//! The download lifecycle driven through `DownloadManager`: a local origin on
//! one side, the ledger rows and the typed `CoreEvent`s the UI receives on the other.

use super::*;
use crate::engine::file_io;
use crate::engine::range_http::{assert_file, spawn_server, BodyMode};
use crate::event_bus::CoreEvent;
use crate::state::db::Db;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// One event as the UI would get it, plus the ledger status of that
/// download at the moment it was emitted.
struct Seen {
    event: CoreEvent,
    status: Option<DownloadStatus>,
}

struct Rig {
    dm: Arc<DownloadManager>,
    ledger: Arc<ProgressLedger>,
    seen: Arc<Mutex<Vec<Seen>>>,
    dir: PathBuf,
}

impl Rig {
    /// `max_active == 0` is unlimited, as in settings.
    fn new(max_active: u32) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        crate::state::gob::init_test_home();
        let dir = std::env::temp_dir().join(format!("pdm_lifecycle_{}_{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ledger = Arc::new(ProgressLedger::new(
            Db::from_path(&dir.join("test.db")).unwrap(),
        ));

        let seen = Arc::new(Mutex::new(Vec::new()));
        let bus = {
            let seen = seen.clone();
            let ledger = ledger.clone();
            Arc::new(EventBus::with_sink(move |event| {
                let status = event
                    .download_id()
                    .and_then(|id| ledger.get_item(id).ok().flatten())
                    .map(|item| item.status);
                seen.lock().unwrap().push(Seen { event, status });
            }))
        };

        let first_id = (std::process::id() as u64) * 1_000_000 + n * 1_000;
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let pool = WorkerPool::new(max_active, event_tx, false, first_id, 0);
        let settings = Arc::new(SettingsService::with_settings(Settings {
            download_dir: dir.to_string_lossy().into_owned(),
            max_retries: 1,
            ..Settings::default()
        }));
        let dm = Arc::new(DownloadManager::new(
            ledger.clone(),
            pool,
            Logger::new().unwrap(),
            settings,
            bus,
        ));

        let pump = dm.clone();
        tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                pump.handle_event(event);
            }
        });

        Self {
            dm,
            ledger,
            seen,
            dir,
        }
    }

    async fn start(&self, url: &str, file_name: &str, start_paused: bool) -> PdmResult<u64> {
        self.dm
            .start_download(
                url.to_string(),
                file_name.to_string(),
                String::new(),
                String::new(),
                4,
                HashMap::new(),
                0,
                start_paused,
            )
            .await
    }

    fn item(&self, id: u64) -> DownloadItem {
        self.ledger
            .list_items()
            .unwrap()
            .into_iter()
            .find(|item| item.id == id)
            .unwrap_or_else(|| panic!("download {id} has no row"))
    }

    async fn wait_for(
        &self,
        id: u64,
        what: &str,
        done: impl Fn(&DownloadItem) -> bool,
    ) -> DownloadItem {
        for _ in 0..500 {
            let item = self.item(id);
            if done(&item) {
                return item;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let item = self.item(id);
        panic!(
            "download {id} never reached {what}: status={:?} downloaded={}",
            item.status, item.downloaded
        );
    }

    async fn wait_completed(&self, id: u64) -> DownloadItem {
        self.wait_for(id, "Completed", |item| {
            matches!(item.status, DownloadStatus::Completed)
        })
        .await
    }

    fn events(&self, id: u64) -> Vec<CoreEvent> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| seen.event.download_id() == Some(id))
            .map(|seen| seen.event.clone())
            .collect()
    }

    fn position(&self, id: u64, pred: impl Fn(&CoreEvent) -> bool) -> Option<usize> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .position(|e| e.event.download_id() == Some(id) && pred(&e.event))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn a_started_download_completes_and_the_ledger_knows_first() {
    let rig = Rig::new(0);
    let size = 8 * 1024 * 1024;
    let (url, _srv) = spawn_server(size, BodyMode::Exact, false).await;

    let id = rig.start(&url, "plain.bin", false).await.unwrap();
    let done = rig.wait_completed(id).await;

    assert_eq!(done.downloaded, size);
    assert_eq!(done.parts.len(), 4, "four connections plan four parts");
    assert!(done.parts.iter().all(|p| p.downloaded == p.end - p.start));
    assert_file(&done.save_path, size);
    assert!(!Path::new(&file_io::temp_path(id)).exists());

    let started = rig.position(id, |e| matches!(e, CoreEvent::DownloadStarted(_)));
    let completed = rig.position(id, |e| matches!(e, CoreEvent::DownloadCompleted { .. }));
    assert!(started.is_some() && started < completed);
    assert!(rig
        .events(id)
        .iter()
        .any(|e| matches!(e, CoreEvent::DownloadProgress { .. })));

    let seen = rig.seen.lock().unwrap();
    let entry = &seen[completed.unwrap()];
    assert!(matches!(entry.status, Some(DownloadStatus::Completed)));
    assert_eq!(
        entry.event,
        CoreEvent::DownloadCompleted {
            id,
            file_name: "plain.bin".to_string()
        }
    );
}

#[tokio::test]
async fn pause_keeps_the_bytes_and_resume_finishes_the_same_download() {
    let rig = Rig::new(0);
    let size = 256 * 1024;
    let (url, srv) = spawn_server(size, BodyMode::Exact, true).await;

    let id = rig.start(&url, "paused.bin", false).await.unwrap();
    rig.wait_for(id, "its first bytes", |item| item.downloaded > 0)
        .await;

    let asked = Instant::now();
    rig.dm.pause_download(id).await.unwrap();
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "pause waited {:?} on a silent origin",
        asked.elapsed()
    );

    let paused = rig.item(id);
    assert!(matches!(paused.status, DownloadStatus::Paused));
    assert!(paused.downloaded > 0 && paused.downloaded < size);
    assert!(Path::new(&file_io::temp_path(id)).exists());

    srv.stall.store(false, Ordering::Relaxed);
    rig.dm.resume_download(id).await.unwrap();
    let done = rig.wait_completed(id).await;

    assert_eq!(done.save_path, paused.save_path);
    assert_file(&done.save_path, size);
    let events = rig.events(id);
    assert!(events
        .iter()
        .any(|e| matches!(e, CoreEvent::DownloadPaused(_))));
    assert!(events
        .iter()
        .any(|e| matches!(e, CoreEvent::DownloadResumed(_))));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, CoreEvent::DownloadError { .. })),
        "the paused worker's exit reached the UI as an error: {events:?}"
    );
}

#[tokio::test]
async fn a_download_added_paused_waits_for_resume() {
    let rig = Rig::new(0);
    let size = 512 * 1024;
    let (url, _srv) = spawn_server(size, BodyMode::Exact, false).await;

    let id = rig.start(&url, "later.bin", true).await.unwrap();
    assert!(matches!(rig.item(id).status, DownloadStatus::Paused));
    assert!(rig
        .position(id, |e| matches!(e, CoreEvent::DownloadStarted(_)))
        .is_none());

    rig.dm.resume_download(id).await.unwrap();
    let done = rig.wait_completed(id).await;
    assert_file(&done.save_path, size);
}

#[tokio::test]
async fn over_the_limit_a_download_queues_and_starts_when_the_slot_frees() {
    let rig = Rig::new(1);
    let size = 256 * 1024;
    let (slow_url, slow) = spawn_server(size, BodyMode::Exact, true).await;
    let (fast_url, _fast) = spawn_server(size, BodyMode::Exact, false).await;

    let first = rig.start(&slow_url, "first.bin", false).await.unwrap();
    let second = rig.start(&fast_url, "second.bin", false).await.unwrap();
    assert!(matches!(rig.item(second).status, DownloadStatus::Queued));

    slow.stall.store(false, Ordering::Relaxed);
    rig.wait_completed(first).await;
    let done = rig.wait_completed(second).await;
    assert_file(&done.save_path, size);

    let first_completed = rig.position(first, |e| matches!(e, CoreEvent::DownloadCompleted { .. }));
    let second_started = rig.position(second, |e| matches!(e, CoreEvent::DownloadStarted(_)));
    assert!(first_completed.is_some() && first_completed < second_started);
}

#[tokio::test]
async fn pausing_a_queued_download_takes_it_out_of_the_line() {
    let rig = Rig::new(1);
    let size = 256 * 1024;
    let (slow_url, slow) = spawn_server(size, BodyMode::Exact, true).await;
    let (fast_url, _fast) = spawn_server(size, BodyMode::Exact, false).await;

    let first = rig.start(&slow_url, "first.bin", false).await.unwrap();
    let second = rig.start(&fast_url, "second.bin", false).await.unwrap();
    assert!(matches!(rig.item(second).status, DownloadStatus::Queued));

    rig.dm.pause_download(second).await.unwrap();
    assert!(matches!(rig.item(second).status, DownloadStatus::Paused));

    slow.stall.store(false, Ordering::Relaxed);
    rig.wait_completed(first).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(matches!(rig.item(second).status, DownloadStatus::Paused));
    assert!(rig
        .position(second, |e| matches!(e, CoreEvent::DownloadStarted(_)))
        .is_none());
}

#[tokio::test]
async fn the_same_source_cannot_be_started_twice_while_active() {
    let rig = Rig::new(0);
    let (url, _srv) = spawn_server(256 * 1024, BodyMode::Exact, true).await;

    let first = rig.start(&url, "once.bin", false).await.unwrap();
    let again = rig.start(&url, "twice.bin", false).await;
    assert_eq!(again, Err(PdmError::DuplicateDownload(first)));

    rig.dm.delete_download(first, true).await.unwrap();
}

#[tokio::test]
async fn an_unreachable_source_retries_then_fails_in_the_ledger_before_the_frontend_hears() {
    let rig = Rig::new(0);
    let url = "http://127.0.0.1:1/gone.bin";

    let id = rig.start(url, "gone.bin", false).await.unwrap();
    rig.wait_for(id, "Failed", |item| {
        matches!(item.status, DownloadStatus::Failed(_))
    })
    .await;

    let at = rig
        .position(id, |e| matches!(e, CoreEvent::DownloadError { .. }))
        .expect("the failure was never announced");
    let seen = rig.seen.lock().unwrap();
    let retrying = seen.iter().position(|entry| {
        matches!(
            entry.event,
            CoreEvent::PhaseChanged {
                id: eid,
                phase: Phase::Retrying
            } if eid == id
        )
    });
    assert!(
        retrying.is_some_and(|retrying| retrying < at),
        "the UI never heard about the retry"
    );
    assert!(matches!(seen[at].status, Some(DownloadStatus::Failed(_))));
    match &seen[at].event {
        CoreEvent::DownloadError {
            url: u, message, ..
        } => {
            assert_eq!(u, url);
            assert!(!message.is_empty());
        }
        other => panic!("expected DownloadError, got {other:?}"),
    }
}

#[tokio::test]
async fn delete_stops_the_worker_and_leaves_nothing_behind() {
    let rig = Rig::new(0);
    let (url, _srv) = spawn_server(256 * 1024, BodyMode::Exact, true).await;

    let id = rig.start(&url, "doomed.bin", false).await.unwrap();
    let running = rig
        .wait_for(id, "its first bytes", |item| item.downloaded > 0)
        .await;

    let asked = Instant::now();
    rig.dm.delete_download(id, true).await.unwrap();
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "delete waited {:?} on a silent origin",
        asked.elapsed()
    );

    assert!(rig.ledger.get_item(id).unwrap().is_none());
    assert!(!Path::new(&file_io::temp_path(id)).exists());
    assert!(!Path::new(&running.save_path).exists());
    assert!(rig
        .position(id, |e| matches!(e, CoreEvent::DownloadError { .. }))
        .is_none());
}

#[tokio::test]
async fn resuming_a_fully_downloaded_file_only_finalizes_it() {
    let rig = Rig::new(0);
    let size = 64 * 1024u64;
    let id = rig.dm.worker_pool.next_id();
    let save_path = rig.dir.join("whole.bin").to_string_lossy().into_owned();

    let temp = file_io::temp_path(id);
    std::fs::create_dir_all(Path::new(&temp).parent().unwrap()).unwrap();
    let body: Vec<u8> = (0..size).map(|at| at as u8).collect();
    std::fs::write(&temp, body).unwrap();
    rig.ledger
        .insert_item(&DownloadItem {
            id,
            url: "http://127.0.0.1:1/whole.bin".to_string(),
            file_name: "whole.bin".to_string(),
            save_path: save_path.clone(),
            total_size: size,
            downloaded: size,
            status: DownloadStatus::Paused,
            resumable: Some(true),
            created_at: now_str(),
            ..Default::default()
        })
        .unwrap();

    rig.dm.resume_download(id).await.unwrap();

    assert!(matches!(rig.item(id).status, DownloadStatus::Completed));
    assert_file(&save_path, size);
    assert!(!Path::new(&temp).exists());
    assert!(rig
        .position(id, |e| matches!(e, CoreEvent::DownloadStarted(_)))
        .is_none());
    assert!(rig
        .position(id, |e| matches!(e, CoreEvent::DownloadCompleted { .. }))
        .is_some());
}

#[tokio::test]
async fn engine_reports_reach_the_frontend_in_their_typed_shape() {
    let rig = Rig::new(0);
    let id = rig.dm.worker_pool.next_id();
    rig.ledger
        .insert_item(&DownloadItem {
            id,
            url: "http://127.0.0.1:1/shape.bin".to_string(),
            file_name: "shape.bin".to_string(),
            status: DownloadStatus::Downloading,
            created_at: now_str(),
            ..Default::default()
        })
        .unwrap();

    for kind in [
        EventKind::DownloadStarted,
        EventKind::DownloadProgress {
            downloaded: 300,
            parts: vec![100, 200],
            reset_to_single: false,
        },
        EventKind::DownloadProgress {
            downloaded: 0,
            parts: vec![0],
            reset_to_single: true,
        },
        EventKind::SegmentProgress {
            done: 2,
            total: 5,
            phase: Phase::Merging,
        },
        EventKind::PhaseChanged(Phase::Retrying),
        EventKind::PhaseChanged(Phase::Downloading),
        EventKind::DownloadErrored(PdmError::Http(403)),
    ] {
        rig.dm.handle_event(Event {
            kind,
            download_id: id,
        });
    }

    let seen = rig.seen.lock().unwrap();
    let sent: Vec<CoreEvent> = seen.iter().map(|e| e.event.clone()).collect();
    assert_eq!(
        sent,
        vec![
            CoreEvent::DownloadStarted(id),
            CoreEvent::DownloadProgress {
                id,
                downloaded: 300,
                parts: vec![100, 200],
                reset_to_single: false,
            },
            CoreEvent::DownloadProgress {
                id,
                downloaded: 0,
                parts: vec![0],
                reset_to_single: true,
            },
            CoreEvent::SegmentProgress {
                id,
                done: 2,
                total: 5,
                phase: Phase::Merging,
            },
            CoreEvent::PhaseChanged {
                id,
                phase: Phase::Retrying,
            },
            CoreEvent::PhaseChanged {
                id,
                phase: Phase::Downloading,
            },
            CoreEvent::DownloadError {
                id,
                url: "http://127.0.0.1:1/shape.bin".to_string(),
                message: "HTTP 403".to_string(),
            },
        ]
    );
}

#[tokio::test]
async fn distinct_urls_sharing_filename_auto_rename_and_finish_without_clobbering() {
    let rig = Rig::new(0);
    let size_a = 128 * 1024u64;
    let size_b = 192 * 1024u64;
    let (url_a, srv_a) = spawn_server(size_a, BodyMode::Exact, true).await;
    let (url_b, srv_b) = spawn_server(size_b, BodyMode::Exact, true).await;

    // Launch both concurrently targeting the exact same filename "shared.bin".
    let (res_a, res_b) = tokio::join!(
        rig.start(&url_a, "shared.bin", false),
        rig.start(&url_b, "shared.bin", false),
    );
    let id_a = res_a.expect("first download must start");
    let id_b = res_b
        .expect("second distinct URL with same filename must auto-rename, not DuplicateDownload");

    let item_a = rig.item(id_a);
    let item_b = rig.item(id_b);
    assert_ne!(
        item_a.save_path, item_b.save_path,
        "concurrent downloads with same filename must receive distinct save_paths"
    );
    assert_ne!(
        item_a.file_name, item_b.file_name,
        "renamed download must update item.file_name to match save_path"
    );
    let names: std::collections::HashSet<&str> =
        [item_a.file_name.as_str(), item_b.file_name.as_str()]
            .into_iter()
            .collect();
    assert!(names.contains("shared.bin"), "{names:?}");
    assert!(names.contains("shared.1.bin"), "{names:?}");

    srv_a.stall.store(false, Ordering::Relaxed);
    srv_b.stall.store(false, Ordering::Relaxed);

    let done_a = rig.wait_completed(id_a).await;
    let done_b = rig.wait_completed(id_b).await;
    assert_file(&done_a.save_path, size_a);
    assert_file(&done_b.save_path, size_b);
}

#[tokio::test]
async fn distinct_url_sharing_filename_with_queued_and_disk_files_skips_both() {
    let rig = Rig::new(1);
    let size = 64 * 1024u64;
    let (url_a, srv_a) = spawn_server(size, BodyMode::Exact, true).await;
    let (url_b, _srv_b) = spawn_server(size, BodyMode::Exact, false).await;

    // Pre-create video.mp4 on disk, then start A (active -> video.1.mp4) and B (queued -> video.2.mp4).
    std::fs::write(rig.dir.join("video.mp4"), b"existing").unwrap();
    let id_a = rig.start(&url_a, "video.mp4", false).await.unwrap();
    let id_b = rig.start(&url_b, "video.mp4", false).await.unwrap();

    let item_a = rig.item(id_a);
    let item_b = rig.item(id_b);
    assert_eq!(item_a.file_name, "video.1.mp4");
    assert_eq!(item_b.file_name, "video.2.mp4");
    assert!(item_a.save_path.ends_with("video.1.mp4"));
    assert!(item_b.save_path.ends_with("video.2.mp4"));

    srv_a.stall.store(false, Ordering::Relaxed);
    rig.wait_completed(id_a).await;
    rig.wait_completed(id_b).await;
    assert_eq!(
        std::fs::read(rig.dir.join("video.mp4")).unwrap(),
        b"existing"
    );
    assert_file(&item_a.save_path, size);
    assert_file(&item_b.save_path, size);
}

#[tokio::test]
async fn resuming_a_truncated_temp_file_does_not_finalize_as_completed() {
    let rig = Rig::new(0);
    let size = 64 * 1024u64;
    let id = rig.dm.worker_pool.next_id();
    let save_path = rig.dir.join("trunc.bin").to_string_lossy().into_owned();

    let temp = file_io::temp_path(id);
    std::fs::create_dir_all(Path::new(&temp).parent().unwrap()).unwrap();
    // Partial file is truncated to only 100 bytes despite DB claiming 64 KiB downloaded.
    std::fs::write(&temp, vec![0xAA; 100]).unwrap();
    rig.ledger
        .insert_item(&DownloadItem {
            id,
            url: "http://127.0.0.1:1/trunc.bin".to_string(),
            file_name: "trunc.bin".to_string(),
            save_path: save_path.clone(),
            total_size: size,
            downloaded: size,
            status: DownloadStatus::Paused,
            resumable: Some(true),
            created_at: now_str(),
            ..Default::default()
        })
        .unwrap();

    let err = rig.dm.resume_download(id).await.unwrap_err();
    assert!(
        matches!(err, PdmError::Incomplete(_)),
        "expected Incomplete error for truncated partial file, got {err:?}"
    );
    assert!(matches!(rig.item(id).status, DownloadStatus::Paused));
    assert!(!Path::new(&save_path).exists());
    let _ = std::fs::remove_file(&temp);
}

#[tokio::test]
async fn cross_origin_redirect_strips_cookie_and_authorization_before_download() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Origin B (CDN on a different port = different origin) rejects requests that
    // leak Origin A's Authorization or Cookie headers (mirrors S3 presigned URLs).
    let cdn_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cdn_port = cdn_listener.local_addr().unwrap().port();
    let payload: Vec<u8> = (0..16 * 1024u32).map(|i| (i % 251) as u8).collect();
    let cdn_payload = payload.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = cdn_listener.accept().await else {
                return;
            };
            let body = cdn_payload.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                if req.contains("authorization:") || req.contains("cookie:") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                }
                if let Some(line) = req.lines().find(|l| l.starts_with("range:")) {
                    if let Some((s, e)) = line
                        .split("bytes=")
                        .nth(1)
                        .and_then(|spec| spec.trim().split_once('-'))
                    {
                        let start: usize = s.parse().unwrap_or(0);
                        let end: usize = e.parse().unwrap_or(body.len() - 1).min(body.len() - 1);
                        let slice = &body[start..=end];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len(),
                            slice.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(slice).await;
                        return;
                    }
                }
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(hdr.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    // Origin A requires Authorization/Cookie, then 302-redirects to Origin B.
    let origin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = origin_listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                if req.contains("authorization: bearer secret") && req.contains("cookie: sid=xyz") {
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{cdn_port}/signed.bin?sig=ok\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            });
        }
    });

    let rig = Rig::new(0);
    let mut headers = HashMap::new();
    headers.insert("Authorization".into(), "Bearer secret".into());
    headers.insert("Cookie".into(), "sid=xyz".into());
    headers.insert("Referer".into(), "https://app.example/".into());

    let id = rig
        .dm
        .start_download(
            format!("http://127.0.0.1:{origin_port}/protected/file.bin"),
            "signed.bin".into(),
            String::new(),
            String::new(),
            2,
            headers,
            0,
            false,
        )
        .await
        .expect("start_download through cross-origin redirect must succeed");

    let done = rig.wait_completed(id).await;
    assert_eq!(std::fs::read(&done.save_path).unwrap(), payload);
    assert!(
        !done.headers.contains_key("Authorization") && !done.headers.contains_key("Cookie"),
        "cross-origin credentials must not be stored against redirected final_url: {:?}",
        done.headers
    );
    assert_eq!(
        done.headers.get("Referer").map(String::as_str),
        Some("https://app.example/")
    );
}
