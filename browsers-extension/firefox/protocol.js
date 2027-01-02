export const PROTOCOL_VERSION = 1;

/**
 * What must never be replayed: hop-by-hop and framing headers would corrupt the
 * request, pseudo-headers are HTTP/2 internals, and Range / If-Range belong to
 * the engine. Everything else the browser sent is kept — a media CDN can key on
 * any of it, and `x-*` playback session ids in particular are how an origin
 * tells a legitimate player from a stranger.
 */
const BLOCKED_HEADERS = new Set([
  "host",
  "connection",
  "keep-alive",
  "proxy-connection",
  "proxy-authenticate",
  "proxy-authorization",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
  "content-length",
  "content-encoding",
  "expect",
  "range",
  "if-range",
  "if-none-match",
  "if-modified-since",
]);

const CANONICAL_HEADERS = {
  cookie: "Cookie",
  referer: "Referer",
  origin: "Origin",
  "user-agent": "User-Agent",
  authorization: "Authorization",
  accept: "Accept",
  "accept-language": "Accept-Language",
  "accept-encoding": "Accept-Encoding",
};

function blocked(lowerName) {
  return BLOCKED_HEADERS.has(lowerName) || lowerName.startsWith(":");
}

function canonical(name, lowerName) {
  return CANONICAL_HEADERS[lowerName] || name;
}

const RE_CONTENT_RANGE = /^bytes\s+(?:\d+-\d+|\*)\/(\d+)\s*$/i;
const RE_RFC5987 = /^([^']*)'[^']*'(.*)$/;
const RE_RANGE_VAL = /^\d+-\d*$/;
const RE_DIGITS = /^\d+$/;
const RE_M3U8 = /\.m3u8(\?|#|$)/i;
const RE_MPD = /\.mpd(\?|#|$)/i;
const RE_M4S = /\.m4s(\?|#|$)/i;
const RE_TS = /\.ts(\?|#|$)/i;
const RE_F4F = /\.f4f(\?|#|$)/i;
const RE_SEG_FRAG = /seg\d+-frag\d+/i;
const RE_ISO_FRAG = /\.(m4s|cmfv|cmfa)(\?|#|$)/i;
const RE_INIT_SEG = /\/init(?:[-_a-z0-9]*)?\.(?:mp4|m4s)(\?|#|$)/i;
const RE_AUDIO_EXT = /\.(mp3|m4a|aac|flac|opus|ogg|oga|wav)(\?|#|$)/i;
const RE_BILI_CODE = /-1-(\d+)\.m4s(\?|$)/i;
const RE_BILI_VIDEO_CODE = /-1-(30\d{3})\.m4s(\?|$)/i;
const RE_URL_RES = /(?:^|[/_.-])(2160p|4k|1440p|1080p|720p|480p|360p)(?:[/_.-]|\?|$)/i;
const RE_RES_DIMS = /(\d{3,4})x(\d{3,4})/i;
const RE_TITLE_UNREAD = /^\s*[(\uff08]\d+[)\uff09]\s*/;
const RE_TITLE_GLYPHS = /[\u25B6\u23F5\r\n\t]+/g;
const RE_TITLE_SITE =
  /\s*(?:[-_|—·]+\s*)(?:YouTube|哔哩哔哩_bilibili|哔哩哔哩|bilibili|Vimeo|Twitch|TikTok|抖音|西瓜视频)\s*$/i;
const RE_UNSAFE_CHARS = /[\\/:*?"<>|]+/g;
const RE_TRAILING_DOTS = /[. ]+$/;
const RE_HTTP_SCHEME = /^https?:/i;

function stripMimeParams(raw) {
  if (!raw) return "";
  const s = String(raw);
  const semi = s.indexOf(";");
  return (semi === -1 ? s : s.slice(0, semi)).trim().toLowerCase();
}

export function filterHeaders(input) {
  const out = {};
  if (!input) return out;
  if (Array.isArray(input)) {
    for (let i = 0; i < input.length; i += 1) {
      const h = input[i];
      if (!h) continue;
      const k = h.name;
      const v = h.value;
      if (!k || v == null || v === "") continue;
      const lower = String(k).toLowerCase();
      if (blocked(lower)) continue;
      const key = canonical(k, lower);
      const strVal = String(v);
      out[key] = key === "Cookie" && out.Cookie ? `${out.Cookie}; ${strVal}` : strVal;
    }
    return out;
  }
  for (const k in input) {
    if (!Object.prototype.hasOwnProperty.call(input, k)) continue;
    const v = input[k];
    if (!k || v == null || v === "") continue;
    const lower = k.toLowerCase();
    if (blocked(lower)) continue;
    const key = canonical(k, lower);
    const strVal = String(v);
    out[key] = key === "Cookie" && out.Cookie ? `${out.Cookie}; ${strVal}` : strVal;
  }
  return out;
}

export function buildDownloadRequest(partial) {
  const headers = filterHeaders(partial.headers || {});
  if (partial.cookies && !headers.Cookie) headers.Cookie = partial.cookies;
  if (partial.referrer && !headers.Referer) headers.Referer = partial.referrer;
  if (partial.userAgent && !headers["User-Agent"]) headers["User-Agent"] = partial.userAgent;
  return {
    protocol_version: PROTOCOL_VERSION,
    request_id: partial.requestId || crypto.randomUUID(),
    action: partial.action || "add",
    url: partial.url || "",
    final_url: partial.finalUrl || partial.url || "",
    filename: partial.filename || "",
    method: partial.method || "GET",
    referrer: partial.referrer || "",
    user_agent: partial.userAgent || "",
    cookies: partial.cookies || headers.Cookie || "",
    headers,
    tab_url: partial.tabUrl || "",
    content_type: partial.contentType || "",
    content_length: Number(partial.contentLength || 0) || 0,
    proxy_name: partial.proxyName || "",
    connections: partial.connections ?? 0,
  };
}

export function parseAck(data) {
  if (data == null) return { ok: false, accepted: false, reason: "empty ack" };
  let parsed = data;
  if (typeof data === "string") {
    try {
      parsed = JSON.parse(data);
    } catch {
      return { ok: false, accepted: false, reason: "non-json ack" };
    }
  }
  if (typeof parsed !== "object") return { ok: false, accepted: false, reason: "invalid ack" };
  if (parsed.accepted === true) return { ok: true, accepted: true, reason: "", requestId: parsed.request_id || "" };
  if (parsed.status === "ok" && parsed.accepted !== false) {
    return { ok: true, accepted: true, reason: "legacy", requestId: parsed.request_id || "" };
  }
  return {
    ok: false,
    accepted: false,
    reason: parsed.reason || "rejected",
    requestId: parsed.request_id || "",
  };
}

export function mediaDedupKey(url, contentType) {
  const clean = normalizeMediaUrl(url);
  try {
    const u = new URL(clean);
    u.hash = "";
    return `${u.origin}${u.pathname}|${contentType || ""}`;
  } catch {
    return `${clean}|${contentType || ""}`;
  }
}

/**
 * Extract the full stream byte length from response headers.
 * HTML5 `<video>` and DASH/MSE players (`Range: bytes=0-985`) receive a tiny
 * `Content-Length` (e.g. 986 B) alongside `Content-Range: bytes 0-985/64829104`.
 * Preferring the `Content-Range` total shows the real 61.8 MB track size.
 *
 * @param {Record<string, string> | Array<{name?: string, value?: string}>} headers
 * @returns {{ totalSize: number, contentLength: number, hasContentRange: boolean, acceptRanges: string }}
 */
/**
 * Compute sizing metadata from already-extracted response header values.
 * Avoids intermediate header map / `Object.entries()` allocations on the hot
 * `webRequest.onHeadersReceived` path.
 */
export function parseResponseSizingValues(rawLen, rawAccept, rawRange) {
  const contentLength = Math.max(0, Number(rawLen || 0) || 0);
  const acceptRanges = rawAccept ? String(rawAccept).trim().toLowerCase() : "";
  const cr = rawRange ? String(rawRange).trim() : "";
  if (cr) {
    const m = RE_CONTENT_RANGE.exec(cr);
    if (m) {
      const total = Number(m[1]);
      if (Number.isFinite(total) && total > 0) {
        return { totalSize: total, contentLength, hasContentRange: true, acceptRanges };
      }
    }
  }
  return {
    totalSize: contentLength,
    contentLength,
    hasContentRange: cr.length >= 6 && cr.slice(0, 6).toLowerCase() === "bytes ",
    acceptRanges,
  };
}

export function parseResponseSizing(headers) {
  let rawLen = "";
  let rawAccept = "";
  let rawRange = "";
  if (Array.isArray(headers)) {
    for (let i = 0; i < headers.length; i += 1) {
      const h = headers[i];
      if (!h || !h.name || h.value == null) continue;
      const name = String(h.name);
      const len = name.length;
      if (len === 14) {
        if (name.toLowerCase() === "content-length") rawLen = String(h.value);
      } else if (len === 13) {
        const lower = name.toLowerCase();
        if (lower === "accept-ranges") rawAccept = String(h.value);
        else if (lower === "content-range") rawRange = String(h.value);
      }
    }
  } else if (headers && typeof headers === "object") {
    for (const k in headers) {
      if (!Object.prototype.hasOwnProperty.call(headers, k)) continue;
      const v = headers[k];
      if (!k || v == null) continue;
      const len = k.length;
      if (len === 14) {
        if (k.toLowerCase() === "content-length") rawLen = String(v);
      } else if (len === 13) {
        const lower = k.toLowerCase();
        if (lower === "accept-ranges") rawAccept = String(v);
        else if (lower === "content-range") rawRange = String(v);
      }
    }
  }
  return parseResponseSizingValues(rawLen, rawAccept, rawRange);
}

function splitHeaderParams(header) {
  const parts = [];
  let start = 0;
  let quote = "";
  let escaped = false;
  for (let i = 0; i < header.length; i += 1) {
    const ch = header[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote) {
      if (ch === "\\" && quote === '"') escaped = true;
      else if (ch === quote) quote = "";
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === ";") {
      parts.push(header.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(header.slice(start));
  return parts;
}

function sanitizeHeaderFilename(name) {
  const leaf = String(name || "")
    .replace(/\\"/g, '"')
    .split(/[/\\]/)
    .pop()
    ?.trim();
  if (!leaf || leaf === "." || leaf === "..") return "";
  return leaf;
}

/**
 * Extract RFC 6266 / RFC 5987 filename from a `Content-Disposition` header.
 * `filename*=` wins over `filename=`.
 * @param {string} header
 * @returns {string}
 */
export function parseContentDispositionFilename(header) {
  if (!header) return "";
  let extName = "";
  let plainName = "";
  for (const rawPart of splitHeaderParams(String(header))) {
    const eq = rawPart.indexOf("=");
    if (eq <= 0) continue;
    const key = rawPart.slice(0, eq).trim().toLowerCase();
    let val = rawPart.slice(eq + 1).trim();
    if ((val.startsWith('"') && val.endsWith('"')) || (val.startsWith("'") && val.endsWith("'"))) {
      val = val.slice(1, -1).trim();
    }
    if (!val) continue;
    if (key === "filename*") {
      const rfc = RE_RFC5987.exec(val);
      const encoded = rfc ? rfc[2] : val;
      try {
        extName = decodeURIComponent(encoded);
      } catch {
        extName = encoded;
      }
    } else if (key === "filename" && !plainName) {
      try {
        plainName = decodeURIComponent(val);
      } catch {
        plainName = val;
      }
    }
  }
  return sanitizeHeaderFilename(extName || plainName);
}

/**
 * Strip MSE player byte-slice query params (`range=0-999`, `bytestart`+`byteend`)
 * ONLY when they are strictly numeric and NOT listed in signed-parameter lists
 * (`sparams`, `X-Amz-SignedHeaders`, `SignedHeaders`). Never touches `part` or IDs.
 *
 * @param {string} url
 * @returns {string}
 */
export function normalizeMediaUrl(url) {
  if (!url) return "";
  // Fast path: 95%+ of URLs carry no MSE byte-slice params, avoiding URL/Set allocations.
  const q = url.indexOf("?");
  if (q === -1) return url;
  if (url.indexOf("range=", q) === -1 && url.indexOf("bytestart=", q) === -1) return url;
  try {
    const u = new URL(url);
    const params = u.searchParams;
    const rangeVal = params.get("range");
    const bs = params.get("bytestart");
    const be = params.get("byteend");
    const hasRange = rangeVal != null && RE_RANGE_VAL.test(rangeVal);
    const hasByteSlice = bs != null && be != null && RE_DIGITS.test(bs) && RE_DIGITS.test(be);
    if (!hasRange && !hasByteSlice) return url;

    const signedRaw = [
      params.get("sparams"),
      params.get("X-Amz-SignedHeaders"),
      params.get("SignedHeaders"),
    ]
      .filter(Boolean)
      .join(",");
    const signed = signedRaw
      ? new Set(
          signedRaw
            .split(/[,;]+/)
            .map((s) => s.trim().toLowerCase())
            .filter(Boolean),
        )
      : null;
    let changed = false;
    if (hasRange && (!signed || !signed.has("range"))) {
      params.delete("range");
      changed = true;
    }
    if (hasByteSlice && (!signed || (!signed.has("bytestart") && !signed.has("byteend")))) {
      params.delete("bytestart");
      params.delete("byteend");
      changed = true;
    }
    return changed ? u.toString() : url;
  } catch {
    return url;
  }
}

/**
 * Clean a document/tab title into a human filename stem (IDM-style): drops
 * leading `(3)` unread badges, play glyphs, and common site suffixes.
 * @param {string} rawTitle
 * @returns {string}
 */
export function cleanPageTitle(rawTitle) {
  if (!rawTitle) return "";
  let s = String(rawTitle)
    .replace(RE_TITLE_UNREAD, "")
    .replace(RE_TITLE_GLYPHS, " ")
    .replace(/\s+/g, " ")
    .trim();
  s = s.replace(RE_TITLE_SITE, "");
  s = s.replace(RE_UNSAFE_CHARS, "_").replace(RE_TRAILING_DOTS, "").trim();
  if (s.length > 96) s = s.slice(0, 96).trim();
  return s;
}

const CORE_MEDIA_PARAMS = ["v", "bvid", "aid", "p", "ep_id", "season_id", "id", "vid", "clip"];

/**
 * Whether a `tabs.onUpdated` URL change represents a genuinely different media
 * page (true) vs a cosmetic SPA `history.replaceState` tracking-param cleanup
 * like Bilibili stripping `spm_id_from` 1s after playback starts (false).
 *
 * @param {string} prevUrl
 * @param {string} nextUrl
 * @returns {boolean}
 */
export function navigationClearsMedia(prevUrl, nextUrl) {
  if (!prevUrl || !nextUrl) return false;
  if (prevUrl === nextUrl) return false;
  try {
    const a = new URL(prevUrl);
    const b = new URL(nextUrl);
    if (a.origin !== b.origin || a.pathname !== b.pathname) return true;
    for (const key of CORE_MEDIA_PARAMS) {
      if ((a.searchParams.get(key) || "") !== (b.searchParams.get(key) || "")) {
        return true;
      }
    }
    return false;
  } catch {
    return prevUrl !== nextUrl;
  }
}

/**
 * Extensions a media file (or a manifest of one) is served under. The response
 * content type alone is not enough: Bilibili's DASH tracks (`…-1-30232.m4s`,
 * a whole 60 MB video or audio track fetched with Range requests) come back as
 * `application/octet-stream`, so a type-only test silently misses every one of
 * them, which reads as "sniffing stopped working".
 */
const MEDIA_EXTENSION = /\.(m4s|m4v|m4a|mp4|webm|mkv|flv|mov|aac|flac|mp3|opus|ogg|oga|wav|mpd|m3u8)(\?|#|$)/i;

/**
 * Is this response a media file worth offering?
 *
 * A media content type or manifest type is taken at face value. Otherwise a
 * media-looking extension counts, but only when the response is binary or
 * untyped — an error page served for a `.mp4` path is HTML, not a video.
 *
 * @param {{url?: string, contentType?: string}} response
 * @returns {boolean}
 */
export function isMediaResponse(response) {
  // Parameters (`; charset=…`) are not part of the type.
  const type = stripMimeParams(response?.contentType);
  if (type) {
    if (type.startsWith("video/") || type.startsWith("audio/")) return true;
    if (
      type === "application/vnd.apple.mpegurl" ||
      type === "application/x-mpegurl" ||
      type === "application/dash+xml"
    ) {
      return true;
    }
    if (
      type !== "application/octet-stream" &&
      type !== "binary/octet-stream" &&
      type !== "application/binary"
    ) {
      return false;
    }
  }
  const url = String(response?.url || "");
  return url ? MEDIA_EXTENSION.test(url) : false;
}

/**
 * Container-semantic segment noise filter.
 * - `.ts` / `video/mp2t` / `audio/mp2t` and `.f4f` HDS fragments are individual
 *   streaming chunks, not standalone files.
 * - `.m4s` / `.cmfv` / `.cmfa` served with `200 OK` (no `206 Content-Range`) and
 *   small size (`< 4 MiB`) are ISO-BMFF `moof+mdat` fragments without `ftyp/moov`
 *   headers and cannot be played alone; `206 Partial Content` `.m4s` (or `>= 4 MiB`)
 *   are full On-Demand tracks (e.g. Bilibili DASH) and ARE kept.
 * - Standalone `200 OK` audio clips of any size (dictionary pronunciations, etc.)
 *   are preserved.
 *
 * @param {string} url
 * @param {{contentType?: string, statusCode?: number, size?: number, hasContentRange?: boolean}} [meta]
 * @returns {boolean}
 */
export function shouldSkipMediaUrl(url, meta) {
  if (!url) return true;
  if (url.startsWith("blob:") || url.startsWith("data:")) return true;
  const isM3u8 = RE_M3U8.test(url);
  if (!isM3u8 && RE_TS.test(url)) return true;
  if (RE_F4F.test(url) || RE_SEG_FRAG.test(url)) return true;

  if (meta && typeof meta === "object") {
    const type = stripMimeParams(meta.contentType);
    if (!isM3u8 && (type === "video/mp2t" || type === "audio/mp2t")) return true;

    if (RE_ISO_FRAG.test(url)) {
      const status = Number(meta.statusCode || 0);
      const size = Number(meta.size || 0);
      const ranged = status === 206 || meta.hasContentRange === true;
      if (!ranged && status === 200 && size > 0 && size < 4 * 1024 * 1024) {
        return true;
      }
    }
    // Tiny MP4 init header segments (`init.mp4`, `init-stream0.mp4`) in DASH/CMAF
    if (RE_INIT_SEG.test(url)) {
      const size = Number(meta.size || 0);
      if (size > 0 && size < 64 * 1024 && meta.statusCode === 200 && !meta.hasContentRange) {
        return true;
      }
    }
  }
  return false;
}

const BILI_AUDIO_IDS = new Set(["30216", "30232", "30280", "30250", "30251", "30255"]);
const BILI_VIDEO_QUALITY = {
  "30016": "360p",
  "30032": "480p",
  "30064": "720p",
  "30077": "1080p",
  "30080": "1080p",
  "30112": "1080p+",
  "30120": "4K",
  "30121": "4K",
  "30125": "HDR",
  "30127": "8K",
};

function detectResolutionHint(url, resolution) {
  if (resolution) {
    const m = RE_RES_DIMS.exec(String(resolution));
    if (m) {
      const h = Math.min(Number(m[1]), Number(m[2]));
      if (h >= 2160) return "4K";
      if (h >= 1440) return "1440p";
      if (h >= 1080) return "1080p";
      if (h >= 720) return "720p";
      if (h >= 480) return "480p";
      if (h >= 360) return "360p";
    }
    return String(resolution);
  }
  const biliMatch = RE_BILI_VIDEO_CODE.exec(url);
  if (biliMatch && BILI_VIDEO_QUALITY[biliMatch[1]]) {
    return BILI_VIDEO_QUALITY[biliMatch[1]];
  }
  const urlRes = RE_URL_RES.exec(url);
  if (urlRes) {
    return urlRes[1].toUpperCase() === "4K" ? "4K" : urlRes[1].toLowerCase();
  }
  return "";
}

/**
 * Classify a sniffed media item into human-readable kind/badge/filename so split
 * DASH tracks (e.g. Bilibili silent video `.m4s` vs audio `.m4s`) and HLS streams
 * never collide or appear as cryptic hashes.
 *
 * @param {{url?: string, contentType?: string, pageTitle?: string, filename?: string, resolution?: string}} item
 * @returns {{ kind: "HLS" | "DASH" | "AUDIO" | "VIDEO", badge: string, displayName: string, suggestedFilename: string }}
 */
export function describeMediaItem(item) {
  const url = String(item?.url || "");
  const type = stripMimeParams(item?.contentType);
  const isM3u8 = type.includes("mpegurl") || RE_M3U8.test(url);
  const isMpd = type === "application/dash+xml" || RE_MPD.test(url);
  const isM4s = RE_M4S.test(url);
  const biliCode = isM4s ? RE_BILI_CODE.exec(url)?.[1] || "" : "";

  const isAudio =
    !isM3u8 &&
    !isMpd &&
    (type.startsWith("audio/") ||
      RE_AUDIO_EXT.test(url) ||
      (isM4s && BILI_AUDIO_IDS.has(biliCode)));

  const kind = isM3u8 ? "HLS" : isMpd ? "DASH" : isAudio ? "AUDIO" : "VIDEO";
  const quality = kind === "AUDIO" ? "" : detectResolutionHint(url, item?.resolution);
  const badge = quality ? `${kind} ${quality}` : kind;

  const cdName = String(item?.filename || "").trim();
  const titleStem = cleanPageTitle(item?.pageTitle || "");
  let rawLeaf = "";
  try {
    rawLeaf = decodeURIComponent(new URL(url).pathname.split("/").filter(Boolean).pop() || "");
  } catch {
    rawLeaf = "";
  }

  let ext = extensionOf(cdName, url);
  if (isM3u8) ext = "ts";
  else if (isM4s) ext = isAudio ? "m4a" : "mp4";
  else if (!ext) {
    if (isAudio) ext = type.includes("mpeg") ? "mp3" : "m4a";
    else if (type.includes("webm")) ext = "webm";
    else ext = "mp4";
  }

  let suggestedFilename = cdName;
  if (!suggestedFilename) {
    if (titleStem) {
      if (isM4s) {
        const tag = isAudio ? "Audio" : quality ? `Video ${quality}` : "Video";
        suggestedFilename = `${titleStem} [${tag}].${ext}`;
      } else if (isM3u8 && quality) {
        suggestedFilename = `${titleStem} [${quality}].${ext}`;
      } else {
        suggestedFilename = `${titleStem}.${ext}`;
      }
    } else if (rawLeaf) {
      if (/\.m3u8$/i.test(rawLeaf)) {
        suggestedFilename = rawLeaf.replace(/\.m3u8$/i, `.${ext}`);
      } else if (/\.m4s$/i.test(rawLeaf)) {
        suggestedFilename = rawLeaf.replace(/\.m4s$/i, `.${ext}`);
      } else {
        suggestedFilename = rawLeaf;
      }
    } else {
      suggestedFilename = `media.${ext}`;
    }
  }

  return {
    kind,
    badge,
    displayName: suggestedFilename,
    suggestedFilename,
  };
}

/**
 * Origin of a URL (`scheme://host[:port]`), or "" when it cannot be parsed.
 * @param {string} url
 * @returns {string}
 */
export function originOf(url) {
  try {
    return new URL(url).origin;
  } catch {
    return "";
  }
}

/**
 * A URL fit to replay as Referer: the whole thing, minus its fragment.
 * @param {string} url
 * @returns {string}
 */
export function refererFor(url) {
  if (!url) return "";
  try {
    const u = new URL(url);
    u.hash = "";
    return u.href;
  } catch {
    return "";
  }
}

/**
 * The headers to hand the desktop for one media download.
 *
 * `captured` is what the browser itself sent for that request, straight from
 * `webRequest.onBeforeSendHeaders`. It wins wherever it exists: a site's own
 * Origin / Referer / Accept / Authorization is ground truth, and replaying
 * something else is how a sniffed download turns into a 403.
 *
 * What the browser did *not* send gets derived from the page: a plain
 * `<video>` load is not a CORS request, so there is no Origin to capture while
 * the CDN checking it still expects one, and `details.initiator` only ever
 * carries the origin — never the page path a hotlink check compares against.
 *
 * @param {{captured?: Record<string, string>, url?: string, pageUrl?: string, cookies?: string, userAgent?: string}} input
 * @returns {Record<string, string>}
 */
export function mediaHeaders({ captured, url, pageUrl, cookies, userAgent }) {
  const headers = { ...(captured || {}) };
  if (!headers.Origin) {
    const origin = originOf(pageUrl) || originOf(headers.Referer) || originOf(url);
    if (origin) headers.Origin = origin;
  }
  if (!headers.Referer) {
    const referer = refererFor(pageUrl);
    if (referer) headers.Referer = referer;
  }
  // The cookie jar is fresher than a header captured minutes ago.
  if (cookies) headers.Cookie = cookies;
  if (userAgent) headers["User-Agent"] = userAgent;
  return filterHeaders(headers);
}

function extensionOf(filename, url) {
  let path = filename || "";
  if (!path) {
    try {
      path = new URL(url).pathname;
    } catch {
      path = String(url || "").split(/[?#]/)[0];
    }
  }
  const leaf = String(path).split(/[/\\]/).pop() || "";
  const dot = leaf.lastIndexOf(".");
  if (dot <= 0 || dot === leaf.length - 1) return "";
  return leaf.slice(dot + 1).toLowerCase();
}

/** Split a comma/space separated host list, or pass an array through. */
function hostList(patterns) {
  const raw = Array.isArray(patterns) ? patterns : String(patterns || "").split(/[,\s]+/);
  return raw
    .map((p) => String(p).trim().toLowerCase().replace(/^\*?\./, ""))
    .filter(Boolean);
}

/**
 * Does a hostname match one of the patterns, exactly or as a subdomain?
 * `patterns` is either an array (the panel's hidden sites) or the comma
 * separated string the settings inputs hold.
 * @param {string} hostname
 * @param {string[] | string} patterns
 * @returns {boolean}
 */
export function hostMatches(hostname, patterns) {
  const host = String(hostname || "").toLowerCase();
  if (!host) return false;
  return hostList(patterns).some((p) => host === p || host.endsWith("." + p));
}

/**
 * Whether the on-page panel belongs on this page right now. An empty page has
 * nothing to show, so it only appears once something was sniffed.
 * @param {{sniff?: boolean, panel?: boolean, hiddenHosts?: string[] | string, hostname?: string, mediaCount?: number, closed?: boolean}} state
 * @returns {boolean}
 */
export function panelVisible({ sniff, panel, hiddenHosts, hostname, mediaCount, closed }) {
  if (panel === false || sniff === false || closed === true) return false;
  if (hostMatches(hostname, hiddenHosts)) return false;
  return Number(mediaCount || 0) > 0;
}

/**
 * Add a host to the hidden list: lower-cased, deduped, order preserved.
 * @param {string[]} [list]
 * @param {string} host
 * @returns {string[]}
 */
export function addHiddenHost(list, host) {
  const next = Array.isArray(list) ? list.slice() : [];
  const h = String(host || "").trim().toLowerCase();
  if (h && !next.map((x) => String(x).toLowerCase()).includes(h)) next.push(h);
  return next;
}

/**
 * Drop a host from the hidden list.
 * @param {string[]} [list]
 * @param {string} host
 * @returns {string[]}
 */
export function removeHiddenHost(list, host) {
  const h = String(host || "").trim().toLowerCase();
  return (Array.isArray(list) ? list : []).filter((x) => String(x).toLowerCase() !== h);
}

// Why a browser download must be left alone. Empty string means it can be taken.
export function ignoreReason(url, filename, fileSize, settings) {
  const cfg = settings || {};
  let hostname = "";
  try {
    hostname = new URL(url).hostname;
  } catch {
    return "";
  }
  if (hostMatches(hostname, cfg.ignoredDomains)) return "ignored-domain";
  const ext = extensionOf(filename, url);
  const ignoredExt = String(cfg.ignoredExtensions || "")
    .split(/[,\s]+/)
    .filter(Boolean)
    .map((s) => s.replace(/^\./, "").toLowerCase());
  if (ext && ignoredExt.includes(ext)) return "ignored-extension";
  const minSize = Number(cfg.minSize || 0);
  const size = Number(fileSize || 0);
  if (minSize > 0 && size > 0 && size < minSize) return "min-size";
  return "";
}

// Fast-path decision. Reads only the values the caller already has in memory.
export function interceptDecision(input) {
  const src = input || {};
  if (!src.enabled) return { take: false, reason: "disabled" };
  if (!src.connected) return { take: false, reason: "offline" };
  const url = src.url || "";
  if (!url) return { take: false, reason: "empty-url" };
  if (url.startsWith("blob:")) return { take: false, reason: "blob" };
  if (url.startsWith("data:")) return { take: false, reason: "data" };
  if (!RE_HTTP_SCHEME.test(url)) return { take: false, reason: "unsupported-scheme" };
  if (src.method && String(src.method).toUpperCase() !== "GET") {
    return { take: false, reason: "non-get" };
  }
  if (src.restored) return { take: false, reason: "restored" };
  if (src.knownDynamicStream === true) {
    return { take: false, reason: "dynamic-stream" };
  }
  const ignored = ignoreReason(url, src.filename || "", src.fileSize, src.settings);
  if (ignored) return { take: false, reason: ignored };
  if (src.bypass) return { take: false, reason: "bypass" };
  return { take: true, reason: "take" };
}
