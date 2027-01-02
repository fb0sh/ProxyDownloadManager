// =============================================================================
// background.js — ProxyDM Browser Extension
//
// Intercept downloads with full request context, ACK-gated cancel, media
// sniffing, and a toolbar popup for connection / capture / skip-once.
// Source of truth: shared/. Run build.sh to sync browser folders.
// =============================================================================

import {
  buildDownloadRequest,
  parseAck,
  filterHeaders,
  mediaDedupKey,
  mediaHeaders,
  isMediaResponse,
  panelVisible,
  addHiddenHost,
  removeHiddenHost,
  shouldSkipMediaUrl,
  interceptDecision,
  parseResponseSizingValues,
  parseContentDispositionFilename,
  normalizeMediaUrl,
  navigationClearsMedia,
  describeMediaItem,
  originOf,
  PROTOCOL_VERSION,
} from "./protocol.js";
import { t } from "./i18n.js";

const DEBUG = false;
const WS_URL = "ws://127.0.0.1:18999";
const CLAIM_TIMEOUT_MS = 800;
const ADD_TIMEOUT_MS = 3000;
const WS_PING_MS = 20000;
const WAKE_CONNECT_MS = 450;
const RECONNECT_BASE_MS = 1500;
const RECONNECT_MAX_MS = 20000;

let ws = null;
let reconnectTimer = null;
let reconnectAttempt = 0;
let pingTimer = null;
let awaitingPong = false;
let sessionSaveTimer = null;
let sessionSaveMaxTimer = null;
let sessionDirtyMedia = false;
let sessionDirtyTitles = false;
let statusBroadcastTimer = null;
let lastIconStateKey = "";
let menuGeneration = 0;
let lastNotRunningNotificationAt = 0;
let connected = false;
let downloaderVersion = "";
const pendingRequests = new Map();
const openWaiters = new Set();
const pendingTabPushes = new Map();

const startedAt = Date.now();
let browserStartedAt = startedAt;
let sessionStartLoaded = false;
const STARTUP_GRACE_MS = 10000;
const NOT_RUNNING_NOTIFICATION_COOLDOWN_MS = 15000;

const STORAGE_KEY = "proxydm_enabled";
const SETTINGS_KEY = "proxydm_settings";
const BYPASS_NEXT_KEY = "proxydm_bypass_next";
const SESSION_MEDIA_KEY = "proxydm_session_media";
const SESSION_TITLES_KEY = "proxydm_session_titles";
const SESSION_BROWSER_START_KEY = "proxydm_browser_started_at";
// Media sniffing and the on-page panel are their own switches, deliberately
// separate from proxydm_enabled (which gates interception): a user may want
// downloads intercepted without a panel on every page, or the reverse.
const SNIFF_KEY = "proxydm_sniff";
const PANEL_KEY = "proxydm_panel";
const HIDDEN_HOSTS_KEY = "proxydm_panel_hidden_hosts";

const defaultSettings = {
  minSize: 0,
  ignoredDomains: "",
  ignoredExtensions: "ico,svg,json,woff,woff2,ttf,map",
  interceptTypes: "",
};

const mediaByTab = new Map();
const tabTitles = new Map();
const lastTabUrl = new Map();
const determinedFilenames = new Map();
const requestCtx = new Map();
// Request headers the browser actually sent, by requestId, waiting for the
// response that follows. This is the ground truth a sniffed download must
// replay: Origin / Referer / Accept / Authorization as the site saw them.
const sentHeaders = new Map();
// Entries are read long after the response, when the user clicks Download, so
// the map is bounded rather than cleaned per request.
const REQUEST_CTX_MAX = 500;
const SENT_HEADERS_MAX = 500;
const SESSION_PERSIST_DEBOUNCE_MS = 600;
const SESSION_PERSIST_MAX_WAIT_MS = 2000;
const WEB_REQUEST_TYPES = [
  "main_frame",
  "sub_frame",
  "media",
  "xmlhttprequest",
  "object",
  "other",
];
const SKIP_REQUEST_TYPES = new Set([
  "stylesheet",
  "font",
  "image",
  "imageset",
  "ping",
  "csp_report",
  "script",
]);
const entryBaseKey = new WeakMap();
const bypassTabs = new Set();
const passthroughUntil = new Map();

function isHttpUrl(url) {
  return typeof url === "string" && (url.startsWith("http://") || url.startsWith("https://"));
}

let runtimeEnabled = true;
let runtimeSettings = { ...defaultSettings };
let runtimeSniff = true;
let runtimePanel = true;
let runtimeHiddenHosts = [];
let bypassNext = false;
let activeTabId = null;

function debug(...args) {
  if (DEBUG) console.debug("[ProxyDM]", ...args);
}

function isEnabled() {
  return runtimeEnabled;
}

function getSettings() {
  return runtimeSettings;
}

function safeCall(fn) {
  try {
    const res = fn();
    if (res && typeof res.then === "function") res.catch(() => {});
  } catch {
    /* ignore transient extension API errors */
  }
}

async function setEnabled(enabled) {
  await runtimeReady;
  const next = !!enabled;
  runtimeEnabled = next;
  await chrome.storage.local.set({ [STORAGE_KEY]: next });
  updateIcon(next);
  broadcastStatus();
  if (next) {
    createContextMenus();
    reconnectAttempt = 0;
    connect();
  } else {
    destroyContextMenus();
    disconnect();
  }
}

function updateIcon(enabled) {
  const stateKey = `${enabled ? 1 : 0}|${connected ? 1 : 0}`;
  if (stateKey === lastIconStateKey) return;
  lastIconStateKey = stateKey;
  const suffix = enabled ? "" : "_off";
  safeCall(() =>
    chrome.action.setIcon({
      path: {
        16: `icons/icon16${suffix}.png`,
        48: `icons/icon48${suffix}.png`,
        128: `icons/icon128${suffix}.png`,
      },
    }),
  );
  const title = connected
    ? t("actionConnected")
    : enabled
      ? t("actionOffline")
      : t("actionDisabled");
  safeCall(() => chrome.action.setTitle({ title }));
  if (!enabled) {
    safeCall(() => chrome.action.setBadgeText({ text: "✕" }));
    safeCall(() => chrome.action.setBadgeBackgroundColor({ color: "#C2373A" }));
    safeCall(() => chrome.action.setBadgeTextColor?.({ color: "#FFFFFF" }));
  } else if (!connected) {
    safeCall(() => chrome.action.setBadgeText({ text: "!" }));
    safeCall(() => chrome.action.setBadgeBackgroundColor({ color: "#9A6200" }));
    safeCall(() => chrome.action.setBadgeTextColor?.({ color: "#FFFFFF" }));
  } else {
    safeCall(() => chrome.action.setBadgeText({ text: "" }));
  }
}

function settleOpenWaiters(ok) {
  for (const resolve of openWaiters) resolve(ok);
  openWaiters.clear();
}

function startPing() {
  stopPing();
  awaitingPong = false;
  pingTimer = setInterval(() => {
    const socket = ws;
    if (!socket || socket.readyState !== WebSocket.OPEN) return;
    if (awaitingPong) {
      debug("ws ping timeout; reconnecting");
      handleSocketClosed(socket, true);
      return;
    }
    awaitingPong = true;
    try {
      socket.send(JSON.stringify({ action: "ping" }));
    } catch {
      handleSocketClosed(socket, true);
    }
  }, WS_PING_MS);
}

function stopPing() {
  if (pingTimer) {
    clearInterval(pingTimer);
    pingTimer = null;
  }
  awaitingPong = false;
}

function ensureConnected(timeoutMs = WAKE_CONNECT_MS) {
  if (connected && ws && ws.readyState === WebSocket.OPEN) {
    return Promise.resolve(true);
  }
  if (!runtimeEnabled) return Promise.resolve(false);
  reconnectAttempt = 0;
  connect();
  if (connected && ws && ws.readyState === WebSocket.OPEN) {
    return Promise.resolve(true);
  }
  return new Promise((resolve) => {
    let done = false;
    const finish = (ok) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      openWaiters.delete(finish);
      resolve(ok);
    };
    const timer = setTimeout(() => finish(false), timeoutMs);
    openWaiters.add(finish);
  });
}

function flushSessionPersist() {
  if (sessionSaveTimer) {
    clearTimeout(sessionSaveTimer);
    sessionSaveTimer = null;
  }
  if (sessionSaveMaxTimer) {
    clearTimeout(sessionSaveMaxTimer);
    sessionSaveMaxTimer = null;
  }
  if (!chrome.storage?.session?.set) return;
  const writeMedia = sessionDirtyMedia;
  const writeTitles = sessionDirtyTitles;
  sessionDirtyMedia = false;
  sessionDirtyTitles = false;
  if (!writeMedia && !writeTitles) return;
  const payload = {};
  if (writeMedia) {
    const mediaObj = {};
    let count = 0;
    for (const [tabId, list] of mediaByTab.entries()) {
      if (count >= 16) break;
      mediaObj[tabId] = list.slice(0, 30);
      count += 1;
    }
    payload[SESSION_MEDIA_KEY] = mediaObj;
  }
  if (writeTitles) {
    const titleObj = {};
    for (const [tabId, title] of tabTitles.entries()) {
      titleObj[tabId] = title;
    }
    payload[SESSION_TITLES_KEY] = titleObj;
  }
  safeCall(() => chrome.storage.session.set(payload));
}

function scheduleSessionPersist(opts) {
  if (!chrome.storage?.session?.set) return;
  if (!opts) {
    sessionDirtyMedia = true;
    sessionDirtyTitles = true;
  } else {
    if (opts.media) sessionDirtyMedia = true;
    if (opts.titles) sessionDirtyTitles = true;
  }
  if (sessionSaveTimer) clearTimeout(sessionSaveTimer);
  sessionSaveTimer = setTimeout(flushSessionPersist, SESSION_PERSIST_DEBOUNCE_MS);
  if (!sessionSaveMaxTimer) {
    sessionSaveMaxTimer = setTimeout(flushSessionPersist, SESSION_PERSIST_MAX_WAIT_MS);
  }
}

function handleSocketClosed(socket, forceClose = false) {
  if (ws !== socket) return;
  stopPing();
  connected = false;
  downloaderVersion = "";
  ws = null;
  if (forceClose) {
    try {
      socket.close();
    } catch {
      /* already closing */
    }
  }
  settleOpenWaiters(false);
  failPending();
  updateIcon(runtimeEnabled);
  broadcastStatus();
  scheduleReconnect();
}

function connect() {
  if (!runtimeEnabled) return;
  if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) return;
  if (reconnectTimer) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  let socket;
  try {
    socket = new WebSocket(WS_URL);
  } catch {
    settleOpenWaiters(false);
    scheduleReconnect();
    return;
  }
  ws = socket;
  socket.onopen = () => {
    if (ws !== socket) return;
    connected = true;
    reconnectAttempt = 0;
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
    startPing();
    settleOpenWaiters(true);
    updateIcon(runtimeEnabled);
    broadcastStatus();
  };
  socket.onmessage = (evt) => {
    if (ws !== socket) return;
    awaitingPong = false;
    let parsed = null;
    try {
      parsed = JSON.parse(evt.data);
    } catch {
      parsed = null;
    }
    if (parsed && parsed.type === "pong") return;
    if (parsed && parsed.type === "hello") {
      downloaderVersion = String(parsed.version || "");
      broadcastStatus();
      return;
    }
    settleAck(evt.data);
  };
  socket.onclose = () => handleSocketClosed(socket, false);
  socket.onerror = () => handleSocketClosed(socket, true);
}

function scheduleReconnect() {
  if (!runtimeEnabled) return;
  if (reconnectTimer) return;
  const base = Math.min(RECONNECT_MAX_MS, RECONNECT_BASE_MS * Math.pow(2, reconnectAttempt));
  reconnectAttempt = Math.min(reconnectAttempt + 1, 6);
  const jitter = Math.floor(Math.random() * 250);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    connect();
  }, base + jitter);
}

function disconnect() {
  stopPing();
  reconnectAttempt = 0;
  settleOpenWaiters(false);
  if (reconnectTimer) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  if (ws) {
    const socket = ws;
    ws = null;
    connected = false;
    downloaderVersion = "";
    failPending();
    try {
      socket.close();
    } catch {
      /* already closing */
    }
  } else {
    connected = false;
    downloaderVersion = "";
    failPending();
  }
}

function failPending() {
  const pending = [...pendingRequests.values()];
  pendingRequests.clear();
  for (const item of pending) item.finish(false);
}

function settleAck(data) {
  const ack = parseAck(data);
  if (ack.requestId && pendingRequests.has(ack.requestId)) {
    const pending = pendingRequests.get(ack.requestId);
    pendingRequests.delete(ack.requestId);
    pending.finish(ack.accepted === true);
    return;
  }
  // Older desktop builds omit request_id. Only accept that when a single
  // request is in flight, so two downloads cannot take each other's ACK.
  if (!ack.requestId && pendingRequests.size === 1) {
    const [id, pending] = pendingRequests.entries().next().value;
    pendingRequests.delete(id);
    pending.finish(ack.accepted === true);
  }
}

function sendReliable(payload, timeoutMs = ADD_TIMEOUT_MS) {
  const requestId = (payload && payload.request_id) || crypto.randomUUID();
  if (payload && typeof payload === "object") payload.request_id = requestId;
  return new Promise((resolve) => {
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      resolve(false);
      return;
    }
    let finished = false;
    const finish = (ok) => {
      if (finished) return;
      finished = true;
      clearTimeout(timer);
      pendingRequests.delete(requestId);
      resolve(ok);
    };
    const timer = setTimeout(() => finish(false), timeoutMs);
    pendingRequests.set(requestId, { finish });
    try {
      ws.send(JSON.stringify(payload));
    } catch {
      finish(false);
    }
  });
}

function createContextMenus() {
  const gen = ++menuGeneration;
  chrome.contextMenus.removeAll(() => {
    void chrome.runtime.lastError;
    if (gen !== menuGeneration || !runtimeEnabled) return;
    const swallow = () => {
      void chrome.runtime.lastError;
    };
    chrome.contextMenus.create(
      { id: "dl-link", title: t("menuLink"), contexts: ["link", "video", "audio"] },
      swallow,
    );
    chrome.contextMenus.create({ id: "dl-page", title: t("menuPage"), contexts: ["page"] }, swallow);
    chrome.contextMenus.create(
      { id: "dl-sel", title: t("menuSel"), contexts: ["selection"] },
      swallow,
    );
  });
}

function destroyContextMenus() {
  menuGeneration += 1;
  chrome.contextMenus.removeAll(() => {
    void chrome.runtime.lastError;
  });
}

async function extractSelectedUrlsFromTab(tab, fallbackText) {
  if (tab?.id != null) {
    const reply = await new Promise((resolve) => {
      try {
        chrome.tabs.sendMessage(tab.id, { action: "proxydm-extract-selection" }, (res) => {
          void chrome.runtime.lastError;
          resolve(res || null);
        });
      } catch {
        resolve(null);
      }
    });
    if (Array.isArray(reply?.urls) && reply.urls.length > 0) {
      return [...new Set(reply.urls.filter((u) => /^https?:/i.test(u)))].slice(0, 20);
    }
  }
  const single = extractUrl(fallbackText);
  return single ? [single] : [];
}

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  await runtimeReady;
  if (info.menuItemId === "dl-sel") {
    const urls = await extractSelectedUrlsFromTab(tab, info.selectionText);
    if (!urls.length) return;
    await ensureConnected();
    let anyFailed = false;
    for (const url of urls) {
      const req = await buildFromTab(url, tab);
      if (!(await sendReliable(req))) anyFailed = true;
    }
    if (anyFailed) notifyNotRunning();
    return;
  }
  let url = null;
  switch (info.menuItemId) {
    case "dl-link":
      url = info.linkUrl || info.srcUrl;
      break;
    case "dl-page":
      url = tab?.url;
      break;
  }
  if (!url) return;
  await ensureConnected();
  const req = await buildFromTab(url, tab);
  if (!(await sendReliable(req))) notifyNotRunning();
});

chrome.downloads?.onDeterminingFilename?.addListener?.((item, suggest) => {
  if (item?.id != null && item.filename) {
    determinedFilenames.set(item.id, basename(item.filename));
    if (determinedFilenames.size > 200) {
      const oldest = determinedFilenames.keys().next().value;
      if (oldest !== undefined) determinedFilenames.delete(oldest);
    }
  }
  if (typeof suggest === "function") suggest();
});

function pauseBrowserDownload(id) {
  return new Promise((resolve) => {
    try {
      chrome.downloads.pause(id, () => {
        void chrome.runtime.lastError;
        resolve();
      });
    } catch {
      resolve();
    }
  });
}

function resumeBrowserDownload(id) {
  try {
    chrome.downloads.resume(id, () => {
      void chrome.runtime.lastError;
    });
  } catch {
    /* already completed or cancelled */
  }
}

function eraseBrowserDownload(id) {
  try {
    chrome.downloads.erase({ id }, () => {
      void chrome.runtime.lastError;
    });
  } catch {
    /* already erased */
  }
}

chrome.downloads.onCreated.addListener((item) => {
  const downloadUrl = getDownloadUrl(item);
  if (consumePassthrough(downloadUrl, item.url, item.finalUrl)) {
    debug("passthrough", item.id);
    return;
  }
  const once = bypassNext;
  const held = activeTabId != null && bypassTabs.has(activeTabId);
  const ctx = requestCtx.get(downloadUrl) || requestCtx.get(item.url) || null;
  const resolvedFilename =
    basename(item.filename) ||
    determinedFilenames.get(item.id) ||
    ctx?.filename ||
    filenameFromUrl(downloadUrl);
  const resolvedSize = item.fileSize > 0 ? item.fileSize : ctx?.totalSize || 0;
  const isHls =
    /\.m3u8(\?|#|$)/i.test(downloadUrl) ||
    String(ctx?.contentType || "").toLowerCase().includes("mpegurl");
  // Non-Range chunked dynamic streams (`Content-Length` absent/0 AND `Accept-Ranges != bytes`)
  // gain 0% from multi-threading and risk burning one-time export tokens on re-fetch.
  const knownDynamicStream = !!(
    ctx &&
    !isHls &&
    resolvedSize <= 0 &&
    ctx.statusCode === 200 &&
    ctx.acceptRanges !== "bytes"
  );

  const isSocketOpen = !!(connected && ws && ws.readyState === WebSocket.OPEN);
  const baseInput = {
    enabled: runtimeEnabled,
    connected: isSocketOpen,
    url: downloadUrl,
    method: item.method || "GET",
    filename: resolvedFilename,
    fileSize: resolvedSize,
    knownDynamicStream,
    settings: runtimeSettings,
    bypass: once || held,
    restored: isRestoredDownloadEvent(item),
  };

  const decision = interceptDecision(baseInput);
  if (decision.take) {
    void takeover(item, downloadUrl);
    return;
  }

  // MV3 Service Worker wake-up path: if we declined because the SW woke cold
  // (either `ws` hasn't reconnected yet or `browserStartedAt`/settings haven't
  // loaded from storage), pause briefly, await `runtimeReady`, re-evaluate the
  // full decision with loaded settings/bypassNext/restored, and take over or resume.
  const mayNeedColdWakeCheck =
    (decision.reason === "offline" ||
      (decision.reason === "restored" &&
        !sessionStartLoaded &&
        (!item.state || item.state === "in_progress"))) &&
    runtimeEnabled &&
    interceptDecision({ ...baseInput, connected: true, restored: false }).take;

  if (mayNeedColdWakeCheck) {
    void (async () => {
      await pauseBrowserDownload(item.id);
      await runtimeReady;
      const freshOnce = bypassNext;
      const freshHeld = activeTabId != null && bypassTabs.has(activeTabId);
      const postWake = interceptDecision({
        ...baseInput,
        enabled: runtimeEnabled,
        connected: true,
        settings: runtimeSettings,
        bypass: freshOnce || freshHeld,
        restored: isRestoredDownloadEvent(item),
      });
      if (!postWake.take) {
        if (postWake.reason === "bypass" && freshOnce) clearBypassNext();
        resumeBrowserDownload(item.id);
        return;
      }
      const woke = await ensureConnected(WAKE_CONNECT_MS);
      if (woke) {
        await takeover(item, downloadUrl, { wasPaused: true });
      } else {
        resumeBrowserDownload(item.id);
        notifyNotRunning({ allowStartupGrace: true });
      }
    })();
    return;
  }

  if (decision.reason === "bypass" && once) clearBypassNext();
  debug("skip", item.id, decision.reason);
});

function clearBypassNext() {
  bypassNext = false;
  safeCall(() => chrome.storage.session?.set?.({ [BYPASS_NEXT_KEY]: false }));
  broadcastStatus();
}

function prunePassthrough(now) {
  for (const [key, until] of passthroughUntil.entries()) {
    if (until < now) passthroughUntil.delete(key);
  }
}

function allowPassthrough(url) {
  if (!url) return;
  const now = Date.now();
  if (passthroughUntil.size > 32) prunePassthrough(now);
  passthroughUntil.set(url, now + 15000);
}

function consumePassthrough(...urls) {
  if (passthroughUntil.size === 0) return false;
  const now = Date.now();
  let matched = false;
  for (const url of urls) {
    if (!url || !passthroughUntil.has(url)) continue;
    const until = passthroughUntil.get(url);
    passthroughUntil.delete(url);
    if (now <= until) matched = true;
  }
  if (passthroughUntil.size > 32) prunePassthrough(now);
  return matched;
}

async function takeover(item, downloadUrl, { wasPaused = false } = {}) {
  const started = Date.now();
  const requestId = crypto.randomUUID();
  const ctx = requestCtx.get(downloadUrl) || requestCtx.get(item.url) || {};
  const filename =
    basename(item.filename) ||
    determinedFilenames.get(item.id) ||
    ctx.filename ||
    filenameFromUrl(downloadUrl);
  debug(`intercept #${item.id}`);
  const claimed = await sendReliable(
    {
      protocol_version: PROTOCOL_VERSION,
      request_id: requestId,
      action: "claim",
      url: downloadUrl,
      filename,
    },
    CLAIM_TIMEOUT_MS,
  );
  if (!claimed) {
    debug(`claim failed #${item.id}`);
    if (wasPaused) resumeBrowserDownload(item.id);
    notifyNotRunning({ allowStartupGrace: true });
    return;
  }
  debug(`claim accepted in ${Date.now() - started}ms`);

  const state = await cancelDownload(item.id);
  debug(`browser download cancelled in ${Date.now() - started}ms state=${state}`);
  if (state === "complete") {
    debug(`already complete #${item.id}; leaving the browser file`);
    return;
  }
  if (state === "in_progress") {
    debug(`cancel did not stop #${item.id}`);
    if (wasPaused) resumeBrowserDownload(item.id);
    return;
  }

  const tab = await activeTab();
  const req = await buildFromDownload(item, tab, requestId);
  let sent = await sendReliable(req);
  if (!sent) sent = await sendReliable(req);
  if (!sent) {
    debug(`add failed, restoring browser download #${item.id}`);
    restoreBrowserDownload(item, downloadUrl);
    notifyNotRunning({ allowStartupGrace: true });
    return;
  }
  debug(`full request sent in ${Date.now() - started}ms`);
  eraseBrowserDownload(item.id);
}

function downloadState(id) {
  return new Promise((resolve) => {
    try {
      chrome.downloads.search({ id }, (items) => {
        void chrome.runtime.lastError;
        resolve((items && items[0] && items[0].state) || "interrupted");
      });
    } catch {
      resolve("interrupted");
    }
  });
}

async function cancelDownload(id) {
  await new Promise((resolve) => {
    try {
      chrome.downloads.cancel(id, () => {
        void chrome.runtime.lastError;
        resolve();
      });
    } catch {
      resolve();
    }
  });
  let state = await downloadState(id);
  // Cancel is sometimes visible one tick later. One short re-read avoids
  // treating a successful cancel as "still downloading".
  if (state === "in_progress") {
    await new Promise((resolve) => setTimeout(resolve, 40));
    state = await downloadState(id);
  }
  return state;
}

function restoreBrowserDownload(item, url) {
  allowPassthrough(url);
  allowPassthrough(item.url);
  allowPassthrough(item.finalUrl);
  const filename = basename(item.filename);
  const start = (withName) => {
    const options = { url, conflictAction: "uniquify", saveAs: false };
    if (withName && filename) options.filename = filename;
    try {
      chrome.downloads.download(options, (downloadId) => {
        const err = chrome.runtime.lastError;
        if ((err || downloadId == null) && withName && filename) {
          start(false);
          return;
        }
        if (!err && downloadId != null) eraseBrowserDownload(item.id);
      });
    } catch {
      /* cancelled entry stays so the user can retry it */
    }
  };
  start(true);
}

function basename(path) {
  if (!path) return "";
  const parts = String(path).split(/[/\\]/);
  return parts[parts.length - 1] || "";
}

async function activeTab() {
  const focused = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  const usable = focused.find((t) => t.id >= 0 && t.url && !t.url.startsWith("chrome-extension:") && !t.url.startsWith("moz-extension:"));
  if (usable) return usable;
  const all = await chrome.tabs.query({ active: true });
  return all.find((t) => t.url && !String(t.url).startsWith("chrome-extension:") && !String(t.url).startsWith("moz-extension:")) || all[0];
}

async function buildFromTab(url, tab) {
  const cookies = await cookiesFor(url, tab);
  const pageUrl = tab?.url || "";
  const headers = mediaHeaders({ url, pageUrl, cookies, userAgent: navigator.userAgent });
  return buildDownloadRequest({
    url,
    filename: filenameFromUrl(url),
    referrer: headers.Referer || pageUrl,
    tabUrl: pageUrl,
    cookies,
    userAgent: navigator.userAgent,
    headers,
  });
}

function getCtxRequestHeaders(ctx) {
  if (!ctx) return null;
  if (!ctx.requestHeaders && ctx.rawRequestHeaders) {
    ctx.requestHeaders = filterHeaders(ctx.rawRequestHeaders);
    ctx.rawRequestHeaders = null;
  }
  return ctx.requestHeaders || null;
}

async function buildFromDownload(item, tab, requestId) {
  const url = getDownloadUrl(item);
  const cookies = await cookiesFor(url, tab);
  const finalCtx = requestCtx.get(url);
  const originCtx = requestCtx.get(item.url);
  const crossOriginRedirect =
    item.finalUrl && item.url && originOf(item.finalUrl) !== originOf(item.url);
  const ctx = finalCtx || originCtx || {};
  // Cross-origin redirects (e.g. app.site.com -> s3.amazonaws.com presigned URL):
  // never replay the first hop's `Authorization` header onto a third-party CDN
  // unless Chrome itself sent it on the final hop (S3 rejects dual auth with 400).
  let capturedHeaders = getCtxRequestHeaders(finalCtx);
  const originHeaders = !capturedHeaders ? getCtxRequestHeaders(originCtx) : null;
  if (!capturedHeaders && originHeaders) {
    if (crossOriginRedirect) {
      const safe = { ...originHeaders };
      delete safe.Authorization;
      delete safe.Cookie;
      capturedHeaders = safe;
    } else {
      capturedHeaders = originHeaders;
    }
  }
  const pageUrl = item.referrer || ctx.pageUrl || tab?.url || "";
  const headers = mediaHeaders({
    captured: capturedHeaders,
    url,
    pageUrl,
    cookies,
    userAgent: navigator.userAgent,
  });
  const resolvedName =
    basename(item.filename) ||
    determinedFilenames.get(item.id) ||
    ctx.filename ||
    filenameFromUrl(url);
  determinedFilenames.delete(item.id);
  return buildDownloadRequest({
    requestId,
    action: "add",
    url: item.url,
    finalUrl: item.finalUrl || item.url,
    filename: resolvedName,
    method: item.method || "GET",
    referrer: headers.Referer || pageUrl,
    tabUrl: ctx.pageUrl || tab?.url || "",
    cookies,
    userAgent: navigator.userAgent,
    headers,
    contentType: item.mime || ctx.contentType || "",
    contentLength: item.fileSize > 0 ? item.fileSize : ctx.totalSize || ctx.contentLength || 0,
  });
}

async function resolveCookieStoreId(tab) {
  if (!tab) return undefined;
  if (tab.cookieStoreId) return tab.cookieStoreId;
  if (!tab.incognito || !chrome.cookies?.getAllCookieStores) return undefined;
  try {
    const stores = await chrome.cookies.getAllCookieStores();
    const match = stores.find((s) => Array.isArray(s.tabIds) && s.tabIds.includes(tab.id));
    return match?.id;
  } catch {
    return undefined;
  }
}

async function cookiesFor(url, tab) {
  if (!chrome.cookies?.getAll) return "";
  try {
    const query = { url };
    const storeId = await resolveCookieStoreId(tab);
    if (storeId) query.storeId = storeId;
    const list = await chrome.cookies.getAll(query);
    return list.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return "";
  }
}

function filenameFromUrl(url) {
  try {
    const u = new URL(url);
    const last = u.pathname.split("/").filter(Boolean).pop() || "";
    return decodeURIComponent(last);
  } catch {
    return "";
  }
}

/** Store raw browser request headers lazily; filter only on actual download/media hits. */
function onBeforeSendHeaders(details) {
  if (!runtimeEnabled && !runtimeSniff) return;
  if (details.method === "OPTIONS" || SKIP_REQUEST_TYPES.has(details.type)) return;
  if (!isHttpUrl(details.url)) return;
  const raw = details.requestHeaders;
  sentHeaders.delete(details.requestId);
  if (!raw || raw.length === 0) return;
  sentHeaders.set(details.requestId, raw);
  if (sentHeaders.size > SENT_HEADERS_MAX) {
    const oldest = sentHeaders.keys().next().value;
    if (oldest !== undefined) sentHeaders.delete(oldest);
  }
}

/** A request is over: its headers are no longer needed. */
function forgetSentHeaders(details) {
  sentHeaders.delete(details.requestId);
}

function baseKeyOfEntry(entry) {
  let k = entryBaseKey.get(entry);
  if (!k) {
    k = mediaDedupKey(entry.url, "");
    entryBaseKey.set(entry, k);
  }
  return k;
}

function refreshMediaLabels(entry, fallbackTitle = "") {
  const pageTitle = entry.pageTitle || fallbackTitle || "";
  if (pageTitle) entry.pageTitle = pageTitle;
  const desc = describeMediaItem({
    url: entry.url,
    contentType: entry.contentType,
    pageTitle: entry.pageTitle,
    filename: entry.filename,
    resolution: entry.resolution,
  });
  entry.kind = desc.kind;
  entry.badge = desc.badge;
  entry.displayName = desc.displayName;
  entry.suggestedFilename = desc.suggestedFilename;
  return entry;
}

function upsertMediaForTab(tabId, candidate) {
  if (tabId == null || tabId < 0) return false;
  const cleanUrl = normalizeMediaUrl(candidate.url);
  if (!cleanUrl) return false;
  const rawType = candidate.contentType ? String(candidate.contentType) : "";
  const semi = rawType.indexOf(";");
  const type = (semi === -1 ? rawType : rawType.slice(0, semi)).trim();
  const key = mediaDedupKey(cleanUrl, type);
  const baseKey = mediaDedupKey(cleanUrl, "");
  const list = mediaByTab.get(tabId) || [];
  const pageTitle = candidate.pageTitle || tabTitles.get(tabId) || "";
  let existing = null;
  for (let i = 0; i < list.length; i += 1) {
    const m = list[i];
    if (
      m.key === key ||
      ((candidate.fromDom || m.fromDom || !type || !m.contentType) &&
        baseKeyOfEntry(m) === baseKey)
    ) {
      existing = m;
      break;
    }
  }
  if (existing) {
    const prevUrl = existing.url;
    const prevType = existing.contentType;
    const prevSize = existing.size || 0;
    const prevBadge = existing.badge;
    const prevName = existing.displayName;
    const prevSuggested = existing.suggestedFilename;
    const prevFilename = existing.filename || "";
    const prevResolution = existing.resolution || "";
    const prevTitle = existing.pageTitle || "";

    if (type && (!candidate.fromDom || !existing.contentType)) {
      existing.contentType = type;
      existing.key = mediaDedupKey(cleanUrl, type);
    }
    if (!candidate.fromDom) existing.fromDom = false;
    if (existing.url !== cleanUrl) {
      existing.url = cleanUrl;
      entryBaseKey.set(existing, baseKey);
    }
    if (candidate.rawUrl) existing.rawUrl = candidate.rawUrl;
    if (candidate.size > 0) existing.size = Math.max(existing.size || 0, candidate.size);
    if (candidate.rawCaptured && candidate.rawCaptured.length > 0) {
      const filtered = filterHeaders(candidate.rawCaptured);
      if (Object.keys(filtered).length > 0) existing.captured = filtered;
    } else if (candidate.captured && Object.keys(candidate.captured).length > 0) {
      existing.captured = candidate.captured;
    }
    if (candidate.filename) existing.filename = candidate.filename;
    if (candidate.resolution) existing.resolution = candidate.resolution;
    if (candidate.pageUrl && !existing.pageUrl) {
      existing.pageUrl = candidate.pageUrl;
      existing.referrer = candidate.pageUrl;
    }
    const effectiveTitle = existing.pageTitle || pageTitle || "";
    if (
      existing.url !== prevUrl ||
      existing.contentType !== prevType ||
      (existing.filename || "") !== prevFilename ||
      (existing.resolution || "") !== prevResolution ||
      effectiveTitle !== prevTitle
    ) {
      refreshMediaLabels(existing, pageTitle);
    }
    // Avoid churning IPC + panel DOM on repeat 206 range chunks whose visible
    // metadata is unchanged.
    return (
      existing.url !== prevUrl ||
      existing.contentType !== prevType ||
      (existing.size || 0) !== prevSize ||
      existing.badge !== prevBadge ||
      existing.displayName !== prevName ||
      existing.suggestedFilename !== prevSuggested
    );
  }

  const captured =
    candidate.rawCaptured && candidate.rawCaptured.length > 0
      ? filterHeaders(candidate.rawCaptured)
      : candidate.captured || {};
  const entry = refreshMediaLabels(
    {
      key,
      url: cleanUrl,
      rawUrl: candidate.rawUrl || candidate.url,
      contentType: type,
      size: candidate.size || 0,
      tabId,
      referrer: candidate.pageUrl || "",
      pageUrl: candidate.pageUrl || "",
      filename: candidate.filename || "",
      resolution: candidate.resolution || "",
      pageTitle,
      fromDom: !!candidate.fromDom,
      // Kept with the hit: the user may click Download long after the
      // request finished and sentHeaders was cleared.
      captured,
      capturedAt: Date.now(),
    },
    pageTitle,
  );
  entryBaseKey.set(entry, baseKey);
  list.unshift(entry);
  if (list.length > 50) list.length = 50;
  mediaByTab.set(tabId, list);
  return true;
}

function onHeadersReceived(details) {
  if (!runtimeEnabled && !runtimeSniff && mediaByTab.size === 0) return;
  if (details.method === "OPTIONS" || SKIP_REQUEST_TYPES.has(details.type)) return;
  if (!isHttpUrl(details.url)) return;

  // Single-pass zero-allocation scan of responseHeaders using name-length dispatch.
  let rawType = "";
  let rawLen = "";
  let rawAccept = "";
  let rawRange = "";
  let cdHeader = "";
  const respHeaders = details.responseHeaders;
  if (respHeaders) {
    for (let i = 0; i < respHeaders.length; i += 1) {
      const h = respHeaders[i];
      if (!h || !h.name || h.value == null) continue;
      const name = h.name;
      const len = name.length;
      if (len === 12) {
        if (name.toLowerCase() === "content-type") rawType = h.value;
      } else if (len === 13) {
        const low = name.toLowerCase();
        if (low === "content-range") rawRange = h.value;
        else if (low === "accept-ranges") rawAccept = h.value;
      } else if (len === 14) {
        if (name.toLowerCase() === "content-length") rawLen = h.value;
      } else if (len === 19) {
        if (name.toLowerCase() === "content-disposition") cdHeader = h.value;
      }
    }
  }

  const semi = rawType.indexOf(";");
  const type = (semi === -1 ? rawType : rawType.slice(0, semi)).trim();
  const typeLower = type.toLowerCase();
  const statusCode = details.statusCode || 0;

  // Clear sniffed media on genuine main-frame document loads (including F5
  // and 304 cached reloads), without wiping media when clicking a download link.
  if (details.type === "main_frame" && details.frameId === 0 && details.tabId >= 0) {
    const isHtmlDocType = typeLower === "text/html" || typeLower === "application/xhtml+xml";
    const isDocumentNavigation =
      (!cdHeader || !/\battachment\b/i.test(cdHeader)) &&
      ((statusCode >= 200 && statusCode < 300 && isHtmlDocType) ||
        (statusCode === 304 && (!typeLower || isHtmlDocType)));
    if (isDocumentNavigation) {
      lastTabUrl.set(details.tabId, details.url);
      const hadTitle = tabTitles.delete(details.tabId);
      const hadMedia = mediaByTab.delete(details.tabId);
      if (hadMedia) {
        scheduleSessionPersist({ media: true, titles: hadTitle });
        broadcastStatus();
        pushMediaForTab(details.tabId, true);
      } else if (hadTitle) {
        scheduleSessionPersist({ titles: true });
      }
    }
  }

  const sizing = parseResponseSizingValues(rawLen, rawAccept, rawRange);
  const cdFilename = cdHeader ? parseContentDispositionFilename(cdHeader) : "";

  // `documentUrl` is the frame the request came from — the page a hotlink
  // check compares against. `initiator` only ever carries its origin.
  const pageUrl = details.documentUrl || details.initiator || "";
  const rawSent = sentHeaders.get(details.requestId) || null;
  if (statusCode >= 200 && statusCode < 400 && statusCode !== 204) {
    requestCtx.delete(details.url);
    requestCtx.set(details.url, {
      rawRequestHeaders: rawSent,
      requestHeaders: null,
      contentType: type,
      contentLength: sizing.contentLength,
      totalSize: sizing.totalSize,
      acceptRanges: sizing.acceptRanges,
      hasContentRange: sizing.hasContentRange,
      statusCode,
      filename: cdFilename,
      pageUrl,
    });
    if (requestCtx.size > REQUEST_CTX_MAX) {
      const oldest = requestCtx.keys().next().value;
      if (oldest !== undefined) requestCtx.delete(oldest);
    }
  }
  // requestCtx above is still filled while sniffing is off: interception
  // needs it. Only media detection is what the switch turns off.
  if (!runtimeSniff) return;
  const tabId = details.tabId;
  if (tabId < 0) return;
  if (details.method && details.method !== "GET") return;
  if (statusCode < 200 || statusCode === 204 || (statusCode >= 300 && statusCode !== 304)) return;
  // Reject non-media responses (99% of XHR/HTML traffic) BEFORE running URL
  // noise regexes or allocating metadata objects.
  if (!isMediaResponse({ url: details.url, contentType: type })) return;
  if (
    shouldSkipMediaUrl(details.url, {
      contentType: type,
      statusCode,
      size: sizing.totalSize,
      hasContentRange: sizing.hasContentRange,
    })
  ) {
    return;
  }
  const changed = upsertMediaForTab(tabId, {
    url: details.url,
    rawUrl: details.url,
    contentType: type,
    size: sizing.totalSize,
    pageUrl,
    filename: cdFilename,
    pageTitle: tabTitles.get(tabId) || "",
    rawCaptured: rawSent,
  });
  if (changed) {
    scheduleSessionPersist({ media: true });
    broadcastStatus();
    pushMediaForTab(tabId);
  }
}

function addWebRequestListener(event, listener, extraSpecs, fallbackSpecs) {
  if (!event) return;
  const typedFilter = { urls: ["<all_urls>"], types: WEB_REQUEST_TYPES };
  const allFilter = { urls: ["<all_urls>"] };
  const attempts = extraSpecs
    ? [
        [typedFilter, extraSpecs],
        [typedFilter, fallbackSpecs],
        [allFilter, extraSpecs],
        [allFilter, fallbackSpecs],
      ]
    : [[typedFilter], [allFilter]];
  for (let i = 0; i < attempts.length; i += 1) {
    const [filter, specs] = attempts[i];
    try {
      if (specs) event.addListener(listener, filter, specs);
      else event.addListener(listener, filter);
      return;
    } catch {
      /* try next browser-compatible filter/spec combination */
    }
  }
}

addWebRequestListener(
  chrome.webRequest?.onBeforeSendHeaders,
  onBeforeSendHeaders,
  ["requestHeaders", "extraHeaders"],
  ["requestHeaders"],
);
addWebRequestListener(
  chrome.webRequest?.onHeadersReceived,
  onHeadersReceived,
  ["responseHeaders", "extraHeaders"],
  ["responseHeaders"],
);
addWebRequestListener(chrome.webRequest?.onCompleted, forgetSentHeaders);
addWebRequestListener(chrome.webRequest?.onErrorOccurred, forgetSentHeaders);

chrome.tabs?.onUpdated?.addListener((tabId, changeInfo, tab) => {
  // Clear sniffed media only on genuine document/video navigations, NOT on
  // cosmetic SPA `history.replaceState` tracking-param cleanups (e.g. Bilibili
  // stripping `spm_id_from` 1s into playback) or lazy subframe loads.
  if (changeInfo.url) {
    const prev = lastTabUrl.get(tabId);
    lastTabUrl.set(tabId, changeInfo.url);
    if (prev && navigationClearsMedia(prev, changeInfo.url)) {
      mediaByTab.delete(tabId);
      tabTitles.delete(tabId);
      scheduleSessionPersist();
      broadcastStatus();
      pushMediaForTab(tabId, true);
    }
  } else if (tab?.url && !lastTabUrl.has(tabId)) {
    lastTabUrl.set(tabId, tab.url);
  }

  if (changeInfo.title && changeInfo.title !== tabTitles.get(tabId)) {
    tabTitles.set(tabId, changeInfo.title);
    const list = mediaByTab.get(tabId);
    if (list && list.length > 0) {
      for (const item of list) {
        item.pageTitle = changeInfo.title;
        refreshMediaLabels(item, changeInfo.title);
      }
      scheduleSessionPersist();
      broadcastStatus();
      pushMediaForTab(tabId);
    }
  }
});

function cleanupTabState(tabId) {
  const pending = pendingTabPushes.get(tabId);
  if (pending) {
    clearTimeout(pending.timer);
    pendingTabPushes.delete(tabId);
  }
  const hadMedia = mediaByTab.delete(tabId);
  const hadTitle = tabTitles.delete(tabId);
  lastTabUrl.delete(tabId);
  bypassTabs.delete(tabId);
  if (hadMedia || hadTitle) scheduleSessionPersist({ media: hadMedia, titles: hadTitle });
  if (activeTabId === tabId) activeTabId = null;
}

chrome.tabs?.onRemoved?.addListener(cleanupTabState);
chrome.tabs?.onReplaced?.addListener((_addedTabId, removedTabId) => {
  cleanupTabState(removedTabId);
});

chrome.tabs?.onActivated?.addListener((info) => {
  activeTabId = info.tabId;
});

function arraysEqual(a, b) {
  if (a === b) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

chrome.storage?.onChanged?.addListener((changes, area) => {
  if (area === "local") {
    let shouldPush = false;
    let shouldReset = false;
    if (changes[STORAGE_KEY]) runtimeEnabled = changes[STORAGE_KEY].newValue !== false;
    if (changes[SETTINGS_KEY]) {
      runtimeSettings = { ...defaultSettings, ...(changes[SETTINGS_KEY].newValue || {}) };
    }
    if (changes[SNIFF_KEY]) {
      const nextSniff = changes[SNIFF_KEY].newValue !== false;
      if (nextSniff !== runtimeSniff) {
        runtimeSniff = nextSniff;
        shouldPush = true;
      }
    }
    if (changes[PANEL_KEY]) {
      const nextPanel = changes[PANEL_KEY].newValue !== false;
      if (nextPanel !== runtimePanel) {
        runtimePanel = nextPanel;
        shouldPush = true;
        shouldReset = true;
      }
    }
    if (changes[HIDDEN_HOSTS_KEY]) {
      const nextHosts = Array.isArray(changes[HIDDEN_HOSTS_KEY].newValue)
        ? changes[HIDDEN_HOSTS_KEY].newValue
        : [];
      if (!arraysEqual(nextHosts, runtimeHiddenHosts)) {
        runtimeHiddenHosts = nextHosts;
        shouldPush = true;
      }
    }
    if (shouldPush) pushMediaToAllTabs(shouldReset);
  }
  if (area === "session" && changes[BYPASS_NEXT_KEY]) {
    bypassNext = !!changes[BYPASS_NEXT_KEY].newValue;
  }
});

chrome.runtime.onMessage.addListener((request, sender, sendResponse) => {
  if (request.action === "sendUrl") {
    (async () => {
      await runtimeReady;
      await ensureConnected();
      const req = await buildFromTab(request.url, sender.tab);
      const ok = await sendReliable(req);
      sendResponse({ ok });
    })();
    return true;
  }
  if (request.action === "page-meta") {
    (async () => {
      await runtimeReady;
      const tabId = sender.tab?.id;
      if (tabId == null || tabId < 0) {
        sendResponse({ ok: false });
        return;
      }
      let changed = false;
      if (request.title) {
        const nextTitle = String(request.title);
        if (nextTitle !== tabTitles.get(tabId)) {
          tabTitles.set(tabId, nextTitle);
          const existing = mediaByTab.get(tabId);
          if (existing && existing.length > 0) {
            for (const item of existing) {
              item.pageTitle = nextTitle;
              refreshMediaLabels(item, nextTitle);
            }
            changed = true;
          }
        }
      }
      if (runtimeSniff && Array.isArray(request.mediaElements)) {
        const pageUrl = request.pageUrl || sender.tab?.url || "";
        for (const el of request.mediaElements) {
          const url = String(el?.url || "");
          if (!/^https?:/i.test(url) || shouldSkipMediaUrl(url)) continue;
          const fallbackType = el.type || (el.kind === "audio" ? "audio/mp4" : "video/mp4");
          if (
            upsertMediaForTab(tabId, {
              url,
              rawUrl: url,
              contentType: fallbackType,
              size: 0,
              pageUrl,
              resolution: el.resolution || "",
              pageTitle: tabTitles.get(tabId) || "",
              fromDom: true,
            })
          ) {
            changed = true;
          }
        }
      }
      if (changed) {
        scheduleSessionPersist();
        broadcastStatus();
        pushMediaForTab(tabId);
      }
      sendResponse({ ok: true });
    })();
    return true;
  }
  if (request.action === "proxydm-bypass-change") {
    const tabId = sender.tab?.id;
    if (tabId != null) {
      if (request.bypass) bypassTabs.add(tabId);
      else bypassTabs.delete(tabId);
    }
    sendResponse({ ok: true });
    return;
  }
  if (request.action === "popup-status") {
    (async () => {
      await runtimeReady;
      const enabled = isEnabled();
      const tab = await activeTab();
      let media = mediaByTab.get(tab?.id ?? -1) || [];
      if (media.length === 0) {
        for (const list of mediaByTab.values()) {
          if (list.length) { media = list; break; }
        }
      }
      const settings = getSettings();
      sendResponse({
        enabled,
        bypassNext,
        sniff: runtimeSniff,
        panel: runtimePanel,
        hiddenHosts: runtimeHiddenHosts,
        connected,
        downloaderVersion,
        mediaCount: media.length,
        media,
        settings,
      });
    })();
    return true;
  }
  if (request.action === "set-enabled") {
    setEnabled(!!request.enabled).then(() => sendResponse({ ok: true }));
    return true;
  }
  if (request.action === "save-settings") {
    (async () => {
      await runtimeReady;
      const raw = request.settings || {};
      runtimeSettings = {
        ...defaultSettings,
        ...runtimeSettings,
        ...raw,
        minSize: Math.max(0, Math.floor(Number(raw.minSize) || 0)),
      };
      await chrome.storage.local.set({ [SETTINGS_KEY]: runtimeSettings });
      broadcastStatus();
      sendResponse({ ok: true });
    })();
    return true;
  }
  if (request.action === "bypass-next") {
    (async () => {
      await runtimeReady;
      bypassNext = true;
      safeCall(() => chrome.storage.session?.set?.({ [BYPASS_NEXT_KEY]: true }));
      broadcastStatus();
      sendResponse({ ok: true });
    })();
    return true;
  }
  if (request.action === "media-for-tab") {
    (async () => {
      await runtimeReady;
      const tab = sender.tab || (await activeTab());
      sendResponse(mediaPayloadForTab(tab));
    })();
    return true;
  }
  if (request.action === "set-sniff") {
    (async () => {
      await runtimeReady;
      runtimeSniff = request.sniff !== false;
      await chrome.storage.local.set({ [SNIFF_KEY]: runtimeSniff });
      pushMediaToAllTabs();
      broadcastStatus();
      sendResponse({ ok: true, sniff: runtimeSniff });
    })();
    return true;
  }
  if (request.action === "set-panel") {
    (async () => {
      await runtimeReady;
      runtimePanel = request.panel !== false;
      await chrome.storage.local.set({ [PANEL_KEY]: runtimePanel });
      // reset: a page the user closed the panel on gets it back when the
      // switch is turned on, which is the only way to undo that close.
      pushMediaToAllTabs(true);
      broadcastStatus();
      sendResponse({ ok: true, panel: runtimePanel });
    })();
    return true;
  }
  if (request.action === "hide-panel-site") {
    (async () => {
      await runtimeReady;
      const host = String(request.host || hostnameOf(sender.tab?.url || "")).toLowerCase();
      if (host) {
        runtimeHiddenHosts = addHiddenHost(runtimeHiddenHosts, host);
        await chrome.storage.local.set({ [HIDDEN_HOSTS_KEY]: runtimeHiddenHosts });
      }
      pushMediaToAllTabs();
      broadcastStatus();
      sendResponse({ ok: true, hiddenHosts: runtimeHiddenHosts });
    })();
    return true;
  }
  if (request.action === "unhide-panel-site") {
    (async () => {
      await runtimeReady;
      runtimeHiddenHosts = removeHiddenHost(runtimeHiddenHosts, request.host);
      await chrome.storage.local.set({ [HIDDEN_HOSTS_KEY]: runtimeHiddenHosts });
      pushMediaToAllTabs();
      broadcastStatus();
      sendResponse({ ok: true, hiddenHosts: runtimeHiddenHosts });
    })();
    return true;
  }
  if (request.action === "download-media") {
    (async () => {
      await runtimeReady;
      await ensureConnected();
      const tab = request.tabId != null
        ? await chrome.tabs.get(request.tabId).catch(() => null)
        : sender.tab || (await activeTab());
      const list = mediaByTab.get(tab?.id ?? request.tabId ?? -1) || [];
      const hit =
        list.find(
          (m) =>
            (request.key && m.key === request.key) ||
            m.url === request.url ||
            m.rawUrl === request.url,
        ) || {};
      const targetUrl = hit.url || normalizeMediaUrl(request.url) || request.url;
      const cookies = await cookiesFor(targetUrl, tab);
      // The page the media played on, in this order: the frame the request
      // came from, the tab it belongs to, then whatever the caller knew.
      // `details.initiator` is an origin, never a page path, so it is last.
      const pageUrl = hit.pageUrl || tab?.url || request.tabUrl || request.referrer || "";
      const headers = mediaHeaders({
        captured: hit.captured,
        url: targetUrl,
        pageUrl,
        cookies,
        userAgent: navigator.userAgent,
      });
      const filename =
        hit.suggestedFilename ||
        describeMediaItem({
          url: targetUrl,
          contentType: request.contentType || hit.contentType || "",
          pageTitle: tabTitles.get(tab?.id ?? -1) || hit.pageTitle || tab?.title || "",
          filename: hit.filename || "",
          resolution: hit.resolution || "",
        }).suggestedFilename ||
        filenameFromUrl(targetUrl);
      const req = buildDownloadRequest({
        url: targetUrl,
        finalUrl: targetUrl,
        filename,
        referrer: headers.Referer || pageUrl,
        tabUrl: tab?.url || "",
        cookies,
        userAgent: navigator.userAgent,
        headers,
        contentType: request.contentType || hit.contentType || "",
        contentLength: request.size || hit.size || 0,
      });
      const ok = await sendReliable(req);
      if (!ok) notifyNotRunning();
      sendResponse({ ok });
    })();
    return true;
  }
});

function hostnameOf(url) {
  try {
    return new URL(url).hostname;
  } catch {
    return "";
  }
}

/**
 * What the page-side panel needs to know: the sniffed list and whether it
 * belongs on this page. Visibility is decided here, not in the content script,
 * so the rule lives once — in protocol.panelVisible, under test — and the
 * content script never needs the settings or the hidden-site list.
 */
function mediaPayloadForTab(tab, reset) {
  const media = mediaByTab.get(tab?.id ?? -1) || [];
  return {
    media,
    visible: panelVisible({
      sniff: runtimeSniff,
      panel: runtimePanel,
      hiddenHosts: runtimeHiddenHosts,
      hostname: hostnameOf(tab?.url || ""),
      mediaCount: media.length,
    }),
    ...(reset ? { reset: true } : {}),
  };
}

function sendMedia(tab, reset) {
  if (tab?.id == null) return;
  chrome.tabs.sendMessage(
    tab.id,
    { action: "proxydm-media", ...mediaPayloadForTab(tab, reset) },
    () => {
      // No content script on this tab (chrome:// pages, the store, a PDF
      // viewer). Reading lastError keeps Chrome from logging it as unchecked.
      const error = chrome.runtime.lastError;
      if (error) debug("media push skipped", tab.id, error.message);
    },
  );
}

function pushMediaForTab(tabId, reset = false) {
  if (tabId == null || tabId < 0) return;
  const existing = pendingTabPushes.get(tabId);
  if (existing) {
    if (reset) existing.reset = true;
    return;
  }
  const entry = { reset: !!reset, timer: null };
  entry.timer = setTimeout(() => {
    pendingTabPushes.delete(tabId);
    chrome.tabs.get(tabId, (tab) => {
      if (chrome.runtime.lastError || !tab) return;
      sendMedia(tab, entry.reset);
    });
  }, 80);
  pendingTabPushes.set(tabId, entry);
}

function pushMediaToAllTabs(reset) {
  chrome.tabs.query({}, (tabs) => {
    if (chrome.runtime.lastError || !tabs) return;
    for (let i = 0; i < tabs.length; i += 1) {
      const tab = tabs[i];
      if (tab.url && !isHttpUrl(tab.url)) continue;
      sendMedia(tab, reset);
    }
  });
}

function broadcastStatus() {
  if (statusBroadcastTimer) return;
  statusBroadcastTimer = setTimeout(() => {
    statusBroadcastTimer = null;
    safeCall(() => chrome.runtime.sendMessage({ action: "status-changed" }));
  }, 80);
}

let activeLoad = null;

function loadRuntime() {
  if (activeLoad) return activeLoad;
  const p = doLoadRuntime().finally(() => {
    if (activeLoad === p) activeLoad = null;
  });
  activeLoad = p;
  return p;
}

async function doLoadRuntime() {
  try {
    const r = await chrome.storage.local.get([
      STORAGE_KEY,
      SETTINGS_KEY,
      SNIFF_KEY,
      PANEL_KEY,
      HIDDEN_HOSTS_KEY,
    ]);
    runtimeEnabled = r[STORAGE_KEY] !== false;
    runtimeSettings = { ...defaultSettings, ...(r[SETTINGS_KEY] || {}) };
    runtimeSniff = r[SNIFF_KEY] !== false;
    runtimePanel = r[PANEL_KEY] !== false;
    runtimeHiddenHosts = Array.isArray(r[HIDDEN_HOSTS_KEY]) ? r[HIDDEN_HOSTS_KEY] : [];
  } catch {
    /* keep defaults until storage is readable */
  }
  try {
    const stored = await chrome.storage.session?.get?.([
      BYPASS_NEXT_KEY,
      SESSION_MEDIA_KEY,
      SESSION_TITLES_KEY,
      SESSION_BROWSER_START_KEY,
    ]);
    bypassNext = !!(stored && stored[BYPASS_NEXT_KEY]);
    const savedStart = stored?.[SESSION_BROWSER_START_KEY];
    if (Number.isFinite(savedStart) && savedStart > 0) {
      browserStartedAt = savedStart;
    } else {
      safeCall(() => chrome.storage.session?.set?.({ [SESSION_BROWSER_START_KEY]: browserStartedAt }));
    }
    const savedTitles = stored?.[SESSION_TITLES_KEY];
    if (savedTitles && typeof savedTitles === "object") {
      for (const [k, v] of Object.entries(savedTitles)) {
        const id = Number(k);
        if (Number.isFinite(id) && v && !tabTitles.has(id)) {
          tabTitles.set(id, String(v));
        }
      }
    }
    const savedMedia = stored?.[SESSION_MEDIA_KEY];
    if (savedMedia && typeof savedMedia === "object") {
      for (const [k, v] of Object.entries(savedMedia)) {
        const id = Number(k);
        if (Number.isFinite(id) && Array.isArray(v) && v.length > 0 && !mediaByTab.has(id)) {
          mediaByTab.set(id, v);
        }
      }
    }
  } catch {
    /* session storage is optional */
  } finally {
    sessionStartLoaded = true;
  }
  updateIcon(runtimeEnabled);
  if (runtimeEnabled) {
    createContextMenus();
    connect();
  } else {
    disconnect();
  }
  try {
    const [activeTabs, allTabs] = await Promise.all([
      chrome.tabs.query({ active: true, lastFocusedWindow: true }),
      chrome.tabs.query({}),
    ]);
    if (activeTabs[0]?.id != null) activeTabId = activeTabs[0].id;
    if (Array.isArray(allTabs)) {
      const openIds = new Set(allTabs.map((tab) => tab.id).filter((id) => id != null));
      let pruned = false;
      for (const id of mediaByTab.keys()) {
        if (!openIds.has(id)) {
          mediaByTab.delete(id);
          pruned = true;
        }
      }
      for (const id of tabTitles.keys()) {
        if (!openIds.has(id)) {
          tabTitles.delete(id);
          pruned = true;
        }
      }
      if (pruned) scheduleSessionPersist();
    }
  } catch {
    /* tabs permission missing */
  }
}

const runtimeReady = loadRuntime();

chrome.runtime.onInstalled.addListener(() => {
  lastIconStateKey = "";
  void loadRuntime();
});

chrome.runtime.onStartup.addListener(() => {
  browserStartedAt = Date.now();
  sessionStartLoaded = true;
  safeCall(() => chrome.storage.session?.set?.({ [SESSION_BROWSER_START_KEY]: browserStartedAt }));
  void loadRuntime();
});

function notify(title, message) {
  if (!chrome.notifications) return;
  chrome.notifications.create({
    type: "basic",
    iconUrl: "icons/icon128.png",
    title,
    message,
  });
}

function notifyNotRunning({ allowStartupGrace = false } = {}) {
  const now = Date.now();
  const inStartupGrace = allowStartupGrace && now - startedAt < STARTUP_GRACE_MS;
  const inCooldown = now - lastNotRunningNotificationAt < NOT_RUNNING_NOTIFICATION_COOLDOWN_MS;
  if (!inStartupGrace && !inCooldown) {
    notify(t("notifyOfflineTitle"), t("notifyOfflineBody"));
    lastNotRunningNotificationAt = now;
  }
  updateIcon(runtimeEnabled);
}

function getDownloadUrl(item) {
  return item.finalUrl || item.url || "";
}

function isRestoredDownloadEvent(item) {
  if (item.state && item.state !== "in_progress") return true;
  const startTime = Date.parse(item.startTime || "");
  return Number.isFinite(startTime) && startTime + STARTUP_GRACE_MS < browserStartedAt;
}

function extractUrl(text) {
  if (!text) return null;
  const m = text.match(/https?:\/\/[^\s<>"']+/);
  return m ? m[0] : null;
}
