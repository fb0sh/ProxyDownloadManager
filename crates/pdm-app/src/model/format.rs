use crate::i18n::Strings;
use pdm_core::types::{DownloadItem, DownloadStatus};
use std::fmt;

pub fn is_failed(status: &DownloadStatus) -> bool {
    matches!(status, DownloadStatus::Failed(_))
}

pub fn is_active_status(status: &DownloadStatus) -> bool {
    status.is_live()
}

pub fn is_segment_item(content_type: &str, file_name: &str) -> bool {
    let ct_has = content_type
        .as_bytes()
        .windows(7)
        .any(|w| w.eq_ignore_ascii_case(b"mpegurl"));
    if ct_has {
        return true;
    }
    let name = file_name.as_bytes();
    name.len() >= 5 && name[name.len() - 5..].eq_ignore_ascii_case(b".m3u8")
}

pub fn status_label<'a>(status: &DownloadStatus, s: &'a Strings) -> &'a str {
    match status {
        DownloadStatus::Connecting => s.status.connecting,
        DownloadStatus::Retrying => s.status.retrying,
        DownloadStatus::Merging => s.status.merging,
        DownloadStatus::Failed(_) => s.status.failed,
        DownloadStatus::Downloading => s.status.downloading,
        DownloadStatus::Paused => s.status.paused,
        DownloadStatus::Completed => s.status.completed,
        DownloadStatus::Queued => s.status.queued,
    }
}

/// Zero-allocation version of [`failure_text`] returning a borrowed message slice.
pub fn failure_text_ref<'a>(
    status: &'a DownloadStatus,
    error_message: &'a str,
) -> (Option<u16>, &'a str) {
    let msg = match status {
        DownloadStatus::Failed(m) if !m.is_empty() => m.as_str(),
        _ => error_message,
    };
    let code = extract_http_code(msg);
    (code, msg)
}

/// Extract an embedded HTTP status code and full failure message.
pub fn failure_text(status: &DownloadStatus, error_message: &str) -> (Option<u16>, String) {
    let (code, msg) = failure_text_ref(status, error_message);
    (code, msg.to_string())
}

fn extract_http_code(msg: &str) -> Option<u16> {
    let bytes = msg.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i..i + 4].eq_ignore_ascii_case(b"http") {
            let mut j = i + 4;
            // Support optional "/1.1" or "/2" version suffix (e.g. "HTTP/1.1 403").
            if j < bytes.len() && bytes[j] == b'/' {
                j += 1;
                let ver_start = j;
                while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
                    j += 1;
                }
                if j == ver_start {
                    i += 1;
                    continue;
                }
            }
            if j < bytes.len() && bytes[j].is_ascii_whitespace() {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j + 3 <= bytes.len() && bytes[j..j + 3].iter().all(|b| b.is_ascii_digit()) {
                    let after_ok = j + 3 == bytes.len() || !bytes[j + 3].is_ascii_digit();
                    if after_ok {
                        if let Ok(code) = msg[j..j + 3].parse::<u16>() {
                            return Some(code);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Strip redundant "HTTP <code>" prefix/token so a bare "HTTP 403" is not repeated.
pub fn error_detail(code: Option<u16>, message: &str) -> String {
    let text = message.trim();
    let Some(code) = code else {
        return text.to_string();
    };
    if text.is_empty() {
        return String::new();
    }
    let needle = format!("http {code}");
    let lower = text.to_ascii_lowercase();
    let cleaned = if let Some(idx) = lower.find(&needle) {
        let mut s = String::with_capacity(text.len());
        s.push_str(&text[..idx]);
        s.push_str(&text[idx + needle.len()..]);
        s
    } else {
        text.to_string()
    };
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .trim_matches(|c: char| matches!(c, ' ' | ':' | '(' | ')' | '-' | '–' | ','))
        .trim()
        .to_string()
}

/// Zero-allocation `Display` wrapper for byte counts (avoids per-frame `String` allocs in CPUI).
#[derive(Debug, Clone, Copy)]
pub struct BytesDisplay(pub u64);

impl fmt::Display for BytesDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bytes = self.0;
        if bytes == 0 {
            return f.write_str("0 B");
        }
        const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
        let mut val = bytes as f64;
        let mut idx = 0;
        while val >= 1024.0 && idx + 1 < UNITS.len() {
            val /= 1024.0;
            idx += 1;
        }
        if idx == 0 {
            write!(f, "{bytes} B")
        } else {
            let mut rounded = (val * 10.0).round() / 10.0;
            if rounded >= 1024.0 && idx + 1 < UNITS.len() {
                idx += 1;
                rounded = 1.0;
            }
            if rounded.fract().abs() < f64::EPSILON {
                write!(f, "{} {}", rounded as u64, UNITS[idx])
            } else {
                write!(f, "{rounded:.1} {}", UNITS[idx])
            }
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    BytesDisplay(bytes).to_string()
}

/// Zero-allocation `Display` wrapper for rate limits.
#[derive(Debug, Clone, Copy)]
pub struct RateLimitDisplay<'a>(pub u64, pub &'a str);

impl fmt::Display for RateLimitDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bps = self.0;
        if bps == 0 {
            return f.write_str(self.1);
        }
        const MIB: u64 = 1024 * 1024;
        if bps >= MIB {
            if bps % MIB == 0 {
                write!(f, "{} MB/s", bps / MIB)
            } else {
                write!(f, "{:.1} MB/s", bps as f64 / MIB as f64)
            }
        } else if bps >= 1024 {
            let kb = ((bps as f64) / 1024.0).round() as u64;
            if kb >= 1024 {
                write!(f, "1 MB/s")
            } else {
                write!(f, "{kb} KB/s")
            }
        } else {
            write!(f, "{bps} B/s")
        }
    }
}

pub fn format_rate_limit(bps: u64, unlimited: &str) -> String {
    RateLimitDisplay(bps, unlimited).to_string()
}

/// Zero-allocation `Display` wrapper for a download row's Size cell.
#[derive(Clone, Copy)]
pub struct SizeCellDisplay<'a>(pub &'a DownloadItem, pub &'a Strings);

impl fmt::Display for SizeCellDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let item = self.0;
        let s = self.1;
        if is_segment_item(&item.content_type, &item.file_name) {
            if item.total_size > 0 {
                if let Some((before, rest)) = s.properties.segments.split_once("{done}") {
                    if let Some((mid, after)) = rest.split_once("{total}") {
                        return write!(
                            f,
                            "{before}{}{mid}{}{after}",
                            item.downloaded, item.total_size
                        );
                    }
                }
                write!(f, "{} / {}", item.downloaded, item.total_size)
            } else {
                f.write_str("—")
            }
        } else if item.total_size == 0 {
            f.write_str("—")
        } else if matches!(item.status, DownloadStatus::Completed) {
            write!(f, "{}", BytesDisplay(item.total_size))
        } else {
            write!(
                f,
                "{} / {}",
                BytesDisplay(item.downloaded),
                BytesDisplay(item.total_size)
            )
        }
    }
}

pub fn format_size_cell(item: &DownloadItem, s: &Strings) -> String {
    SizeCellDisplay(item, s).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{strings, Lang};

    #[test]
    fn format_bytes_values() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1024 * 1024 - 1), "1 MB");
        assert_eq!(format_bytes(1024 * 1024 * 5), "5 MB");
        assert_eq!(format_bytes(1024 * 1024 * 1024 - 1), "1 GB");
    }

    #[test]
    fn format_rate_limit_values() {
        assert_eq!(format_rate_limit(0, "Unlimited"), "Unlimited");
        assert_eq!(format_rate_limit(256 * 1024, "Unlimited"), "256 KB/s");
        assert_eq!(format_rate_limit(1024 * 1024 - 1, "Unlimited"), "1 MB/s");
        assert_eq!(format_rate_limit(1024 * 1024, "Unlimited"), "1 MB/s");
        assert_eq!(format_rate_limit(1536 * 1024, "Unlimited"), "1.5 MB/s");
    }

    #[test]
    fn failure_text_and_detail() {
        let (code, msg) = failure_text(&DownloadStatus::Failed("HTTP 403".into()), "");
        assert_eq!(code, Some(403));
        assert_eq!(msg, "HTTP 403");
        assert_eq!(error_detail(code, &msg), "");

        let (code2, msg2) = failure_text(&DownloadStatus::Failed("HTTP 404: Not Found".into()), "");
        assert_eq!(code2, Some(404));
        assert_eq!(error_detail(code2, &msg2), "Not Found");

        let (code3, _) = failure_text(
            &DownloadStatus::Failed("HTTP/1.1 502 Bad Gateway".into()),
            "",
        );
        assert_eq!(code3, Some(502));
    }

    #[test]
    fn status_labels_localized() {
        let en = strings(Lang::En);
        let zh = strings(Lang::Zh);
        assert_eq!(status_label(&DownloadStatus::Paused, en), "Paused");
        assert_eq!(status_label(&DownloadStatus::Paused, zh), "已暂停");
        assert_eq!(
            status_label(&DownloadStatus::Failed("x".into()), zh),
            "失败"
        );
    }
}
