use crate::engine::EngineHooks;
use crate::event_bus::{CoreEvent, EventBus};
use crate::logger::Logger;
use crate::services::settings_service::SettingsService;
use crate::state::ledger::ProgressLedger;
use crate::types::engine_config::item_is_hls;
use crate::types::*;
use crate::worker::{Admission, PendingPatch, WorkerPool};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct DownloadManager {
    ledger: Arc<ProgressLedger>,
    pub(crate) worker_pool: WorkerPool,
    logger: Mutex<Logger>,
    pub(crate) settings: Arc<SettingsService>,
    bus: Arc<EventBus>,
    probe_cache: crate::probe::ProbeCache,
    /// Serializes duplicate check + conflict-policy path reservation + DB insert
    /// so concurrent starts never claim the same `save_path`.
    reserve_lock: Mutex<()>,
}

impl DownloadManager {
    pub fn new(
        ledger: Arc<ProgressLedger>,
        worker_pool: WorkerPool,
        logger: Logger,
        settings: Arc<SettingsService>,
        bus: Arc<EventBus>,
    ) -> Self {
        Self {
            ledger,
            worker_pool,
            logger: Mutex::new(logger),
            settings,
            bus,
            probe_cache: crate::probe::ProbeCache::new(),
            reserve_lock: Mutex::new(()),
        }
    }

    pub fn log_info(&self, msg: &str) {
        if let Ok(l) = self.logger.lock() {
            l.info(msg);
        }
    }

    pub fn log_warn(&self, msg: &str) {
        if let Ok(l) = self.logger.lock() {
            l.warn(msg);
        }
    }

    fn make_hooks(&self) -> EngineHooks {
        let save_ledger = self.ledger.clone();
        let invalidate_ledger = self.ledger.clone();
        EngineHooks {
            save_resume_state: Box::new(move |id, state| {
                save_ledger.save_resume_state(id, state);
            }),
            invalidate_for_restart: Box::new(move |id| {
                invalidate_ledger.invalidate_for_restart(id);
            }),
        }
    }

    pub fn clear_client_pool(&self) {
        self.worker_pool.clear_clients();
    }

    pub fn set_danger_accept_invalid_certs(&self, accept: bool) {
        self.worker_pool.set_danger_accept_invalid_certs(accept);
    }

    /// Handle one engine report: the ledger records it, then the frontend is
    /// told. State first: the frontend refetches on these events, and the
    /// refetch must see what the report changed.
    pub fn handle_event(&self, event: Event) {
        let id = event.download_id;
        self.ledger.apply(id, &event.kind);

        let ui_event = match event.kind {
            EventKind::DownloadStarted => {
                self.log_info(&format!("Event: DownloadStarted id={}", id));
                CoreEvent::DownloadStarted(id)
            }
            EventKind::DownloadCompleted => {
                let meta = self.ledger.get_url_and_filename(id).ok().flatten();
                let url_info = meta
                    .as_ref()
                    .map(|(url, _)| format!(" url={}", url))
                    .unwrap_or_default();
                self.log_info(&format!("Event: DownloadCompleted id={}{}", id, url_info));
                let file_name = meta.map(|(_, name)| name).unwrap_or_default();
                CoreEvent::DownloadCompleted { id, file_name }
            }
            EventKind::DownloadErrored(error) => {
                let url = self
                    .ledger
                    .get_url_and_filename(id)
                    .ok()
                    .flatten()
                    .map(|(url, _)| url)
                    .unwrap_or_default();
                self.log_info(&format!(
                    "Event: DownloadErrored id={} url={} err={}",
                    id, url, error
                ));
                CoreEvent::DownloadError {
                    id,
                    url,
                    message: error.to_string(),
                }
            }
            // Hot path: skip SQLite SELECT and log writes on high-frequency progress/phase events.
            EventKind::DownloadProgress {
                downloaded,
                parts,
                reset_to_single,
            } => CoreEvent::DownloadProgress {
                id,
                downloaded,
                parts,
                reset_to_single,
            },
            EventKind::SegmentProgress { done, total, phase } => CoreEvent::SegmentProgress {
                id,
                done,
                total,
                phase,
            },
            EventKind::PhaseChanged(phase) => CoreEvent::PhaseChanged { id, phase },
        };
        self.bus.emit(ui_event);
    }

    /// Start a new download.
    pub async fn start_download(
        &self,
        url: String,
        filename: String,
        save_path: String,
        proxy_name: String,
        connections: u32,
        headers: std::collections::HashMap<String, String>,
        rate_limit_bps: u64,
        start_paused: bool,
    ) -> PdmResult<u64> {
        self.log_info(&format!("Download start url={} proxy={}", url, proxy_name));
        self.execute_download(DownloadSpec {
            url,
            file_name: filename,
            save_path,
            proxy_name,
            connections,
            headers,
            rate_limit_bps,
            start_paused,
        })
        .await
    }

    /// Redownload an existing download with a new ID.
    pub async fn redownload_download(&self, id: u64) -> PdmResult<u64> {
        let existing = self
            .ledger
            .get_item(id)?
            .ok_or_else(|| format!("Download {} not found", id))?;
        self.log_info(&format!("Redownload start id={} url={}", id, existing.url));
        // save_path on the item is the full file path; the pipeline expects a
        // directory (passing the file path nested a second copy inside it).
        let save_dir = std::path::Path::new(&existing.save_path)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        self.execute_download(DownloadSpec {
            url: existing.url,
            file_name: existing.file_name,
            save_path: save_dir,
            proxy_name: existing.proxy_name,
            connections: existing.connections,
            headers: existing.headers,
            rate_limit_bps: existing.rate_limit_bps,
            start_paused: false,
        })
        .await
    }

    /// Pause a download: cancel workers → persist state → emit event.
    pub async fn pause_download(&self, id: u64) -> PdmResult<()> {
        self.log_info(&format!("Pause id={}", id));
        self.worker_pool.cancel_and_wait(id).await;
        self.ledger.on_paused(id)?;
        self.bus.emit(CoreEvent::DownloadPaused(id));
        Ok(())
    }

    /// Resume a paused download: the ledger reconciles progress and returns a
    /// complete plan; nothing is patched afterwards.
    pub async fn resume_download(&self, id: u64) -> PdmResult<()> {
        self.log_info(&format!("Resume id={}", id));

        let plan = self.ledger.begin_resume(id)?;
        log::info!(
            "[ProxyDM] resume id={} tasks={} downloaded={}/{}",
            id,
            plan.tasks.len(),
            plan.downloaded,
            plan.item.total_size
        );

        // Fully downloaded but never finalized (pause landed right after the
        // last task): finish it here instead of letting the engine error on an
        // empty task list and degrade into a full re-download.
        if plan.tasks.is_empty()
            && plan.item.total_size > 0
            && plan.downloaded >= plan.item.total_size
        {
            let save_path = plan.item.save_path.clone();
            let file_name = plan.item.file_name.clone();
            let expected_size = plan.item.total_size;
            crate::engine::file_io::migrate_legacy_temp(id, &save_path);
            let temp = crate::engine::file_io::temp_path(id);
            if let Ok(meta) = std::fs::metadata(&temp) {
                if meta.len() >= expected_size {
                    match crate::engine::file_io::finalize_file(id, &save_path).await {
                        Ok(()) => {
                            self.ledger.on_completed(id);
                            self.bus
                                .emit(CoreEvent::DownloadCompleted { id, file_name });
                            return Ok(());
                        }
                        Err(e) => {
                            let _ = self.ledger.on_paused(id);
                            return Err(PdmError::Io(e));
                        }
                    }
                }
                let _ = self.ledger.on_paused(id);
                return Err(PdmError::Incomplete(format!(
                    "partial file truncated on disk: {}/{} bytes",
                    meta.len(),
                    expected_size
                )));
            }
            if let Ok(meta) = std::fs::metadata(&save_path) {
                if meta.len() == expected_size {
                    self.ledger.on_completed(id);
                    self.bus
                        .emit(CoreEvent::DownloadCompleted { id, file_name });
                    return Ok(());
                }
            }
            let _ = self.ledger.on_paused(id);
            return Err(PdmError::Io(format!(
                "partial file missing for download {id}"
            )));
        }

        let settings = self.settings.get();
        let proxy_url = self
            .settings
            .resolve_proxy_url(&plan.item.proxy_name)
            .unwrap_or_default();
        let cfg = plan.into_engine_config(
            &proxy_url,
            &settings.user_agent,
            settings.global_rate_limit,
            settings.max_retries,
        );

        match self
            .worker_pool
            .add_with_id(cfg, id, self.make_hooks())
            .await
        {
            Ok(Admission::Started) => {}
            Ok(Admission::Queued) => {
                // All slots busy: the row waits as Queued and starts on its own.
                self.ledger.mark_queued(id);
            }
            Err(e) => {
                // No worker was spawned — roll the row back to Paused, or the
                // begin_resume status guard would reject every retry.
                let _ = self.ledger.on_paused(id);
                return Err(e);
            }
        }
        self.bus.emit(CoreEvent::DownloadResumed(id));
        Ok(())
    }

    /// Delete a download: cancel → delete DB/gob → optionally delete files.
    pub async fn delete_download(&self, id: u64, delete_file: bool) -> PdmResult<()> {
        self.log_info(&format!("Delete id={} delete_file={}", id, delete_file));

        let save_path = if delete_file {
            self.ledger
                .get_item(id)
                .ok()
                .flatten()
                .map(|item| item.save_path)
        } else {
            None
        };

        self.worker_pool.cancel_and_wait(id).await;
        self.ledger.on_deleted(id)?;
        crate::engine::file_io::remove_temp(id);
        if let Some(path) = save_path {
            let _ = std::fs::remove_file(path);
        }
        self.bus.emit(CoreEvent::DownloadDeleted(id));
        Ok(())
    }

    /// Cancel a download without deleting records.
    pub async fn cancel_download(&self, id: u64) {
        let was_queued = self
            .ledger
            .get_item(id)
            .ok()
            .flatten()
            .map(|item| matches!(item.status, DownloadStatus::Queued))
            .unwrap_or(false);
        self.worker_pool.cancel(id).await;
        if was_queued {
            let _ = self.ledger.on_paused(id);
        }
        self.bus.emit(CoreEvent::DownloadCancelled(id));
    }

    pub async fn probe_url(
        &self,
        url: String,
        headers: std::collections::HashMap<String, String>,
        proxy_name: String,
    ) -> PdmResult<ProbeInfo> {
        let pool = self.worker_pool.pool_ref();
        let headers = crate::headers::filter_headers(&headers);
        let settings = self.settings.get();
        let proxy_url = self.settings.resolve_proxy_url(&proxy_name);
        let default_url = self.settings.resolve_proxy_url(&settings.default_proxy);
        let fallback = if proxy_url != default_url {
            default_url.as_deref()
        } else {
            None
        };
        let user_agents = self.settings.build_user_agents();
        let result = crate::probe::cached_probe(
            &self.probe_cache,
            &url,
            &headers,
            proxy_url.as_deref(),
            fallback,
            pool.as_ref(),
            &user_agents,
        )
        .await?;
        let suggested = crate::engine::chunk::compute_connection_count(
            result.file_size,
            0,
            settings.max_connections,
        );
        let mut info = ProbeInfo {
            url: url.clone(),
            final_url: result.final_url,
            file_name: result.file_name,
            file_size: result.file_size,
            content_type: result.content_type.clone(),
            supports_range: result.supports_range,
            etag: result.etag,
            last_modified: result.last_modified,
            suggested_connections: suggested,
            is_hls: result.is_hls,
            hls_variants: vec![],
        };
        if result.is_hls {
            let raw_probe_name = info.file_name.clone();
            info.file_name = normalize_hls_filename(&raw_probe_name, false);
            let ua = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
                .map(|(_, v)| v.as_str())
                .unwrap_or(&settings.user_agent);
            let playlist_headers =
                crate::headers::strip_cross_origin_credentials(&headers, &url, &info.final_url);
            if let Ok(text) = crate::engine::hls::fetch_text(
                info.final_url.as_str(),
                &playlist_headers,
                proxy_url.as_deref(),
                pool.as_ref(),
                ua,
            )
            .await
            {
                if let Ok(p) = crate::engine::hls::parse_playlist(&text, &info.final_url) {
                    let is_fmp4 = p.init_map.as_ref().is_some_and(|m| {
                        let u = m.uri.to_ascii_lowercase();
                        u.contains(".mp4") || u.contains(".m4s")
                    });
                    if is_fmp4 {
                        info.file_name = normalize_hls_filename(&raw_probe_name, true);
                    }
                    info.hls_variants = p.variants;
                    if p.drm {
                        return Err(PdmError::Unsupported(
                            "DRM-protected HLS is not supported".into(),
                        ));
                    }
                }
            }
        }
        Ok(info)
    }

    pub async fn set_runtime_connections(&self, id: u64, connections: u32) -> PdmResult<()> {
        let item = self.ledger.get_item(id)?.ok_or(PdmError::NotFound(id))?;
        let caps = runtime_control_capabilities(&item.status, item.resumable, item_is_hls(&item));
        if !caps.connections {
            return Err(PdmError::Unsupported(
                "connections cannot be changed in this state".into(),
            ));
        }
        let settings = self.settings.get();
        let applied = crate::engine::chunk::compute_connection_count(
            item.total_size,
            connections,
            settings.max_connections,
        );
        // 0 stays Auto only when settings is also Auto. A settings default is
        // a concrete count, so this task does not keep size-detecting.
        let stored = if connections == 0 && settings.max_connections == 0 {
            0
        } else {
            applied
        };
        let previous = item.connections;
        self.ledger.update_connections(id, stored)?;
        if item.status.is_live() {
            // Auto means the engine keeps adapting; an explicit count means the
            // engine stops adapting and holds exactly what the user picked.
            let applied_ok = if stored == 0 {
                self.worker_pool.set_auto(id).await
            } else {
                self.worker_pool.set_connections(id, applied).await
            };
            if !applied_ok {
                let _ = self.ledger.update_connections(id, previous);
                return Err(PdmError::Other(
                    "download is not running, connections were not changed".into(),
                ));
            }
        } else if matches!(item.status, DownloadStatus::Queued) {
            if !self
                .worker_pool
                .configure_pending(
                    id,
                    PendingPatch {
                        connections: Some(stored),
                        ..PendingPatch::default()
                    },
                )
                .await
            {
                let _ = self.ledger.update_connections(id, previous);
                return Err(PdmError::Other(
                    "download is no longer queued, connections were not changed".into(),
                ));
            }
        }
        Ok(())
    }

    /// Change the proxy the download will use.
    /// An active resumable HTTP download is paused, the name is stored, then
    /// the same id resumes so the new client is built from that name. A failed
    /// resume leaves the row paused with its temp file and progress intact.
    pub async fn switch_download_proxy(&self, id: u64, proxy_name: String) -> PdmResult<()> {
        let item = self.ledger.get_item(id)?.ok_or(PdmError::NotFound(id))?;
        let caps = runtime_control_capabilities(&item.status, item.resumable, item_is_hls(&item));
        if !caps.proxy {
            return Err(PdmError::Unsupported(
                "proxy cannot be changed in this state".into(),
            ));
        }
        if item.status.is_live() {
            self.pause_download(id).await?;
            let after = self.ledger.get_item(id)?.ok_or(PdmError::NotFound(id))?;
            if !matches!(after.status, DownloadStatus::Paused) {
                return Err(PdmError::Other(
                    "download could not be paused to switch proxy".into(),
                ));
            }
            self.ledger.update_proxy_name(id, proxy_name)?;
            return self.resume_download(id).await;
        }
        if matches!(item.status, DownloadStatus::Paused) {
            return self.ledger.update_proxy_name(id, proxy_name);
        }
        if matches!(item.status, DownloadStatus::Queued) {
            let previous = item.proxy_name.clone();
            self.ledger.update_proxy_name(id, proxy_name.clone())?;
            let url = self
                .settings
                .resolve_proxy_url(&proxy_name)
                .unwrap_or_default();
            if !self
                .worker_pool
                .configure_pending(
                    id,
                    PendingPatch {
                        proxy_url: Some(url),
                        proxy_name: Some(proxy_name),
                        ..PendingPatch::default()
                    },
                )
                .await
            {
                let _ = self.ledger.update_proxy_name(id, previous);
                return Err(PdmError::Other(
                    "download is no longer queued, proxy was not changed".into(),
                ));
            }
            return Ok(());
        }
        Err(PdmError::Unsupported(
            "proxy cannot be changed in this state".into(),
        ))
    }

    pub async fn set_runtime_rate_limit(&self, id: u64, rate_limit_bps: u64) -> PdmResult<()> {
        let item = self.ledger.get_item(id)?.ok_or(PdmError::NotFound(id))?;
        let caps = runtime_control_capabilities(&item.status, item.resumable, item_is_hls(&item));
        if !caps.rate_limit {
            return Err(PdmError::Unsupported(
                "rate limit cannot be changed in this state".into(),
            ));
        }
        let previous = item.rate_limit_bps;
        self.ledger.update_rate_limit(id, rate_limit_bps)?;
        if item.status.is_live() {
            if !self
                .worker_pool
                .set_download_rate_limit(id, rate_limit_bps)
                .await
            {
                let _ = self.ledger.update_rate_limit(id, previous);
                return Err(PdmError::Other(
                    "download is not running, rate limit was not changed".into(),
                ));
            }
        } else if matches!(item.status, DownloadStatus::Queued) {
            if !self
                .worker_pool
                .configure_pending(
                    id,
                    PendingPatch {
                        rate_limit_bps: Some(rate_limit_bps),
                        ..PendingPatch::default()
                    },
                )
                .await
            {
                let _ = self.ledger.update_rate_limit(id, previous);
                return Err(PdmError::Other(
                    "download is no longer queued, rate limit was not changed".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn set_global_rate_limit(&self, bps: u64) {
        self.worker_pool.set_global_rate_limit(bps);
    }

    /// Change how many downloads may run at once. `0` is unlimited; queued
    /// downloads start immediately when the new limit allows.
    pub async fn set_max_active_downloads(&self, max_active: u32) {
        self.worker_pool.set_max_active(max_active).await;
    }

    pub async fn refresh_url(
        &self,
        id: u64,
        new_url: String,
        headers: std::collections::HashMap<String, String>,
    ) -> PdmResult<()> {
        let headers = crate::headers::filter_headers(&headers);
        let existing = self.ledger.get_item(id)?.ok_or(PdmError::NotFound(id))?;
        let pool = self.worker_pool.pool_ref();
        let proxy_url = self.settings.resolve_proxy_url(&existing.proxy_name);
        let user_agents = self.settings.build_user_agents();
        let probed = crate::probe::probe(
            &new_url,
            &headers,
            proxy_url.as_deref(),
            &pool,
            &user_agents,
        )
        .await?;
        let effective_headers =
            crate::headers::strip_cross_origin_credentials(&headers, &new_url, &probed.final_url);
        self.ledger.refresh_source_with_final_url(
            id,
            new_url,
            probed.final_url,
            effective_headers,
            probed.etag,
            probed.last_modified,
            probed.content_type,
            probed.file_size,
        )?;
        Ok(())
    }

    // ── Shared pipeline: probe → plan chunks → disk check → DB insert → spawn worker. ──
    async fn execute_download(&self, spec: DownloadSpec) -> PdmResult<u64> {
        let pool = self.worker_pool.pool_ref();
        let headers = crate::headers::filter_headers(&spec.headers);
        let settings = self.settings.get();
        let proxy_url_str = self.settings.resolve_proxy_url(&spec.proxy_name);
        let default_url = self.settings.resolve_proxy_url(&settings.default_proxy);
        let fallback = if proxy_url_str != default_url {
            default_url.clone()
        } else {
            None
        };
        let user_agents = self.settings.build_user_agents();
        let startup = Instant::now();

        let probed = crate::probe::cached_probe(
            &self.probe_cache,
            &spec.url,
            &headers,
            proxy_url_str.as_deref(),
            fallback.as_deref(),
            pool.as_ref(),
            &user_agents,
        )
        .await;
        log::debug!("[startup] probe={}ms", startup.elapsed().as_millis());
        let outcome = match probed {
            Ok(r) => {
                let name = if spec.file_name.is_empty() {
                    r.file_name
                } else {
                    spec.file_name.clone()
                };
                crate::probe::ProbeOutcome {
                    file_name: crate::filename::sanitize(&name),
                    file_size: r.file_size,
                    supports_range: r.supports_range,
                    content_type: r.content_type,
                    etag: r.etag,
                    last_modified: r.last_modified,
                    final_url: r.final_url,
                    is_hls: r.is_hls,
                }
            }
            Err(_) => {
                // `cached_probe` already exhausted primary + fallback proxy attempts.
                // Derive blind-download outcome directly without a second network round.
                let raw_name = if spec.file_name.is_empty() {
                    crate::filename::from_url(&spec.url).unwrap_or_else(|| "download".to_string())
                } else {
                    spec.file_name.clone()
                };
                let is_hls = crate::probe::url_path_is_hls(&spec.url)
                    || raw_name.to_ascii_lowercase().ends_with(".m3u8");
                crate::probe::ProbeOutcome {
                    file_name: crate::filename::sanitize(&raw_name),
                    file_size: 0,
                    supports_range: false,
                    is_hls,
                    ..Default::default()
                }
            }
        };

        let file_name = if outcome.is_hls {
            crate::filename::sanitize(&normalize_hls_filename(&outcome.file_name, false))
        } else {
            outcome.file_name
        };
        // For HLS, the probed HTTP Content-Length is the `.m3u8` playlist size,
        // NOT the segment count. Leave `total_size` at 0 so `set_total_if_unknown`
        // records the real segment count once the playlist is parsed.
        let file_size = if outcome.is_hls { 0 } else { outcome.file_size };
        let supports_range = outcome.supports_range;

        if outcome.is_hls {
            self.log_info(&format!(
                "Probe ok (HLS) url={} name={}",
                spec.url, file_name
            ));
        } else if file_size > 0 {
            self.log_info(&format!(
                "Probe ok url={} size={} range={} name={}",
                spec.url, file_size, supports_range, file_name
            ));
        } else {
            self.log_warn(&format!(
                "Probe failed, forcing blind download url={}",
                spec.url
            ));
        }

        let requested_connections = spec.connections;
        let connections = crate::engine::chunk::compute_connection_count(
            file_size,
            requested_connections,
            settings.max_connections,
        );

        let save_dir = if spec.save_path.is_empty() {
            settings.download_dir.clone()
        } else {
            spec.save_path.clone()
        };

        // Serialize duplicate URL check + conflict-policy path reservation + DB
        // insert so two concurrent starts never race to the same `save_path`.
        let (id, item) = {
            let _reserve_guard = self.reserve_lock.lock().unwrap_or_else(|e| e.into_inner());

            if let Some(dup) = self.ledger.find_active_duplicate(&spec.url, "")? {
                return Err(PdmError::DuplicateDownload(dup));
            }
            if !outcome.final_url.is_empty() && outcome.final_url != spec.url {
                if let Some(dup) = self.ledger.find_active_duplicate(&outcome.final_url, "")? {
                    return Err(PdmError::DuplicateDownload(dup));
                }
            }

            let reserved = self.ledger.reserved_save_paths()?;
            let full_path = apply_conflict_policy_with_reserved(
                &save_dir,
                &file_name,
                settings.file_conflict,
                &reserved,
            )?;
            let resolved_file_name = std::path::Path::new(&full_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or(file_name);

            crate::engine::chunk::check_disk_space(&full_path, file_size)?;

            let id = self.worker_pool.next_id();
            let planning = Instant::now();
            let plan = crate::engine::chunk::plan_chunks(
                file_size,
                requested_connections,
                supports_range && !outcome.is_hls,
                settings.max_connections,
            );
            log::debug!("[startup] planning={}ms", planning.elapsed().as_millis());

            let effective_final_url = if outcome.final_url.is_empty() {
                spec.url.clone()
            } else {
                outcome.final_url
            };
            let effective_headers = crate::headers::strip_cross_origin_credentials(
                &headers,
                &spec.url,
                &effective_final_url,
            );

            let item = DownloadItem {
                id,
                url: spec.url,
                file_name: resolved_file_name,
                save_path: full_path,
                total_size: file_size,
                downloaded: 0,
                status: if spec.start_paused {
                    DownloadStatus::Paused
                } else {
                    DownloadStatus::Connecting
                },
                parts: plan.parts,
                proxy_name: spec.proxy_name,
                // 0 stays Auto only when settings is also Auto. A settings default
                // is applied once and stored, so the worker does not size-detect.
                connections: if requested_connections == 0 && settings.max_connections == 0 {
                    0
                } else {
                    connections
                },
                resumable: Some(supports_range),
                created_at: now_str(),
                last_try: String::new(),
                headers: effective_headers,
                final_url: effective_final_url,
                content_type: if outcome.is_hls
                    && !outcome
                        .content_type
                        .to_ascii_lowercase()
                        .contains("mpegurl")
                {
                    "application/vnd.apple.mpegurl".into()
                } else {
                    outcome.content_type
                },
                etag: outcome.etag,
                last_modified: outcome.last_modified,
                rate_limit_bps: spec.rate_limit_bps,
                ..Default::default()
            };
            self.ledger.insert_item(&item)?;
            (id, item)
        };

        if spec.start_paused {
            self.bus.emit(CoreEvent::DownloadCreated(id));
            return Ok(id);
        }

        let cfg = item.to_engine_config(
            &proxy_url_str.unwrap_or_default(),
            &settings.user_agent,
            settings.global_rate_limit,
            settings.max_retries,
        );
        match self
            .worker_pool
            .add_with_id(cfg, id, self.make_hooks())
            .await?
        {
            Admission::Queued => self.ledger.mark_queued(id),
            Admission::Started => {}
        }
        self.bus.emit(CoreEvent::DownloadCreated(id));
        log::debug!("[startup] workers={}ms", startup.elapsed().as_millis());

        Ok(id)
    }
}

/// Rewrite `.m3u8` / `.m3u` playlist extensions onto the actual merged container
/// extension (`.mp4` for fMP4 playlists with `#EXT-X-MAP`, `.ts` otherwise) so
/// double-clicking the finished file plays it instead of opening as a playlist.
pub(crate) fn normalize_hls_filename(name: &str, fmp4: bool) -> String {
    let trimmed = name.trim();
    let target_ext = if fmp4 { ".mp4" } else { ".ts" };
    let lower = trimmed.to_ascii_lowercase();
    let stem = if lower.ends_with(".m3u8") {
        &trimmed[..trimmed.len() - 5]
    } else if lower.ends_with(".m3u") {
        &trimmed[..trimmed.len() - 4]
    } else {
        return trimmed.to_string();
    };
    let clean_stem = stem.trim_end_matches(['.', ' ', '_']);
    if clean_stem.is_empty() {
        format!("stream{target_ext}")
    } else {
        format!("{clean_stem}{target_ext}")
    }
}

/// Which detail-window controls the engine will actually honor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeCaps {
    pub proxy: bool,
    pub connections: bool,
    pub rate_limit: bool,
}

pub fn runtime_control_capabilities(
    status: &DownloadStatus,
    resumable: Option<bool>,
    is_hls: bool,
) -> RuntimeCaps {
    let none = RuntimeCaps {
        proxy: false,
        connections: false,
        rate_limit: false,
    };
    match status {
        DownloadStatus::Completed | DownloadStatus::Failed(_) => none,
        // Paused values are stored and used on the next resume.
        DownloadStatus::Paused => RuntimeCaps {
            proxy: true,
            connections: true,
            rate_limit: true,
        },
        // Queued values are written into the pending engine config. A
        // non-range HTTP download never reads the connection count.
        DownloadStatus::Queued => RuntimeCaps {
            proxy: true,
            connections: is_hls || resumable != Some(false),
            rate_limit: true,
        },
        _ => {
            if is_hls || resumable == Some(false) {
                RuntimeCaps {
                    proxy: false,
                    connections: false,
                    rate_limit: true,
                }
            } else {
                RuntimeCaps {
                    proxy: true,
                    connections: true,
                    rate_limit: true,
                }
            }
        }
    }
}

pub fn apply_conflict_policy(
    dir: &str,
    filename: &str,
    policy: crate::types::FileConflictPolicy,
) -> PdmResult<String> {
    let empty = std::collections::HashSet::new();
    apply_conflict_policy_with_reserved(dir, filename, policy, &empty)
}

pub fn apply_conflict_policy_with_reserved(
    dir: &str,
    filename: &str,
    policy: crate::types::FileConflictPolicy,
    reserved: &std::collections::HashSet<String>,
) -> PdmResult<String> {
    let trimmed = dir.trim_end_matches(['/', '\\']);
    let dir = if trimmed.is_empty() || trimmed.ends_with(':') {
        dir
    } else {
        trimmed
    };
    let dir_path = std::path::Path::new(dir);
    let candidate = dir_path.join(filename);
    let candidate_str = candidate.to_string_lossy().to_string();
    let taken = candidate.symlink_metadata().is_ok() || reserved.contains(&candidate_str);
    if !taken {
        return Ok(candidate_str);
    }
    match policy {
        crate::types::FileConflictPolicy::Rename => {
            Ok(unique_filename_with_reserved(dir, filename, reserved))
        }
        crate::types::FileConflictPolicy::Overwrite => Ok(candidate_str),
        crate::types::FileConflictPolicy::Skip | crate::types::FileConflictPolicy::Ask => {
            Err(PdmError::FileExists(candidate_str))
        }
    }
}

pub fn unique_filename(dir: &str, filename: &str) -> String {
    let empty = std::collections::HashSet::new();
    unique_filename_with_reserved(dir, filename, &empty)
}

pub fn unique_filename_with_reserved(
    dir: &str,
    filename: &str,
    reserved: &std::collections::HashSet<String>,
) -> String {
    // Trim trailing separators, but keep them for bare roots ("/" or "C:\"),
    // where trimming would yield "" or a drive-relative "C:".
    let trimmed = dir.trim_end_matches(['/', '\\']);
    let dir = if trimmed.is_empty() || trimmed.ends_with(':') {
        dir
    } else {
        trimmed
    };
    let dir = std::path::Path::new(dir);
    let candidate = dir.join(filename);
    let candidate_str = candidate.to_string_lossy().to_string();
    if candidate.symlink_metadata().is_err() && !reserved.contains(&candidate_str) {
        return candidate_str;
    }
    let (stem, ext) = match filename.rfind('.') {
        Some(dot) if dot > 0 => (&filename[..dot], &filename[dot..]),
        _ => (filename, ""),
    };
    let mut n = 1;
    loop {
        let candidate = dir.join(format!("{}.{}{}", stem, n, ext));
        let candidate_str = candidate.to_string_lossy().to_string();
        if candidate.symlink_metadata().is_err() && !reserved.contains(&candidate_str) {
            return candidate_str;
        }
        n += 1;
    }
}

/// Spec for the shared download pipeline.
struct DownloadSpec {
    url: String,
    file_name: String,
    save_path: String,
    proxy_name: String,
    connections: u32,
    headers: std::collections::HashMap<String, String>,
    rate_limit_bps: u64,
    start_paused: bool,
}

#[cfg(test)]
mod lifecycle_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_caps_follow_what_the_engine_can_apply() {
        let all = RuntimeCaps {
            proxy: true,
            connections: true,
            rate_limit: true,
        };
        let rate_only = RuntimeCaps {
            proxy: false,
            connections: false,
            rate_limit: true,
        };
        let none = RuntimeCaps {
            proxy: false,
            connections: false,
            rate_limit: false,
        };
        assert_eq!(
            runtime_control_capabilities(&DownloadStatus::Paused, Some(false), true),
            all
        );
        assert_eq!(
            runtime_control_capabilities(&DownloadStatus::Downloading, Some(true), false),
            all
        );
        assert_eq!(
            runtime_control_capabilities(&DownloadStatus::Connecting, None, false),
            all
        );
        assert_eq!(
            runtime_control_capabilities(&DownloadStatus::Downloading, Some(false), false),
            rate_only
        );
        assert_eq!(
            runtime_control_capabilities(&DownloadStatus::Retrying, Some(true), true),
            rate_only
        );
        assert_eq!(
            runtime_control_capabilities(&DownloadStatus::Completed, Some(true), false),
            none
        );
        assert_eq!(
            runtime_control_capabilities(
                &DownloadStatus::Failed("HTTP 403".into()),
                Some(true),
                false
            ),
            none
        );
        let queued_single =
            runtime_control_capabilities(&DownloadStatus::Queued, Some(false), false);
        assert!(queued_single.proxy && queued_single.rate_limit);
        assert!(!queued_single.connections);
        let queued_hls = runtime_control_capabilities(&DownloadStatus::Queued, Some(false), true);
        assert!(queued_hls.connections);
    }

    #[test]
    fn test_unique_filename_no_conflict() {
        let dir = std::env::temp_dir().join("pdm_test_unique_1");
        let _ = std::fs::create_dir_all(&dir);
        let result = unique_filename(dir.to_str().unwrap(), "test.zip");
        assert!(result.ends_with("test.zip"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conflict_rename_adds_number() {
        let dir = std::env::temp_dir().join("pdm_test_unique_2");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("test.zip"), b"x").unwrap();
        let result = apply_conflict_policy(
            dir.to_str().unwrap(),
            "test.zip",
            crate::types::FileConflictPolicy::Rename,
        )
        .unwrap();
        assert!(result.ends_with("test.1.zip"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conflict_ask_errors() {
        let dir = std::env::temp_dir().join("pdm_test_unique_3");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("test.zip"), b"x").unwrap();
        let err = apply_conflict_policy(
            dir.to_str().unwrap(),
            "test.zip",
            crate::types::FileConflictPolicy::Ask,
        )
        .unwrap_err();
        assert!(matches!(err, PdmError::FileExists(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_filename_preserves_dotfile_prefix() {
        let dir = std::env::temp_dir().join(format!("pdm_test_dotfile_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join(".env"), b"x").unwrap();
        let result = unique_filename(dir.to_str().unwrap(), ".env");
        assert!(
            result.ends_with(".env.1"),
            "dotfile rename should append suffix, got {result}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn conflict_policy_detects_dangling_symlink() {
        let dir = std::env::temp_dir().join(format!("pdm_test_symlink_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("dangling.zip");
        std::os::unix::fs::symlink(dir.join("nonexistent_target.zip"), &link).unwrap();
        let renamed = apply_conflict_policy(
            dir.to_str().unwrap(),
            "dangling.zip",
            crate::types::FileConflictPolicy::Rename,
        )
        .unwrap();
        assert!(
            renamed.ends_with("dangling.1.zip"),
            "dangling symlink must be treated as occupied, got {renamed}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
