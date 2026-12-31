use crate::i18n::Strings;
use pdm_core::types::{DownloadItem, DownloadStatus};

pub fn is_failed(status: &DownloadStatus) -> bool {
    matches!(status, DownloadStatus::Failed(_))
}

pub fn is_active_status(status: &DownloadStatus) -> bool {
    status.is_live()
}

pub fn is_segment_item(content_type: &str, file_name: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    ct.contains("mpegurl") || file_name.to_ascii_lowercase().ends_with(".m3u8")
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

/// Extract an embedded HTTP status code and full failure message.
pub fn failure_text(status: &DownloadStatus, error_message: &str) -> (Option<u16>, String) {
    let msg = match status {
        DownloadStatus::Failed(m) if !m.is_empty() => m.as_str(),
        _ => error_message,
    };
    let code = extract_http_code(msg);
    (code, msg.to_string())
}

fn extract_http_code(msg: &str) -> Option<u16> {
    let lower = msg.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if &bytes[i..i + 4] == b"http" {
            let mut j = i + 4;
            if j < bytes.len() && bytes[j].is_ascii_whitespace() {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j + 3 <= bytes.len() && bytes[j..j + 3].iter().all(|b| b.is_ascii_digit()) {
                    let after_ok = j + 3 == bytes.len() || !bytes[j + 3].is_ascii_digit();
                    if after_ok {
                        if let Ok(code) = lower[j..j + 3].parse::<u16>() {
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

pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        let rounded = (val * 10.0).round() / 10.0;
        if (rounded.fract()).abs() < f64::EPSILON {
            format!("{} {}", rounded as u64, UNITS[idx])
        } else {
            format!("{rounded:.1} {}", UNITS[idx])
        }
    }
}

pub fn format_rate_limit(bps: u64, unlimited: &str) -> String {
    if bps == 0 {
        return unlimited.to_string();
    }
    const MIB: u64 = 1024 * 1024;
    if bps >= MIB {
        if bps % MIB == 0 {
            format!("{} MB/s", bps / MIB)
        } else {
            format!("{:.1} MB/s", bps as f64 / MIB as f64)
        }
    } else if bps >= 1024 {
        format!("{} KB/s", ((bps as f64) / 1024.0).round() as u64)
    } else {
        format!("{bps} B/s")
    }
}

pub fn format_size_cell(item: &DownloadItem, s: &Strings) -> String {
    if is_segment_item(&item.content_type, &item.file_name) {
        if item.total_size > 0 {
            s.properties
                .segments
                .replace("{done}", &item.downloaded.to_string())
                .replace("{total}", &item.total_size.to_string())
        } else {
            "—".to_string()
        }
    } else if item.total_size == 0 {
        "—".to_string()
    } else if matches!(item.status, DownloadStatus::Completed) {
        format_bytes(item.total_size)
    } else {
        format!(
            "{} / {}",
            format_bytes(item.downloaded),
            format_bytes(item.total_size)
        )
    }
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
        assert_eq!(format_bytes(1024 * 1024 * 5), "5 MB");
    }

    #[test]
    fn format_rate_limit_values() {
        assert_eq!(format_rate_limit(0, "Unlimited"), "Unlimited");
        assert_eq!(format_rate_limit(256 * 1024, "Unlimited"), "256 KB/s");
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
