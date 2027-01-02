// =============================================================================
// panel.js — the on-page media panel (ProxyDM)
//
// Content scripts cannot use ES modules, so this is a plain script that
// publishes one namespaced global for content.js to drive. The UI lives in a
// shadow root with strict style isolation so dark or heavily styled websites
// cannot bleed into the Winc Day companion theme.
//
// Placement follows NeatDownloadManager: the panel sits just above the media
// element the page is playing, with a caret pointing at it. When no element can
// be found (MSE/blob players, HLS pulled by XHR, media we cannot see) it falls
// back to the bottom-right corner.
//
// Strings come from chrome.i18n (a content script has no module to import
// i18n.js from); the palette mirrors crates/pdm-app/src/ui/theme.rs (Winc Day).
// =============================================================================

(() => {
  const HOST_ID = "proxydm-media-panel";
  const IDLE_FADE_MS = 15000;
  const GAP_ABOVE = 8;
  const EDGE = 8;
  const SIZE_UNITS = ["B", "KB", "MB", "GB", "TB"];
  const MEDIA_TAGS = ["video", "audio"];
  const SVG_NS = "http://www.w3.org/2000/svg";

  function t(key, fallback) {
    try {
      return chrome.i18n.getMessage(key) || fallback;
    } catch {
      return fallback;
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

  function kindOf(item) {
    if (item?.badge) return String(item.badge);
    if (item?.kind) return String(item.kind);
    const type = String(item?.contentType || "").toLowerCase();
    const url = String(item?.url || "").toLowerCase();
    if (type.includes("mpegurl") || /\.m3u8(\?|$)/.test(url)) return "HLS";
    if (type === "application/dash+xml" || /\.mpd(\?|$)/.test(url)) return "DASH";
    if (type.startsWith("audio/")) return "AUDIO";
    if (type.startsWith("video/")) return "VIDEO";
    return "MEDIA";
  }

  function isAudioItem(item, kindText) {
    const k = String(item?.kind || kindText || "").toUpperCase();
    return k === "AUDIO" || k.startsWith("AUDIO ");
  }

  function nameOf(item) {
    if (item?.displayName) return String(item.displayName);
    if (item?.suggestedFilename) return String(item.suggestedFilename);
    try {
      const last = new URL(item.url).pathname.split("/").filter(Boolean).pop() || "";
      return decodeURIComponent(last) || item.url;
    } catch {
      return item.url || "";
    }
  }

  function clamp(value, min, max) {
    return Math.max(min, Math.min(max, value));
  }

  function viewportSize() {
    const w = document.documentElement?.clientWidth || window.innerWidth || 360;
    const h = document.documentElement?.clientHeight || window.innerHeight || 360;
    return { w, h };
  }

  function createSvg(paths, size = 13, strokeWidth = 1.7) {
    const svg = document.createElementNS(SVG_NS, "svg");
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

  function iconDownload() {
    return createSvg([
      { d: "M8 2.5v7.25" },
      { d: "M5 7 8 10l3-3" },
      { d: "M3 13h10" },
    ], 12, 1.75);
  }

  function iconCheck() {
    return createSvg([{ d: "M3.25 8.5 6.5 11.75 12.75 4.75" }], 12, 1.9);
  }

  function iconAlert() {
    return createSvg([
      { tag: "circle", cx: "8", cy: "8", r: "5.75" },
      { d: "M8 5.2v3.3" },
      { tag: "circle", cx: "8", cy: "10.9", r: "0.75", fill: "currentColor", stroke: "none" },
    ], 12, 1.65);
  }

  function setGoIcon(el, state) {
    if (!el) return;
    if (state === "sent") el.replaceChildren(iconCheck());
    else if (state === "failed") el.replaceChildren(iconAlert());
    else el.replaceChildren(iconDownload());
  }

  /** Two URLs point at the same bytes when their parsed forms match. */
  function sameUrl(a, b) {
    if (!a || !b) return false;
    if (a === b) return true;
    try {
      const ua = new URL(a, location.href);
      const ub = new URL(b, location.href);
      return ua.origin === ub.origin && ua.pathname === ub.pathname;
    } catch {
      return false;
    }
  }

  /** Every URL a media element could be carrying for this item. */
  function elementUrls(el) {
    const urls = [el.currentSrc, el.src, el.getAttribute?.("src"), el.getAttribute?.("data")];
    for (const source of el.querySelectorAll?.("source") || []) {
      urls.push(source.src, source.getAttribute?.("src"));
    }
    return urls.filter(Boolean);
  }

  function isVisibleBox(el, minW = 1, minH = 1) {
    const rect = el.getBoundingClientRect?.();
    if (!rect || rect.width < minW || rect.height < minH) return null;
    const style = el.ownerDocument?.defaultView?.getComputedStyle?.(el);
    if (style && (style.visibility === "hidden" || style.display === "none")) return null;
    return rect;
  }

  /**
   * The element playing `url`, NeatDownloadManager-style: an exact URL match
   * first, then the largest visible player on the page — which is what a
   * blob:/MSE player needs, since its src never carries the sniffed URL.
   * Falls back to a visible player-sized `<iframe>` embed when the top frame
   * hosts no `<video>`/`<audio>` directly.
   * @param {string} url
   * @param {Document | Element} [root]
   * @returns {Element | null}
   */
  function pickElement(url, root) {
    const scope = root || document;
    const candidates = [];
    for (const tag of MEDIA_TAGS) candidates.push(...scope.querySelectorAll(tag));
    if (candidates.length) {
      for (const el of candidates) {
        if (isVisibleBox(el, 1, 1) && elementUrls(el).some((candidate) => sameUrl(candidate, url))) {
          return el;
        }
      }

      let best = null;
      let bestArea = 0;
      for (const el of candidates) {
        const rect = isVisibleBox(el, 1, 1);
        if (!rect) continue;
        const area = rect.width * rect.height;
        if (area > bestArea) {
          bestArea = area;
          best = el;
        }
      }
      if (best) return best;
    }

    let bestIframe = null;
    let bestIframeArea = 0;
    for (const frame of scope.querySelectorAll?.("iframe") || []) {
      const rect = isVisibleBox(frame, 240, 135);
      if (!rect) continue;
      const src = frame.getAttribute?.("src") || frame.src || "";
      const allow = frame.getAttribute?.("allow") || "";
      const looksLikePlayer =
        sameUrl(src, url) ||
        frame.allowFullscreen === true ||
        frame.hasAttribute?.("allowfullscreen") ||
        /\b(autoplay|fullscreen|encrypted-media|picture-in-picture)\b/i.test(allow) ||
        /player|embed|video/i.test(src);
      if (!looksLikePlayer) continue;
      const area = rect.width * rect.height;
      if (area > bestIframeArea) {
        bestIframeArea = area;
        bestIframe = frame;
      }
    }
    return bestIframe;
  }

  const STYLE = `
    :host {
      all: initial !important;
      color-scheme: light !important;
      position: static !important;
    }
    .panel, .panel * {
      box-sizing: border-box;
    }
    .panel {
      /* Winc Day ("晴昼") tokens — matched to crates/pdm-app/src/ui/theme.rs */
      --bg: #FFFFFF;
      --head-bg: #F5F6F8;
      --segment: #ECEEF2;
      --fg: #24272E;
      --muted-fg: #5C6370;
      --dim-fg: #949BA7;
      --border: #E7E9EF;
      --border-strong: #D5D9E2;
      --shell-border: rgba(36, 39, 46, 0.14);
      --primary: #2B66D2;
      --primary-hover: #2255B8;
      --primary-fg: #FFFFFF;
      --primary-bg: rgba(43, 102, 210, 0.09);
      --row-hover: #EBF1FB;
      --btn-hover: rgba(36, 39, 46, 0.06);
      --close-hover: rgba(232, 17, 35, 0.12);
      --ok: #16805F;
      --ok-bg: rgba(22, 128, 95, 0.10);
      --ok-border: rgba(22, 128, 95, 0.24);
      --bad: #C2373A;
      --bad-bg: rgba(194, 55, 58, 0.10);
      --bad-border: rgba(194, 55, 58, 0.24);

      color-scheme: light;
      direction: ltr;
      text-align: left;
      font-style: normal;
      font-variant: normal;
      font-weight: 400;
      text-transform: none;
      letter-spacing: normal;
      word-spacing: normal;
      white-space: normal;
      -webkit-font-smoothing: antialiased;

      position: fixed;
      right: 16px;
      bottom: 16px;
      width: min(352px, calc(100vw - 16px));
      z-index: 2147483000;
      background: var(--bg);
      color: var(--fg);
      border: 1px solid var(--shell-border);
      border-radius: 10px;
      box-shadow:
        0 12px 32px rgba(15, 23, 42, 0.18),
        0 3px 10px rgba(15, 23, 42, 0.08),
        0 0 0 1px rgba(255, 255, 255, 0.65) inset;
      font: 12px/1.35 -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", ui-sans-serif, system-ui, sans-serif;
      transition: opacity 0.2s ease;
    }
    .panel.idle {
      opacity: 0.48;
    }
    .panel:hover,
    .panel:focus-within {
      opacity: 1;
    }
    .caret {
      position: absolute;
      bottom: -6px;
      width: 11px;
      height: 11px;
      background: var(--bg);
      border-right: 1px solid var(--shell-border);
      border-bottom: 1px solid var(--shell-border);
      transform: rotate(45deg);
      display: none;
      pointer-events: none;
      z-index: 0;
    }
    .panel.anchored .caret {
      display: block;
    }
    .panel.collapsed .caret {
      background: var(--head-bg);
    }
    .head {
      position: relative;
      z-index: 1;
      display: flex;
      align-items: center;
      gap: 6px;
      height: 32px;
      padding: 0 6px 0 7px;
      background: var(--head-bg);
      border-bottom: 1px solid var(--border);
      border-radius: 9px 9px 0 0;
      user-select: none;
      cursor: grab;
      touch-action: none;
    }
    .head:active {
      cursor: grabbing;
    }
    .panel.collapsed .head {
      border-bottom: 0;
      border-radius: 9px;
    }
    .grip {
      color: var(--dim-fg);
      display: inline-flex;
      align-items: center;
      justify-content: center;
      width: 14px;
      height: 20px;
      flex: 0 0 14px;
      cursor: grab;
      user-select: none;
      touch-action: none;
    }
    .grip:active {
      cursor: grabbing;
    }
    .brand-ico {
      color: var(--primary);
      display: inline-flex;
      align-items: center;
      justify-content: center;
      flex: 0 0 auto;
    }
    .title {
      font-size: 12px;
      font-weight: 650;
      color: var(--fg);
      letter-spacing: -0.01em;
      white-space: nowrap;
    }
    .pill {
      display: inline-flex;
      align-items: center;
      justify-content: center;
      min-width: 18px;
      height: 17px;
      padding: 0 5px;
      border-radius: 999px;
      background: var(--primary-bg);
      color: var(--primary);
      font-size: 10px;
      font-weight: 650;
      font-variant-numeric: tabular-nums;
      line-height: 1;
    }
    .spacer {
      margin-left: auto;
    }
    button {
      font: inherit;
      border: 0;
      background: transparent;
      color: var(--muted-fg);
      cursor: pointer;
      padding: 0;
      margin: 0;
    }
    .icon {
      width: 22px;
      height: 22px;
      border-radius: 6px;
      display: inline-flex;
      align-items: center;
      justify-content: center;
      color: var(--muted-fg);
      flex: 0 0 22px;
      transition: background-color 0.12s ease, color 0.12s ease;
    }
    .icon:hover {
      background: var(--btn-hover);
      color: var(--fg);
    }
    .icon[data-act="close"]:hover {
      background: var(--close-hover);
      color: var(--bad);
    }
    .icon[data-act="collapse"] svg {
      transition: transform 0.16s ease;
    }
    .panel.collapsed .icon[data-act="collapse"] svg {
      transform: rotate(-90deg);
    }
    .icon:focus-visible,
    .row:focus-visible {
      outline: 2px solid rgba(43, 102, 210, 0.45);
      outline-offset: -1px;
    }
    .list {
      position: relative;
      z-index: 1;
      background: var(--bg);
      border-radius: 0 0 9px 9px;
      list-style: none;
      margin: 0;
      padding: 4px;
      max-height: 184px;
      overflow-y: auto;
      overflow-x: hidden;
      scrollbar-width: thin;
      scrollbar-color: #CFD5E0 transparent;
    }
    .list::-webkit-scrollbar {
      width: 5px;
    }
    .list::-webkit-scrollbar-thumb {
      background: #CFD5E0;
      border-radius: 999px;
    }
    .list::-webkit-scrollbar-track {
      background: transparent;
    }
    .list li {
      margin: 0;
      padding: 0;
    }
    .list li + li {
      margin-top: 2px;
    }
    .row {
      display: flex;
      align-items: center;
      gap: 7px;
      padding: 5px 6px;
      min-height: 30px;
      border-radius: 6px;
      cursor: pointer;
      transition: background-color 0.1s ease;
    }
    .row:hover {
      background: var(--row-hover);
    }
    .kind {
      flex: 0 0 auto;
      min-width: 40px;
      max-width: 96px;
      padding: 2px 6px;
      border-radius: 5px;
      background: var(--primary-bg);
      color: var(--primary);
      text-align: center;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      font-size: 9.5px;
      font-weight: 650;
      letter-spacing: 0.02em;
      line-height: 1.25;
    }
    .kind.is-audio {
      background: var(--ok-bg);
      color: var(--ok);
    }
    .name {
      flex: 1 1 auto;
      min-width: 0;
      display: flex;
      align-items: baseline;
      gap: 6px;
    }
    .name b {
      flex: 1 1 auto;
      min-width: 0;
      font-size: 11.5px;
      font-weight: 500;
      color: var(--fg);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .name span {
      font-size: 10.5px;
      color: var(--muted-fg);
      flex: 0 0 auto;
      max-width: 132px;
      overflow: hidden;
      text-overflow: ellipsis;
      font-variant-numeric: tabular-nums;
      white-space: nowrap;
    }
    .row.sent .name span {
      color: var(--ok);
      font-weight: 550;
    }
    .row.failed .name span {
      color: var(--bad);
      font-weight: 550;
    }
    .go {
      width: 22px;
      height: 22px;
      flex: 0 0 22px;
      border-radius: 6px;
      border: 1px solid var(--border-strong);
      background: var(--bg);
      color: var(--muted-fg);
      display: inline-flex;
      align-items: center;
      justify-content: center;
      transition: background-color 0.12s ease, border-color 0.12s ease, color 0.12s ease;
    }
    .row:hover .go {
      background: var(--primary);
      color: var(--primary-fg);
      border-color: var(--primary);
    }
    .row.sent .go,
    .row.sent:hover .go {
      background: var(--ok-bg);
      border-color: var(--ok-border);
      color: var(--ok);
    }
    .row.failed .go,
    .row.failed:hover .go {
      background: var(--bad-bg);
      border-color: var(--bad-border);
      color: var(--bad);
    }
    .panel.collapsed .list {
      display: none;
    }
  `;

  let host = null;
  let shadow = null;
  let panel = null;
  let listEl = null;
  let countEl = null;
  let caretEl = null;
  let idleTimer = null;
  let followTimer = null;
  let trackingActive = false;
  let frame = 0;
  let media = [];
  let handlers = {};
  let anchorEl = null;
  // A manual drag wins over auto-follow for the rest of the page's life.
  let freePos = null;
  let lastRenderSig = "";
  const rowStatus = new Map();

  function startTracking() {
    if (trackingActive) return;
    trackingActive = true;
    window.addEventListener("scroll", schedulePlace, { capture: true, passive: true });
    window.addEventListener("resize", schedulePlace, { passive: true });
    followTimer = setInterval(() => {
      if (!document.hidden && !freePos && anchorEl) schedulePlace();
    }, 1000);
  }

  function stopTracking() {
    if (!trackingActive) return;
    trackingActive = false;
    window.removeEventListener("scroll", schedulePlace, { capture: true });
    window.removeEventListener("resize", schedulePlace);
    if (followTimer) {
      clearInterval(followTimer);
      followTimer = null;
    }
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
  }

  function ensureMounted() {
    if (host?.isConnected) return;
    // Clean up any stale timers/listeners if the page detached our host.
    stopTracking();
    if (idleTimer) {
      clearTimeout(idleTimer);
      idleTimer = null;
    }
    lastRenderSig = "";
    host = document.createElement("div");
    host.id = HOST_ID;
    shadow = host.attachShadow({ mode: "open" });

    const dragLabel = t("panelDrag", "Drag");
    const hideLabel = t("panelHideSite", "Don't show on this site");
    const collapseLabel = t("panelCollapse", "Collapse");
    const closeLabel = t("panelClose", "Close");

    shadow.innerHTML = `
      <style>${STYLE}</style>
      <div class="panel" role="dialog" aria-label="ProxyDM">
        <span class="caret" aria-hidden="true"></span>
        <div class="head">
          <span class="grip" data-act="drag" aria-hidden="true">
            <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor">
              <circle cx="5.5" cy="4" r="1.15"/><circle cx="10.5" cy="4" r="1.15"/>
              <circle cx="5.5" cy="8" r="1.15"/><circle cx="10.5" cy="8" r="1.15"/>
              <circle cx="5.5" cy="12" r="1.15"/><circle cx="10.5" cy="12" r="1.15"/>
            </svg>
          </span>
          <span class="brand-ico" aria-hidden="true">
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M8 2.5v7.25"/><path d="M4.75 7.25 8 10.5l3.25-3.25"/><path d="M3 13.5h10"/>
            </svg>
          </span>
          <span class="title">ProxyDM</span>
          <span class="pill">0</span>
          <button type="button" class="icon spacer" data-act="hide-site">
            <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M2 2l12 12"/>
              <path d="M6.6 6.6a2 2 0 0 0 2.8 2.8"/>
              <path d="M9.9 11.7A6.7 6.7 0 0 1 8 12c-3.3 0-5.8-2.4-6.5-4 .4-.9 1.2-2 2.4-2.8"/>
              <path d="M6.3 4.2A6.5 6.5 0 0 1 8 4c3.3 0 5.8 2.4 6.5 4-.3.7-.9 1.6-1.7 2.3"/>
            </svg>
          </button>
          <button type="button" class="icon" data-act="collapse" aria-expanded="true">
            <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M4 6l4 4 4-4"/>
            </svg>
          </button>
          <button type="button" class="icon" data-act="close">
            <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M4.25 4.25l7.5 7.5"/><path d="M11.75 4.25l-7.5 7.5"/>
            </svg>
          </button>
        </div>
        <ul class="list"></ul>
      </div>`;

    panel = shadow.querySelector(".panel");
    caretEl = shadow.querySelector(".caret");
    listEl = shadow.querySelector(".list");
    countEl = shadow.querySelector(".pill");

    const dragEl = shadow.querySelector('[data-act="drag"]');
    const hideEl = shadow.querySelector('[data-act="hide-site"]');
    const collapseEl = shadow.querySelector('[data-act="collapse"]');
    const closeEl = shadow.querySelector('[data-act="close"]');
    dragEl.title = dragLabel;
    hideEl.title = hideLabel;
    hideEl.setAttribute("aria-label", hideLabel);
    collapseEl.title = collapseLabel;
    collapseEl.setAttribute("aria-label", collapseLabel);
    closeEl.title = closeLabel;
    closeEl.setAttribute("aria-label", closeLabel);

    wire();
    const parent = document.documentElement || document.body;
    if (parent) parent.appendChild(host);
    else document.addEventListener("DOMContentLoaded", () => {
      if (host && !host.isConnected) document.documentElement?.appendChild(host);
    }, { once: true });
    refreshIdleFade();
  }

  function wire() {
    shadow.addEventListener("click", (event) => {
      const target = event.target;
      const row = target.closest?.(".row");
      if (row) {
        event.preventDefault();
        event.stopPropagation();
        request(Number(row.dataset.index), row);
        return;
      }
      const btn = target.closest?.("[data-act]");
      const act = btn?.dataset.act;
      if (!act || act === "drag") return;
      event.preventDefault();
      event.stopPropagation();
      if (act === "close") {
        setVisible(false);
        handlers.onClose?.();
      } else if (act === "collapse") {
        const collapsed = panel.classList.toggle("collapsed");
        btn.setAttribute("aria-expanded", String(!collapsed));
        place();
      } else if (act === "hide-site") {
        handlers.onHideSite?.();
      }
    });

    shadow.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" && event.key !== " ") return;
      const row = event.target?.closest?.(".row");
      if (!row) return;
      event.preventDefault();
      event.stopPropagation();
      request(Number(row.dataset.index), row);
    });

    // Clicks inside the panel must not reach the page's own handlers.
    for (const type of ["mousedown", "mouseup", "pointerdown", "pointerup"]) {
      shadow.addEventListener(type, (event) => event.stopPropagation());
    }

    // mouseenter/mouseleave do not fire on ShadowRoot; bind directly on panel.
    panel.addEventListener("mouseenter", () => {
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
      panel.classList.remove("idle");
    });
    panel.addEventListener("mouseleave", refreshIdleFade);

    // Dragging uses pointer capture on the header bar (excluding action buttons):
    // moves keep arriving even while the cursor crosses iframes or video players.
    const head = shadow.querySelector(".head");
    let drag = null;
    head.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      if (event.target?.closest?.("button")) return;
      event.preventDefault();
      event.stopPropagation();
      head.setPointerCapture?.(event.pointerId);
      const rect = panel.getBoundingClientRect();
      drag = { dx: event.clientX - rect.left, dy: event.clientY - rect.top };
      panel.classList.remove("idle");
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
    });
    head.addEventListener("pointermove", (event) => {
      if (!drag) return;
      event.preventDefault();
      const { w: vw, h: vh } = viewportSize();
      freePos = {
        left: clamp(event.clientX - drag.dx, EDGE, Math.max(EDGE, vw - panel.offsetWidth - EDGE)),
        top: clamp(event.clientY - drag.dy, EDGE, Math.max(EDGE, vh - panel.offsetHeight - EDGE)),
      };
      anchorEl = null;
      place();
    });
    const endDrag = (event) => {
      if (!drag) return;
      drag = null;
      try {
        head.releasePointerCapture?.(event.pointerId);
      } catch {
        /* pointer capture already released */
      }
      refreshIdleFade();
    };
    head.addEventListener("pointerup", endDrag);
    head.addEventListener("pointercancel", endDrag);
  }

  function schedulePlace() {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      place();
    });
  }

  function placeCorner() {
    panel.classList.remove("anchored");
    panel.style.left = "auto";
    panel.style.top = "auto";
    panel.style.right = "16px";
    panel.style.bottom = "16px";
  }

  /** Put the panel above its media element, or in the corner when unanchored. */
  function place() {
    if (!panel || !host || host.style.display === "none") return;
    const { w: vw, h: vh } = viewportSize();
    const width = panel.offsetWidth || Math.min(352, Math.max(200, vw - 16));
    const height = panel.offsetHeight || 80;
    if (freePos) {
      freePos.left = clamp(freePos.left, EDGE, Math.max(EDGE, vw - width - EDGE));
      freePos.top = clamp(freePos.top, EDGE, Math.max(EDGE, vh - height - EDGE));
      panel.classList.remove("anchored");
      panel.style.right = "auto";
      panel.style.bottom = "auto";
      panel.style.left = `${freePos.left}px`;
      panel.style.top = `${freePos.top}px`;
      return;
    }
    if (!anchorEl?.isConnected) {
      placeCorner();
      return;
    }
    const rect = anchorEl.getBoundingClientRect();
    if (
      rect.width < 1 ||
      rect.height < 1 ||
      rect.bottom <= 0 ||
      rect.top >= vh ||
      rect.right <= 0 ||
      rect.left >= vw
    ) {
      placeCorner();
      return;
    }
    // Above the element when it fits, otherwise pinned to the top of the
    // viewport — what NeatDownloadManager does for a player that starts high.
    const fitsAbove = rect.top - height - GAP_ABOVE >= EDGE;
    const top = fitsAbove ? rect.top - height - GAP_ABOVE : EDGE;
    const left = clamp(rect.left, EDGE, Math.max(EDGE, vw - width - EDGE));
    panel.classList.toggle("anchored", fitsAbove);
    panel.style.right = "auto";
    panel.style.bottom = "auto";
    panel.style.left = `${left}px`;
    panel.style.top = `${top}px`;
    if (fitsAbove) {
      const centre = rect.left + rect.width / 2 - left;
      caretEl.style.left = `${clamp(centre - 6, 12, width - 24)}px`;
    }
  }

  function refreshIdleFade() {
    if (idleTimer) clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      idleTimer = null;
      panel?.classList.add("idle");
    }, IDLE_FADE_MS);
  }

  function itemStatusKey(item) {
    return item?.key || item?.url || "";
  }

  function render() {
    if (!listEl) return;
    const sig = media
      .map((item) => {
        const key = itemStatusKey(item);
        return `${key}|${kindOf(item)}|${nameOf(item)}|${item.size || 0}|${rowStatus.get(key) || ""}`;
      })
      .join("\n");
    if (sig === lastRenderSig) return;
    lastRenderSig = sig;
    countEl.textContent = String(media.length);
    const frag = document.createDocumentFragment();
    for (let index = 0; index < media.length; index += 1) {
      const item = media[index];
      const kindText = kindOf(item);
      const itemName = nameOf(item);
      const saved = rowStatus.get(itemStatusKey(item));

      const row = document.createElement("div");
      row.className = "row";
      row.dataset.index = String(index);
      row.setAttribute("role", "button");
      row.setAttribute("tabindex", "0");
      row.setAttribute("aria-label", `${t("panelDownload", "Download")} ${itemName}`);

      const kindEl = document.createElement("span");
      kindEl.className = `kind${isAudioItem(item, kindText) ? " is-audio" : ""}`;
      kindEl.textContent = kindText;

      const nameWrap = document.createElement("span");
      nameWrap.className = "name";
      const nameB = document.createElement("b");
      nameB.textContent = itemName;
      nameB.title = item.url || "";
      const metaSpan = document.createElement("span");
      if (saved === "sent") {
        row.classList.add("sent");
        metaSpan.textContent = t("panelSent", "Sent to ProxyDM");
      } else if (saved === "failed") {
        row.classList.add("failed");
        metaSpan.textContent = t("panelFailed", "ProxyDM did not accept it");
      } else {
        metaSpan.textContent = formatBytes(item.size) || t("panelDownload", "Download");
      }
      nameWrap.append(nameB, metaSpan);

      const goEl = document.createElement("span");
      goEl.className = "go";
      goEl.setAttribute("aria-hidden", "true");
      setGoIcon(goEl, saved);

      row.append(kindEl, nameWrap, goEl);
      const li = document.createElement("li");
      li.appendChild(row);
      frag.appendChild(li);
    }
    listEl.replaceChildren(frag);
  }

  async function request(index, row) {
    const item = media[index];
    if (!item || row.dataset.busy === "1") return;
    row.dataset.busy = "1";
    const status = row.querySelector(".name span");
    const goEl = row.querySelector(".go");
    const statusKey = itemStatusKey(item);
    let outcome = "failed";
    try {
      const ok = await handlers.onDownload?.(item);
      outcome = ok ? "sent" : "failed";
    } catch {
      outcome = "failed";
    } finally {
      delete row.dataset.busy;
    }
    if (statusKey) {
      rowStatus.set(statusKey, outcome);
      if (rowStatus.size > 100) {
        const oldest = rowStatus.keys().next().value;
        if (oldest !== undefined) rowStatus.delete(oldest);
      }
    }
    if (row.isConnected) {
      const isSent = outcome === "sent";
      row.classList.toggle("sent", isSent);
      row.classList.toggle("failed", !isSent);
      if (status) {
        status.textContent = isSent
          ? t("panelSent", "Sent to ProxyDM")
          : t("panelFailed", "ProxyDM did not accept it");
      }
      setGoIcon(goEl, outcome);
      // Keep signature aligned with live DOM state
      lastRenderSig = "";
    } else {
      lastRenderSig = "";
      render();
    }
  }

  function setVisible(visible) {
    // Never mount just to hide: a page the panel does not belong on keeps no
    // shadow host at all.
    if (!host) return;
    host.style.display = visible ? "" : "none";
    if (visible) {
      startTracking();
      schedulePlace();
    } else {
      stopTracking();
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
    }
  }

  globalThis.__proxydmPanel = {
    /**
     * Render the list and show or hide the panel. `visible` is authoritative:
     * content.js owns the settings, the site hide list and the per-page close,
     * so there is exactly one place that decides.
     */
    update(nextMedia, nextHandlers, visible) {
      media = Array.isArray(nextMedia) ? nextMedia : [];
      if (media.length === 0) rowStatus.clear();
      if (nextHandlers) handlers = nextHandlers;
      if (!visible && !host) return media.length;
      ensureMounted();
      anchorEl = null;
      if (!freePos) {
        // Anchor to the element playing the first item we can place.
        for (const item of media) {
          const el = pickElement(item.url);
          if (el) {
            anchorEl = el;
            break;
          }
        }
      }
      render();
      host.style.display = visible ? "" : "none";
      if (visible) {
        startTracking();
        place();
      } else {
        stopTracking();
      }
      return media.length;
    },
    setVisible,
    /** Exposed for the unit tests; the DOM walk is the fiddly part. */
    pickElement,
    destroy() {
      stopTracking();
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
      host?.remove();
      host = null;
      shadow = null;
      panel = null;
      listEl = null;
      countEl = null;
      caretEl = null;
      anchorEl = null;
      freePos = null;
      lastRenderSig = "";
      rowStatus.clear();
    },
  };
})();
