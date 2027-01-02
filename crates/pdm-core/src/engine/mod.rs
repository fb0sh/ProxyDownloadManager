pub mod adaptive;
pub mod chunk;
pub mod concurrent;

pub mod file_io;
pub mod hls;
pub mod part_progress;
#[cfg(test)]
pub(crate) mod range_http;
pub mod single;
pub mod transfer;

use crate::network::limiter::MultiLimiter;
use crate::network::pool::NetworkPool;
use crate::types::{DownloadState, EngineConfig, Event, EventKind, PdmError, PdmResult};
use async_trait::async_trait;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Callback invoked by the engine when a download is cancelled,
/// to persist remaining tasks for resume. Avoids direct gob access.
pub type OnResumeState = Box<dyn Fn(u64, &DownloadState) + Send + Sync>;

/// The engine's callbacks into the progress ledger. The engine owns files and
/// bytes; the ledger owns progress records — these hooks are the only channel
/// between them that must happen synchronously (events cover the rest).
pub struct EngineHooks {
    /// Persist a resume snapshot (pause / abort).
    pub save_resume_state: OnResumeState,
    /// Reset every progress record before a truncate-and-restart, so a crash
    /// between the two can never leave records claiming progress the
    /// truncated file no longer has.
    pub invalidate_for_restart: Box<dyn Fn(u64) + Send + Sync>,
}

/// Trait for download engine implementations.
/// Both ConcurrentDownloader and SingleDownloader implement this,
/// allowing the dispatch logic to be polymorphic.
#[async_trait]
pub trait DownloadEngine: Send + Sync {
    async fn download(
        &self,
        cfg: &EngineConfig,
        limiter: Arc<MultiLimiter>,
        cancel: Arc<AtomicBool>,
        on_cancelled: &OnResumeState,
    ) -> PdmResult<()>;
}

#[async_trait]
impl DownloadEngine for concurrent::ConcurrentDownloader {
    async fn download(
        &self,
        cfg: &EngineConfig,
        limiter: Arc<MultiLimiter>,
        cancel: Arc<AtomicBool>,
        on_cancelled: &OnResumeState,
    ) -> PdmResult<()> {
        self.download(cfg, limiter, cancel, on_cancelled).await
    }
}

#[async_trait]
impl DownloadEngine for hls::HlsDownloader {
    async fn download(
        &self,
        cfg: &EngineConfig,
        limiter: Arc<MultiLimiter>,
        cancel: Arc<AtomicBool>,
        on_cancelled: &OnResumeState,
    ) -> PdmResult<()> {
        self.download(cfg, limiter, cancel, on_cancelled).await
    }
}

#[async_trait]
impl DownloadEngine for single::SingleDownloader {
    async fn download(
        &self,
        cfg: &EngineConfig,
        limiter: Arc<MultiLimiter>,
        cancel: Arc<AtomicBool>,
        on_cancelled: &OnResumeState,
    ) -> PdmResult<()> {
        self.download(cfg, limiter, cancel, on_cancelled).await
    }
}

/// Factory: create the appropriate engine based on config.
fn create_engine(
    cfg: &EngineConfig,
    pool: Arc<NetworkPool>,
    event_tx: &mpsc::UnboundedSender<Event>,
) -> Box<dyn DownloadEngine> {
    if cfg.is_hls {
        Box::new(hls::HlsDownloader::new(pool, event_tx.clone()))
    } else if cfg.supports_range {
        Box::new(concurrent::ConcurrentDownloader::new(
            pool,
            event_tx.clone(),
        ))
    } else {
        Box::new(single::SingleDownloader::new(pool, event_tx.clone()))
    }
}

pub async fn run_download(
    mut cfg: EngineConfig,
    pool: Arc<NetworkPool>,
    event_tx: mpsc::UnboundedSender<Event>,
    limiter: Arc<MultiLimiter>,
    cancel: Arc<AtomicBool>,
    hooks: EngineHooks,
) -> PdmResult<()> {
    let engine_kind = if cfg.is_hls {
        "hls"
    } else if cfg.supports_range {
        "concurrent"
    } else {
        "single"
    };
    log::info!(
        "[ProxyDM] run_download id={} engine={} url={} size={} range={}",
        cfg.id,
        engine_kind,
        cfg.url,
        cfg.total_size,
        cfg.supports_range
    );

    let _ = event_tx.send(Event {
        kind: EventKind::DownloadStarted,
        download_id: cfg.id,
    });

    let engine = create_engine(&cfg, pool.clone(), &event_tx);
    let result = engine
        .download(
            &cfg,
            limiter.clone(),
            cancel.clone(),
            &hooks.save_resume_state,
        )
        .await;

    // Degrade policy — a whitelist, not a catch-all: only failures that mean
    // "ranged transfer itself is broken" (RangeLost, Incomplete) are worth
    // truncating saved progress for a sequential restart. Pause keeps
    // everything; retry exhaustion and setup errors (file create, client
    // build, network) fail resumable — degrading them would destroy progress
    // a plain retry could keep.
    let can_degrade = cfg.supports_range && !cfg.is_hls;
    let result = match result {
        Ok(()) => result,
        Err(ref e)
            if !(can_degrade && matches!(e, PdmError::RangeLost | PdmError::Incomplete(_))) =>
        {
            result
        }
        Err(e) => {
            log::info!(
                "[ProxyDM] Concurrent id={} failed, degrading to Single: {}",
                cfg.id,
                e
            );
            // Records first, then the file: after invalidation a crash at any
            // point simply restarts the download from zero — no record can
            // claim progress the truncated file doesn't have.
            (hooks.invalidate_for_restart)(cfg.id);
            let pdm_path = file_io::temp_path(cfg.id);
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(parent) = std::path::Path::new(&pdm_path).parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&pdm_path);
            })
            .await;
            // Progress Map: Concurrent → Single becomes one cell; reset progress.
            let _ = event_tx.send(Event {
                kind: EventKind::DownloadProgress {
                    downloaded: 0,
                    parts: vec![0],
                    reset_to_single: true,
                },
                download_id: cfg.id,
            });
            cfg.is_resume = false;
            cfg.downloaded = 0;
            let fallback: Box<dyn DownloadEngine> =
                Box::new(single::SingleDownloader::new(pool, event_tx.clone()));
            fallback
                .download(&cfg, limiter, cancel, &hooks.save_resume_state)
                .await
        }
    };

    match &result {
        Ok(_) => log::info!(
            "[ProxyDM] run_download id={} engine={} OK",
            cfg.id,
            engine_kind
        ),
        Err(e) => log::error!(
            "[ProxyDM] run_download id={} engine={} FAILED: {}",
            cfg.id,
            engine_kind,
            e
        ),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::pool::NetworkPool;
    use crate::types::Phase;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn test_config(url: &str, supports_range: bool, total_size: u64) -> EngineConfig {
        EngineConfig {
            url: url.to_string(),
            save_path: std::env::temp_dir()
                .join(format!("pdm_engine_test_{}.bin", std::process::id()))
                .to_str()
                .unwrap()
                .to_string(),
            id: unique_test_id(),
            file_name: "file.bin".to_string(),
            is_resume: false,
            headers: std::collections::HashMap::new(),
            proxy_url: String::new(),
            proxy_name: String::new(),
            total_size,
            supports_range,
            rate_limit_bps: 0,
            connections: 2,
            max_retries: 3,
            user_agent: "test-agent".to_string(),
            resume_tasks: vec![],
            downloaded: 0,
            part_ranges: if total_size > 0 {
                vec![(0, total_size)]
            } else {
                vec![]
            },
            part_downloaded: vec![],
            desired_connections: None,
            auto_connections: false,
            auto_flag: None,
            is_hls: false,
        }
    }

    fn unique_test_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        (std::process::id() as u64)
            .saturating_mul(10_000)
            .saturating_add(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn test_hooks() -> EngineHooks {
        EngineHooks {
            save_resume_state: Box::new(|_, _| {}),
            invalidate_for_restart: Box::new(|_| {}),
        }
    }

    fn header_lines<'a>(req: &'a str, name: &str) -> Vec<&'a str> {
        let prefix = format!("{name}:");
        req.lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.len() >= prefix.len() && line[..prefix.len()].eq_ignore_ascii_case(&prefix)
                {
                    Some(line[prefix.len()..].trim())
                } else {
                    None
                }
            })
            .collect()
    }

    /// Inclusive byte range from the first Range header, if any.
    fn first_range(req: &str) -> Option<(u64, Option<u64>)> {
        let raw = header_lines(req, "range").into_iter().next()?;
        let spec = raw.split(',').next()?.trim();
        let spec = spec
            .strip_prefix("bytes=")
            .or_else(|| spec.strip_prefix("bytes ="))?;
        let spec = spec.trim();
        let (start, end) = spec.split_once('-')?;
        let start = start.trim().parse().ok()?;
        let end = if end.trim().is_empty() {
            None
        } else {
            Some(end.trim().parse().ok()?)
        };
        Some((start, end))
    }

    async fn read_http_headers(stream: &mut tokio::net::TcpStream) -> Option<String> {
        let mut total = Vec::new();
        let mut buf = vec![0u8; 4096];
        loop {
            let n = stream.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                return None;
            }
            total.extend_from_slice(&buf[..n]);
            if total.windows(4).any(|w| w == b"\r\n\r\n") || total.len() > 64 * 1024 {
                break;
            }
        }
        Some(String::from_utf8_lossy(&total).into_owned())
    }

    /// HTTP/1.1 server. When `supports_range` is set, a Range request gets 206
    /// with that exact slice. Otherwise every request is a full 200.
    async fn spawn_mock_server(file_data: Vec<u8>, supports_range: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let file_len = file_data.len() as u64;

        tokio::spawn(async move {
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(conn) => conn,
                    Err(_) => return,
                };
                let file_data = file_data.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_headers(&mut stream).await else {
                        return;
                    };
                    if supports_range {
                        if let Some((start, end)) = first_range(&req) {
                            if file_len == 0 || start >= file_len {
                                let _ = stream
                                    .write_all(
                                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                    )
                                    .await;
                                return;
                            }
                            let end = end.unwrap_or(file_len - 1).min(file_len - 1);
                            if end < start {
                                return;
                            }
                            let body = &file_data[start as usize..=end as usize];
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{file_len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(body).await;
                            return;
                        }
                    }
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=test.bin\r\nConnection: close\r\n\r\n",
                        file_data.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes()).await;
                    let _ = stream.write_all(&file_data).await;
                });
            }
        });

        format!("http://127.0.0.1:{}", addr.port())
    }

    #[test]
    fn test_factory_creates_concurrent_when_range_supported() {
        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let cfg = test_config("https://example.com/file.zip", true, 1000);
        let engine = create_engine(&cfg, pool, &tx);
        drop(engine);
    }

    #[test]
    fn test_factory_creates_single_when_no_range() {
        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let cfg = test_config("https://example.com/file.zip", false, 1000);
        let engine = create_engine(&cfg, pool, &tx);
        drop(engine);
    }

    #[tokio::test]
    async fn test_run_download_emits_started_event() {
        let pool = Arc::new(NetworkPool::new(false));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let cfg = test_config("https://example.com/file.zip", false, 1000);
        let limiter = Arc::new(MultiLimiter::new(0, 0));
        let cancel = Arc::new(AtomicBool::new(false));

        let _ = run_download(cfg, pool, tx, limiter, cancel, test_hooks()).await;

        let event = rx.try_recv();
        assert!(
            event.is_ok(),
            "Expected at least one event (DownloadStarted)"
        );
        assert!(matches!(event.unwrap().kind, EventKind::DownloadStarted));
    }

    #[tokio::test]
    async fn test_run_download_single_engine_with_mock_server() {
        // Create a small test file
        let file_data = vec![0xABu8; 4096]; // 4KB of test data
        let server_url = spawn_mock_server(file_data.clone(), false).await;
        let url = format!("{}/test.bin", server_url);

        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let cfg = test_config_at("single", &url, false, file_data.len() as u64);
        let limiter = Arc::new(MultiLimiter::new(0, 0));
        let cancel = Arc::new(AtomicBool::new(false));

        let result = run_download(cfg, pool.clone(), tx, limiter, cancel, test_hooks()).await;

        // Single engine should succeed
        assert!(
            result.is_ok(),
            "Single engine download failed: {:?}",
            result.err()
        );

        // Clean up temp file
        let save_path =
            std::env::temp_dir().join(format!("pdm_engine_single_{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
    }

    #[tokio::test]
    async fn test_run_download_concurrent_engine_with_mock_server() {
        // Create test data large enough for multiple chunks
        // With 2 connections and 4KB alignment, we need enough data
        let file_data = vec![0xCDu8; 4 * 1024 * 1024]; // 4MB for multi-chunk
        let server_url = spawn_mock_server(file_data.clone(), true).await;
        let url = format!("{}/test-large.bin", server_url);

        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let cfg = test_config_at("conc", &url, true, file_data.len() as u64);
        let limiter = Arc::new(MultiLimiter::new(0, 0));
        let cancel = Arc::new(AtomicBool::new(false));

        let result = run_download(cfg, pool.clone(), tx, limiter, cancel, test_hooks()).await;

        assert!(
            result.is_ok(),
            "Concurrent engine download failed: {:?}",
            result.err()
        );

        // Clean up
        let save_path =
            std::env::temp_dir().join(format!("pdm_engine_conc_{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let pdm_path =
            std::env::temp_dir().join(format!("pdm_engine_conc_{}.bin.pdm", std::process::id()));
        let _ = std::fs::remove_file(&pdm_path);
    }

    #[tokio::test]
    async fn test_run_download_emits_progress_events() {
        let file_data = vec![0xEFu8; 8192]; // 8KB
        let server_url = spawn_mock_server(file_data.clone(), false).await;
        let url = format!("{}/test.bin", server_url);

        let pool = Arc::new(NetworkPool::new(false));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let cfg = test_config_at("progress", &url, false, file_data.len() as u64);
        let limiter = Arc::new(MultiLimiter::new(0, 0));
        let cancel = Arc::new(AtomicBool::new(false));

        let _ = run_download(cfg, pool.clone(), tx, limiter, cancel, test_hooks()).await;

        // Collect all events — should include DownloadStarted, progress, and DownloadCompleted
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }

        let has_started = events
            .iter()
            .any(|e| matches!(e.kind, EventKind::DownloadStarted));
        let has_completed = events
            .iter()
            .any(|e| matches!(e.kind, EventKind::DownloadCompleted));
        let has_progress = events
            .iter()
            .any(|e| matches!(e.kind, EventKind::DownloadProgress { .. }));

        assert!(has_started, "Missing DownloadStarted event");
        assert!(
            has_completed,
            "Missing DownloadCompleted event (got {} events)",
            events.len()
        );
        assert!(
            has_progress,
            "Missing DownloadProgress events (got {} events)",
            events.len()
        );

        // Clean up
        let save_path =
            std::env::temp_dir().join(format!("pdm_engine_progress_{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
    }

    #[tokio::test]
    async fn test_run_download_cancel_stops_engine() {
        let file_data = vec![0x11u8; 1024 * 1024]; // 1MB
        let server_url = spawn_mock_server(file_data.clone(), true).await;
        let url = format!("{}/test-cancel.bin", server_url);

        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let cfg = test_config_at("cancel", &url, true, file_data.len() as u64);
        let limiter = Arc::new(MultiLimiter::new(0, 0));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_clone = cancel.clone();
        let resume_called = Arc::new(AtomicBool::new(false));
        let resume_called_clone = resume_called.clone();

        let hooks = EngineHooks {
            save_resume_state: Box::new(move |_id, _state| {
                resume_called_clone.store(true, Ordering::Relaxed);
            }),
            invalidate_for_restart: Box::new(|_| {}),
        };

        // Cancel after a short delay
        let cancel_handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            cancel_clone.store(true, Ordering::Relaxed);
        });

        let result = run_download(cfg, pool.clone(), tx, limiter, cancel, hooks).await;
        cancel_handle.await.unwrap();

        // Should fail with Cancelled, and the save_resume_state hook should have fired
        assert!(result.is_err(), "Expected error after cancel");
        assert!(
            resume_called.load(Ordering::Relaxed),
            "save_resume_state hook was not called"
        );

        // Clean up
        let save_path =
            std::env::temp_dir().join(format!("pdm_engine_cancel_{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&save_path);
        let pdm_path =
            std::env::temp_dir().join(format!("pdm_engine_cancel_{}.bin.pdm", std::process::id()));
        let _ = std::fs::remove_file(&pdm_path);
    }

    fn test_config_at(
        name: &str,
        url: &str,
        supports_range: bool,
        total_size: u64,
    ) -> EngineConfig {
        let mut cfg = test_config(url, supports_range, total_size);
        cfg.save_path = std::env::temp_dir()
            .join(format!("pdm_engine_{}_{}.bin", name, std::process::id()))
            .to_str()
            .unwrap()
            .to_string();
        cfg
    }

    /// Hooks that record which callbacks fired.
    fn recording_hooks() -> (EngineHooks, Arc<AtomicBool>, Arc<AtomicBool>) {
        let saved = Arc::new(AtomicBool::new(false));
        let invalidated = Arc::new(AtomicBool::new(false));
        let saved_c = saved.clone();
        let invalidated_c = invalidated.clone();
        let hooks = EngineHooks {
            save_resume_state: Box::new(move |_, _| {
                saved_c.store(true, Ordering::Relaxed);
            }),
            invalidate_for_restart: Box::new(move |id| {
                invalidated_c.store(true, Ordering::Relaxed);
                let _ = id;
            }),
        };
        (hooks, saved, invalidated)
    }

    #[tokio::test]
    async fn test_retry_exhaustion_saves_progress_and_does_not_degrade() {
        // Server that accepts and immediately drops every connection: all
        // tasks fail fatally, retries (0) exhaust at once.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => drop(stream),
                    Err(_) => return,
                }
            }
        });
        let url = format!("http://127.0.0.1:{}/x.bin", addr.port());

        let mut cfg = test_config_at("exhaust", &url, true, 8192);
        cfg.max_retries = 0;
        cfg.connections = 1;
        let save_path = cfg.save_path.clone();

        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let (hooks, saved, invalidated) = recording_hooks();

        let result = run_download(
            cfg,
            pool,
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            Arc::new(AtomicBool::new(false)),
            hooks,
        )
        .await;

        assert!(
            matches!(result, Err(PdmError::RetriesExhausted(_))),
            "expected RetriesExhausted, got {:?}",
            result
        );
        assert!(
            saved.load(Ordering::Relaxed),
            "abort must save a resume snapshot"
        );
        assert!(
            !invalidated.load(Ordering::Relaxed),
            "retry exhaustion must NOT degrade/invalidate — progress stays resumable"
        );

        let _ = std::fs::remove_file(&save_path);
    }

    /// Server that honors Range only from offset 0; any offset>0 request gets
    /// HTTP 200 + the full file (a server that stopped honoring ranges).
    async fn spawn_range_lossy_server(file_data: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(conn) => conn,
                    Err(_) => return,
                };
                let mut buf = vec![0u8; 4096];
                let mut total = Vec::new();
                loop {
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    total.extend_from_slice(&buf[..n]);
                    if total.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let req = String::from_utf8_lossy(&total);
                let range = req.lines().find(|l| l.starts_with("Range:")).map(|l| {
                    let spec = l.split("bytes=").nth(1).unwrap_or("0-");
                    let start = spec
                        .split('-')
                        .next()
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .unwrap_or(0);
                    let end = spec
                        .split('-')
                        .nth(1)
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .unwrap_or(file_data.len() as u64 - 1);
                    (start, end)
                });
                match range {
                    Some((0, end)) => {
                        let body = &file_data[0..=(end as usize).min(file_data.len() - 1)];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\n\r\n",
                            end, file_data.len(), body.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    }
                    _ => {
                        // offset>0 or no Range: pretend ranges don't exist
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                            file_data.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&file_data).await;
                    }
                }
            }
        });

        format!("http://127.0.0.1:{}", addr.port())
    }

    #[tokio::test]
    async fn test_range_lost_degrades_to_single_with_invalidation_first() {
        // 8MB → two 4MB tasks; the offset-4MB task gets HTTP 200 → RangeLost.
        let file_data: Vec<u8> = (0..8 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
        let server_url = spawn_range_lossy_server(file_data.clone()).await;
        let url = format!("{}/test-rangelost.bin", server_url);

        let cfg = test_config_at("rangelost", &url, true, file_data.len() as u64);
        let save_path = cfg.save_path.clone();
        let download_id = cfg.id;

        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let (hooks, _saved, invalidated) = recording_hooks();

        let result = run_download(
            cfg,
            pool,
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            Arc::new(AtomicBool::new(false)),
            hooks,
        )
        .await;

        assert!(
            result.is_ok(),
            "degrade to single should complete: {:?}",
            result.err()
        );
        assert!(
            invalidated.load(Ordering::Relaxed),
            "degrade must invalidate progress records before truncating"
        );
        let written = std::fs::read(&save_path).expect("final file missing");
        assert_eq!(written.len(), file_data.len());
        assert_eq!(
            written, file_data,
            "degraded download must produce intact content"
        );
        assert!(
            !std::path::Path::new(&file_io::temp_path(download_id)).exists(),
            "temp file must be renamed away on completion"
        );

        let _ = std::fs::remove_file(&save_path);
    }

    #[tokio::test]
    async fn test_single_short_body_stays_incomplete() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = vec![b'x'; 60];
            let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        });
        let url = format!("http://127.0.0.1:{}/short.bin", addr.port());
        let cfg = test_config_at("short", &url, false, 100);
        let save_path = cfg.save_path.clone();
        let id = cfg.id;
        let pool = Arc::new(NetworkPool::new(false));
        let (tx, _rx) = mpsc::unbounded_channel();
        let result = run_download(
            cfg,
            pool,
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            Arc::new(AtomicBool::new(false)),
            test_hooks(),
        )
        .await;
        assert!(
            matches!(result, Err(PdmError::Incomplete(_))),
            "short body must not complete: {:?}",
            result
        );
        assert!(
            !std::path::Path::new(&save_path).exists(),
            "final file must not exist"
        );
        assert!(
            std::path::Path::new(&file_io::temp_path(id)).exists(),
            ".pdm must be kept"
        );
        let _ = std::fs::remove_file(file_io::temp_path(id));
    }

    /// Every report the engine sent.
    fn drain(rx: &mut mpsc::UnboundedReceiver<Event>) -> Vec<EventKind> {
        let mut reports = Vec::new();
        while let Ok(event) = rx.try_recv() {
            reports.push(event.kind);
        }
        reports
    }

    #[tokio::test]
    async fn test_single_retries_a_dropped_connection_and_completes() {
        let file_data: Vec<u8> = (0..64 * 1024u32).map(|i| (i % 251) as u8).collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = file_data.clone();
        tokio::spawn(async move {
            // The first connection is closed without an answer.
            if let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = read_http_headers(&mut stream).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });
        let url = format!("http://127.0.0.1:{}/flaky.bin", addr.port());

        let mut cfg = test_config_at("single_retry", &url, false, file_data.len() as u64);
        cfg.max_retries = 2;
        let save_path = cfg.save_path.clone();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let result = run_download(
            cfg,
            Arc::new(NetworkPool::new(false)),
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            Arc::new(AtomicBool::new(false)),
            test_hooks(),
        )
        .await;

        assert!(result.is_ok(), "single did not retry: {:?}", result.err());
        assert_eq!(std::fs::read(&save_path).unwrap(), file_data);
        let reports = drain(&mut rx);
        assert!(
            reports.contains(&EventKind::PhaseChanged(Phase::Retrying)),
            "the retry was never reported: {reports:?}"
        );
        let _ = std::fs::remove_file(&save_path);
    }

    /// A resume whose Range the server ignores (a 200) is truncated and
    /// rewritten from byte 0. Pausing before a byte arrives must not persist
    /// the offset that was asked for: those bytes are no longer on disk.
    #[tokio::test]
    async fn a_paused_restart_does_not_claim_the_truncated_bytes() {
        let total = 4000u64;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = read_http_headers(&mut stream).await;
                    // 200 to a Range request, then silence: no byte is ever sent.
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.flush().await;
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                });
            }
        });
        let url = format!("http://127.0.0.1:{}/resume.bin", addr.port());

        let mut cfg = test_config_at("restart_pause", &url, false, total);
        cfg.is_resume = true;
        cfg.downloaded = 2000;
        let id = cfg.id;
        // What a previous run left on disk, at the resume offset.
        let pdm_path = file_io::temp_path(id);
        std::fs::create_dir_all(std::path::Path::new(&pdm_path).parent().unwrap()).unwrap();
        std::fs::write(&pdm_path, vec![7u8; 2000]).unwrap();

        let saved: Arc<std::sync::Mutex<Option<DownloadState>>> =
            Arc::new(std::sync::Mutex::new(None));
        let recorder = saved.clone();
        let hooks = EngineHooks {
            save_resume_state: Box::new(move |_, state: &DownloadState| {
                *recorder.lock().unwrap() = Some(state.clone());
            }),
            invalidate_for_restart: Box::new(|_| {}),
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let stopper = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            stopper.store(true, Ordering::Relaxed);
        });

        let (tx, _rx) = mpsc::unbounded_channel();
        let result = run_download(
            cfg,
            Arc::new(NetworkPool::new(false)),
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            cancel,
            hooks,
        )
        .await;

        assert!(
            matches!(result, Err(PdmError::Cancelled)),
            "pause was not reported: {result:?}"
        );
        assert_eq!(
            std::fs::metadata(&pdm_path).unwrap().len(),
            0,
            "the restart did not truncate"
        );
        let claimed = saved
            .lock()
            .unwrap()
            .as_ref()
            .map(|state| state.downloaded)
            .unwrap_or(0);
        assert_eq!(claimed, 0, "a restart that wrote nothing is not progress");
        let _ = std::fs::remove_file(&pdm_path);
    }

    /// One media playlist and its segments on one port. The segment at
    /// `flaky` answers 503 the first time it is asked for.
    async fn spawn_hls_server(segments: Vec<Vec<u8>>, flaky: usize) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let failed_once = Arc::new(AtomicBool::new(false));
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let segments = segments.clone();
                let failed_once = failed_once.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_headers(&mut stream).await else {
                        return;
                    };
                    let path = req.split_whitespace().nth(1).unwrap_or("");
                    let (status, body) = if path == "/media.m3u8" {
                        let mut list = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:4\n");
                        for i in 0..segments.len() {
                            list.push_str(&format!("#EXTINF:4.0,\nseg{i}.ts\n"));
                        }
                        list.push_str("#EXT-X-ENDLIST\n");
                        ("200 OK", list.into_bytes())
                    } else {
                        let index: usize = path
                            .trim_start_matches("/seg")
                            .trim_end_matches(".ts")
                            .parse()
                            .unwrap();
                        if index == flaky && !failed_once.swap(true, Ordering::Relaxed) {
                            ("503 Service Unavailable", Vec::new())
                        } else {
                            ("200 OK", segments[index].clone())
                        }
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        format!("http://127.0.0.1:{}/media.m3u8", addr.port())
    }

    #[tokio::test]
    async fn test_hls_retries_a_segment_and_merges_them_in_order() {
        let segments: Vec<Vec<u8>> = (0..5u8).map(|i| vec![i; 1000 + i as usize]).collect();
        let url = spawn_hls_server(segments.clone(), 2).await;

        let mut cfg = test_config_at("hls", &url, false, 0);
        cfg.is_hls = true;
        cfg.max_retries = 2;
        let save_path = cfg.save_path.clone();
        let id = cfg.id;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let result = run_download(
            cfg,
            Arc::new(NetworkPool::new(false)),
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            Arc::new(AtomicBool::new(false)),
            test_hooks(),
        )
        .await;

        assert!(result.is_ok(), "hls failed: {:?}", result.err());
        assert_eq!(std::fs::read(&save_path).unwrap(), segments.concat());
        assert!(!file_io::hls_part_dir(id).exists());
        assert!(!std::path::Path::new(&file_io::temp_path(id)).exists());
        let reports = drain(&mut rx);
        assert!(
            reports.contains(&EventKind::SegmentProgress {
                done: 5,
                total: 5,
                phase: Phase::Merging,
            }),
            "merging was never reported: {reports:?}"
        );
        let _ = std::fs::remove_file(&save_path);
    }

    #[tokio::test]
    async fn test_hls_byterange_segments_and_init_map_merge_exact_bytes() {
        let media_blob: Vec<u8> = (0..16_384u32).map(|i| ((i * 13 + 5) % 251) as u8).collect();
        let blob_srv = media_blob.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let blob = blob_srv.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_headers(&mut stream).await else {
                        return;
                    };
                    let path = req.split_whitespace().nth(1).unwrap_or("");
                    if path == "/br.m3u8" {
                        let body = "#EXTM3U\n\
#EXT-X-VERSION:7\n\
#EXT-X-TARGETDURATION:4\n\
#EXT-X-MAP:URI=\"media.mp4\",BYTERANGE=\"512@1000\"\n\
#EXTINF:4.0,\n\
#EXT-X-BYTERANGE:2048@4000\n\
media.mp4\n\
#EXTINF:4.0,\n\
#EXT-X-BYTERANGE:1500\n\
media.mp4\n\
#EXT-X-ENDLIST\n";
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(body.as_bytes()).await;
                    } else if let Some((start, end)) = first_range(&req) {
                        let end = end
                            .unwrap_or(blob.len() as u64 - 1)
                            .min(blob.len() as u64 - 1);
                        let slice = &blob[start as usize..=end as usize];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            blob.len(),
                            slice.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(slice).await;
                    }
                });
            }
        });

        let url = format!("http://127.0.0.1:{}/br.m3u8", addr.port());
        let mut cfg = test_config_at("hls_br", &url, false, 0);
        cfg.is_hls = true;
        cfg.max_retries = 1;
        let save_path = cfg.save_path.clone();
        let (tx, _rx) = mpsc::unbounded_channel();
        let result = run_download(
            cfg,
            Arc::new(NetworkPool::new(false)),
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            Arc::new(AtomicBool::new(false)),
            test_hooks(),
        )
        .await;
        assert!(result.is_ok(), "HLS byterange failed: {:?}", result.err());

        let mut expected = Vec::new();
        expected.extend_from_slice(&media_blob[1000..1512]);
        expected.extend_from_slice(&media_blob[4000..6048]);
        expected.extend_from_slice(&media_blob[6048..7548]);
        assert_eq!(std::fs::read(&save_path).unwrap(), expected);
        let _ = std::fs::remove_file(&save_path);
    }

    #[tokio::test]
    async fn single_saves_progress_when_fetch_fails_after_partial_write() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            // First request sends 2000 of 8000 bytes then drops; second returns 503.
            if let Ok((mut stream, _)) = listener.accept().await {
                let _ = read_http_headers(&mut stream).await;
                let head = "HTTP/1.1 200 OK\r\nContent-Length: 8000\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&vec![0x42u8; 2000]).await;
                let _ = stream.flush().await;
            }
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = read_http_headers(&mut stream).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        });

        let url = format!("http://127.0.0.1:{}/fail_partial.bin", addr.port());
        let mut cfg = test_config_at("single_fail_save", &url, false, 8000);
        cfg.max_retries = 0;
        let id = cfg.id;
        let saved: Arc<std::sync::Mutex<Option<DownloadState>>> =
            Arc::new(std::sync::Mutex::new(None));
        let recorder = saved.clone();
        let hooks = EngineHooks {
            save_resume_state: Box::new(move |_, state| {
                *recorder.lock().unwrap() = Some(state.clone());
            }),
            invalidate_for_restart: Box::new(|_| {}),
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let result = run_download(
            cfg,
            Arc::new(NetworkPool::new(false)),
            tx,
            Arc::new(MultiLimiter::new(0, 0)),
            Arc::new(AtomicBool::new(false)),
            hooks,
        )
        .await;
        assert!(result.is_err());
        let snap = saved
            .lock()
            .unwrap()
            .clone()
            .expect("single failure after partial write must save resume progress");
        assert_eq!(snap.downloaded, 2000);
        file_io::remove_temp(id);
    }
}
