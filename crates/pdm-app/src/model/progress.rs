use pdm_core::types::{DownloadItem, DownloadPart, DownloadStatus};

/// Floor-based overall percent (0..=100). Completed always reads 100.
pub fn overall_percent(downloaded: u64, total_size: u64, status: &DownloadStatus) -> u8 {
    if matches!(status, DownloadStatus::Completed) {
        return 100;
    }
    if total_size == 0 {
        return 0;
    }
    let clamped = downloaded.min(total_size);
    ((clamped as f64 / total_size as f64) * 100.0)
        .floor()
        .clamp(0.0, 100.0) as u8
}

pub fn part_percent(downloaded: u64, start: u64, end: u64) -> u8 {
    let len = end.saturating_sub(start);
    if len == 0 {
        return 0;
    }
    let clamped = downloaded.min(len);
    ((clamped as f64 / len as f64) * 100.0)
        .floor()
        .clamp(0.0, 100.0) as u8
}

pub fn auto_connection_count(file_size: u64) -> u32 {
    const MIB: u64 = 1024 * 1024;
    if file_size == 0 {
        2
    } else if file_size < 2 * MIB {
        1
    } else if file_size < 16 * MIB {
        4
    } else {
        8
    }
}

pub fn live_connection_count(item: &DownloadItem) -> u32 {
    if !item.parts.is_empty() {
        item.parts.len() as u32
    } else if item.connections > 0 {
        item.connections
    } else {
        auto_connection_count(item.total_size)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionSegment {
    pub index: u32,
    pub percent: u8,
    pub weight: u64,
    pub start: u64,
    pub end: u64,
    pub downloaded: u64,
}

pub fn connection_segments(
    parts: &[DownloadPart],
    fallback_connections: u32,
    status: &DownloadStatus,
) -> Vec<ConnectionSegment> {
    let completed = matches!(status, DownloadStatus::Completed);
    if !parts.is_empty() {
        return parts
            .iter()
            .map(|p| {
                let size = p.end.saturating_sub(p.start);
                let percent = if completed {
                    100
                } else {
                    part_percent(p.downloaded, p.start, p.end)
                };
                ConnectionSegment {
                    index: p.index + 1,
                    percent,
                    weight: size.max(1),
                    start: p.start,
                    end: p.end,
                    downloaded: if completed && size > 0 {
                        size
                    } else {
                        p.downloaded
                    },
                }
            })
            .collect();
    }
    if fallback_connections == 0 {
        return Vec::new();
    }
    (0..fallback_connections)
        .map(|i| ConnectionSegment {
            index: i + 1,
            percent: if completed { 100 } else { 0 },
            weight: 1,
            start: 0,
            end: 0,
            downloaded: 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdm_core::types::PartStatus;

    #[test]
    fn overall_percent_floors_and_respects_completed() {
        assert_eq!(overall_percent(999, 1000, &DownloadStatus::Downloading), 99);
        assert_eq!(overall_percent(0, 0, &DownloadStatus::Downloading), 0);
        assert_eq!(overall_percent(500, 1000, &DownloadStatus::Completed), 100);
    }

    #[test]
    fn connection_segments_handles_parts_zero_length_and_fallback() {
        let parts = vec![
            DownloadPart {
                index: 0,
                start: 0,
                end: 100,
                downloaded: 50,
                temp_path: String::new(),
                status: PartStatus::Downloading,
                retries: 0,
            },
            DownloadPart {
                index: 1,
                start: 100,
                end: 100, // zero-length guard
                downloaded: 0,
                temp_path: String::new(),
                status: PartStatus::Pending,
                retries: 0,
            },
        ];
        let segs = connection_segments(&parts, 4, &DownloadStatus::Downloading);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].percent, 50);
        assert_eq!(segs[0].weight, 100);
        assert_eq!(segs[1].percent, 0);
        assert_eq!(segs[1].weight, 1);

        let completed = connection_segments(&parts, 4, &DownloadStatus::Completed);
        assert!(completed.iter().all(|s| s.percent == 100));

        let fallback = connection_segments(&[], 3, &DownloadStatus::Connecting);
        assert_eq!(fallback.len(), 3);
        assert!(fallback.iter().all(|s| s.percent == 0 && s.weight == 1));
    }
}
