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

const ICONS = {
  download: () =>
    createSvgIcon([
      { d: "M8 2.5v7.25" },
      { d: "M5 7 8 10l3-3" },
      { d: "M3 13h10" },
    ], 12, 1.75),
  check: () =>
    createSvgIcon([{ d: "M3.25 8.5 6.5 11.75 12.75 4.75" }], 12, 1.85),
  video: () =>
    createSvgIcon([
      { tag: "rect", x: "2", y: "3.5", width: "12", height: "9", rx: "1.6" },
      { d: "M6.8 6.4 10 8 6.8 9.6z", fill: "currentColor", stroke: "none" },
    ], 11, 1.55),
  audio: () =>
    createSvgIcon([
      { d: "M6.5 11.5V4.25l6-1.25v7.25" },
      { tag: "circle", cx: "4.75", cy: "11.5", r: "1.75" },
      { tag: "circle", cx: "10.75", cy: "10.25", r: "1.75" },
    ], 11, 1.55),
  stream: () =>
    createSvgIcon([
      { d: "M4.8 11.2a4.5 4.5 0 0 1 0-6.4" },
      { d: "M11.2 4.8a4.5 4.5 0 0 1 0 6.4" },
      { tag: "circle", cx: "8", cy: "8", r: "1.4", fill: "currentColor", stroke: "none" },
    ], 11, 1.6),
  globe: () =>
    createSvgIcon([
      { tag: "circle", cx: "8", cy: "8", r: "5.75" },
      { d: "M2.5 8h11" },
      { d: "M8 2.25c1.75 1.6 1.75 9.9 0 11.5" },
      { d: "M8 2.25c-1.75 1.6-1.75 9.9 0 11.5" },
    ], 12, 1.45),
  eye: () =>
    createSvgIcon([
      { d: "M1.75 8s2.25-4 6.25-4 6.25 4 6.25 4-2.25 4-6.25 4-6.25-4-6.25-4z" },
      { tag: "circle", cx: "8", cy: "8", r: "1.75" },
    ], 12, 1.55),
  alert: () =>
    createSvgIcon([
      { tag: "circle", cx: "8", cy: "8", r: "5.75" },
      { d: "M8 5.2v3.3" },
      { tag: "circle", cx: "8", cy: "10.9", r: "0.75", fill: "currentColor", stroke: "none" },
    ], 13, 1.6),
  save: () =>
    createSvgIcon([
      { d: "M3 8.25 6.4 11.5 13 4.75" },
    ], 13, 1.85),
  skip: () =>
    createSvgIcon([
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

for (const input of [minSizeInput, domainsInput, extsInput]) {
  input.addEventListener("input", () => {
    settingsDirty = true;
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      $("save").click();
    }
  });
}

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

function badgeIconFor(kind) {
  const k = String(kind || "").toUpperCase();
  if (k === "AUDIO") return ICONS.audio;
  if (k === "HLS" || k === "DASH") return ICONS.stream;
  return ICONS.video;
}

async function downloadMedia(item, btn) {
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
      if (btn && btn.isConnected) {
        btn.classList.add("is-sent");
        setButtonLabel(btn, ICONS.check, t("download"));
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

async function refresh() {
  const seq = ++refreshSeq;
  const status = await sendMessageSafe({ action: "popup-status" });
  if (seq !== refreshSeq || !status) return;
  lastStatus = status;

  $("versions").textContent = versionLine(status);

  const conn = $("conn");
  conn.className = status.connected ? "is-on" : "is-off";
  const dot = document.createElement("span");
  dot.className = status.connected ? "dot on" : "dot off";
  const connText = document.createElement("span");
  connText.textContent = status.connected ? t("connected") : t("disconnected");
  conn.replaceChildren(dot, connText);

  setSwitchState($("toggle"), !!status.enabled);
  const bypassBtn = $("bypass");
  const armed = !!status.bypassNext;
  bypassBtn.dataset.armed = String(armed);
  setButtonLabel(bypassBtn, armed ? ICONS.check : ICONS.skip, armed ? t("armed") : t("once"));

  const mediaCount = Number(status.mediaCount || 0);
  const countEl = $("count");
  countEl.textContent = String(mediaCount);
  countEl.classList.toggle("has-items", mediaCount > 0);

  const list = $("media");
  const mediaItems = Array.isArray(status.media) ? status.media : [];
  if (mediaItems.length === 0) {
    sentMediaKeys.clear();
    renderEmptyRow(list, t("noMedia"));
  } else {
    const frag = document.createDocumentFragment();
    for (const m of mediaItems) {
      const li = document.createElement("li");
      li.className = "media-item";

      const badgeText = m.badge || m.kind || "MEDIA";
      const kindEl = document.createElement("span");
      kindEl.className = `kind-badge${String(m.kind || "").toUpperCase() === "AUDIO" ? " is-audio" : ""}`;
      const kindLabel = document.createElement("span");
      kindLabel.textContent = badgeText;
      kindEl.append(badgeIconFor(m.kind)(), kindLabel);

      const main = document.createElement("div");
      main.className = "item-main";
      const nameEl = document.createElement("span");
      nameEl.className = "item-name";
      const label = m.displayName || m.suggestedFilename || m.url;
      nameEl.textContent = label;
      nameEl.title = [m.displayName, m.contentType, m.url].filter(Boolean).join("\n");
      main.appendChild(nameEl);

      const sizeStr = formatBytes(m.size);
      if (sizeStr) {
        const metaEl = document.createElement("span");
        metaEl.className = "item-meta";
        metaEl.textContent = sizeStr;
        main.appendChild(metaEl);
      }

      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "row-btn";
      const wasSent = sentMediaKeys.has(m.key || m.url || "");
      if (wasSent) btn.classList.add("is-sent");
      setButtonLabel(btn, wasSent ? ICONS.check : ICONS.download, t("download"));

      const go = (e) => {
        e.preventDefault();
        e.stopPropagation();
        void downloadMedia(m, btn);
      };
      btn.addEventListener("click", go);
      li.addEventListener("click", go);
      li.append(kindEl, main, btn);
      frag.appendChild(li);
    }
    list.replaceChildren(frag);
  }

  setSwitchState($("sniff"), !!status.sniff);
  setSwitchState($("panel"), !!status.panel);

  const hidden = Array.isArray(status.hiddenHosts) ? status.hiddenHosts : [];
  const hiddenCountEl = $("hidden-count");
  hiddenCountEl.textContent = String(hidden.length);
  hiddenCountEl.classList.toggle("has-items", hidden.length > 0);
  const hiddenList = $("hidden");
  if (hidden.length === 0) {
    renderEmptyRow(hiddenList, t("noHidden"));
  } else {
    const frag = document.createDocumentFragment();
    for (const host of hidden) {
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
      setButtonLabel(btn, ICONS.eye, t("showSite"));
      btn.addEventListener("click", async (e) => {
        e.preventDefault();
        e.stopPropagation();
        btn.disabled = true;
        await sendMessageSafe({ action: "unhide-panel-site", host });
        void refresh();
      });
      li.append(iconWrap, span, btn);
      frag.appendChild(li);
    }
    hiddenList.replaceChildren(frag);
  }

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
    setSwitchState(btn, next);
    await sendMessageSafe({ action, [payloadKey]: next });
    void refresh();
  } finally {
    toggleBusy = false;
  }
}

$("toggle").onclick = () => runToggle("enabled", "set-enabled", "enabled", $("toggle"));
$("sniff").onclick = () => runToggle("sniff", "set-sniff", "sniff", $("sniff"));
$("panel").onclick = () => runToggle("panel", "set-panel", "panel", $("panel"));

$("bypass").onclick = async () => {
  await sendMessageSafe({ action: "bypass-next" });
  if (lastStatus) lastStatus.bypassNext = true;
  const bypassBtn = $("bypass");
  bypassBtn.dataset.armed = "true";
  setButtonLabel(bypassBtn, ICONS.check, t("armed"));
};

$("save").onclick = async () => {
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
  const saveBtn = $("save");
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
