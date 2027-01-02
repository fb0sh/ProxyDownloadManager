#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Downloading,
    Completed,
    Incomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeFilter {
    #[default]
    All,
    Archive,
    Video,
    Audio,
    Document,
    Other,
}

impl TypeFilter {
    pub const ALL: [TypeFilter; 6] = [
        Self::All,
        Self::Archive,
        Self::Video,
        Self::Audio,
        Self::Document,
        Self::Other,
    ];
}

const ARCHIVE_EXTS: &[&str] = &[".zip", ".tar", ".gz", ".7z", ".rar", ".iso", ".bz2", ".xz"];
const VIDEO_EXTS: &[&str] = &[".mp4", ".mkv", ".avi", ".mov", ".webm", ".ts", ".m3u8"];
const AUDIO_EXTS: &[&str] = &[".mp3", ".flac", ".aac", ".wav", ".ogg", ".m4a"];
const DOC_EXTS: &[&str] = &[
    ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".txt",
];

const BINARY_EXTS: &[&str] = &[
    ".zip",
    ".7z",
    ".rar",
    ".tar",
    ".gz",
    ".bz2",
    ".xz",
    ".tgz",
    ".dmg",
    ".exe",
    ".msi",
    ".pkg",
    ".deb",
    ".rpm",
    ".appimage",
    ".apk",
    ".iso",
    ".mp4",
    ".mkv",
    ".webm",
    ".mov",
    ".flv",
    ".avi",
    ".m4s",
    ".m4v",
    ".ts",
    ".mp3",
    ".m4a",
    ".flac",
    ".wav",
    ".ogg",
    ".opus",
    ".aac",
    ".pdf",
    ".doc",
    ".docx",
    ".xls",
    ".xlsx",
    ".ppt",
    ".pptx",
    ".bin",
];

pub fn file_type_of(name: &str) -> TypeFilter {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return TypeFilter::Other;
    };
    if ARCHIVE_EXTS
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(&e[1..]))
    {
        TypeFilter::Archive
    } else if VIDEO_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(&e[1..])) {
        TypeFilter::Video
    } else if AUDIO_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(&e[1..])) {
        TypeFilter::Audio
    } else if DOC_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(&e[1..])) {
        TypeFilter::Document
    } else {
        TypeFilter::Other
    }
}

pub fn is_http_url(raw: &str) -> bool {
    let t = raw.trim().as_bytes();
    (t.len() >= 7 && t[..7].eq_ignore_ascii_case(b"http://"))
        || (t.len() >= 8 && t[..8].eq_ignore_ascii_case(b"https://"))
}

pub fn has_binary_ext(s: &str) -> bool {
    let before_query = s.split(['?', '#']).next().unwrap_or(s).as_bytes();
    BINARY_EXTS.iter().any(|ext| {
        let eb = ext.as_bytes();
        before_query.len() >= eb.len()
            && before_query[before_query.len() - eb.len()..].eq_ignore_ascii_case(eb)
    })
}

pub fn is_html_trap(filename: &str, target_url: &str, content_type: &str) -> bool {
    let ct = content_type.split(';').next().unwrap_or("").trim();
    if !ct.eq_ignore_ascii_case("text/html") && !ct.eq_ignore_ascii_case("application/xhtml+xml") {
        return false;
    }
    has_binary_ext(filename) || has_binary_ext(target_url)
}

pub fn compact_url(raw: &str) -> &str {
    if let Some(pos) = raw.find("://") {
        let scheme = &raw[..pos];
        if !scheme.is_empty()
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return &raw[pos + 3..];
        }
    }
    raw
}

pub fn extract_filename(raw_url: &str) -> String {
    let Ok(parsed) = url::Url::parse(raw_url.trim()) else {
        return String::new();
    };
    if let Some(segments) = parsed.path_segments() {
        if let Some(last) = segments.filter(|s| !s.is_empty()).next_back() {
            if last.contains('.') && !last.ends_with('.') {
                return sanitize_extracted_filename(&percent_decode(last));
            }
        }
    }
    for (key, val) in parsed.query_pairs() {
        if key.eq_ignore_ascii_case("filename") && !val.trim().is_empty() {
            let clean = sanitize_extracted_filename(&percent_decode(&val));
            if !clean.is_empty() {
                return clean;
            }
        }
        let lower = val.to_ascii_lowercase();
        if let Some(idx) = lower.find("filename") {
            let rest = val[idx + 8..].trim_start();
            let rest = rest.strip_prefix('*').unwrap_or(rest).trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim_start();
                let rest = if rest.to_ascii_lowercase().starts_with("utf-8''") {
                    &rest[7..]
                } else {
                    rest
                };
                let rest = rest.trim_start_matches('"');
                let end = rest
                    .find(|c: char| matches!(c, '"' | ';' | ' ' | '\t'))
                    .unwrap_or(rest.len());
                if end > 0 {
                    return sanitize_extracted_filename(&percent_decode(&rest[..end]));
                }
            }
        }
    }
    String::new()
}

fn sanitize_extracted_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    if base.is_empty() || base == "." || base == ".." {
        return String::new();
    }
    base.to_string()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_filename_from_path_and_query() {
        assert_eq!(
            extract_filename("  https://example.com/a/b/my%20file.zip?token=1\n"),
            "my file.zip"
        );
        assert_eq!(
            extract_filename("https://example.com/dl/..%2F..%2Fsecret.zip"),
            "secret.zip"
        );
        assert_eq!(
            extract_filename(
                "https://cdn.example/dl?response-content-disposition=attachment%3B%20filename%3D%22report.pdf%22"
            ),
            "report.pdf"
        );
        assert_eq!(
            extract_filename("https://cdn.example/dl?filename=direct%20report.pdf"),
            "direct report.pdf"
        );
        assert_eq!(extract_filename("not a url"), "");
    }

    #[test]
    fn is_http_url_handles_case_whitespace_and_rejects_prefix_false_positives() {
        assert!(is_http_url("https://example.com/a.zip"));
        assert!(is_http_url("  HTTP://EXAMPLE.COM/a.zip\n"));
        assert!(is_http_url("HTTPS://example.com/a.zip"));
        assert!(!is_http_url("httpfoo"));
        assert!(!is_http_url("ftp://example.com/a.zip"));
        assert!(!is_http_url(""));
    }

    #[test]
    fn html_trap_detects_binary_target_with_html_content_type() {
        assert!(is_html_trap(
            "archive.zip",
            "https://x/dl",
            "text/html; charset=utf-8"
        ));
        assert!(is_html_trap(
            "",
            "https://x/archive.ZIP#frag",
            "TEXT/HTML; charset=UTF-8"
        ));
        assert!(!is_html_trap("index.html", "https://x/", "text/html"));
        assert!(!is_html_trap(
            "archive.zip",
            "https://x/archive.zip",
            "application/zip"
        ));
    }

    #[test]
    fn file_type_classification() {
        assert_eq!(file_type_of("foo.tar.gz"), TypeFilter::Archive);
        assert_eq!(file_type_of("clip.m3u8"), TypeFilter::Video);
        assert_eq!(file_type_of("song.flac"), TypeFilter::Audio);
        assert_eq!(file_type_of("spec.pdf"), TypeFilter::Document);
        assert_eq!(file_type_of("app.exe"), TypeFilter::Other);
    }

    #[test]
    fn compact_url_strips_scheme() {
        assert_eq!(compact_url("https://example.com/a"), "example.com/a");
        assert_eq!(compact_url("example.com/a"), "example.com/a");
    }
}
