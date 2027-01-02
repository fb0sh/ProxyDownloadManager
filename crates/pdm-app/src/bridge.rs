use crate::icon_cache::DecodedIcon;
use crate::self_update::StagedUpdate;
use cpui::Waker;
use pdm_core::event_bus::CoreEvent;
use pdm_core::types::{DownloadItem, PendingDownloadRequest, ProbeInfo};
use pdm_core::update::UpdateInfo;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Minimum interval between progress-only UI wakes (~30 Hz) so bursts of download/HLS/update
/// progress events coalesce cleanly instead of causing back-to-back software frame storms.
/// Non-progress events (lifecycle, clicks, probes, icons, dialogs) always wake immediately.
pub const PROGRESS_WAKE_MIN_INTERVAL_MS: u64 = 33;

#[derive(Debug, Clone)]
pub enum FolderPickerTarget {
    NewDownloadSavePath(u64),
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
    IconsLoaded(Vec<DecodedIcon>),
    ProbeResult {
        dialog_id: u64,
        seq: u64,
        probe_key: String,
        result: Result<ProbeInfo, String>,
    },
    DownloadStartedFromDialog {
        dialog_id: u64,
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

impl UiMsg {
    /// Returns `true` for high-frequency byte/segment progress notifications that can safely
    /// be coalesced into a ~30 Hz wake cadence without delaying lifecycle or user-action events.
    #[inline]
    pub fn is_coalescable_progress(&self) -> bool {
        matches!(
            self,
            Self::Core(CoreEvent::DownloadProgress { .. } | CoreEvent::SegmentProgress { .. })
                | Self::UpdateDownloadProgress { .. }
        )
    }
}

struct WakeState {
    waker: Mutex<Option<Waker>>,
    rt: OnceLock<tokio::runtime::Handle>,
    epoch: Instant,
    /// Ensures at most one `Event::Wake` is queued between consecutive `drain_messages()` calls.
    wake_pending: AtomicBool,
    /// Set whenever a coalescable progress message is pushed; cleared at the start of `drain_messages()`.
    unread_progress: AtomicBool,
    /// Timestamp (ms since `epoch`) of the most recent progress-driven wake (`u64::MAX` = none yet).
    last_progress_wake_ms: AtomicU64,
    /// Guards against spawning more than one deferred flush timer per 33ms pacing window.
    deferred_progress_scheduled: AtomicBool,
}

/// Thread-safe sender that pushes a `UiMsg` and wakes the CPUI event loop with wake deduplication
/// and ~30 Hz progress-event pacing.
#[derive(Clone)]
pub struct UiSender {
    tx: mpsc::UnboundedSender<UiMsg>,
    state: Arc<WakeState>,
}

impl UiSender {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<UiMsg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                tx,
                state: Arc::new(WakeState {
                    waker: Mutex::new(None),
                    rt: OnceLock::new(),
                    epoch: Instant::now(),
                    wake_pending: AtomicBool::new(false),
                    unread_progress: AtomicBool::new(false),
                    last_progress_wake_ms: AtomicU64::new(u64::MAX),
                    deferred_progress_scheduled: AtomicBool::new(false),
                }),
            },
            rx,
        )
    }

    pub fn attach_runtime(&self, rt: tokio::runtime::Handle) {
        let _ = self.state.rt.set(rt);
    }

    pub fn set_waker(&self, waker: Waker) {
        if let Ok(mut guard) = self.state.waker.lock() {
            *guard = Some(waker);
        }
    }

    /// Must be called at the start of `PdmApp::drain_messages()` BEFORE `rx.try_recv()`.
    /// Uses `SeqCst` ordering paired with `wake_pending.swap(true, SeqCst)` in `wake()` so
    /// no concurrent `send()` can ever miss a wakeup.
    pub fn clear_wake_pending(&self) {
        self.state.wake_pending.store(false, Ordering::SeqCst);
        self.state.unread_progress.store(false, Ordering::SeqCst);
    }

    pub fn wake(&self) {
        if self.state.wake_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let woke = if let Ok(guard) = self.state.waker.lock() {
            if let Some(w) = guard.as_ref() {
                w.wake();
                true
            } else {
                false
            }
        } else {
            false
        };
        if !woke {
            // No waker installed yet; clear the latch so future sends can wake once installed.
            self.state.wake_pending.store(false, Ordering::SeqCst);
        }
    }

    fn wake_for_progress(&self) {
        let now_ms = self.state.epoch.elapsed().as_millis() as u64;
        let last_ms = self.state.last_progress_wake_ms.load(Ordering::Relaxed);
        let elapsed_ms = now_ms.saturating_sub(last_ms);
        let due_now = last_ms == u64::MAX || elapsed_ms >= PROGRESS_WAKE_MIN_INTERVAL_MS;
        if due_now {
            self.state
                .last_progress_wake_ms
                .store(now_ms, Ordering::Relaxed);
            self.wake();
            return;
        }

        let Some(rt) = self.state.rt.get() else {
            self.wake();
            return;
        };

        if self
            .state
            .deferred_progress_scheduled
            .swap(true, Ordering::SeqCst)
        {
            return;
        }

        let remaining_ms = PROGRESS_WAKE_MIN_INTERVAL_MS.saturating_sub(elapsed_ms);
        let sender = self.clone();
        rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(remaining_ms.max(1))).await;
            sender
                .state
                .deferred_progress_scheduled
                .store(false, Ordering::SeqCst);
            if sender.state.unread_progress.load(Ordering::SeqCst) {
                let flushed_ms = sender.state.epoch.elapsed().as_millis() as u64;
                sender
                    .state
                    .last_progress_wake_ms
                    .store(flushed_ms, Ordering::Relaxed);
                sender.wake();
            }
        });
    }

    pub fn send(&self, msg: UiMsg) {
        let coalescable = msg.is_coalescable_progress();
        let _ = self.tx.send(msg);
        if coalescable {
            // Store AFTER `tx.send` with `SeqCst` so `clear_wake_pending()` + `try_recv()`
            // cannot observe an empty channel and clear `unread_progress` before the send lands.
            self.state.unread_progress.store(true, Ordering::SeqCst);
            self.wake_for_progress();
        } else {
            self.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn wake_deduplicates_concurrent_sends_until_drained() {
        let (sender, mut rx) = UiSender::new();
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        sender.set_waker(Waker::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }));

        for i in 0..20 {
            sender.send(UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: i * 1024,
                parts: vec![i * 1024],
                reset_to_single: false,
            }));
        }
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            1,
            "20 queued messages before drain must coalesce into 1 wake"
        );

        sender.clear_wake_pending();
        let mut count = 0;
        while rx.try_recv().is_ok() {
            count += 1;
        }
        assert_eq!(count, 20);

        // Next message after drain wakes again.
        sender.send(UiMsg::WsServerStatus(true));
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn progress_pacing_coalesces_burst_and_flushes_latest_with_runtime() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let (sender, mut rx) = UiSender::new();
        sender.attach_runtime(rt.handle().clone());

        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        sender.set_waker(Waker::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }));

        rt.block_on(async {
            // First progress event wakes immediately.
            sender.send(UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: 100,
                parts: vec![100],
                reset_to_single: false,
            }));
            assert_eq!(wakes.load(Ordering::SeqCst), 1);

            // Simulate UI draining that first event immediately.
            sender.clear_wake_pending();
            assert!(rx.try_recv().is_ok());

            // Burst of 10 more progress events within <33ms must NOT wake immediately.
            for i in 2..=11 {
                sender.send(UiMsg::Core(CoreEvent::DownloadProgress {
                    id: 1,
                    downloaded: i * 100,
                    parts: vec![i * 100],
                    reset_to_single: false,
                }));
            }
            assert_eq!(
                wakes.load(Ordering::SeqCst),
                1,
                "burst within pacing window must defer wake"
            );

            // After pacing window elapses, exactly one deferred flush wake fires.
            tokio::time::sleep(Duration::from_millis(PROGRESS_WAKE_MIN_INTERVAL_MS + 20)).await;
            assert_eq!(wakes.load(Ordering::SeqCst), 2);

            // Lifecycle events bypass progress pacing and wake immediately after drain.
            sender.clear_wake_pending();
            while rx.try_recv().is_ok() {}
            sender.send(UiMsg::Core(CoreEvent::DownloadPaused(1)));
            assert_eq!(wakes.load(Ordering::SeqCst), 3);
        });
    }
}
