import { t } from "./i18n.js";

const $ = (id) => document.getElementById(id);
const SVG_NS = "http://www.w3.org/2000/svg";

function createSvgIcon(paths, size = 12, strokeWidth = 1.65) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("class", "ico");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", String(strokeWidth));
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  for (const spec of paths) {
    const el = document.createElementNS(SVG_NS, spec.tag || "path");
    for (const [k, v] of Object.entries(spec)) {
      if (k !== "tag") el.setAttribute(k, String(v));
    }
    svg.appendChild(el);
  }
  return svg;
}

function cachedIcon(paths, size = 12, strokeWidth = 1.65) {
  let tpl = null;
  return () => {
    if (!tpl) tpl = createSvgIcon(paths, size, strokeWidth);
    return tpl.cloneNode(true);
  };
}

const ICONS = {
  download: cachedIcon([
    { d: "M8 2.5v7.25" },
    { d: "M5 7 8 10l3-3" },
    { d: "M3 13h10" },
  ], 12, 1.75),
  check: cachedIcon([{ d: "M3.25 8.5 6.5 11.75 12.75 4.75" }], 12, 1.85),
  video: cachedIcon([
    { tag: "rect", x: "2", y: "3.5", width: "12", height: "9", rx: "1.6" },
    { d: "M6.8 6.4 10 8 6.8 9.6z", fill: "currentColor", stroke: "none" },
  ], 11, 1.55),
  audio: cachedIcon([
    { d: "M6.5 11.5V4.25l6-1.25v7.25" },
    { tag: "circle", cx: "4.75", cy: "11.5", r: "1.75" },
    { tag: "circle", cx: "10.75", cy: "10.25", r: "1.75" },
  ], 11, 1.55),
  stream: cachedIcon([
    { d: "M4.8 11.2a4.5 4.5 0 0 1 0-6.4" },
    { d: "M11.2 4.8a4.5 4.5 0 0 1 0 6.4" },
    { tag: "circle", cx: "8", cy: "8", r: "1.4", fill: "currentColor", stroke: "none" },
  ], 11, 1.6),
  globe: cachedIcon([
    { tag: "circle", cx: "8", cy: "8", r: "5.75" },
    { d: "M2.5 8h11" },
    { d: "M8 2.25c1.75 1.6 1.75 9.9 0 11.5" },
    { d: "M8 2.25c-1.75 1.6-1.75 9.9 0 11.5" },
  ], 12, 1.45),
  eye: cachedIcon([
    { d: "M1.75 8s2.25-4 6.25-4 6.25 4 6.25 4-2.25 4-6.25 4-6.25-4-6.25-4z" },
    { tag: "circle", cx: "8", cy: "8", r: "1.75" },
  ], 12, 1.55),
  alert: cachedIcon([
    { tag: "circle", cx: "8", cy: "8", r: "5.75" },
    { d: "M8 5.2v3.3" },
    { tag: "circle", cx: "8", cy: "10.9", r: "0.75", fill: "currentColor", stroke: "none" },
  ], 13, 1.6),
  save: cachedIcon([
    { d: "M3 8.25 6.4 11.5 13 4.75" },
  ], 13, 1.85),
  skip: cachedIcon([
    { d: "M3.5 4.75 8.5 8l-5 3.25z" },
    { d: "M12 4.75v6.5" },
  ], 11, 1.6),
};

function setButtonLabel(btn, iconFn, text) {
  const span = document.createElement("span");
  span.textContent = text;
  btn.replaceChildren(iconFn(), span);
}

function setSwitchState(btn, on) {
  btn.dataset.state = on ? "on" : "off";
  btn.setAttribute("aria-checked", String(!!on));
  btn.textContent = on ? t("on") : t("off");
}

function setError(message) {
  const el = $("error");
  if (!message) {
    el.hidden = true;
    el.replaceChildren();
    return;
  }
  const span = document.createElement("span");
  span.textContent = message;
  el.replaceChildren(ICONS.alert(), span);
  el.hidden = false;
}

const uiLang = (
  (typeof chrome !== "undefined" && chrome.i18n?.getUILanguage?.()) ||
  (typeof navigator !== "undefined" && navigator.language) ||
  "en"
);
document.documentElement.lang = String(uiLang).toLowerCase().startsWith("zh") ? "zh-CN" : "en";

$("lbl-capture").textContent = t("capture");
$("lbl-skip").textContent = t("skipNext");
$("skip-hint").textContent = t("skipHint");
$("lbl-media").textContent = t("media");
$("lbl-filters").textContent = t("filters");
$("lbl-minsize").textContent = t("minSize");
$("lbl-domains").textContent = t("ignoredDomains");
$("lbl-exts").textContent = t("ignoredExtensions");
setButtonLabel($("bypass"), ICONS.skip, t("once"));
$("lbl-sniff").textContent = t("sniff");
$("lbl-panel").textContent = t("panel");
$("panel-note").textContent = t("panelNote");
$("lbl-hidden").textContent = t("hiddenSites");
setButtonLabel($("save"), ICONS.save, t("save"));
$("ignoredDomains").placeholder = "cdn.example, static.foo";
$("ignoredExtensions").placeholder = "ico, svg, json";

const SIZE_UNITS = ["B", "KB", "MB", "GB", "TB"];
const STR_DOWNLOAD = t("download");
const STR_SHOW_SITE = t("showSite");
const STR_NO_MEDIA = t("noMedia");
const STR_NO_HIDDEN = t("noHidden");

const versionsEl = $("versions");
const connEl = $("conn");
const toggleBtn = $("toggle");
const bypassBtn = $("bypass");
const sniffBtn = $("sniff");
const panelBtn = $("panel");
const countEl = $("count");
const mediaListEl = $("media");
const hiddenCountEl = $("hidden-count");
const hiddenListEl = $("hidden");
const saveBtn = $("save");
const minSizeInput = $("minSize");
const domainsInput = $("ignoredDomains");
const extsInput = $("ignoredExtensions");

let lastStatus = null;
let refreshSeq = 0;
let refreshTimer = null;
let saveLabelTimer = null;
let settingsDirty = false;
let settingsHydrated = false;
let toggleBusy = false;
const sentMediaKeys = new Set();

// Cached render state to avoid redundant DOM rebuilds on status updates.
let lastVersionText = null;
let lastConnected = null;
let lastEnabled = null;
let lastArmed = null;
let lastSniff = null;
let lastPanel = null;
let lastMediaCount = null;
let lastHiddenCount = null;
let lastHiddenSig = null;
let mediaListShowingEmpty = false;
const mediaRowPool = new Map();
const mediaRecByLi = new WeakMap();
let renderedMediaKeys = [];

for (const input of [minSizeInput, domainsInput, extsInput]) {
  input.addEventListener("input", () => {
    settingsDirty = true;
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      saveBtn.click();
    }
  });
}

// Single delegated click handlers avoid binding 2*N listeners per render.
mediaListEl.addEventListener("click", (e) => {
  const li = e.target?.closest?.("li.media-item");
  if (!li) return;
  const rec = mediaRecByLi.get(li);
  if (!rec) return;
  e.preventDefault();
  e.stopPropagation();
  void downloadMedia(rec.item, rec.btn, rec);
});

hiddenListEl.addEventListener("click", async (e) => {
  const btn = e.target?.closest?.("button.row-btn");
  if (!btn || btn.disabled) return;
  const host = btn.dataset.host;
  if (!host) return;
  e.preventDefault();
  e.stopPropagation();
  btn.disabled = true;
  await sendMessageSafe({ action: "unhide-panel-site", host });
  void refresh();
});

function sendMessageSafe(payload) {
  try {
    const res = chrome.runtime.sendMessage(payload);
    if (res && typeof res.then === "function") return res.catch(() => null);
    return Promise.resolve(res ?? null);
  } catch {
    return Promise.resolve(null);
  }
}

function formatBytes(bytes) {
  const n = Number(bytes || 0);
  if (!n || n < 0) return "";
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < SIZE_UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${unit === 0 ? value : value.toFixed(1)} ${SIZE_UNITS[unit]}`;
}

function badgeKindOf(kind) {
  const k = String(kind || "").toUpperCase();
  if (k === "AUDIO") return "audio";
  if (k === "HLS" || k === "DASH") return "stream";
  return "video";
}

function badgeIconFor(kindType) {
  if (kindType === "audio") return ICONS.audio;
  if (kindType === "stream") return ICONS.stream;
  return ICONS.video;
}

async function downloadMedia(item, btn, rec) {
  if (btn?.dataset.busy === "1") return;
  if (btn) {
    btn.dataset.busy = "1";
    btn.disabled = true;
  }
  setError("");
  try {
    const resp = await sendMessageSafe({
      action: "download-media",
      key: item.key,
      url: item.url,
      contentType: item.contentType,
      tabId: item.tabId,
      referrer: item.referrer,
      pageUrl: item.pageUrl,
      size: item.size,
    });
    if (!resp?.ok) {
      setError(t("downloadFailed"));
    } else {
      const k = item.key || item.url || "";
      if (k) sentMediaKeys.add(k);
      if (rec) rec.lastSent = true;
      if (btn && btn.isConnected) {
        btn.classList.add("is-sent");
        setButtonLabel(btn, ICONS.check, STR_DOWNLOAD);
      }
    }
  } finally {
    if (btn) {
      delete btn.dataset.busy;
      btn.disabled = false;
    }
  }
}

function versionLine(status) {
  const ext = chrome.runtime.getManifest?.()?.version || "";
  const dl = !status?.connected
    ? t("dlOffline")
    : status.downloaderVersion
      ? `${t("dlVersion")} ${status.downloaderVersion}`
      : t("dlVersion");
  return `${t("extVersion")} ${ext} · ${dl}`;
}

function renderEmptyRow(list, text) {
  const li = document.createElement("li");
  li.className = "empty-row";
  const span = document.createElement("span");
  span.className = "muted";
  span.textContent = text;
  li.appendChild(span);
  list.replaceChildren(li);
}

function createMediaRowRecord() {
  const li = document.createElement("li");
  li.className = "media-item";

  const kindEl = document.createElement("span");
  kindEl.className = "kind-badge";
  const kindLabel = document.createElement("span");

  const main = document.createElement("div");
  main.className = "item-main";
  const nameEl = document.createElement("span");
  nameEl.className = "item-name";
  main.appendChild(nameEl);

  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "row-btn";

  li.append(kindEl, main, btn);
  const rec = {
    li,
    kindEl,
    kindLabel,
    main,
    nameEl,
    metaEl: null,
    btn,
    item: null,
    lastKindType: null,
    lastBadgeText: null,
    lastName: null,
    lastTitle: null,
    lastSizeStr: null,
    lastSent: null,
  };
  mediaRecByLi.set(li, rec);
  return rec;
}

function patchMediaRow(rec, m) {
  rec.item = m;
  const kindType = badgeKindOf(m.kind);
  const badgeText = m.badge || m.kind || "MEDIA";
  if (rec.lastKindType !== kindType) {
    rec.lastKindType = kindType;
    rec.kindEl.className = kindType === "audio" ? "kind-badge is-audio" : "kind-badge";
    rec.kindEl.replaceChildren(badgeIconFor(kindType)(), rec.kindLabel);
  }
  if (rec.lastBadgeText !== badgeText) {
    rec.lastBadgeText = badgeText;
    rec.kindLabel.textContent = badgeText;
  }

  const label = m.displayName || m.suggestedFilename || m.url;
  if (rec.lastName !== label) {
    rec.lastName = label;
    rec.nameEl.textContent = label;
  }
  const title = [m.displayName, m.contentType, m.url].filter(Boolean).join("\n");
  if (rec.lastTitle !== title) {
    rec.lastTitle = title;
    rec.nameEl.title = title;
  }

  const sizeStr = formatBytes(m.size);
  if (rec.lastSizeStr !== sizeStr) {
    rec.lastSizeStr = sizeStr;
    if (sizeStr) {
      if (!rec.metaEl) {
        rec.metaEl = document.createElement("span");
        rec.metaEl.className = "item-meta";
        rec.main.appendChild(rec.metaEl);
      }
      rec.metaEl.textContent = sizeStr;
    } else if (rec.metaEl) {
      rec.metaEl.remove();
      rec.metaEl = null;
    }
  }

  const wasSent = sentMediaKeys.has(m.key || m.url || "");
  if (rec.lastSent !== wasSent) {
    rec.lastSent = wasSent;
    rec.btn.classList.toggle("is-sent", wasSent);
    setButtonLabel(rec.btn, wasSent ? ICONS.check : ICONS.download, STR_DOWNLOAD);
  }
}

function renderMediaList(mediaItems) {
  if (mediaItems.length === 0) {
    sentMediaKeys.clear();
    mediaRowPool.clear();
    renderedMediaKeys = [];
    if (!mediaListShowingEmpty) {
      mediaListShowingEmpty = true;
      renderEmptyRow(mediaListEl, STR_NO_MEDIA);
    }
    return;
  }

  const nextKeys = new Array(mediaItems.length);
  const seenKeys = new Set();
  for (let i = 0; i < mediaItems.length; i += 1) {
    const m = mediaItems[i];
    const base = m.key || m.url || `__idx_${i}`;
    let key = base;
    if (seenKeys.has(key)) {
      let suffix = 1;
      while (seenKeys.has(`${base}#${suffix}`)) suffix += 1;
      key = `${base}#${suffix}`;
    }
    seenKeys.add(key);
    nextKeys[i] = key;
  }

  // Fast path: identical item order — patch changed badges/sizes/buttons in place.
  if (!mediaListShowingEmpty && nextKeys.length === renderedMediaKeys.length) {
    let sameOrder = true;
    for (let i = 0; i < nextKeys.length; i += 1) {
      if (nextKeys[i] !== renderedMediaKeys[i]) {
        sameOrder = false;
        break;
      }
    }
    if (sameOrder) {
      for (let i = 0; i < mediaItems.length; i += 1) {
        const rec = mediaRowPool.get(nextKeys[i]);
        if (rec) patchMediaRow(rec, mediaItems[i]);
      }
      return;
    }
  }

  for (const [key, rec] of mediaRowPool.entries()) {
    if (!seenKeys.has(key)) {
      rec.li.remove();
      mediaRowPool.delete(key);
    }
  }

  if (mediaListShowingEmpty || renderedMediaKeys.length === 0) {
    const frag = document.createDocumentFragment();
    for (let i = 0; i < mediaItems.length; i += 1) {
      const key = nextKeys[i];
      let rec = mediaRowPool.get(key);
      if (!rec) {
        rec = createMediaRowRecord();
        mediaRowPool.set(key, rec);
      }
      patchMediaRow(rec, mediaItems[i]);
      frag.appendChild(rec.li);
    }
    mediaListEl.replaceChildren(frag);
  } else {
    let cursor = mediaListEl.firstElementChild;
    for (let i = 0; i < mediaItems.length; i += 1) {
      const key = nextKeys[i];
      let rec = mediaRowPool.get(key);
      if (!rec) {
        rec = createMediaRowRecord();
        mediaRowPool.set(key, rec);
      }
      patchMediaRow(rec, mediaItems[i]);
      if (rec.li === cursor) {
        cursor = cursor.nextElementSibling;
      } else {
        mediaListEl.insertBefore(rec.li, cursor);
      }
    }
    while (cursor) {
      const next = cursor.nextElementSibling;
      cursor.remove();
      cursor = next;
    }
  }

  mediaListShowingEmpty = false;
  renderedMediaKeys = nextKeys;
}

function renderHiddenList(hidden) {
  const sig = hidden.join("\0");
  if (sig === lastHiddenSig) return;
  lastHiddenSig = sig;
  if (hidden.length === 0) {
    renderEmptyRow(hiddenListEl, STR_NO_HIDDEN);
    return;
  }
  const frag = document.createDocumentFragment();
  for (let i = 0; i < hidden.length; i += 1) {
    const host = hidden[i];
    const li = document.createElement("li");
    const iconWrap = document.createElement("span");
    iconWrap.className = "row-icon";
    iconWrap.appendChild(ICONS.globe());

    const span = document.createElement("span");
    span.className = "host-name";
    span.textContent = host;
    span.title = host;

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "row-btn";
    btn.dataset.host = host;
    setButtonLabel(btn, ICONS.eye, STR_SHOW_SITE);
    li.append(iconWrap, span, btn);
    frag.appendChild(li);
  }
  hiddenListEl.replaceChildren(frag);
}

async function refresh() {
  const seq = ++refreshSeq;
  const status = await sendMessageSafe({ action: "popup-status" });
  if (seq !== refreshSeq || !status) return;
  lastStatus = status;

  const vText = versionLine(status);
  if (vText !== lastVersionText) {
    lastVersionText = vText;
    versionsEl.textContent = vText;
  }

  const isConn = !!status.connected;
  if (isConn !== lastConnected) {
    lastConnected = isConn;
    connEl.className = isConn ? "is-on" : "is-off";
    const dot = document.createElement("span");
    dot.className = isConn ? "dot on" : "dot off";
    const connText = document.createElement("span");
    connText.textContent = isConn ? t("connected") : t("disconnected");
    connEl.replaceChildren(dot, connText);
  }

  const enabled = !!status.enabled;
  if (enabled !== lastEnabled) {
    lastEnabled = enabled;
    setSwitchState(toggleBtn, enabled);
  }

  const armed = !!status.bypassNext;
  if (armed !== lastArmed) {
    lastArmed = armed;
    bypassBtn.dataset.armed = String(armed);
    setButtonLabel(bypassBtn, armed ? ICONS.check : ICONS.skip, armed ? t("armed") : t("once"));
  }

  const mediaCount = Number(status.mediaCount || 0);
  if (mediaCount !== lastMediaCount) {
    lastMediaCount = mediaCount;
    countEl.textContent = String(mediaCount);
    countEl.classList.toggle("has-items", mediaCount > 0);
  }

  const mediaItems = Array.isArray(status.media) ? status.media : [];
  renderMediaList(mediaItems);

  const sniff = !!status.sniff;
  if (sniff !== lastSniff) {
    lastSniff = sniff;
    setSwitchState(sniffBtn, sniff);
  }

  const panelOn = !!status.panel;
  if (panelOn !== lastPanel) {
    lastPanel = panelOn;
    setSwitchState(panelBtn, panelOn);
  }

  const hidden = Array.isArray(status.hiddenHosts) ? status.hiddenHosts : [];
  if (hidden.length !== lastHiddenCount) {
    lastHiddenCount = hidden.length;
    hiddenCountEl.textContent = String(hidden.length);
    hiddenCountEl.classList.toggle("has-items", hidden.length > 0);
  }
  renderHiddenList(hidden);

  // Never clobber filter inputs while the user is editing them.
  if (!settingsDirty && (!settingsHydrated || ![minSizeInput, domainsInput, extsInput].includes(document.activeElement))) {
    const s = status.settings || {};
    minSizeInput.value = s.minSize || 0;
    domainsInput.value = s.ignoredDomains || "";
    extsInput.value = s.ignoredExtensions || "";
    settingsHydrated = true;
  }
}

function scheduleRefresh() {
  if (refreshTimer) return;
  refreshTimer = setTimeout(() => {
    refreshTimer = null;
    void refresh();
  }, 50);
}

async function runToggle(key, action, payloadKey, btn) {
  if (toggleBusy) return;
  toggleBusy = true;
  try {
    const current = lastStatus ?? (await sendMessageSafe({ action: "popup-status" }));
    if (!current) return;
    const next = !current[key];
    current[key] = next;
    if (key === "enabled") lastEnabled = next;
    else if (key === "sniff") lastSniff = next;
    else if (key === "panel") lastPanel = next;
    setSwitchState(btn, next);
    await sendMessageSafe({ action, [payloadKey]: next });
    void refresh();
  } finally {
    toggleBusy = false;
  }
}

toggleBtn.onclick = () => runToggle("enabled", "set-enabled", "enabled", toggleBtn);
sniffBtn.onclick = () => runToggle("sniff", "set-sniff", "sniff", sniffBtn);
panelBtn.onclick = () => runToggle("panel", "set-panel", "panel", panelBtn);

bypassBtn.onclick = async () => {
  await sendMessageSafe({ action: "bypass-next" });
  if (lastStatus) lastStatus.bypassNext = true;
  lastArmed = true;
  bypassBtn.dataset.armed = "true";
  setButtonLabel(bypassBtn, ICONS.check, t("armed"));
};

saveBtn.onclick = async () => {
  const minSize = Math.max(0, Math.floor(Number(minSizeInput.value) || 0));
  minSizeInput.value = String(minSize);
  await sendMessageSafe({
    action: "save-settings",
    settings: {
      minSize,
      ignoredDomains: domainsInput.value,
      ignoredExtensions: extsInput.value,
    },
  });
  settingsDirty = false;
  saveBtn.classList.add("is-saved");
  setButtonLabel(saveBtn, ICONS.check, t("saved"));
  if (saveLabelTimer) clearTimeout(saveLabelTimer);
  saveLabelTimer = setTimeout(() => {
    saveLabelTimer = null;
    saveBtn.classList.remove("is-saved");
    setButtonLabel(saveBtn, ICONS.save, t("save"));
  }, 1200);
};

chrome.runtime.onMessage?.addListener?.((msg) => {
  if (msg?.action === "status-changed") scheduleRefresh();
});

void refresh();
