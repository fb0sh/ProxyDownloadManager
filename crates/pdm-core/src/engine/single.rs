use crate::engine::file_io::{self, length_shortfall};
use crate::engine::transfer::{Fetched, Transfer, TransferBuffers, Want};
use crate::network::limiter::MultiLimiter;
use crate::network::pool::NetworkPool;
use crate::network::protocol::PerfStats;
use crate::types::{EngineConfig, Event, EventKind, PdmError, PdmResult, Phase, Task};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;

/// Throttle progress emissions to at most once every 250ms (plus first & final emit).
const PROGRESS_THROTTLE_MS: u64 = 250;

pub struct SingleDownloader {
    pool: Arc<NetworkPool>,
    event_tx: mpsc::UnboundedSender<Event>,
}

impl SingleDownloader {
    pub fn new(pool: Arc<NetworkPool>, event_tx: mpsc::UnboundedSender<Event>) -> Self {
        Self { pool, event_tx }
    }

    pub async fn download(
        &self,
        cfg: &EngineConfig,
        limiter: Arc<MultiLimiter>,
        cancel: Arc<AtomicBool>,
        on_resume: &crate::engine::OnResumeState,
    ) -> PdmResult<()> {
        log::info!("[ProxyDM] single id={} url={}", cfg.id, cfg.url);
        let client = self
            .pool
            .get_client(if cfg.proxy_url.is_empty() {
                None
            } else {
                Some(&cfg.proxy_url)
            })
            .map_err(|e| PdmError::ClientBuild(e.to_string()))?;
        let perf = Arc::new(PerfStats::new(cfg.id));
        let transfer = Transfer::new(client, cfg, limiter, cancel.clone(), perf.clone());

        let download_id = cfg.id;
        let save_path_for_open = cfg.save_path.clone();
        let (file, on_disk) = tokio::task::spawn_blocking(move || {
            file_io::migrate_legacy_temp(download_id, &save_path_for_open);
            let pdm_path = file_io::temp_path(download_id);
            if let Some(parent) = std::path::Path::new(&pdm_path).parent() {
                std::fs::create_dir_all(parent).map_err(|e| PdmError::Io(e.to_string()))?;
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .read(true)
                .open(&pdm_path)
                .map_err(|e| PdmError::Io(e.to_string()))?;
            let on_disk = file.metadata().map(|m| m.len()).unwrap_or(0);
            Ok::<_, PdmError>((Arc::new(file), on_disk))
        })
        .await
        .map_err(|e| PdmError::Io(e.to_string()))??;

        // Ask for the tail only when the bytes before it are on disk. A
        // server that ignores the Range sends everything, and the transfer
        // then replaces the file from byte 0.
        let resume_from = if cfg.is_resume { cfg.downloaded } else { 0 };
        let want = if resume_from > 0 && on_disk >= resume_from {
            Want::Range(Task {
                offset: resume_from,
                length: 0,
            })
        } else {
            Want::Whole
        };

        // This engine writes front to back, so the end of the last write is
        // the byte count; it drops back when a broken body starts over.
        let written = AtomicU64::new(match &want {
            Want::Range(task) => task.offset,
            Want::Whole => 0,
        });
        let started = Instant::now();
        // `u64::MAX` means no progress has been emitted yet (forces first write to emit).
        let last_emit_ms = AtomicU64::new(u64::MAX);
        let report = |total: u64| {
            let _ = self.event_tx.send(Event {
                kind: EventKind::DownloadProgress {
                    downloaded: total,
                    parts: vec![total],
                    reset_to_single: true,
                },
                download_id: cfg.id,
            });
        };
        let on_write = |offset: u64, len: u64| {
            let total = offset + len;
            written.store(total, Ordering::Relaxed);
            // Idempotent: reports the first byte that reached the file.
            perf.note_progress();
            let now_ms = started.elapsed().as_millis() as u64;
            let prev = last_emit_ms.load(Ordering::Relaxed);
            if prev == u64::MAX || now_ms.saturating_sub(prev) >= PROGRESS_THROTTLE_MS {
                last_emit_ms.store(now_ms, Ordering::Relaxed);
                report(total);
            }
        };
        let on_phase = |phase: Phase| {
            let _ = self.event_tx.send(Event {
                kind: EventKind::PhaseChanged(phase),
                download_id: cfg.id,
            });
        };

        let mut buffers = TransferBuffers::new();
        let outcome = transfer
            .fetch_buffered(
                &cfg.url,
                &file,
                want,
                cfg.total_size,
                &mut buffers,
                &on_write,
                &on_phase,
            )
            .await;
        // A 200 answer to a resume Range makes the transfer rewrite the file
        // from byte 0. Bytes the file no longer holds are not progress, so what
        // is left after a stop is what is on disk, not the offset that was
        // asked for.
        let disk_len = {
            let f = Arc::clone(&file);
            tokio::task::spawn_blocking(move || f.metadata().map(|m| m.len()).unwrap_or(0))
                .await
                .unwrap_or(0)
        };
        let total = written.load(Ordering::Relaxed).min(disk_len);

        let save_progress = |written: u64| {
            let remaining = cfg.total_size.saturating_sub(written);
            if written > 0 && (cfg.total_size == 0 || remaining > 0) {
                let saved = crate::types::DownloadState {
                    url: cfg.url.clone(),
                    id: cfg.id,
                    file_name: cfg.file_name.clone(),
                    save_path: cfg.save_path.clone(),
                    total_size: cfg.total_size,
                    downloaded: written,
                    tasks: vec![Task {
                        offset: written,
                        length: remaining,
                    }],
                    proxy_name: cfg.proxy_name.clone(),
                    workers: 1,
                };
                on_resume(cfg.id, &saved);
            }
        };

        match outcome {
            Fetched::Complete => {}
            Fetched::Stopped => {
                if total > 0 {
                    report(total);
                }
                save_progress(total);
                return Err(PdmError::Cancelled);
            }
            // A 206 that is not the tail that was asked for.
            Fetched::RangeLost => {
                log::warn!(
                    "[ProxyDM] single id={} resume range rejected at {}",
                    cfg.id,
                    resume_from
                );
                return Err(PdmError::Incomplete(format!(
                    "resume rejected at offset {resume_from}"
                )));
            }
            Fetched::Failed(error) => {
                if total > 0 {
                    report(total);
                }
                save_progress(total);
                return Err(error);
            }
        }

        {
            let f = Arc::clone(&file);
            tokio::task::spawn_blocking(move || f.sync_all())
                .await
                .map_err(|e| PdmError::Io(e.to_string()))?
                .map_err(|e| PdmError::Io(e.to_string()))?;
        }
        drop(file);

        if cancel.load(Ordering::Relaxed) {
            if total > 0 {
                report(total);
            }
            save_progress(total);
            return Err(PdmError::Cancelled);
        }

        if let Some(missing) = length_shortfall(total, cfg.total_size) {
            log::error!(
                "[ProxyDM] single id={} incomplete, missing {missing} bytes",
                cfg.id
            );
            save_progress(total);
            return Err(PdmError::Incomplete(format!(
                "{total}/{} bytes",
                cfg.total_size
            )));
        }

        file_io::finalize_file(cfg.id, &cfg.save_path)
            .await
            .map_err(PdmError::Io)?;

        log::info!("[ProxyDM] single id={} done total={} bytes", cfg.id, total);

        report(total);

        let _ = self.event_tx.send(Event {
            kind: EventKind::DownloadCompleted,
            download_id: cfg.id,
        });

        Ok(())
    }
}
