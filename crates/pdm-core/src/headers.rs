use crate::types::PendingDownloadRequest;
use std::borrow::Cow;
use std::collections::HashMap;

/// Headers that must never be replayed, rather than a list of the ones that
/// may be: a media CDN can key on anything the browser sent (`x-*` playback
/// session ids especially), and dropping a header the origin required is
/// exactly how a request that worked in the tab fails here.
///
/// Hop-by-hop and framing headers would corrupt the request, and Range /
/// If-Range belong to the engine — a stored browser value appended beside a
/// chunk's Range is two of them.

/// Hop-by-hop, framing, pseudo and engine-owned headers.
fn is_blocked(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "host"
            | "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "content-encoding"
            | "expect"
            | "range"
            | "if-range"
    ) || n.starts_with(':')
}

/// Keep only headers a download engine should replay.
pub fn filter_headers(input: &HashMap<String, String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (k, v) in input {
        if v.is_empty() {
            continue;
        }
        if is_blocked(k) {
            continue;
        }
        out.insert(canonical_name(k), v.clone());
    }
    out
}

fn canonical_name(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "cookie" => "Cookie".into(),
        "referer" => "Referer".into(),
        "origin" => "Origin".into(),
        "user-agent" => "User-Agent".into(),
        "authorization" => "Authorization".into(),
        "accept" => "Accept".into(),
        "accept-language" => "Accept-Language".into(),
        "accept-encoding" => "Accept-Encoding".into(),
        // Anything else keeps the caller's spelling: header names are
        // case-insensitive on the wire, and the settings UI shows them back.
        _ => name.to_string(),
    }
}

/// Merge structured request fields into a single header map.
pub fn merge_request_headers(req: &PendingDownloadRequest) -> HashMap<String, String> {
    let mut headers = req.headers.clone();
    if !req.cookies.is_empty() {
        headers
            .entry("Cookie".into())
            .or_insert_with(|| req.cookies.clone());
    }
    if !req.referrer.is_empty() {
        headers
            .entry("Referer".into())
            .or_insert_with(|| req.referrer.clone());
    }
    if !req.user_agent.is_empty() {
        headers
            .entry("User-Agent".into())
            .or_insert_with(|| req.user_agent.clone());
    }
    filter_headers(&headers)
}

/// Apply filtered headers onto a reqwest builder. `user_agent` is used only
/// when the map does not already contain User-Agent.
pub fn apply_headers(
    mut req: reqwest::RequestBuilder,
    headers: &HashMap<String, String>,
    user_agent: &str,
) -> reqwest::RequestBuilder {
    let mut has_ua = false;
    for (k, v) in headers {
        // Old rows may still store these. reqwest appends headers, so they
        // have to be dropped here — setting Range afterwards would not replace them.
        if k.eq_ignore_ascii_case("range")
            || k.eq_ignore_ascii_case("if-range")
            || k.eq_ignore_ascii_case("accept-encoding")
        {
            continue;
        }
        if k.eq_ignore_ascii_case("user-agent") {
            has_ua = true;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    if !has_ua && !user_agent.is_empty() {
        req = req.header("User-Agent", user_agent);
    }
    req
}

/// Replay caller headers, then pin the fields the engine owns.
/// `range` is set last so the request carries exactly one Range.
/// Accept-Encoding is always `identity`: a gzip body does not match byte ranges.
pub fn prepare_request(
    req: reqwest::RequestBuilder,
    headers: &HashMap<String, String>,
    user_agent: &str,
    range: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut req = apply_headers(req, headers, user_agent);
    req = req.header("Accept-Encoding", "identity");
    if let Some(range) = range {
        if !range.is_empty() {
            req = req.header("Range", range);
        }
    }
    req
}

const SENSITIVE: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
];

/// Replace sensitive header values with `<redacted>`.
pub fn redact_headers(headers: &HashMap<String, String>) -> HashMap<String, String> {
    headers
        .iter()
        .map(|(k, v)| {
            if SENSITIVE.iter().any(|s| k.eq_ignore_ascii_case(s)) {
                (k.clone(), "<redacted>".into())
            } else {
                (k.clone(), v.clone())
            }
        })
        .collect()
}

/// Fast-path check: zero-allocation ASCII case-insensitive substring match.
fn find_ascii_ci_from(hay: &[u8], needle_lower: &[u8], from: usize) -> Option<usize> {
    if needle_lower.is_empty() || from + needle_lower.len() > hay.len() {
        return None;
    }
    let first = needle_lower[0];
    let limit = hay.len() - needle_lower.len();
    let mut i = from;
    while i <= limit {
        if hay[i].to_ascii_lowercase() == first
            && hay[i..i + needle_lower.len()]
                .iter()
                .zip(needle_lower)
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Zero-allocation fast path when no sensitive headers or URL credentials appear.
pub fn redact_log_cow(line: &str) -> Cow<'_, str> {
    let bytes = line.as_bytes();
    let has_header = find_ascii_ci_from(bytes, b"cookie", 0).is_some()
        || find_ascii_ci_from(bytes, b"authorization", 0).is_some();
    let has_url_creds = bytes.contains(&b'@') && line.contains("://");
    if !has_header && !has_url_creds {
        return Cow::Borrowed(line);
    }

    let mut out = line.to_string();

    if has_header {
        const PATTERNS: &[(&[u8], &[u8])] = &[
            (b"\"authorization\"", b"authorization:"),
            (b"\"cookie\"", b"cookie:"),
            (b"\"proxy-authorization\"", b"proxy-authorization:"),
            (b"\"set-cookie\"", b"set-cookie:"),
        ];
        for &(json_pat, hdr_pat) in PATTERNS {
            // JSON: "Cookie": "..." (redact all occurrences)
            let mut cursor = 0usize;
            while let Some(idx) = find_ascii_ci_from(out.as_bytes(), json_pat, cursor) {
                let after_key = idx + json_pat.len();
                if let Some(colon) = out[after_key..].find(':') {
                    let start = after_key + colon + 1;
                    let (next, new_cursor) = redact_from(&out, start);
                    out = next;
                    cursor = new_cursor;
                } else {
                    cursor = after_key;
                }
            }
            // Header-style: Cookie: value (redact all occurrences)
            let mut cursor = 0usize;
            while let Some(idx) = find_ascii_ci_from(out.as_bytes(), hdr_pat, cursor) {
                let start = idx + hdr_pat.len();
                let (next, new_cursor) = redact_from(&out, start);
                out = next;
                cursor = new_cursor;
            }
        }
    }

    if has_url_creds {
        out = redact_url_userinfo(out);
    }

    Cow::Owned(out)
}

/// Redact sensitive tokens inside a free-form log line.
pub fn redact_log(line: &str) -> String {
    redact_log_cow(line).into_owned()
}

/// Redact `scheme://user:pass@host` (or `scheme://user@host`) credentials in URLs.
fn redact_url_userinfo(mut s: String) -> String {
    let mut cursor = 0usize;
    while let Some(rel) = s[cursor..].find("://") {
        let auth_start = cursor + rel + 3;
        let rest = &s[auth_start..];
        let auth_end_rel = rest
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '/' | '?' | '#' | '"' | '\'' | ',' | ';' | ')' | ']' | '}'
                    )
            })
            .unwrap_or(rest.len());
        let authority = &rest[..auth_end_rel];
        if let Some(at_rel) = authority.rfind('@') {
            let userinfo = &authority[..at_rel];
            let at_abs = auth_start + at_rel;
            if userinfo != "<redacted>" {
                let mut next = String::with_capacity(s.len());
                next.push_str(&s[..auth_start]);
                next.push_str("<redacted>");
                next.push_str(&s[at_abs..]);
                s = next;
                cursor = auth_start + "<redacted>".len() + 1;
                continue;
            }
        }
        cursor = auth_start + auth_end_rel;
    }
    s
}

fn redact_from(s: &str, start: usize) -> (String, usize) {
    let rest = &s[start..];
    let trimmed = rest.trim_start();
    let pad = rest.len() - trimmed.len();
    let at = start + pad;
    if trimmed.starts_with('"') {
        if let Some(end) = trimmed[1..].find('"') {
            let mut out = String::with_capacity(s.len());
            out.push_str(&s[..at]);
            out.push_str("\"<redacted>\"");
            let next_cursor = out.len();
            out.push_str(&trimmed[end + 2..]);
            return (out, next_cursor);
        }
    }
    let end_rel = trimmed
        .find(|c: char| c == ',' || c == ';' || c == '\n' || c == '}')
        .unwrap_or(trimmed.len());
    let mut out = String::with_capacity(s.len());
    out.push_str(&s[..at]);
    out.push_str("<redacted>");
    let next_cursor = out.len();
    out.push_str(&trimmed[end_rel..]);
    (out, next_cursor)
}

fn is_header_token(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn strip_outer_quotes(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"'))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Parse DevTools "Copy request headers" or `curl -H 'Name: value'` lines.
pub fn parse_header_lines(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for raw in text.lines() {
        let mut line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Strip leading `-H ` / `-h ` (case-insensitive)
        if line.len() >= 3
            && (line.starts_with("-H") || line.starts_with("-h"))
            && line.as_bytes()[2].is_ascii_whitespace()
        {
            line = line[2..].trim_start();
        }
        // Strip trailing `,` or `\` (e.g. curl line continuations)
        line = line
            .trim_end_matches(|c: char| c == ',' || c == '\\')
            .trim_end();
        // If wrapped as a single quoted argument like `'Referer: https://...'`, unwrap first.
        line = strip_outer_quotes(line);
        let Some(at) = line.find(':') else {
            continue;
        };
        if at == 0 {
            continue;
        }
        let name = strip_outer_quotes(line[..at].trim());
        let value = strip_outer_quotes(line[at + 1..].trim());
        if !is_header_token(name) {
            continue;
        }
        out.insert(name.to_string(), value.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_the_browser_sent_and_drops_the_unsafe() {
        let mut input = HashMap::new();
        input.insert("Host".into(), "cdn.example".into());
        input.insert("Connection".into(), "keep-alive".into());
        input.insert("Sec-Fetch-Mode".into(), "navigate".into());
        input.insert("Cookie".into(), "sid=1".into());
        input.insert("Referer".into(), "https://example.com/".into());
        input.insert("Content-Length".into(), "12".into());
        input.insert("Range".into(), "bytes=0-0".into());
        input.insert("If-Range".into(), "\"etag\"".into());
        input.insert("X-Playback-Session-Id".into(), "deadbeef".into());
        input.insert(":authority".into(), "cdn.example".into());
        let out = filter_headers(&input);
        assert_eq!(out.get("Cookie").unwrap(), "sid=1");
        assert_eq!(out.get("Referer").unwrap(), "https://example.com/");
        // A header the origin demanded but the old allow-list dropped.
        assert_eq!(out.get("X-Playback-Session-Id").unwrap(), "deadbeef");
        // A browser-managed header is harmless to replay and helps some CDNs.
        assert_eq!(out.get("Sec-Fetch-Mode").unwrap(), "navigate");
        for blocked in ["host", "range", "if-range", "content-length", "connection"] {
            assert!(
                !out.keys().any(|k| k.eq_ignore_ascii_case(blocked)),
                "{blocked} must not be replayed"
            );
        }
        assert!(!out.keys().any(|k| k.starts_with(':')));
    }

    #[test]
    fn merge_prefers_explicit_cookie_field() {
        let req = PendingDownloadRequest {
            cookies: "a=b".into(),
            referrer: "https://ref.example/".into(),
            user_agent: "UA/1".into(),
            url: "https://x".into(),
            ..Default::default()
        };
        let h = merge_request_headers(&req);
        assert_eq!(h.get("Cookie").unwrap(), "a=b");
        assert_eq!(h.get("Referer").unwrap(), "https://ref.example/");
        assert_eq!(h.get("User-Agent").unwrap(), "UA/1");
    }

    #[test]
    fn prepare_request_sends_one_engine_range_and_identity() {
        let client = reqwest::Client::new();
        let mut headers = HashMap::new();
        headers.insert("Range".into(), "bytes=0-0".into());
        headers.insert("If-Range".into(), "\"abc\"".into());
        headers.insert("Accept-Encoding".into(), "gzip".into());
        headers.insert("Cookie".into(), "a=b".into());
        let req = prepare_request(
            client.get("http://127.0.0.1/file"),
            &headers,
            "ProxyDM",
            Some("bytes=10-19"),
        )
        .build()
        .unwrap();
        let ranges: Vec<_> = req
            .headers()
            .get_all("range")
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert_eq!(ranges, vec!["bytes=10-19".to_string()]);
        let encodings: Vec<_> = req
            .headers()
            .get_all("accept-encoding")
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert_eq!(encodings, vec!["identity".to_string()]);
        assert!(req.headers().get("if-range").is_none());
        assert_eq!(req.headers().get("cookie").unwrap(), "a=b");
    }

    #[test]
    fn redact_replaces_sensitive_values() {
        let mut h = HashMap::new();
        h.insert("Authorization".into(), "Bearer secret".into());
        h.insert("Cookie".into(), "sid=abc".into());
        h.insert("Referer".into(), "https://ok".into());
        let r = redact_headers(&h);
        assert_eq!(r.get("Authorization").unwrap(), "<redacted>");
        assert_eq!(r.get("Cookie").unwrap(), "<redacted>");
        assert_eq!(r.get("Referer").unwrap(), "https://ok");
    }

    #[test]
    fn redact_log_line() {
        let line = r#"{"Cookie":"sid=abc","url":"https://x"}"#;
        let out = redact_log(line);
        assert!(out.contains("<redacted>"));
        assert!(!out.contains("sid=abc"));
        assert!(out.contains("https://x"));
    }

    #[test]
    fn redact_log_fast_path_borrows_clean_line() {
        let clean = "Download started id=42 url=https://cdn.example.com/archive.zip";
        let cow = redact_log_cow(clean);
        assert!(matches!(cow, Cow::Borrowed(_)));
        assert_eq!(cow.as_ref(), clean);
    }

    #[test]
    fn redact_log_scrubs_proxy_credentials_and_repeated_headers() {
        let line = "proxy=http://alice:s3cr3t@proxy.local:8080 backup=socks5://bob:pw@10.0.0.1:1080 Cookie: a=1, Cookie: b=2 Authorization: Bearer tok1; Authorization: Bearer tok2";
        let out = redact_log(line);
        assert!(!out.contains("alice"), "{out}");
        assert!(!out.contains("s3cr3t"), "{out}");
        assert!(!out.contains("bob"), "{out}");
        assert!(!out.contains("pw@"), "{out}");
        assert!(out.contains("http://<redacted>@proxy.local:8080"), "{out}");
        assert!(out.contains("socks5://<redacted>@10.0.0.1:1080"), "{out}");
        assert!(!out.contains("a=1"), "{out}");
        assert!(!out.contains("b=2"), "{out}");
        assert!(!out.contains("tok1"), "{out}");
        assert!(!out.contains("tok2"), "{out}");

        // '@' in path (not authority) must not be mangled.
        let path_at = "url=https://example.com/@user/file.zip";
        assert_eq!(redact_log(path_at), path_at);
    }

    #[test]
    fn test_parse_header_lines_devtools_and_curl() {
        let input = r#"
# comment line
curl 'https://example.com/file.bin' \
  -H 'Referer: https://ref.example/page' \
  -H "Cookie: sid=123; theme=dark",
  X-Custom-Token: abc:def
  not a valid header: foo
"#;
        let parsed = parse_header_lines(input);
        assert_eq!(
            parsed.get("Referer").map(String::as_str),
            Some("https://ref.example/page")
        );
        assert_eq!(
            parsed.get("Cookie").map(String::as_str),
            Some("sid=123; theme=dark")
        );
        assert_eq!(
            parsed.get("X-Custom-Token").map(String::as_str),
            Some("abc:def")
        );
        assert!(!parsed.contains_key("curl 'https"));
        assert!(!parsed.contains_key("not a valid header"));
        assert_eq!(parsed.len(), 3);
    }
}
