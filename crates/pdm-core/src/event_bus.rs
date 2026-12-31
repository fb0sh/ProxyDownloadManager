use crate::types::{PendingDownloadRequest, Phase};

/// Strongly-typed UI-facing events emitted by `pdm-core`.
#[derive(Debug, Clone, PartialEq)]
pub enum CoreEvent {
    BrowserDownloadUrl(PendingDownloadRequest),
    DownloadCreated(u64),
    DownloadStarted(u64),
    DownloadProgress {
        id: u64,
        downloaded: u64,
        parts: Vec<u64>,
        reset_to_single: bool,
    },
    SegmentProgress {
        id: u64,
        done: u64,
        total: u64,
        phase: Phase,
    },
    PhaseChanged {
        id: u64,
        phase: Phase,
    },
    DownloadCompleted {
        id: u64,
        file_name: String,
    },
    DownloadError {
        id: u64,
        url: String,
        message: String,
    },
    DownloadPaused(u64),
    DownloadResumed(u64),
    DownloadCancelled(u64),
    DownloadDeleted(u64),
}

impl CoreEvent {
    pub fn download_id(&self) -> Option<u64> {
        match self {
            Self::BrowserDownloadUrl(_) => None,
            Self::DownloadCreated(id)
            | Self::DownloadStarted(id)
            | Self::DownloadProgress { id, .. }
            | Self::SegmentProgress { id, .. }
            | Self::PhaseChanged { id, .. }
            | Self::DownloadCompleted { id, .. }
            | Self::DownloadError { id, .. }
            | Self::DownloadPaused(id)
            | Self::DownloadResumed(id)
            | Self::DownloadCancelled(id)
            | Self::DownloadDeleted(id) => Some(*id),
        }
    }
}

/// Centralized event emission. All UI-bound events flow through this sink.
pub struct EventBus {
    sink: Box<dyn Fn(CoreEvent) + Send + Sync>,
}

impl EventBus {
    pub fn with_sink(sink: impl Fn(CoreEvent) + Send + Sync + 'static) -> Self {
        Self {
            sink: Box::new(sink),
        }
    }

    pub fn emit(&self, event: CoreEvent) {
        (self.sink)(event);
    }
}
