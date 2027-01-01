use crate::model::format::is_active_status;
use crate::model::url::{file_type_of, StatusFilter, TypeFilter};
use pdm_core::types::{DownloadItem, DownloadStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FilterCounts {
    pub all: usize,
    pub downloading: usize,
    pub completed: usize,
    pub incomplete: usize,
}

/// Statuses shown under the "Downloading" tab (includes `Queued` so items waiting on
/// `max_active_downloads` remain visible alongside live transfers).
#[inline]
pub fn is_downloading_tab_status(status: &DownloadStatus) -> bool {
    is_active_status(status) || matches!(status, DownloadStatus::Queued)
}

#[inline]
fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    if needle_lower.len() > h.len() {
        return false;
    }
    h.windows(needle_lower.len())
        .any(|w| w.eq_ignore_ascii_case(needle_lower))
}

#[inline]
fn matches_item(
    d: &DownloadItem,
    status_filter: StatusFilter,
    needle_lower: &[u8],
    type_filter: TypeFilter,
) -> bool {
    let status_ok = match status_filter {
        StatusFilter::All => true,
        StatusFilter::Downloading => is_downloading_tab_status(&d.status),
        StatusFilter::Completed => matches!(d.status, DownloadStatus::Completed),
        StatusFilter::Incomplete => !matches!(d.status, DownloadStatus::Completed),
    };
    if !status_ok {
        return false;
    }
    if type_filter != TypeFilter::All && file_type_of(&d.file_name) != type_filter {
        return false;
    }
    needle_lower.is_empty()
        || contains_ascii_ci(&d.file_name, needle_lower)
        || contains_ascii_ci(&d.url, needle_lower)
}

pub fn filter_counts(items: &[DownloadItem]) -> FilterCounts {
    let mut c = FilterCounts {
        all: items.len(),
        ..Default::default()
    };
    for item in items {
        if is_downloading_tab_status(&item.status) {
            c.downloading += 1;
        }
        if matches!(item.status, DownloadStatus::Completed) {
            c.completed += 1;
        } else {
            c.incomplete += 1;
        }
    }
    c
}

/// Returns indices into `items` matching the active filters with zero per-item heap allocations.
pub fn apply_filter_indices(
    items: &[DownloadItem],
    status_filter: StatusFilter,
    query: &str,
    type_filter: TypeFilter,
) -> Vec<usize> {
    let q = query.trim().to_ascii_lowercase();
    let needle = q.as_bytes();
    let mut indices = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        if matches_item(item, status_filter, needle, type_filter) {
            indices.push(idx);
        }
    }
    indices
}

pub fn apply_filter<'a>(
    items: &'a [DownloadItem],
    status_filter: StatusFilter,
    query: &str,
    type_filter: TypeFilter,
) -> Vec<&'a DownloadItem> {
    apply_filter_indices(items, status_filter, query, type_filter)
        .into_iter()
        .map(|i| &items[i])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: u64, name: &str, url: &str, status: DownloadStatus) -> DownloadItem {
        DownloadItem {
            id,
            file_name: name.into(),
            url: url.into(),
            status,
            ..Default::default()
        }
    }

    #[test]
    fn filter_counts_and_apply_filter() {
        let items = vec![
            mk(1, "movie.mp4", "https://a/1", DownloadStatus::Downloading),
            mk(2, "pack.zip", "https://b/2", DownloadStatus::Completed),
            mk(3, "song.mp3", "https://c/3", DownloadStatus::Paused),
            mk(4, "queued.iso", "https://d/4", DownloadStatus::Queued),
        ];
        assert_eq!(
            filter_counts(&items),
            FilterCounts {
                all: 4,
                downloading: 2,
                completed: 1,
                incomplete: 3,
            }
        );
        assert_eq!(
            apply_filter(&items, StatusFilter::Downloading, "", TypeFilter::All)
                .iter()
                .map(|d| d.id)
                .collect::<Vec<_>>(),
            vec![1, 4],
            "Queued downloads must remain visible in the Downloading tab"
        );
        assert_eq!(
            apply_filter(&items, StatusFilter::Incomplete, "", TypeFilter::All).len(),
            3
        );
        assert_eq!(
            apply_filter(&items, StatusFilter::All, "PACK", TypeFilter::Archive)
                .iter()
                .map(|d| d.id)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(
            apply_filter(&items, StatusFilter::All, "https://c/", TypeFilter::All)
                .iter()
                .map(|d| d.id)
                .collect::<Vec<_>>(),
            vec![3]
        );
        assert_eq!(
            apply_filter_indices(
                &items,
                StatusFilter::Downloading,
                "iso",
                TypeFilter::Archive
            ),
            vec![3]
        );
    }
}
