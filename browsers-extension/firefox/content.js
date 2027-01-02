// =============================================================================
// content.js — the page-side half of the extension.
//
// Two jobs: keep the "hold a key to let the browser take this one" shortcut
// working, and host the media panel. The panel's *visibility* is decided by
// the service worker (it owns the switches and the hidden-site list) and
// arrives with every update; what lives here is only this page's own state.
// =============================================================================

let bypass = false;
let altHeld = false;
let deleteHeld = false;
let media = [];
let closedHere = false;

const PANEL = globalThis.__proxydmPanel;

function sendMessageSafe(payload) {
  try {
    const res = chrome.runtime.sendMessage(payload);
    if (res && typeof res.then === "function") {
      return res.catch(() => null);
    }
    return Promise.resolve(res ?? null);
  } catch {
    return Promise.resolve(null);
  }
}

function setBypass(on) {
  const next = !!on;
  if (bypass === next) return;
  bypass = next;
  void sendMessageSafe({ action: "proxydm-bypass-change", bypass: next });
}

function clearHeldKeys() {
  altHeld = false;
  deleteHeld = false;
  setBypass(false);
}

window.addEventListener(
  "keydown",
  (e) => {
    if (e.altKey || e.key === "Alt") altHeld = true;
    if (e.key === "Delete") deleteHeld = true;
    if (altHeld || deleteHeld) setBypass(true);
  },
  { capture: true, passive: true }
);
window.addEventListener(
  "keyup",
  (e) => {
    if (!e.altKey || e.key === "Alt") altHeld = false;
    if (e.key === "Delete") deleteHeld = false;
    setBypass(altHeld || deleteHeld);
  },
  { capture: true, passive: true }
);
window.addEventListener("blur", clearHeldKeys, { passive: true });

const PANEL_HANDLERS = {
  async onDownload(item) {
    const reply = await sendMessageSafe({
      action: "download-media",
      key: item.key,
      url: item.url,
      contentType: item.contentType,
      tabId: item.tabId,
      referrer: item.referrer,
      pageUrl: item.pageUrl,
      size: item.size,
    });
    return !!reply?.ok;
  },
  onHideSite() {
    closedHere = true;
    render(false);
    void sendMessageSafe({ action: "hide-panel-site", host: location.hostname });
  },
  onClose() {
    // For this page only: a reload, navigation, or turning the switch off and
    // on again brings the panel back.
    closedHere = true;
  },
};

function render(visible) {
  const show = visible && !closedHere;
  if (show) PANEL?.update(media, PANEL_HANDLERS, true);
  else PANEL?.setVisible(false);
}

function resolveHttpUrl(raw) {
  if (!raw || raw.startsWith("blob:") || raw.startsWith("data:") || raw.startsWith("javascript:")) {
    return "";
  }
  try {
    const resolved = new URL(raw, location.href).href;
    return /^https?:/i.test(resolved) ? resolved : "";
  } catch {
    return "";
  }
}

function extractPageTitle() {
  const docTitle = (document.title || "").trim();
  if (docTitle) return docTitle;
  const head = document.head || document;
  const og =
    head.querySelector('meta[property="og:title"]')?.getAttribute("content") ||
    head.querySelector('meta[name="twitter:title"]')?.getAttribute("content") ||
    "";
  return og.trim();
}

function hasDomMediaElements() {
  return (
    document.getElementsByTagName("video").length > 0 ||
    document.getElementsByTagName("audio").length > 0
  );
}

function collectDomMediaElements() {
  const videos = document.getElementsByTagName("video");
  const audios = document.getElementsByTagName("audio");
  if (videos.length === 0 && audios.length === 0) return [];
  const items = [];
  const seen = new Set();
  const scanCollection = (collection, kind) => {
    for (let i = 0; i < collection.length; i += 1) {
      const el = collection[i];
      const resolution =
        kind === "video" && el.videoWidth > 0 && el.videoHeight > 0
          ? `${el.videoWidth}x${el.videoHeight}`
          : "";
      const pushCandidate = (raw, type) => {
        const url = resolveHttpUrl(raw);
        if (!url || seen.has(url)) return;
        seen.add(url);
        items.push({ url, kind, type, resolution });
      };
      if (el.currentSrc) pushCandidate(el.currentSrc, "");
      if (el.src) pushCandidate(el.src, "");
      const attrSrc = el.getAttribute("src");
      if (attrSrc) pushCandidate(attrSrc, el.getAttribute("type") || "");
      const sources = el.getElementsByTagName("source");
      for (let j = 0; j < sources.length; j += 1) {
        const source = sources[j];
        pushCandidate(source.src || source.getAttribute("src"), source.getAttribute("type") || "");
      }
    }
  };
  scanCollection(videos, "video");
  scanCollection(audios, "audio");
  return items;
}

function extractSelectionUrls() {
  const urls = [];
  const seen = new Set();
  const push = (raw) => {
    const u = resolveHttpUrl(raw);
    if (u && !seen.has(u)) {
      seen.add(u);
      urls.push(u);
    }
  };
  const sel = window.getSelection?.();
  if (!sel) return urls;

  const anchorLink = sel.anchorNode?.parentElement?.closest?.("a[href]");
  if (anchorLink) push(anchorLink.getAttribute("href") || anchorLink.href);

  for (let i = 0; i < sel.rangeCount; i += 1) {
    try {
      const frag = sel.getRangeAt(i).cloneContents();
      for (const a of frag.querySelectorAll?.("a[href]") || []) {
        push(a.getAttribute("href") || a.href);
      }
      for (const m of frag.querySelectorAll?.("video[src], audio[src], source[src]") || []) {
        push(m.getAttribute("src") || m.src);
      }
    } catch {
      /* detached range */
    }
  }

  const text = sel.toString() || "";
  const matches = text.match(/https?:\/\/[^\s<>"')]+/gi) || [];
  for (const m of matches) push(m.replace(/[.,;:!?]+$/, ""));
  return urls;
}

let metaTimer = null;
let lastMetaSig = "";

function reportPageMeta() {
  const mediaElements = collectDomMediaElements();
  const hasAnyMedia = media.length > 0 || mediaElements.length > 0;
  // On pages with no media (DOM or sniffed), avoid waking the service worker
  // or keeping head/title MutationObservers alive.
  if (!hasAnyMedia) {
    disconnectObservers();
    return;
  }
  observeTitleChanges();
  const title = extractPageTitle();
  if (!title && mediaElements.length === 0) return;
  let sig = `${title}|${location.href}`;
  for (let i = 0; i < mediaElements.length; i += 1) {
    const m = mediaElements[i];
    sig += `|${m.url}:${m.resolution}`;
  }
  if (sig === lastMetaSig) return;
  lastMetaSig = sig;
  void sendMessageSafe({
    action: "page-meta",
    title,
    pageUrl: location.href,
    mediaElements,
  });
}

function schedulePageMeta() {
  if (metaTimer) return;
  metaTimer = setTimeout(() => {
    metaTimer = null;
    reportPageMeta();
  }, 150);
}

function applyMediaUpdate(nextMedia, visible, reset) {
  media = Array.isArray(nextMedia) ? nextMedia : [];
  // The switch went back on: forget this page's own close.
  if (reset) closedHere = false;
  render(!!visible);
  if (media.length > 0) {
    observeTitleChanges();
    schedulePageMeta();
  } else if (!hasDomMediaElements()) {
    disconnectObservers();
  }
}

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.action === "proxydm-media") {
    applyMediaUpdate(msg.media, msg.visible, msg.reset);
    return false;
  }
  if (msg?.action === "proxydm-bypass-state") {
    sendResponse({ bypass });
    return true;
  }
  if (msg?.action === "proxydm-extract-selection") {
    sendResponse({ urls: extractSelectionUrls() });
    return true;
  }
  return false;
});

// The panel is created by the answer or by the first push from the service
// worker, so an empty page shows nothing at all. A push can be missed (it
// arrived while this document was loading, or the tab's list was cleared by a
// navigation), so ask again as the page settles and whenever it comes back.
function askForMedia() {
  void sendMessageSafe({ action: "media-for-tab" }).then((reply) => {
    if (reply && Array.isArray(reply.media)) {
      applyMediaUpdate(reply.media, reply.visible, reply.reset);
    }
  });
}

let titleObserver = null;
let headObserver = null;
let observedTitleEl = null;

function disconnectObservers() {
  if (titleObserver) {
    titleObserver.disconnect();
    titleObserver = null;
  }
  if (headObserver) {
    headObserver.disconnect();
    headObserver = null;
  }
  observedTitleEl = null;
}

function attachTitleNodeObserver() {
  if (typeof MutationObserver === "undefined") return;
  const titleEl = document.head?.getElementsByTagName("title")[0] || document.getElementsByTagName("title")[0];
  if (!titleEl || titleEl === observedTitleEl) return;
  if (titleObserver) titleObserver.disconnect();
  observedTitleEl = titleEl;
  titleObserver = new MutationObserver(schedulePageMeta);
  titleObserver.observe(titleEl, { subtree: true, childList: true, characterData: true });
}

function observeTitleChanges() {
  if (typeof MutationObserver === "undefined") return;
  attachTitleNodeObserver();
  if (headObserver || !document.head) return;
  // Non-subtree head observer: ignores noisy CSS-in-JS <style> text mutations
  // and only reacts when <title> or og/twitter title <meta> tags change.
  headObserver = new MutationObserver((records) => {
    let relevant = false;
    for (let i = 0; i < records.length; i += 1) {
      const added = records[i].addedNodes;
      for (let j = 0; j < added.length; j += 1) {
        const node = added[j];
        const tag = node.nodeName;
        if (tag === "TITLE") {
          relevant = true;
          break;
        }
        if (tag === "META" && !document.title) {
          relevant = true;
          break;
        }
      }
      if (relevant) break;
    }
    if (relevant) {
      attachTitleNodeObserver();
      schedulePageMeta();
    }
  });
  headObserver.observe(document.head, { childList: true });
}

function onDomReady() {
  askForMedia();
  if (hasDomMediaElements()) {
    observeTitleChanges();
    schedulePageMeta();
  }
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", onDomReady, { once: true, passive: true });
} else {
  onDomReady();
}
document.addEventListener(
  "loadedmetadata",
  () => {
    observeTitleChanges();
    schedulePageMeta();
  },
  { capture: true, passive: true }
);
window.addEventListener(
  "pageshow",
  (e) => {
    if (!e.persisted) return;
    askForMedia();
    if (media.length > 0 || hasDomMediaElements()) {
      observeTitleChanges();
      schedulePageMeta();
    }
  },
  { passive: true }
);
window.addEventListener(
  "pagehide",
  () => {
    clearHeldKeys();
    disconnectObservers();
    if (metaTimer) {
      clearTimeout(metaTimer);
      metaTimer = null;
    }
  },
  { passive: true }
);
document.addEventListener(
  "visibilitychange",
  () => {
    if (document.visibilityState === "visible") {
      askForMedia();
      if (media.length > 0 || hasDomMediaElements()) {
        schedulePageMeta();
      }
    } else {
      clearHeldKeys();
    }
  },
  { passive: true }
);
