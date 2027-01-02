use crate::engine::transfer::{send_headers, Fetched, Transfer, TransferBuffers, Want};
use crate::network::limiter::MultiLimiter;
use crate::network::pool::NetworkPool;
use crate::network::protocol::PerfStats;
use crate::types::{
    EngineConfig, Event, EventKind, HlsVariantInfo, PdmError, PdmResult, Phase, Task,
};
use std::collections::HashMap;
#[cfg(not(target_os = "linux"))]
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::{mpsc, Notify};
use url::Url;

/// Minimum interval between intermediate HLS `SegmentProgress` events so
/// multi-hundred-segment cached resumes or high-FPS streams never flood the UI.
const SEGMENT_PROGRESS_THROTTLE_MS: u64 = 100;

#[derive(Debug, Clone)]
pub struct HlsInitMap {
    pub uri: String,
    pub byte_range: Option<Task>,
}

#[derive(Debug, Clone)]
pub struct HlsPlaylist {
    pub is_master: bool,
    pub variants: Vec<HlsVariantInfo>,
    pub segments: Vec<HlsSegment>,
    pub init_map: Option<HlsInitMap>,
    pub encrypted: bool,
    pub drm: bool,
}

#[derive(Debug, Clone)]
pub struct HlsSegment {
    pub uri: String,
    pub duration: f64,
    pub byte_range: Option<Task>,
}

fn parse_byterange(spec: &str, default_offset: u64) -> Option<Task> {
    // RFC 8216: BYTERANGE="<n>[@<o>]"
    let s = spec.trim();
    if let Some((len_s, off_s)) = s.split_once('@') {
        let length: u64 = len_s.trim().parse().ok()?;
        let offset: u64 = off_s.trim().parse().ok()?;
        if length > 0 {
            return Some(Task { offset, length });
        }
        None
    } else {
        let length: u64 = s.parse().ok()?;
        if length > 0 {
            Some(Task {
                offset: default_offset,
                length,
            })
        } else {
            None
        }
    }
}

pub fn parse_playlist(text: &str, base: &str) -> PdmResult<HlsPlaylist> {
    let text = text.trim_start_matches('\u{FEFF}');
    // RFC 8216 §4.3.1.1: #EXTM3U must be the first non-empty line, not buried
    // inside an HTML error page.
    let first_non_empty = text.lines().map(str::trim).find(|l| !l.is_empty());
    if !first_non_empty.is_some_and(|l| l.starts_with("#EXTM3U")) {
        return Err(PdmError::Hls("not an M3U8 playlist".into()));
    }
    let base_url = Url::parse(base).map_err(|e| PdmError::Hls(e.to_string()))?;
    let mut variants = Vec::new();
    let mut segments = Vec::new();
    let mut init_map: Option<HlsInitMap> = None;
    let mut encrypted = false;
    let mut drm = false;
    let mut pending_stream: Option<(u64, String, String)> = None;
    let mut pending_dur: Option<f64> = None;
    let mut pending_byterange: Option<Task> = None;
    let mut next_byterange_offset: u64 = 0;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-KEY") || line.starts_with("#EXT-X-SESSION-KEY") {
            let method = attr(line, "METHOD").unwrap_or("");
            // RFC 8216 §4.3.2.4: METHOD=NONE explicitly means segments are NOT encrypted.
            if !method.is_empty() && !method.eq_ignore_ascii_case("NONE") {
                encrypted = true;
                if contains_ascii_ci(method, b"sample-aes")
                    || line.contains("com.apple.streamingkeydelivery")
                    || line.contains("urn:uuid:")
                {
                    drm = true;
                }
            }
            continue;
        }
        if line.starts_with("#EXT-X-MAP") {
            if init_map.is_none() {
                if let Some(raw_uri) = attr(line, "URI").filter(|u| !u.is_empty()) {
                    let byte_range = attr(line, "BYTERANGE").and_then(|b| parse_byterange(b, 0));
                    init_map = Some(HlsInitMap {
                        uri: resolve(&base_url, raw_uri),
                        byte_range,
                    });
                }
            }
            continue;
        }
        if line.starts_with("#EXT-X-BYTERANGE:") {
            let spec = line.split_once(':').map(|(_, v)| v).unwrap_or("");
            if let Some(task) = parse_byterange(spec, next_byterange_offset) {
                next_byterange_offset = task.offset.saturating_add(task.length);
                pending_byterange = Some(task);
            }
            continue;
        }
        if line.starts_with("#EXT-X-STREAM-INF") {
            let bw = attr(line, "BANDWIDTH")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let res = attr(line, "RESOLUTION").unwrap_or("").to_string();
            let codecs = attr(line, "CODECS").unwrap_or("").to_string();
            pending_stream = Some((bw, res, codecs));
            continue;
        }
        if line.starts_with("#EXTINF") {
            let dur = line
                .split(':')
                .nth(1)
                .and_then(|s| s.split(',').next())
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0.0);
            pending_dur = Some(dur);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let uri = resolve(&base_url, line);
        if let Some((bandwidth, resolution, codecs)) = pending_stream.take() {
            variants.push(HlsVariantInfo {
                uri,
                bandwidth,
                resolution,
                codecs,
            });
        } else {
            segments.push(HlsSegment {
                uri,
                duration: pending_dur.take().unwrap_or(0.0),
                byte_range: pending_byterange.take(),
            });
        }
    }

    Ok(HlsPlaylist {
        is_master: !variants.is_empty() && segments.is_empty(),
        variants,
        segments,
        init_map,
        encrypted,
        drm,
    })
}

fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    let hay = haystack.as_bytes();
    if needle_lower.is_empty() || hay.len() < needle_lower.len() {
        return false;
    }
    let first = needle_lower[0];
    hay.windows(needle_lower.len()).any(|w| {
        w[0].to_ascii_lowercase() == first
            && w.iter()
                .zip(needle_lower)
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

/// Parse an RFC 8216 attribute list (`#TAG:KEY=VAL,KEY2="VAL,2"`) matching
/// `key` by exact attribute name while ignoring `key=` inside quoted values or
/// hyphenated prefixes (e.g. `AVERAGE-BANDWIDTH` must not match `BANDWIDTH`).
fn attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = line.split_once(':')?.1;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        if rest.is_empty() {
            break;
        }
        let eq = rest.find('=')?;
        let name = rest[..eq].trim();
        let after_eq = &rest[eq + 1..];
        let (val, next) = if let Some(quoted) = after_eq.strip_prefix('"') {
            match quoted.find('"') {
                Some(end) => (&quoted[..end], &quoted[end + 1..]),
                None => (quoted, ""),
            }
        } else {
            match after_eq.find(',') {
                Some(comma) => (after_eq[..comma].trim(), &after_eq[comma + 1..]),
                None => (after_eq.trim(), ""),
            }
        };
        if name.eq_ignore_ascii_case(key) {
            return Some(val);
        }
        rest = next;
    }
    None
}

fn resolve(base: &Url, href: &str) -> String {
    base.join(href)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| href.to_string())
}

pub async fn fetch_text(
    url: &str,
    headers: &HashMap<String, String>,
    proxy: Option<&str>,
    pool: &NetworkPool,
    user_agent: &str,
) -> PdmResult<String> {
    fetch_text_with_final_url(url, headers, proxy, pool, user_agent, None)
        .await
        .map(|(_, body)| body)
}

async fn fetch_text_with_final_url(
    url: &str,
    headers: &HashMap<String, String>,
    proxy: Option<&str>,
    pool: &NetworkPool,
    user_agent: &str,
    cancel: Option<&AtomicBool>,
) -> PdmResult<(String, String)> {
    let client = pool.get_client(proxy)?;
    let req = crate::headers::prepare_request(client.get(url), headers, user_agent, None);
    let resp = send_headers(req, cancel).await.map_err(|e| match e {
        crate::engine::transfer::HeaderWait::Cancelled => PdmError::Cancelled,
        crate::engine::transfer::HeaderWait::TimedOut => PdmError::Timeout(e.to_string()),
        crate::engine::transfer::HeaderWait::Failed(msg) => PdmError::Network(msg),
    })?;
    if !resp.status().is_success() {
        return Err(PdmError::Http(resp.status().as_u16()));
    }
    let final_url = resp.url().to_string();
    let body_fut = resp.text();
    tokio::pin!(body_fut);
    let timeout = tokio::time::sleep(std::time::Duration::from_secs(30));
    tokio::pin!(timeout);
    let cancel_fut = async {
        match cancel {
            Some(flag) => loop {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            },
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(cancel_fut);
    let body = tokio::select! {
        biased;
        _ = &mut cancel_fut => return Err(PdmError::Cancelled),
        res = &mut body_fut => res.map_err(|e| PdmError::Network(e.to_string()))?,
        _ = &mut timeout => return Err(PdmError::Timeout("timed out reading HLS playlist".into())),
    };
    Ok((final_url, body))
}

fn reject_unplayable(plist: &HlsPlaylist) -> PdmResult<()> {
    if plist.drm {
        return Err(PdmError::Unsupported(
            "DRM-protected HLS is not supported".into(),
        ));
    }
    if plist.encrypted {
        return Err(PdmError::Unsupported(
            "AES-128 HLS is not supported in this version".into(),
        ));
    }
    if !plist.is_master && plist.segments.is_empty() {
        return Err(PdmError::Hls("media playlist has no segments".into()));
    }
    Ok(())
}

async fn resolve_media(
    media_url: &str,
    headers: &HashMap<String, String>,
    proxy: Option<&str>,
    pool: &NetworkPool,
    user_agent: &str,
    cancel: Option<&AtomicBool>,
) -> PdmResult<HlsPlaylist> {
    let (master_final_url, text) =
        fetch_text_with_final_url(media_url, headers, proxy, pool, user_agent, cancel).await?;
    let plist = parse_playlist(&text, &master_final_url)?;
    reject_unplayable(&plist)?;
    if !plist.is_master {
        return Ok(plist);
    }
    let variant = plist
        .variants
        .iter()
        .max_by_key(|v| v.bandwidth)
        .ok_or_else(|| PdmError::Hls("master playlist has no variants".into()))?;
    let variant_headers =
        crate::headers::strip_cross_origin_credentials(headers, media_url, &variant.uri);
    let (variant_final_url, nested) = fetch_text_with_final_url(
        &variant.uri,
        &variant_headers,
        proxy,
        pool,
        user_agent,
        cancel,
    )
    .await?;
    let media = parse_playlist(&nested, &variant_final_url)?;
    reject_unplayable(&media)?;
    if media.segments.is_empty() {
        return Err(PdmError::Hls("media playlist has no segments".into()));
    }
    Ok(media)
}

pub struct HlsDownloader {
    pool: Arc<NetworkPool>,
    event_tx: mpsc::UnboundedSender<Event>,
}

impl HlsDownloader {
    pub fn new(pool: Arc<NetworkPool>, event_tx: mpsc::UnboundedSender<Event>) -> Self {
        Self { pool, event_tx }
    }

    pub async fn download(
        &self,
        cfg: &EngineConfig,
        limiter: Arc<MultiLimiter>,
        cancel: Arc<AtomicBool>,
        _on_resume: &crate::engine::OnResumeState,
    ) -> PdmResult<()> {
        log::info!("[ProxyDM] hls id={} url={}", cfg.id, cfg.url);
        if cancel.load(Ordering::Relaxed) {
            return Err(PdmError::Cancelled);
        }
        let proxy = if cfg.proxy_url.is_empty() {
            None
        } else {
            Some(cfg.proxy_url.as_str())
        };
        let media = resolve_media(
            &cfg.url,
            &cfg.headers,
            proxy,
            self.pool.as_ref(),
            &cfg.user_agent,
            Some(&cancel),
        )
        .await?;
        let total = media.segments.len() as u64;
        if total == 0 {
            return Err(PdmError::Hls("media playlist has no segments".into()));
        }

        let part_dir = crate::engine::file_io::hls_part_dir(cfg.id);
        let dir_existed = tokio::fs::try_exists(&part_dir).await.unwrap_or(false);
        tokio::fs::create_dir_all(&part_dir)
            .await
            .map_err(|e| PdmError::Io(e.to_string()))?;

        // Separate internal `stop` from user `cancel` so a fatal segment failure
        // immediately stops sibling workers without masquerading as user pause.
        let stop = Arc::new(AtomicBool::new(false));
        let stop_notify = Arc::new(Notify::new());
        let cancel_mirror = {
            let cancel = cancel.clone();
            let stop = stop.clone();
            let stop_notify = stop_notify.clone();
            tokio::spawn(async move {
                while !stop.load(Ordering::Relaxed) {
                    if cancel.load(Ordering::Relaxed) {
                        stop.store(true, Ordering::Release);
                        stop_notify.notify_waiters();
                        break;
                    }
                    tokio::select! {
                        biased;
                        _ = stop_notify.notified() => break,
                        _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
                    }
                }
            })
        };

        let transfer = Arc::new(
            Transfer::new(
                self.pool.get_client(proxy)?,
                cfg,
                limiter,
                stop.clone(),
                Arc::new(PerfStats::new(cfg.id)),
            )
            .with_stop_notify(stop_notify.clone()),
        );

        // Fetch fMP4 `#EXT-X-MAP` initialization segment first if present, and
        // hand its `TransferBuffers` to worker 0 so the allocation is reused.
        let mut init_buffers: Option<TransferBuffers> = None;
        let init_map = media.init_map.clone();
        if let Some(ref map) = init_map {
            let init_final = part_dir.join("init.part");
            let expected_init_len = map.byte_range.as_ref().map(|r| r.length);
            let already_ok = if dir_existed {
                tokio::fs::metadata(&init_final)
                    .await
                    .map(|m| match expected_init_len {
                        Some(expected) => m.len() == expected,
                        None => m.len() > 0,
                    })
                    .unwrap_or(false)
            } else {
                false
            };
            if !already_ok {
                let init_tmp = part_dir.join("init.part.tmp");
                let tmp_for_open = init_tmp.clone();
                let file =
                    tokio::task::spawn_blocking(move || std::fs::File::create(&tmp_for_open))
                        .await
                        .map_err(|e| PdmError::Io(e.to_string()))?
                        .map_err(|e| PdmError::Io(e.to_string()))?;
                let file = Arc::new(file);
                let want = match map.byte_range.clone() {
                    Some(task) => Want::Range(task),
                    None => Want::Whole,
                };
                let mut buffers = TransferBuffers::new();
                let fetched = transfer
                    .fetch_buffered_zero_based(
                        &map.uri,
                        &file,
                        want,
                        0,
                        &mut buffers,
                        &|_, _| {},
                        &|_| {},
                    )
                    .await;
                drop(file);
                match fetched {
                    Fetched::Complete => {
                        tokio::fs::rename(&init_tmp, &init_final)
                            .await
                            .map_err(|e| PdmError::Io(e.to_string()))?;
                        init_buffers = Some(buffers);
                    }
                    Fetched::Stopped => {
                        let _ = tokio::fs::remove_file(&init_tmp).await;
                        stop.store(true, Ordering::Release);
                        stop_notify.notify_waiters();
                        let _ = cancel_mirror.await;
                        return Err(PdmError::Cancelled);
                    }
                    Fetched::RangeLost => {
                        let _ = tokio::fs::remove_file(&init_tmp).await;
                        stop.store(true, Ordering::Release);
                        stop_notify.notify_waiters();
                        let _ = cancel_mirror.await;
                        return Err(PdmError::RangeLost);
                    }
                    Fetched::Failed(err) => {
                        let _ = tokio::fs::remove_file(&init_tmp).await;
                        stop.store(true, Ordering::Release);
                        stop_notify.notify_waiters();
                        let _ = cancel_mirror.await;
                        return Err(err);
                    }
                }
            }
        }

        // Auto uses 8 sliding-window workers for HLS (`total_size` is 0 for M3U8,
        // so `auto_connections(0)` was previously stuck at 4 lockstep barriers).
        let conns = (if cfg.connections == 0 {
            8
        } else {
            cfg.connections
        })
        .clamp(1, 16)
        .min(media.segments.len() as u32) as usize;

        let segments = Arc::new(media.segments);
        let cursor = Arc::new(AtomicUsize::new(0));
        let done_count = Arc::new(AtomicU64::new(0));
        let last_emit_ms = Arc::new(AtomicU64::new(u64::MAX));
        // Serializes actual (<= 10 Hz) SegmentProgress sends so channel arrival
        // order is strictly monotonic even when two workers race on done==1 / done==total.
        let last_emitted_done = Arc::new(Mutex::new(0u64));
        let started_at = Instant::now();
        let abort_err: Arc<Mutex<Option<PdmError>>> = Arc::new(Mutex::new(None));
        let mut workers = Vec::with_capacity(conns);

        for worker_idx in 0..conns {
            let segments = segments.clone();
            let cursor = cursor.clone();
            let done_count = done_count.clone();
            let last_emit_ms = last_emit_ms.clone();
            let last_emitted_done = last_emitted_done.clone();
            let part_dir = part_dir.clone();
            // Stripe HLS workers across NetworkPool lanes so shaped CDNs don't
            // bottleneck all 8-16 workers onto a single TCP/H2 connection.
            let worker_transfer = match self.pool.get_lane_client(proxy, worker_idx as u32) {
                Ok(client) => transfer.with_client(client),
                Err(_) => transfer.with_client(transfer.client.clone()),
            };
            let stop = stop.clone();
            let stop_notify = stop_notify.clone();
            let abort_err = abort_err.clone();
            let event_tx = self.event_tx.clone();
            let download_id = cfg.id;
            let mut buffers = init_buffers.take().unwrap_or_else(TransferBuffers::new);

            workers.push(tokio::spawn(async move {
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let i = cursor.fetch_add(1, Ordering::Relaxed);
                    if i >= segments.len() {
                        return;
                    }
                    let final_path = part_dir.join(format!("{i:06}.part"));
                    let tmp_path = part_dir.join(format!("{i:06}.part.tmp"));
                    let expected_seg_len = segments[i].byte_range.as_ref().map(|r| r.length);
                    let final_for_check = final_path.clone();
                    let tmp_for_open = tmp_path.clone();
                    // Combine cache-hit check + temp file creation into a single
                    // blocking pool dispatch (and skip stat altogether on a fresh dir).
                    let file_opt = match tokio::task::spawn_blocking(move || {
                        if dir_existed {
                            let cached = std::fs::metadata(&final_for_check)
                                .map(|m| match expected_seg_len {
                                    Some(expected) => m.len() == expected,
                                    None => m.len() > 0,
                                })
                                .unwrap_or(false);
                            if cached {
                                return Ok(None);
                            }
                        }
                        std::fs::File::create(&tmp_for_open).map(|f| Some(Arc::new(f)))
                    })
                    .await
                    {
                        Ok(Ok(f)) => f,
                        Ok(Err(e)) => {
                            if let Ok(mut g) = abort_err.lock() {
                                g.get_or_insert(PdmError::Io(e.to_string()));
                            }
                            stop.store(true, Ordering::Release);
                            stop_notify.notify_waiters();
                            return;
                        }
                        Err(e) => {
                            if let Ok(mut g) = abort_err.lock() {
                                g.get_or_insert(PdmError::Io(e.to_string()));
                            }
                            stop.store(true, Ordering::Release);
                            stop_notify.notify_waiters();
                            return;
                        }
                    };
                    if let Some(file) = file_opt {
                        let want = match segments[i].byte_range.clone() {
                            Some(range) => Want::Range(range),
                            None => Want::Whole,
                        };
                        let outcome = worker_transfer
                            .fetch_buffered_zero_based(
                                &segments[i].uri,
                                &file,
                                want,
                                0,
                                &mut buffers,
                                &|_, _| {},
                                &|_| {},
                            )
                            .await;
                        drop(file);
                        match outcome {
                            Fetched::Complete => {
                                if let Err(e) = tokio::fs::rename(&tmp_path, &final_path).await {
                                    let _ = tokio::fs::remove_file(&tmp_path).await;
                                    if let Ok(mut g) = abort_err.lock() {
                                        g.get_or_insert(PdmError::Io(e.to_string()));
                                    }
                                    stop.store(true, Ordering::Release);
                                    stop_notify.notify_waiters();
                                    return;
                                }
                            }
                            Fetched::Stopped => {
                                let _ = tokio::fs::remove_file(&tmp_path).await;
                                return;
                            }
                            Fetched::RangeLost => {
                                let _ = tokio::fs::remove_file(&tmp_path).await;
                                if let Ok(mut g) = abort_err.lock() {
                                    g.get_or_insert(PdmError::RangeLost);
                                }
                                stop.store(true, Ordering::Release);
                                stop_notify.notify_waiters();
                                return;
                            }
                            Fetched::Failed(err) => {
                                let _ = tokio::fs::remove_file(&tmp_path).await;
                                if let Ok(mut g) = abort_err.lock() {
                                    g.get_or_insert(err);
                                }
                                stop.store(true, Ordering::Release);
                                stop_notify.notify_waiters();
                                return;
                            }
                        }
                    }

                    let done = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                    let should_emit = if done == 1 || done == total {
                        last_emit_ms
                            .store(started_at.elapsed().as_millis() as u64, Ordering::Relaxed);
                        true
                    } else {
                        let now_ms = started_at.elapsed().as_millis() as u64;
                        let prev = last_emit_ms.load(Ordering::Relaxed);
                        (prev == u64::MAX
                            || now_ms.saturating_sub(prev) >= SEGMENT_PROGRESS_THROTTLE_MS)
                            && last_emit_ms
                                .compare_exchange(
                                    prev,
                                    now_ms,
                                    Ordering::Relaxed,
                                    Ordering::Relaxed,
                                )
                                .is_ok()
                    };
                    if should_emit {
                        let mut guard = last_emitted_done.lock().unwrap_or_else(|e| e.into_inner());
                        let latest = done_count.load(Ordering::Relaxed).max(done);
                        if latest > *guard {
                            *guard = latest;
                            let _ = event_tx.send(Event {
                                kind: EventKind::SegmentProgress {
                                    done: latest,
                                    total,
                                    phase: Phase::Downloading,
                                },
                                download_id,
                            });
                        }
                    }
                }
            }));
        }

        for w in workers {
            let _ = w.await;
        }
        stop.store(true, Ordering::Release);
        stop_notify.notify_waiters();
        let _ = cancel_mirror.await;

        if cancel.load(Ordering::Relaxed) {
            return Err(PdmError::Cancelled);
        }
        if let Some(err) = abort_err.lock().ok().and_then(|mut g| g.take()) {
            return Err(err);
        }

        let _ = self.event_tx.send(Event {
            kind: EventKind::SegmentProgress {
                done: total,
                total,
                phase: Phase::Merging,
            },
            download_id: cfg.id,
        });

        crate::engine::file_io::migrate_legacy_temp(cfg.id, &cfg.save_path);
        let pdm = crate::engine::file_io::temp_path(cfg.id);
        let seg_count = segments.len();
        let part_dir_merge = part_dir.clone();
        let has_init_map = init_map.is_some();
        let merge_cancel = cancel.clone();
        tokio::task::spawn_blocking(move || -> PdmResult<()> {
            if let Some(parent) = std::path::Path::new(&pdm).parent() {
                std::fs::create_dir_all(parent)?;
            }
            let merge_res = (|| -> PdmResult<()> {
                let mut out_file = std::fs::File::create(&pdm)?;
                // On Linux, `std::io::copy(&mut File, &mut File)` specializes to
                // kernel `copy_file_range` zero-copy. On other platforms, reuse a
                // single 2 MiB buffer instead of `std::io::copy`'s 8 KiB.
                #[cfg(not(target_os = "linux"))]
                let mut copy_buf = vec![0u8; 2 * 1024 * 1024];

                #[cfg(not(target_os = "linux"))]
                let copy_with_buf = |src: &mut dyn Read,
                                     dst: &mut std::fs::File,
                                     buf: &mut [u8]|
                 -> std::io::Result<()> {
                    loop {
                        let n = src.read(buf)?;
                        if n == 0 {
                            break;
                        }
                        dst.write_all(&buf[..n])?;
                    }
                    Ok(())
                };

                if merge_cancel.load(Ordering::Relaxed) {
                    return Err(PdmError::Cancelled);
                }
                if has_init_map {
                    let init_path = part_dir_merge.join("init.part");
                    let mut init_file = std::fs::File::open(&init_path)?;
                    #[cfg(target_os = "linux")]
                    std::io::copy(&mut init_file, &mut out_file)?;
                    #[cfg(not(target_os = "linux"))]
                    copy_with_buf(&mut init_file, &mut out_file, &mut copy_buf)?;
                }
                for i in 0..seg_count {
                    if merge_cancel.load(Ordering::Relaxed) {
                        return Err(PdmError::Cancelled);
                    }
                    let path = part_dir_merge.join(format!("{i:06}.part"));
                    let mut part = std::fs::File::open(&path)?;
                    #[cfg(target_os = "linux")]
                    std::io::copy(&mut part, &mut out_file)?;
                    #[cfg(not(target_os = "linux"))]
                    copy_with_buf(&mut part, &mut out_file, &mut copy_buf)?;
                }
                out_file.sync_all()?;
                Ok(())
            })();
            if merge_res.is_err() {
                // Keep downloaded `.part` segments intact so resume doesn't
                // re-fetch them; only remove the incomplete merged temp file.
                let _ = std::fs::remove_file(&pdm);
                return merge_res;
            }
            let _ = std::fs::remove_dir_all(&part_dir_merge);
            Ok(())
        })
        .await
        .map_err(|e| PdmError::Hls(e.to_string()))??;

        if cancel.load(Ordering::Relaxed) {
            return Err(PdmError::Cancelled);
        }

        crate::engine::file_io::finalize_file(cfg.id, &cfg.save_path)
            .await
            .map_err(PdmError::Io)?;

        log::info!("[ProxyDM] hls id={} done segments={total}", cfg.id);
        let _ = self.event_tx.send(Event {
            kind: EventKind::DownloadCompleted,
            download_id: cfg.id,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_master() {
        let text = r#"#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS="avc1"
low.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1400000,RESOLUTION=1280x720
high.m3u8
"#;
        let p = parse_playlist(text, "https://cdn.example/master.m3u8").unwrap();
        assert!(p.is_master);
        assert_eq!(p.variants.len(), 2);
        assert!(p.variants[1].uri.ends_with("high.m3u8"));
        assert_eq!(p.variants[1].bandwidth, 1_400_000);
    }

    #[test]
    fn parse_media() {
        let text = r#"#EXTM3U
#EXT-X-TARGETDURATION:10
#EXTINF:9.0,
seg0.ts
#EXTINF:9.0,
seg1.ts
#EXT-X-ENDLIST
"#;
        let p = parse_playlist(text, "https://cdn.example/media.m3u8").unwrap();
        assert!(!p.is_master);
        assert_eq!(p.segments.len(), 2);
        assert!(p.segments[0].uri.ends_with("seg0.ts"));
    }

    #[test]
    fn drm_detected() {
        let text = r#"#EXTM3U
#EXT-X-KEY:METHOD=SAMPLE-AES,URI="skd://x",KEYFORMAT="com.apple.streamingkeydelivery"
#EXTINF:1.0,
a.ts
"#;
        let p = parse_playlist(text, "https://cdn.example/a.m3u8").unwrap();
        assert!(p.drm);
        assert!(p.encrypted);
    }

    #[test]
    fn key_method_none_is_not_encrypted_and_ext_x_map_parses() {
        let text = r#"#EXTM3U
#EXT-X-KEY:METHOD=NONE
#EXT-X-MAP:URI="init.mp4",BYTERANGE="720@0"
#EXTINF:4.0,
seg0.m4s
#EXTINF:4.0,
seg1.m4s
#EXT-X-ENDLIST
"#;
        let p = parse_playlist(text, "https://cdn.example/live/stream.m3u8").unwrap();
        assert!(!p.encrypted, "METHOD=NONE must not be treated as encrypted");
        assert!(!p.drm);
        let map = p.init_map.expect("EXT-X-MAP parsed");
        assert_eq!(map.uri, "https://cdn.example/live/init.mp4");
        assert_eq!(
            map.byte_range,
            Some(Task {
                offset: 0,
                length: 720
            })
        );
        assert_eq!(p.segments.len(), 2);
    }

    #[test]
    fn parse_media_byterange_explicit_and_implicit_offsets() {
        let text = r#"#EXTM3U
#EXT-X-VERSION:4
#EXTINF:4.0,
#EXT-X-BYTERANGE:1000@500
media.mp4
#EXTINF:4.0,
#EXT-X-BYTERANGE:2000
media.mp4
#EXT-X-ENDLIST
"#;
        let p = parse_playlist(text, "https://cdn.example/live/stream.m3u8").unwrap();
        assert_eq!(p.segments.len(), 2);
        assert_eq!(
            p.segments[0].byte_range,
            Some(Task {
                offset: 500,
                length: 1000
            })
        );
        assert_eq!(
            p.segments[1].byte_range,
            Some(Task {
                offset: 1500,
                length: 2000
            })
        );
    }

    #[test]
    fn attr_matches_exact_key_not_average_bandwidth_or_quoted_query_and_strips_bom() {
        let text = "\u{FEFF}#EXTM3U\n\
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=900000,BANDWIDTH=2500000,CODECS=\"avc1,mp4a\",RESOLUTION=1920x1080\n\
high.m3u8\n";
        let p = parse_playlist(text, "https://cdn.example/master.m3u8").unwrap();
        assert!(p.is_master);
        assert_eq!(p.variants.len(), 1);
        assert_eq!(p.variants[0].bandwidth, 2_500_000);
        assert_eq!(p.variants[0].codecs, "avc1,mp4a");
        assert_eq!(p.variants[0].resolution, "1920x1080");

        let key_line = "#EXT-X-KEY:URI=\"https://cdn.example/k?METHOD=NONE\",METHOD=AES-128";
        assert_eq!(attr(key_line, "METHOD").as_deref(), Some("AES-128"));
    }

    #[test]
    fn session_key_drm_and_first_line_extm3u_validation() {
        let master = "#EXTM3U\n\
#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES,URI=\"skd://key\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=1000000\n\
v.m3u8\n";
        let p = parse_playlist(master, "https://cdn.example/master.m3u8").unwrap();
        assert!(p.drm);
        assert!(p.encrypted);

        // An HTML page mentioning #EXTM3U mid-body must be rejected.
        let html = "<html><body>Error: expected #EXTM3U header</body></html>";
        assert!(parse_playlist(html, "https://cdn.example/bad.m3u8").is_err());
    }

    #[tokio::test]
    async fn redirected_hls_playlist_resolves_relative_uris_against_final_url() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let resp = match path {
                        "/entry/master.m3u8" => format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/cdn/v2/master.m3u8\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        ),
                        "/cdn/v2/master.m3u8" => {
                            let body = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000000\n720p.m3u8\n";
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        }
                        "/cdn/v2/720p.m3u8" => format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/edge/chunks/index.m3u8\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        ),
                        "/edge/chunks/index.m3u8" => {
                            let body = "#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXT-X-ENDLIST\n";
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        }
                        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string(),
                    };
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        let pool = NetworkPool::new(false);
        let url = format!("http://127.0.0.1:{port}/entry/master.m3u8");
        let media = resolve_media(&url, &HashMap::new(), None, &pool, "test-ua", None)
            .await
            .expect("redirected HLS must resolve relative URIs against final URL");
        assert_eq!(media.segments.len(), 1);
        assert_eq!(
            media.segments[0].uri,
            format!("http://127.0.0.1:{port}/edge/chunks/seg0.ts")
        );
    }
}
