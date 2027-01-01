use crate::self_update::StagedUpdate;
use cpui::Waker;
use pdm_core::event_bus::CoreEvent;
use pdm_core::types::{DownloadItem, PendingDownloadRequest, ProbeInfo};
use pdm_core::update::UpdateInfo;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum FolderPickerTarget {
    NewDownloadSavePath,
    SettingsDownloadDir,
    SettingsHomeDir,
}

#[derive(Debug, Clone)]
pub enum DetailsControlKind {
    Proxy(String),
    Connections(u32),
    RateLimit(u64),
}

#[derive(Debug)]
pub enum UiMsg {
    Core(CoreEvent),
    DownloadsRefreshed(Vec<DownloadItem>),
    IconsLoaded(Vec<(u64, String, Arc<Vec<u8>>)>),
    ProbeResult {
        seq: u64,
        probe_key: String,
        result: Result<ProbeInfo, String>,
    },
    DownloadStartedFromDialog {
        submit_seq: u64,
        result: Result<u64, String>,
    },
    WsServerStatus(bool),
    FolderPicked {
        target: FolderPickerTarget,
        path: Option<String>,
    },
    ProxyTestResult {
        name: String,
        ok: bool,
        latency_ms: u64,
        error: Option<String>,
    },
    AutoCheckUpdate,
    UpdateCheckResult {
        silent: bool,
        proxy_name: String,
        result: Result<UpdateInfo, String>,
    },
    UpdateDownloadProgress {
        downloaded: u64,
        total: u64,
    },
    UpdateStageResult(Result<StagedUpdate, String>),
    LogsLoaded(Result<Vec<String>, String>),
    DetailsControlResult {
        id: u64,
        kind: DetailsControlKind,
        result: Result<(), String>,
    },
    DetailsActionResult {
        id: u64,
        close_window: bool,
        switch_to_id: Option<u64>,
        error: Option<String>,
    },
    OpenNewDownload(Option<PendingDownloadRequest>),
}

/// Thread-safe sender that pushes a `UiMsg` and wakes the CPUI event loop immediately.
#[derive(Clone)]
pub struct UiSender {
    tx: mpsc::UnboundedSender<UiMsg>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl UiSender {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<UiMsg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                tx,
                waker: Arc::new(Mutex::new(None)),
            },
            rx,
        )
    }

    pub fn set_waker(&self, waker: Waker) {
        if let Ok(mut guard) = self.waker.lock() {
            *guard = Some(waker);
        }
    }

    pub fn wake(&self) {
        if let Ok(guard) = self.waker.lock() {
            if let Some(w) = guard.as_ref() {
                w.wake();
            }
        }
    }

    pub fn send(&self, msg: UiMsg) {
        let _ = self.tx.send(msg);
        self.wake();
    }
}
