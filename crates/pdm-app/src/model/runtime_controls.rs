use crate::model::format::{is_active_status, is_segment_item};
use pdm_core::types::{DownloadItem, DownloadStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeControlCapabilities {
    pub proxy: bool,
    pub connections: bool,
    pub rate_limit: bool,
}

impl RuntimeControlCapabilities {
    pub const NONE: Self = Self {
        proxy: false,
        connections: false,
        rate_limit: false,
    };
}

pub fn runtime_control_capabilities(item: &DownloadItem) -> RuntimeControlCapabilities {
    match item.status {
        DownloadStatus::Completed | DownloadStatus::Failed(_) => RuntimeControlCapabilities::NONE,
        DownloadStatus::Paused => RuntimeControlCapabilities {
            proxy: true,
            connections: true,
            rate_limit: true,
        },
        DownloadStatus::Queued => {
            let hls = is_segment_item(&item.content_type, &item.file_name);
            RuntimeControlCapabilities {
                proxy: true,
                connections: hls || item.resumable != Some(false),
                rate_limit: true,
            }
        }
        _ => {
            if !is_active_status(&item.status) {
                return RuntimeControlCapabilities::NONE;
            }
            let hls = is_segment_item(&item.content_type, &item.file_name);
            if hls || item.resumable == Some(false) {
                RuntimeControlCapabilities {
                    proxy: false,
                    connections: false,
                    rate_limit: true,
                }
            } else {
                RuntimeControlCapabilities {
                    proxy: true,
                    connections: true,
                    rate_limit: true,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_capabilities_matrix() {
        let mut item = DownloadItem {
            file_name: "video.mp4".into(),
            status: DownloadStatus::Downloading,
            resumable: Some(true),
            ..Default::default()
        };
        assert_eq!(
            runtime_control_capabilities(&item),
            RuntimeControlCapabilities {
                proxy: true,
                connections: true,
                rate_limit: true,
            }
        );

        item.resumable = Some(false);
        assert_eq!(
            runtime_control_capabilities(&item),
            RuntimeControlCapabilities {
                proxy: false,
                connections: false,
                rate_limit: true,
            }
        );

        item.status = DownloadStatus::Paused;
        assert_eq!(
            runtime_control_capabilities(&item),
            RuntimeControlCapabilities {
                proxy: true,
                connections: true,
                rate_limit: true,
            }
        );

        item.status = DownloadStatus::Completed;
        assert_eq!(
            runtime_control_capabilities(&item),
            RuntimeControlCapabilities::NONE
        );
    }
}
