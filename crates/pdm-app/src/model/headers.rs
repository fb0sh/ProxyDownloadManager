use pdm_core::headers::parse_header_lines;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ROW_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderRow {
    pub id: u64,
    pub name: String,
    pub value: String,
}

pub fn new_header_row(name: impl Into<String>, value: impl Into<String>) -> HeaderRow {
    HeaderRow {
        id: NEXT_ROW_ID.fetch_add(1, Ordering::Relaxed),
        name: name.into(),
        value: value.into(),
    }
}

pub fn headers_to_rows(headers: &HashMap<String, String>) -> Vec<HeaderRow> {
    let mut entries: Vec<(&String, &String)> = headers.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut rows: Vec<HeaderRow> = entries
        .into_iter()
        .map(|(k, v)| new_header_row(k, v))
        .collect();
    rows.push(new_header_row("", ""));
    rows
}

pub fn rows_to_headers(rows: &[HeaderRow]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for row in rows {
        let name = row.name.trim();
        if name.is_empty() || row.value.trim().is_empty() {
            continue;
        }
        out.insert(name.to_string(), row.value.clone());
    }
    out
}

/// Count valid non-empty header rows without allocating a `HashMap`.
pub fn count_valid_headers(rows: &[HeaderRow]) -> usize {
    rows.iter()
        .filter(|r| !r.name.trim().is_empty() && !r.value.trim().is_empty())
        .count()
}

pub fn import_pasted_headers(existing: &[HeaderRow], pasted: &str) -> Vec<HeaderRow> {
    let parsed = parse_header_lines(pasted);
    let replaced: HashSet<String> = parsed.keys().map(|k| k.to_ascii_lowercase()).collect();
    let mut out: Vec<HeaderRow> = existing
        .iter()
        .filter(|r| {
            !r.name.trim().is_empty() && !replaced.contains(&r.name.trim().to_ascii_lowercase())
        })
        .cloned()
        .collect();
    let mut added: Vec<(String, String)> = parsed.into_iter().collect();
    added.sort_by(|a, b| a.0.cmp(&b.0));
    for (k, v) in added {
        out.push(new_header_row(k, v));
    }
    out.push(new_header_row("", ""));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_roundtrip_and_import_replaces_case_insensitively() {
        let mut init = HashMap::new();
        init.insert("Referer".into(), "https://old".into());
        init.insert("X-Keep".into(), "1".into());
        let rows = headers_to_rows(&init);
        assert_eq!(rows.len(), 3); // 2 + trailing blank

        let merged = import_pasted_headers(&rows, "referer: https://new\nCookie: a=b");
        let map = rows_to_headers(&merged);
        assert_eq!(map.get("referer").map(String::as_str), Some("https://new"));
        assert_eq!(map.get("Cookie").map(String::as_str), Some("a=b"));
        assert_eq!(map.get("X-Keep").map(String::as_str), Some("1"));
        assert_eq!(map.len(), 3);
        assert_eq!(count_valid_headers(&merged), 3);
    }
}
