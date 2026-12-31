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

pub fn filter_counts(items: &[DownloadItem]) -> FilterCounts {
    let mut c = FilterCounts {
        all: items.len(),
        ..Default::default()
    };
    for item in items {
        if is_active_status(&item.status) {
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

pub fn apply_filter<'a>(
    items: &'a [DownloadItem],
    status_filter: StatusFilter,
    query: &str,
    type_filter: TypeFilter,
) -> Vec<&'a DownloadItem> {
    let q = query.trim().to_ascii_lowercase();
    items
        .iter()
        .filter(|d| match status_filter {
            StatusFilter::All => true,
            StatusFilter::Downloading => is_active_status(&d.status),
            StatusFilter::Completed => matches!(d.status, DownloadStatus::Completed),
            StatusFilter::Incomplete => !matches!(d.status, DownloadStatus::Completed),
        })
        .filter(|d| type_filter == TypeFilter::All || file_type_of(&d.file_name) == type_filter)
        .filter(|d| {
            q.is_empty()
                || d.file_name.to_ascii_lowercase().contains(&q)
                || d.url.to_ascii_lowercase().contains(&q)
        })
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
        ];
        assert_eq!(
            filter_counts(&items),
            FilterCounts {
                all: 3,
                downloading: 1,
                completed: 1,
                incomplete: 2,
            }
        );
        assert_eq!(
            apply_filter(&items, StatusFilter::Incomplete, "", TypeFilter::All).len(),
            2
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
    }
}
