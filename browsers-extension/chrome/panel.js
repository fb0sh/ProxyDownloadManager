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

  let _iconDownloadTpl = null;
  let _iconCheckTpl = null;
  let _iconAlertTpl = null;

  function iconDownload() {
    if (!_iconDownloadTpl) {
      _iconDownloadTpl = createSvg([
        { d: "M8 2.5v7.25" },
        { d: "M5 7 8 10l3-3" },
        { d: "M3 13h10" },
      ], 12, 1.75);
    }
    return _iconDownloadTpl.cloneNode(true);
  }

  function iconCheck() {
    if (!_iconCheckTpl) {
      _iconCheckTpl = createSvg([{ d: "M3.25 8.5 6.5 11.75 12.75 4.75" }], 12, 1.9);
    }
    return _iconCheckTpl.cloneNode(true);
  }

  function iconAlert() {
    if (!_iconAlertTpl) {
      _iconAlertTpl = createSvg([
        { tag: "circle", cx: "8", cy: "8", r: "5.75" },
        { d: "M8 5.2v3.3" },
        { tag: "circle", cx: "8", cy: "10.9", r: "0.75", fill: "currentColor", stroke: "none" },
      ], 12, 1.65);
    }
    return _iconAlertTpl.cloneNode(true);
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
    const urls = [];
    if (el.currentSrc) urls.push(el.currentSrc);
    if (el.src) urls.push(el.src);
    const attrSrc = el.getAttribute?.("src");
    if (attrSrc) urls.push(attrSrc);
    const attrData = el.getAttribute?.("data");
    if (attrData) urls.push(attrData);
    const sources = el.getElementsByTagName
      ? el.getElementsByTagName("source")
      : el.querySelectorAll?.("source") || [];
    for (let i = 0; i < sources.length; i += 1) {
      const source = sources[i];
      if (source.src) urls.push(source.src);
      const sAttr = source.getAttribute?.("src");
      if (sAttr) urls.push(sAttr);
    }
    return urls;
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
    if (typeof scope.getElementsByTagName === "function") {
      for (let tIdx = 0; tIdx < MEDIA_TAGS.length; tIdx += 1) {
        const list = scope.getElementsByTagName(MEDIA_TAGS[tIdx]);
        for (let i = 0; i < list.length; i += 1) candidates.push(list[i]);
      }
    } else if (typeof scope.querySelectorAll === "function") {
      for (let tIdx = 0; tIdx < MEDIA_TAGS.length; tIdx += 1) {
        const list = scope.querySelectorAll(MEDIA_TAGS[tIdx]);
        for (let i = 0; i < list.length; i += 1) candidates.push(list[i]);
      }
    }
    if (candidates.length) {
      let best = null;
      let bestArea = 0;
      for (let i = 0; i < candidates.length; i += 1) {
        const el = candidates[i];
        const rect = isVisibleBox(el, 1, 1);
        if (!rect) continue;
        const urls = elementUrls(el);
        for (let j = 0; j < urls.length; j += 1) {
          if (sameUrl(urls[j], url)) return el;
        }
        const area = rect.width * rect.height;
        if (area > bestArea) {
          bestArea = area;
          best = el;
        }
      }
      if (best) return best;
    }

    const frames =
      typeof scope.getElementsByTagName === "function"
        ? scope.getElementsByTagName("iframe")
        : scope.querySelectorAll?.("iframe") || [];
    let bestIframe = null;
    let bestIframeArea = 0;
    for (let i = 0; i < frames.length; i += 1) {
      const frame = frames[i];
      const src = frame.getAttribute?.("src") || frame.src || "";
      const allow = frame.getAttribute?.("allow") || "";
      // Pure attribute/URL check BEFORE getBoundingClientRect() to avoid
      // layout reads on non-player ad/analytics iframes.
      const looksLikePlayer =
        sameUrl(src, url) ||
        frame.allowFullscreen === true ||
        frame.hasAttribute?.("allowfullscreen") ||
        /\b(autoplay|fullscreen|encrypted-media|picture-in-picture)\b/i.test(allow) ||
        /player|embed|video/i.test(src);
      if (!looksLikePlayer) continue;
      const rect = isVisibleBox(frame, 240, 135);
      if (!rect) continue;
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
      left: 0;
      top: 0;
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
      contain: layout style;
    }
    .panel.dragging {
      will-change: transform;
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
      left: 0;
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
      contain: layout style;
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
      contain: layout style paint;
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
      contain: layout style;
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
  let resizeTracking = false;
  let scrollTracking = false;
  let anchorResizeObs = null;
  let anchorIntersectObs = null;
  let observedAnchor = null;
  let panelResizeObs = null;
  let docResizeObs = null;
  let anchorInViewport = null;
  let placedInCorner = false;
  let frame = 0;
  let dragFrame = 0;
  let pendingDragPos = null;
  let media = [];
  let handlers = {};
  let anchorEl = null;
  // A manual drag wins over auto-follow for the rest of the page's life.
  let freePos = null;
  let lastX = null;
  let lastY = null;
  let lastCaretX = null;
  let lastAnchored = false;
  let lastCount = -1;
  const rowStatus = new Map();
  const rowPool = new Map();
  let renderedKeys = [];

  function isPanelVisible() {
    return !!(host && host.isConnected && host.style.display !== "none");
  }

  function onScroll() {
    if (document.hidden) return;
    // Skip getBoundingClientRect() while the anchor is off-screen and the
    // panel is already parked in the corner; IntersectionObserver wakes us
    // the moment the anchor re-enters the viewport.
    if (anchorInViewport === false && placedInCorner) return;
    schedulePlace();
  }

  function onVisibilityChange() {
    if (document.hidden) {
      if (frame) {
        cancelAnimationFrame(frame);
        frame = 0;
      }
      return;
    }
    if (isPanelVisible()) schedulePlace();
  }

  function disconnectAnchorObservers() {
    if (scrollTracking) {
      scrollTracking = false;
      window.removeEventListener("scroll", onScroll, { capture: true });
    }
    if (anchorResizeObs) {
      anchorResizeObs.disconnect();
      anchorResizeObs = null;
    }
    if (anchorIntersectObs) {
      anchorIntersectObs.disconnect();
      anchorIntersectObs = null;
    }
    if (docResizeObs) {
      docResizeObs.disconnect();
      docResizeObs = null;
    }
    observedAnchor = null;
    anchorInViewport = null;
  }

  function syncTracking() {
    if (!isPanelVisible()) {
      stopTracking();
      return;
    }
    if (!resizeTracking) {
      resizeTracking = true;
      window.addEventListener("resize", schedulePlace, { passive: true });
      window.visualViewport?.addEventListener?.("resize", schedulePlace, { passive: true });
      document.addEventListener("visibilitychange", onVisibilityChange, { passive: true });
    }
    if (!panelResizeObs && panel && typeof ResizeObserver !== "undefined") {
      panelResizeObs = new ResizeObserver(schedulePlace);
      panelResizeObs.observe(panel);
    }

    const wantAnchorFollow = !freePos && !!anchorEl?.isConnected;
    if (!wantAnchorFollow) {
      disconnectAnchorObservers();
      return;
    }
    if (!scrollTracking) {
      scrollTracking = true;
      window.addEventListener("scroll", onScroll, { capture: true, passive: true });
    }
    if (observedAnchor !== anchorEl) {
      if (anchorResizeObs) anchorResizeObs.disconnect();
      if (anchorIntersectObs) anchorIntersectObs.disconnect();
      observedAnchor = anchorEl;
      anchorInViewport = null;
      if (typeof ResizeObserver !== "undefined") {
        anchorResizeObs = new ResizeObserver(schedulePlace);
        anchorResizeObs.observe(anchorEl);
      }
      if (typeof IntersectionObserver !== "undefined") {
        anchorIntersectObs = new IntersectionObserver((entries) => {
          const entry = entries[entries.length - 1];
          if (!entry) return;
          anchorInViewport = entry.isIntersecting;
          schedulePlace();
        });
        anchorIntersectObs.observe(anchorEl);
      }
    }
    if (!docResizeObs && document.documentElement && typeof ResizeObserver !== "undefined") {
      docResizeObs = new ResizeObserver(schedulePlace);
      docResizeObs.observe(document.documentElement);
    }
  }

  function stopTracking() {
    disconnectAnchorObservers();
    if (resizeTracking) {
      resizeTracking = false;
      window.removeEventListener("resize", schedulePlace);
      window.visualViewport?.removeEventListener?.("resize", schedulePlace);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    }
    if (panelResizeObs) {
      panelResizeObs.disconnect();
      panelResizeObs = null;
    }
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
    if (dragFrame) {
      cancelAnimationFrame(dragFrame);
      dragFrame = 0;
    }
    pendingDragPos = null;
  }

  function resetPositionCache() {
    lastX = null;
    lastY = null;
    lastCaretX = null;
    lastAnchored = false;
    placedInCorner = false;
  }

  function ensureMounted() {
    if (host?.isConnected) return;
    // Clean up any stale timers/listeners if the page detached our host.
    stopTracking();
    if (idleTimer) {
      clearTimeout(idleTimer);
      idleTimer = null;
    }
    rowPool.clear();
    renderedKeys = [];
    lastCount = -1;
    resetPositionCache();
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
    // All layout reads happen once on pointerdown; pointermove only computes
    // clamped coordinates and applies a GPU-composited translate3d in rAF.
    const head = shadow.querySelector(".head");
    let drag = null;
    const flushDragPos = () => {
      dragFrame = 0;
      if (!pendingDragPos || !panel) return;
      const { x, y } = pendingDragPos;
      pendingDragPos = null;
      placedInCorner = false;
      applyPosition(x, y, false, null);
    };
    head.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      if (event.target?.closest?.("button")) return;
      event.preventDefault();
      event.stopPropagation();
      try {
        head.setPointerCapture?.(event.pointerId);
      } catch {
        /* pointer capture unavailable */
      }
      const rect = panel.getBoundingClientRect();
      const { w: vw, h: vh } = viewportSize();
      drag = {
        dx: event.clientX - rect.left,
        dy: event.clientY - rect.top,
        startX: event.clientX,
        startY: event.clientY,
        moved: false,
        width: rect.width,
        height: rect.height,
        vw,
        vh,
      };
      panel.classList.remove("idle");
      panel.classList.add("dragging");
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
    });
    head.addEventListener("pointermove", (event) => {
      if (!drag) return;
      if (!drag.moved) {
        if (event.clientX === drag.startX && event.clientY === drag.startY) return;
        drag.moved = true;
        anchorEl = null;
        disconnectAnchorObservers();
      }
      event.preventDefault();
      const x = Math.round(
        clamp(event.clientX - drag.dx, EDGE, Math.max(EDGE, drag.vw - drag.width - EDGE)),
      );
      const y = Math.round(
        clamp(event.clientY - drag.dy, EDGE, Math.max(EDGE, drag.vh - drag.height - EDGE)),
      );
      freePos = { left: x, top: y };
      pendingDragPos = { x, y };
      if (!dragFrame) dragFrame = requestAnimationFrame(flushDragPos);
    });
    const endDrag = (event) => {
      if (!drag) return;
      drag = null;
      if (dragFrame) {
        cancelAnimationFrame(dragFrame);
        dragFrame = 0;
      }
      if (pendingDragPos) flushDragPos();
      panel.classList.remove("dragging");
      try {
        head.releasePointerCapture?.(event.pointerId);
      } catch {
        /* pointer capture already released */
      }
      syncTracking();
      refreshIdleFade();
    };
    head.addEventListener("pointerup", endDrag);
    head.addEventListener("pointercancel", endDrag);
  }

  function schedulePlace() {
    if (frame || document.hidden) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      place();
    });
  }

  function applyPosition(x, y, anchored, caretX) {
    if (!panel) return;
    if (anchored !== lastAnchored) {
      lastAnchored = anchored;
      panel.classList.toggle("anchored", anchored);
    }
    if (x !== lastX || y !== lastY) {
      lastX = x;
      lastY = y;
      panel.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    }
    if (anchored && caretX !== null && caretX !== lastCaretX) {
      lastCaretX = caretX;
      caretEl.style.transform = `translate3d(${caretX}px, 0, 0) rotate(45deg)`;
    }
  }

  /** Put the panel above its media element, or in the corner when unanchored. */
  function place() {
    if (!panel || !host || host.style.display === "none") return;

    // ── Read phase: gather all layout metrics before any DOM writes ──
    const { w: vw, h: vh } = viewportSize();
    const width = panel.offsetWidth || Math.min(352, Math.max(200, vw - 16));
    const height = panel.offsetHeight || 80;
    const anchorConnected = !freePos && !!anchorEl?.isConnected;
    const rect = anchorConnected ? anchorEl.getBoundingClientRect() : null;

    // ── Compute phase (pure math) ──
    let x;
    let y;
    let anchored = false;
    let caretX = null;
    let inCorner = false;

    if (freePos) {
      x = Math.round(clamp(freePos.left, EDGE, Math.max(EDGE, vw - width - EDGE)));
      y = Math.round(clamp(freePos.top, EDGE, Math.max(EDGE, vh - height - EDGE)));
      freePos.left = x;
      freePos.top = y;
    } else if (
      !rect ||
      rect.width < 1 ||
      rect.height < 1 ||
      rect.bottom <= 0 ||
      rect.top >= vh ||
      rect.right <= 0 ||
      rect.left >= vw
    ) {
      x = Math.round(clamp(vw - width - 16, EDGE, Math.max(EDGE, vw - width - EDGE)));
      y = Math.round(clamp(vh - height - 16, EDGE, Math.max(EDGE, vh - height - EDGE)));
      inCorner = true;
    } else {
      // Above the element when it fits, otherwise pinned to the top of the
      // viewport — what NeatDownloadManager does for a player that starts high.
      const fitsAbove = rect.top - height - GAP_ABOVE >= EDGE;
      y = Math.round(fitsAbove ? rect.top - height - GAP_ABOVE : EDGE);
      x = Math.round(clamp(rect.left, EDGE, Math.max(EDGE, vw - width - EDGE)));
      anchored = fitsAbove;
      if (fitsAbove) {
        const centre = rect.left + rect.width / 2 - x;
        caretX = Math.round(clamp(centre - 6, 12, width - 24));
      }
    }

    // ── Write phase: GPU-composited transforms only, skipped when unchanged ──
    placedInCorner = inCorner;
    applyPosition(x, y, anchored, caretX);
    if (!freePos && anchorEl && !anchorConnected) {
      anchorEl = null;
      disconnectAnchorObservers();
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

  function createRowRecord(key) {
    const row = document.createElement("div");
    row.className = "row";
    row.setAttribute("role", "button");
    row.setAttribute("tabindex", "0");

    const kindEl = document.createElement("span");
    kindEl.className = "kind";

    const nameWrap = document.createElement("span");
    nameWrap.className = "name";
    const nameB = document.createElement("b");
    const metaSpan = document.createElement("span");
    nameWrap.append(nameB, metaSpan);

    const goEl = document.createElement("span");
    goEl.className = "go";
    goEl.setAttribute("aria-hidden", "true");

    row.append(kindEl, nameWrap, goEl);
    const li = document.createElement("li");
    li.appendChild(row);

    return {
      key,
      li,
      row,
      kindEl,
      nameB,
      metaSpan,
      goEl,
      lastIndex: -1,
      lastKind: null,
      lastIsAudio: null,
      lastName: null,
      lastUrl: null,
      lastMeta: null,
      lastStatus: null,
    };
  }

  function patchRow(rec, item, index) {
    if (rec.lastIndex !== index) {
      rec.lastIndex = index;
      rec.row.dataset.index = String(index);
    }
    const kindText = kindOf(item);
    const isAudio = isAudioItem(item, kindText);
    if (rec.lastKind !== kindText) {
      rec.lastKind = kindText;
      rec.kindEl.textContent = kindText;
    }
    if (rec.lastIsAudio !== isAudio) {
      rec.lastIsAudio = isAudio;
      rec.kindEl.className = isAudio ? "kind is-audio" : "kind";
    }
    const itemName = nameOf(item);
    if (rec.lastName !== itemName) {
      rec.lastName = itemName;
      rec.nameB.textContent = itemName;
      rec.row.setAttribute("aria-label", `${t("panelDownload", "Download")} ${itemName}`);
    }
    const url = item.url || "";
    if (rec.lastUrl !== url) {
      rec.lastUrl = url;
      rec.nameB.title = url;
    }
    const saved = rowStatus.get(itemStatusKey(item)) || "";
    const metaText =
      saved === "sent"
        ? t("panelSent", "Sent to ProxyDM")
        : saved === "failed"
          ? t("panelFailed", "ProxyDM did not accept it")
          : formatBytes(item.size) || t("panelDownload", "Download");
    if (rec.lastStatus !== saved) {
      rec.lastStatus = saved;
      rec.row.classList.toggle("sent", saved === "sent");
      rec.row.classList.toggle("failed", saved === "failed");
      setGoIcon(rec.goEl, saved);
    }
    if (rec.lastMeta !== metaText) {
      rec.lastMeta = metaText;
      rec.metaSpan.textContent = metaText;
    }
  }

  /**
   * Reconcile the media list in place, reusing existing row DOM nodes so
   * single-item status/size updates never tear down or rebuild the list.
   * Returns true if the number of rendered rows changed.
   */
  function render() {
    if (!listEl) return false;
    const prevCount = lastCount;
    if (media.length !== lastCount) {
      lastCount = media.length;
      countEl.textContent = String(media.length);
    }

    const nextKeys = new Array(media.length);
    const seenKeys = new Set();
    for (let i = 0; i < media.length; i += 1) {
      const base = itemStatusKey(media[i]) || `__idx_${i}`;
      let key = base;
      if (seenKeys.has(key)) {
        let suffix = 1;
        while (seenKeys.has(`${base}#${suffix}`)) suffix += 1;
        key = `${base}#${suffix}`;
      }
      seenKeys.add(key);
      nextKeys[i] = key;
    }

    // Fast path: identical key order — patch only changed text/badges in place.
    let sameOrder = nextKeys.length === renderedKeys.length;
    if (sameOrder) {
      for (let i = 0; i < nextKeys.length; i += 1) {
        if (nextKeys[i] !== renderedKeys[i]) {
          sameOrder = false;
          break;
        }
      }
    }
    if (sameOrder) {
      for (let i = 0; i < media.length; i += 1) {
        const rec = rowPool.get(nextKeys[i]);
        if (rec) patchRow(rec, media[i], i);
      }
      return false;
    }

    // Remove rows that are no longer in the list.
    for (const [key, rec] of rowPool.entries()) {
      if (!seenKeys.has(key)) {
        rec.li.remove();
        rowPool.delete(key);
      }
    }

    if (renderedKeys.length === 0) {
      const frag = document.createDocumentFragment();
      for (let i = 0; i < media.length; i += 1) {
        const key = nextKeys[i];
        let rec = rowPool.get(key);
        if (!rec) {
          rec = createRowRecord(key);
          rowPool.set(key, rec);
        }
        patchRow(rec, media[i], i);
        frag.appendChild(rec.li);
      }
      listEl.replaceChildren(frag);
    } else {
      // Reconcile children in order without detaching unchanged rows.
      let cursor = listEl.firstElementChild;
      for (let i = 0; i < media.length; i += 1) {
        const key = nextKeys[i];
        let rec = rowPool.get(key);
        if (!rec) {
          rec = createRowRecord(key);
          rowPool.set(key, rec);
        }
        patchRow(rec, media[i], i);
        if (rec.li === cursor) {
          cursor = cursor.nextElementSibling;
        } else {
          listEl.insertBefore(rec.li, cursor);
        }
      }
      while (cursor) {
        const next = cursor.nextElementSibling;
        cursor.remove();
        cursor = next;
      }
    }

    renderedKeys = nextKeys;
    return media.length !== prevCount;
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
    const rec = statusKey ? rowPool.get(statusKey) : null;
    if (rec && rec.row === row && row.isConnected) {
      const isSent = outcome === "sent";
      const metaText = isSent
        ? t("panelSent", "Sent to ProxyDM")
        : t("panelFailed", "ProxyDM did not accept it");
      rec.lastStatus = outcome;
      rec.lastMeta = metaText;
      row.classList.toggle("sent", isSent);
      row.classList.toggle("failed", !isSent);
      if (status) status.textContent = metaText;
      setGoIcon(goEl, outcome);
    } else if (row.isConnected) {
      const isSent = outcome === "sent";
      row.classList.toggle("sent", isSent);
      row.classList.toggle("failed", !isSent);
      if (status) {
        status.textContent = isSent
          ? t("panelSent", "Sent to ProxyDM")
          : t("panelFailed", "ProxyDM did not accept it");
      }
      setGoIcon(goEl, outcome);
    } else {
      render();
    }
  }

  function setVisible(visible) {
    // Never mount just to hide: a page the panel does not belong on keeps no
    // shadow host at all.
    if (!host) return;
    const wasHidden = host.style.display === "none";
    host.style.display = visible ? "" : "none";
    if (visible) {
      syncTracking();
      if (wasHidden || lastX === null) place();
      else schedulePlace();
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

      // Read phase BEFORE DOM mutations: resolve anchor element before
      // mounting or updating shadow DOM so we never force a sync reflow.
      const prevAnchor = anchorEl;
      let nextAnchor = null;
      if (visible && !freePos) {
        for (let i = 0; i < media.length; i += 1) {
          const el = pickElement(media[i].url);
          if (el) {
            nextAnchor = el;
            break;
          }
        }
      }

      const wasVisible = isPanelVisible();
      ensureMounted();
      anchorEl = nextAnchor;
      const countChanged = render();
      host.style.display = visible ? "" : "none";
      if (visible) {
        syncTracking();
        if (!wasVisible || lastX === null) {
          place();
        } else if (countChanged || anchorEl !== prevAnchor) {
          schedulePlace();
        }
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
      lastCount = -1;
      resetPositionCache();
      rowPool.clear();
      renderedKeys = [];
      rowStatus.clear();
    },
  };
})();
