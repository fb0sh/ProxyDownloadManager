//! One HTTP fetch into a file: the request, the status rules, the body loop
//! (throttle, stall detection, buffered writes, stop) and the retry budget.
//! Engines decide what to fetch and where it goes; no engine reads a body.

use crate::engine::chunk::SpanLease;
use crate::engine::file_io::write_at;
use crate::headers::prepare_request;
use crate::network::limiter::MultiLimiter;
use crate::network::protocol::PerfStats;
use crate::retry::{backoff_delay, is_fatal_client_status};
use crate::types::{EngineConfig, PdmError, Phase, Task};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

/// How long a body may sit with no bytes before it is stalled.
/// Limiter waits happen outside this timer.
pub const BODY_IDLE: Duration = Duration::from_secs(30);
/// 2 MiB write buffer (double-buffered via `spawn_blocking`) keeps syscall
/// overhead minimal while `PROGRESS_FLUSH` keeps UI updates responsive.
const WRITE_BUFFER: usize = 2 * 1024 * 1024;
const PROGRESS_FLUSH: Duration = Duration::from_millis(250);
/// Fallback poll cadence when no `Notify` is attached to `stop`.
const STOP_POLL: Duration = Duration::from_millis(100);

/// Reusable double-buffer pair owned by a worker across attempts so the hot
/// body loop performs zero heap allocations per 2 MiB flush.
#[derive(Default)]
pub struct TransferBuffers {
    active: Vec<u8>,
    spare: Vec<u8>,
}

impl TransferBuffers {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ensure `active` (and optionally `spare`) hold at least `target_cap` bytes
    /// without shrinking or discarding existing allocations from prior chunks.
    pub(crate) fn prepare(&mut self, target_cap: usize, need_spare: bool) {
        if self.active.capacity() < self.spare.capacity() {
            std::mem::swap(&mut self.active, &mut self.spare);
        }
        self.active.clear();
        if self.active.capacity() < target_cap {
            self.active.reserve_exact(target_cap);
        }
        self.spare.clear();
        if need_spare && self.spare.capacity() < target_cap {
            self.spare.reserve_exact(target_cap);
        }
    }

    /// After a blocking write recycles a larger buffer into `spare`, hand it
    /// back to `active` when `active` is empty so subsequent chunks avoid
    /// growing a 0-capacity vector from scratch.
    #[inline]
    fn reclaim_larger_spare(&mut self) {
        if self.active.is_empty() && self.active.capacity() < self.spare.capacity() {
            std::mem::swap(&mut self.active, &mut self.spare);
        }
    }

    #[cfg(test)]
    pub(crate) fn capacities(&self) -> (usize, usize) {
        (self.active.capacity(), self.spare.capacity())
    }
}

/// What to ask the server for, and where the answer goes in the file.
#[derive(Debug, Clone, PartialEq)]
pub enum Want {
    /// These bytes, written at their own offset. `length == 0` asks for
    /// everything from `offset` on; a server that ignores that Range sends
    /// the whole object, which then replaces the file from byte 0.
    Range(Task),
    /// The whole object, no Range header, replacing the file from byte 0.
    Whole,
}

/// Outcome of one request.
#[derive(Debug, PartialEq)]
pub enum Attempt {
    /// Everything asked for is in the file.
    Complete,
    /// Some of it is missing: the transfer was stopped, or the body broke
    /// off after making progress. `remaining` is what to ask for next.
    Partial { remaining: Task },
    /// The server did not answer a bounded Range with that range. Nothing
    /// was written; ranged transfer cannot proceed.
    RangeLost,
    /// A client error that must not be retried (401/403/404…).
    Refused(u16),
    /// Nothing new was written. Worth another try.
    Failed(PdmError),
}

/// Outcome of a fetch that retries on its own.
#[derive(Debug, PartialEq)]
pub enum Fetched {
    Complete,
    /// The stop flag was set. Bytes already written stay in the file.
    Stopped,
    RangeLost,
    Failed(PdmError),
}

/// How many more times one fetch may be retried, and how long to wait.
pub struct RetryBudget {
    max: u32,
    left: u32,
    backoff: fn(u32) -> Duration,
}

impl RetryBudget {
    /// Progress was made: the next failure starts from a full budget.
    pub fn reset(&mut self) {
        self.left = self.max;
    }

    /// Spend one retry. The delay to wait first, or `None` when none is left.
    pub fn take(&mut self) -> Option<Duration> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        Some((self.backoff)(self.max - self.left))
    }
}

/// What every fetch of one download shares.
pub struct Transfer {
    pub client: reqwest::Client,
    pub headers: Arc<HashMap<String, String>>,
    pub user_agent: String,
    pub limiter: Arc<MultiLimiter>,
    /// Set to stop every fetch: a user pause, or an abort the engine decided.
    pub stop: Arc<AtomicBool>,
    /// Optional wakeup paired with `stop` for sub-millisecond stop cancellation
    /// without timer polling.
    pub stop_notify: Option<Arc<Notify>>,
    pub max_retries: u32,
    pub perf: Arc<PerfStats>,
    pub idle: Duration,
    pub backoff: fn(u32) -> Duration,
}

impl Transfer {
    pub fn new(
        client: reqwest::Client,
        cfg: &EngineConfig,
        limiter: Arc<MultiLimiter>,
        stop: Arc<AtomicBool>,
        perf: Arc<PerfStats>,
    ) -> Self {
        Self {
            client,
            headers: Arc::new(cfg.headers.clone()),
            user_agent: cfg.user_agent.clone(),
            limiter,
            stop,
            stop_notify: None,
            max_retries: cfg.max_retries,
            perf,
            idle: BODY_IDLE,
            backoff: backoff_delay,
        }
    }

    pub fn with_stop_notify(mut self, notify: Arc<Notify>) -> Self {
        self.stop_notify = Some(notify);
        self
    }

    pub fn retry_budget(&self) -> RetryBudget {
        RetryBudget {
            max: self.max_retries,
            left: self.max_retries,
            backoff: self.backoff,
        }
    }

    pub fn with_client(&self, client: reqwest::Client) -> Self {
        Self {
            client,
            headers: self.headers.clone(),
            user_agent: self.user_agent.clone(),
            limiter: self.limiter.clone(),
            stop: self.stop.clone(),
            stop_notify: self.stop_notify.clone(),
            max_retries: self.max_retries,
            perf: self.perf.clone(),
            idle: self.idle,
            backoff: self.backoff,
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Wait out a backoff. False when the stop flag was set first.
    pub async fn wait(&self, delay: Duration) -> bool {
        if self.stopped() {
            return false;
        }
        if delay.is_zero() {
            return true;
        }
        tokio::select! {
            biased;
            _ = until_stopped(&self.stop, self.stop_notify.as_deref()) => false,
            _ = tokio::time::sleep(delay) => !self.stopped(),
        }
    }

    /// One request. `on_write(offset, len)` is called for every span that
    /// reached the file. Bytes are never written outside what `want` covers.
    pub async fn attempt(
        &self,
        url: &str,
        file: &std::fs::File,
        want: &Want,
        expected_total: u64,
        on_write: &(dyn Fn(u64, u64) + Sync),
    ) -> Attempt {
        self.attempt_leased(url, file, want, expected_total, None, on_write)
            .await
    }

    /// One request with an optional `SpanLease` allowing idle sibling workers
    /// to dynamically steal the uncommitted upper half of a slow tail chunk.
    pub async fn attempt_leased(
        &self,
        url: &str,
        file: &std::fs::File,
        want: &Want,
        expected_total: u64,
        lease: Option<&SpanLease>,
        on_write: &(dyn Fn(u64, u64) + Sync),
    ) -> Attempt {
        let file = match file.try_clone() {
            Ok(f) => Arc::new(f),
            Err(e) => return Attempt::Failed(PdmError::Io(e.to_string())),
        };
        let mut buffers = TransferBuffers::new();
        self.attempt_leased_buffered(
            url,
            &file,
            want,
            expected_total,
            lease,
            &mut buffers,
            on_write,
        )
        .await
    }

    /// High-throughput entry point reusing worker-owned double buffers and an
    /// `Arc<std::fs::File>` so blocking disk writes run off Tokio's async pool.
    pub async fn attempt_leased_buffered(
        &self,
        url: &str,
        file: &Arc<std::fs::File>,
        want: &Want,
        expected_total: u64,
        lease: Option<&SpanLease>,
        buffers: &mut TransferBuffers,
        on_write: &(dyn Fn(u64, u64) + Sync),
    ) -> Attempt {
        self.attempt_leased_buffered_with_base(
            url,
            file,
            want,
            expected_total,
            lease,
            0,
            None,
            buffers,
            on_write,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn attempt_leased_buffered_with_base(
        &self,
        url: &str,
        file: &Arc<std::fs::File>,
        want: &Want,
        expected_total: u64,
        lease: Option<&SpanLease>,
        write_base: u64,
        mut fell_back_to_whole: Option<&mut bool>,
        buffers: &mut TransferBuffers,
        on_write: &(dyn Fn(u64, u64) + Sync),
    ) -> Attempt {
        let mut range_buf = [0u8; 64];
        let (task, range): (Task, Option<&str>) = match want {
            Want::Whole => (
                Task {
                    offset: 0,
                    length: 0,
                },
                None,
            ),
            Want::Range(task) => {
                let len = {
                    use std::io::Write;
                    let mut cur = std::io::Cursor::new(&mut range_buf[..]);
                    if task.length == 0 {
                        let _ = write!(cur, "bytes={}-", task.offset);
                    } else {
                        let end = task.offset.saturating_add(task.length).saturating_sub(1);
                        let _ = write!(cur, "bytes={}-{}", task.offset, end);
                    }
                    cur.position() as usize
                };
                (task.clone(), std::str::from_utf8(&range_buf[..len]).ok())
            }
        };
        let req = prepare_request(self.client.get(url), &self.headers, &self.user_agent, range);
        log::debug!(
            "[ProxyDM] transfer offset={} range={:?}",
            task.offset,
            range
        );
        let resp =
            match send_headers_notified(req, Some(&self.stop), self.stop_notify.as_deref()).await {
                Ok(resp) => resp,
                Err(HeaderWait::Cancelled) => return Attempt::Partial { remaining: task },
                Err(HeaderWait::TimedOut) => {
                    return Attempt::Failed(PdmError::Timeout(HeaderWait::TimedOut.to_string()));
                }
                Err(HeaderWait::Failed(msg)) => {
                    log::error!(
                        "[ProxyDM] transfer REQUEST ERROR offset={}: {}",
                        task.offset,
                        msg
                    );
                    return Attempt::Failed(PdmError::Network(msg));
                }
            };

        self.perf.note_header(resp.version());
        let status = resp.status();
        if task.offset == 0 {
            log::info!(
                "[ProxyDM] transfer offset=0 HTTP {} range={:?}",
                status,
                range
            );
            log::debug!(
                "[net] offset=0 protocol={} status={}",
                crate::network::protocol::protocol_label(resp.version()),
                status.as_u16()
            );
        } else {
            log::debug!("[ProxyDM] transfer offset={} HTTP {}", task.offset, status);
        }

        if self.stopped() {
            // Nothing written yet: hand the whole request back so a resume
            // snapshot taken now still covers it.
            return Attempt::Partial { remaining: task };
        }

        // `at`: where this body starts in the file. `cap`: how many of its
        // bytes belong there; 0 reads until the body ends.
        let mut at = task.offset;
        let mut cap = task.length;
        // Some origins cap how much one response may carry, so a 206 can end
        // short of the object. The rest is then another request.
        let mut stops_short_of_the_object = false;
        let accepted = if range.is_some() {
            status == reqwest::StatusCode::OK || status == reqwest::StatusCode::PARTIAL_CONTENT
        } else {
            status.is_success()
        };
        if !accepted {
            let code = status.as_u16();
            log::info!(
                "[ProxyDM] transfer offset={} HTTP {} range={:?}",
                task.offset,
                code,
                range
            );
            return if is_fatal_client_status(code) {
                Attempt::Refused(code)
            } else {
                Attempt::Failed(PdmError::Http(code))
            };
        }
        let resp_content_length = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());

        if range.is_some() && status == reqwest::StatusCode::OK {
            // The server ignored the range. An open-ended request takes the
            // whole object from byte 0 instead. A bounded one may only keep a
            // full object that is no longer than the bytes it asked for;
            // anything else must not be written at this offset.
            if task.length == 0 {
                at = 0;
                if let Some(flag) = fell_back_to_whole.as_deref_mut() {
                    *flag = true;
                }
            } else if task.offset > 0
                || (expected_total > 0 && task.length < expected_total)
                || matches!(resp_content_length, Some(n) if n > task.length)
            {
                log::warn!(
                    "[ProxyDM] server ignored Range header (HTTP 200), offset={}",
                    task.offset
                );
                return Attempt::RangeLost;
            }
        }
        if range.is_some() && status == reqwest::StatusCode::PARTIAL_CONTENT {
            let header = resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok());
            let Some((start, end, total)) = header.and_then(parse_content_range) else {
                log::warn!(
                    "[ProxyDM] 206 with missing or bad Content-Range {:?} offset={}",
                    header,
                    task.offset
                );
                return Attempt::RangeLost;
            };
            let requested_end = if task.length == 0 {
                u64::MAX
            } else {
                task.offset.saturating_add(task.length).saturating_sub(1)
            };
            if !validate_content_range(
                task.offset,
                requested_end,
                start,
                end,
                total,
                expected_total,
            ) {
                log::warn!(
                    "[ProxyDM] Content-Range {start}-{end}/{total:?} != requested {}-{} total={expected_total}",
                    task.offset, requested_end
                );
                return Attempt::RangeLost;
            }
            // A short Content-Range caps the body early; the unread tail of a
            // bounded request is handed back as the remainder.
            let Some(sent) = (end - start).checked_add(1) else {
                return Attempt::RangeLost;
            };
            cap = if task.length == 0 {
                sent
            } else {
                task.length.min(sent)
            };
            // An open-ended request is only done when the slice reaches the
            // end of the object. `end + 1 < total` without overflowing.
            stops_short_of_the_object =
                task.length == 0 && total.is_some_and(|total| end < total.saturating_sub(1));
        }
        if at == 0 && task.length == 0 {
            let f = Arc::clone(file);
            match tokio::task::spawn_blocking(move || f.set_len(0)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Attempt::Failed(PdmError::Io(e.to_string())),
                Err(e) => return Attempt::Failed(PdmError::Io(e.to_string())),
            }
        }

        let stream = resp.bytes_stream();
        use futures_util::StreamExt;
        let mut stream = std::pin::pin!(stream);
        let mut committed = 0u64;
        let mut pending_write: Option<PendingWrite> = None;
        let mut noted_body = false;
        let mut pending_limit_bytes = 0u64;

        // Size buffers from known byte cap or response Content-Length so small
        // files and HLS segments don't eagerly allocate 4 MiB per worker while
        // reusing existing worker capacity across subsequent chunks/retries.
        let (target_cap, need_spare) = if cap > 0 {
            (
                cap.min(WRITE_BUFFER as u64) as usize,
                cap > WRITE_BUFFER as u64,
            )
        } else if let Some(cl) = resp_content_length {
            (
                cl.min(WRITE_BUFFER as u64) as usize,
                cl > WRITE_BUFFER as u64,
            )
        } else {
            (WRITE_BUFFER, true)
        };
        buffers.prepare(target_cap, need_spare);

        let has_lease_cap = lease.is_some() && task.length > 0;
        let bounded = cap > 0 || has_lease_cap;

        // Single pinned timer reused for the entire body loop — zero per-chunk
        // timer allocations and zero per-chunk Instant::now() syscalls.
        let half_idle = (self.idle / 2).max(Duration::from_millis(10));
        let tick_interval = if self.stop_notify.is_some() {
            PROGRESS_FLUSH.min(half_idle)
        } else {
            PROGRESS_FLUSH.min(STOP_POLL).min(half_idle)
        };
        let mut now = tokio::time::Instant::now();
        let mut idle_deadline = now + self.idle;
        let mut flush_due = now + PROGRESS_FLUSH;
        let mut got_data_since_tick = false;
        let timer = tokio::time::sleep_until(now + tick_interval);
        tokio::pin!(timer);

        // Pin one stop waiter outside the loop so polling per chunk never
        // re-registers/locks the Notify waiter list across concurrent workers.
        // When no Notify is attached, `timer` already polls `self.stopped()` at
        // `<= STOP_POLL`, so `stop_fut` stays a zero-cost `pending()`.
        let stop_fut = async {
            if let Some(notify) = self.stop_notify.as_deref() {
                until_stopped(&self.stop, Some(notify)).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::pin!(stop_fut);

        let end = loop {
            if self.stopped() {
                break BodyEnd::Stopped;
            }

            // Biased priority: (1) immediate stop, (2) 250ms progress/idle timer
            // so a rate-limited fast stream never starves progress flushes until
            // the 2 MiB buffer fills, (3) next network chunk.
            let next = tokio::select! {
                biased;
                _ = &mut stop_fut => break BodyEnd::Stopped,
                _ = &mut timer => None,
                next = stream.next() => Some(next),
            };

            let Some(next) = next else {
                // Timer tick: check stop, idle deadline, and periodic progress flush.
                if self.stopped() {
                    break BodyEnd::Stopped;
                }
                now = tokio::time::Instant::now();
                if got_data_since_tick {
                    idle_deadline = now + self.idle.saturating_sub(tick_interval / 2);
                    got_data_since_tick = false;
                } else if now >= idle_deadline {
                    log::debug!(
                        "[ProxyDM] body idle offset={} written={} for {}s",
                        at,
                        committed,
                        self.idle.as_secs()
                    );
                    break BodyEnd::Idle;
                }
                if (!buffers.active.is_empty() || pending_write.is_some()) && now >= flush_due {
                    // Drain any batched limiter tokens before flushing to disk.
                    if pending_limit_bytes > 0 && !self.limiter.is_unlimited() {
                        let n = std::mem::take(&mut pending_limit_bytes);
                        tokio::select! {
                            biased;
                            _ = self.limiter.wait_n(n) => {}
                            _ = until_stopped(&self.stop, self.stop_notify.as_deref()) => {}
                        }
                        now = tokio::time::Instant::now();
                        idle_deadline = now + self.idle;
                    }
                    // Socket is currently quiet: flush and complete so progress
                    // reaches the ledger/UI within PROGRESS_FLUSH.
                    match submit_write(
                        file,
                        &mut buffers.active,
                        &mut buffers.spare,
                        &mut pending_write,
                        at,
                        write_base,
                        &mut committed,
                        lease,
                        on_write,
                    )
                    .await
                    {
                        Ok(true) => break BodyEnd::Ended,
                        Ok(false) => {
                            match complete_pending_write(
                                &mut pending_write,
                                &mut buffers.spare,
                                lease,
                                on_write,
                            )
                            .await
                            {
                                Ok((n, reached_limit)) => {
                                    committed += n;
                                    buffers.reclaim_larger_spare();
                                    if reached_limit {
                                        break BodyEnd::Ended;
                                    }
                                }
                                Err(e) => break BodyEnd::WriteFailed(e),
                            }
                        }
                        Err(e) => break BodyEnd::WriteFailed(e),
                    }
                    now = tokio::time::Instant::now();
                    flush_due = now + PROGRESS_FLUSH;
                }
                let next_wake = (now + tick_interval).min(idle_deadline);
                timer.as_mut().reset(next_wake);
                continue;
            };

            let chunk = match next {
                Some(Ok(chunk)) => chunk,
                Some(Err(e)) => break BodyEnd::Broken(e.to_string()),
                None => break BodyEnd::Ended,
            };
            if chunk.is_empty() {
                continue;
            }
            got_data_since_tick = true;
            if !noted_body {
                noted_body = true;
                self.perf.note_body();
            }

            // Batched rate-limiter acquisition: avoids per-16 KiB Mutex<Bucket>
            // contention across 64 concurrent workers while staying smooth.
            let batch_threshold = self.limiter.batch_bytes();
            if batch_threshold > 0 {
                pending_limit_bytes += chunk.len() as u64;
                if pending_limit_bytes >= batch_threshold {
                    let n = std::mem::take(&mut pending_limit_bytes);
                    // A stop ends the throttle wait: the bytes are already here, and
                    // a tight limit must not hold a pause.
                    tokio::select! {
                        biased;
                        _ = self.limiter.wait_n(n) => {}
                        _ = until_stopped(&self.stop, self.stop_notify.as_deref()) => {}
                    }
                    // Idle starts after throttling. A user limit must not look like a stall.
                    now = tokio::time::Instant::now();
                    idle_deadline = now + self.idle;
                    got_data_since_tick = false;
                }
            } else {
                pending_limit_bytes = 0;
            }

            // Flush before extending if this chunk would push `buffers.active`
            // past `WRITE_BUFFER`, avoiding Vec's 2 MiB -> 4 MiB doubling realloc.
            if !buffers.active.is_empty() && buffers.active.len() + chunk.len() > WRITE_BUFFER {
                match submit_write(
                    file,
                    &mut buffers.active,
                    &mut buffers.spare,
                    &mut pending_write,
                    at,
                    write_base,
                    &mut committed,
                    lease,
                    on_write,
                )
                .await
                {
                    Ok(true) => break BodyEnd::Ended,
                    Ok(false) => {}
                    Err(e) => break BodyEnd::WriteFailed(e),
                }
                now = tokio::time::Instant::now();
                flush_due = now + PROGRESS_FLUSH;
                idle_deadline = now + self.idle;
                got_data_since_tick = false;
            }

            buffers.active.extend_from_slice(&chunk);

            // Bound the write to what was asked for (and any dynamically shrunk
            // lease upper bound via lock-free AtomicU64 load).
            let effective_cap = if has_lease_cap {
                let lease_cap = lease.unwrap().limit_end().saturating_sub(at);
                if cap > 0 {
                    cap.min(lease_cap)
                } else {
                    lease_cap
                }
            } else {
                cap
            };
            let inflight_len = pending_write.as_ref().map(|p| p.len).unwrap_or(0);
            let queued = committed + inflight_len + buffers.active.len() as u64;
            if bounded && queued >= effective_cap {
                let keep = effective_cap.saturating_sub(committed + inflight_len) as usize;
                buffers.active.truncate(keep);
                break BodyEnd::Ended;
            }
            if buffers.active.len() >= WRITE_BUFFER {
                match submit_write(
                    file,
                    &mut buffers.active,
                    &mut buffers.spare,
                    &mut pending_write,
                    at,
                    write_base,
                    &mut committed,
                    lease,
                    on_write,
                )
                .await
                {
                    Ok(true) => break BodyEnd::Ended,
                    Ok(false) => {}
                    Err(e) => break BodyEnd::WriteFailed(e),
                }
                now = tokio::time::Instant::now();
                flush_due = now + PROGRESS_FLUSH;
                idle_deadline = now + self.idle;
                got_data_since_tick = false;
            }
        };

        // Drain any remaining batched limiter tokens on clean completion (not stop).
        if pending_limit_bytes > 0
            && !self.stopped()
            && !self.limiter.is_unlimited()
            && matches!(end, BodyEnd::Ended)
        {
            tokio::select! {
                biased;
                _ = self.limiter.wait_n(pending_limit_bytes) => {}
                _ = until_stopped(&self.stop, self.stop_notify.as_deref()) => {}
            }
        }

        // Complete any in-flight blocking write and flush whatever remains in `active`.
        let mut end = end;
        if pending_write.is_some() {
            match complete_pending_write(&mut pending_write, &mut buffers.spare, lease, on_write)
                .await
            {
                Ok((n, reached_limit)) => {
                    committed += n;
                    if reached_limit {
                        buffers.active.clear();
                    }
                }
                Err(e) => {
                    buffers.active.clear();
                    end = BodyEnd::WriteFailed(e);
                }
            }
        }
        if !matches!(end, BodyEnd::WriteFailed(_)) && !buffers.active.is_empty() {
            match submit_write(
                file,
                &mut buffers.active,
                &mut buffers.spare,
                &mut pending_write,
                at,
                write_base,
                &mut committed,
                lease,
                on_write,
            )
            .await
            {
                Ok(true) => {}
                Ok(false) => {
                    match complete_pending_write(
                        &mut pending_write,
                        &mut buffers.spare,
                        lease,
                        on_write,
                    )
                    .await
                    {
                        Ok((n, _)) => committed += n,
                        Err(e) => end = BodyEnd::WriteFailed(e),
                    }
                }
                Err(e) => end = BodyEnd::WriteFailed(e),
            }
        }
        buffers.reclaim_larger_spare();

        let written = committed;
        let target_length = match lease {
            Some(l) if task.length > 0 => l.limit_end().saturating_sub(at).min(task.length),
            _ => task.length,
        };

        let remaining = if task.length == 0 {
            // An open-ended body that ended on its own is all there is —
            // unless its Content-Range stopped short of the object, in which
            // case the slice that is left is another request.
            if matches!(end, BodyEnd::Ended) && !stops_short_of_the_object {
                return Attempt::Complete;
            }
            Task {
                offset: at.saturating_add(written),
                length: 0,
            }
        } else if written < target_length {
            Task {
                offset: at.saturating_add(written),
                length: target_length - written,
            }
        } else {
            return Attempt::Complete;
        };
        // Local disk I/O errors must always surface as `Attempt::Failed(Io)`
        // rather than `Attempt::Partial`, so callers spend retry budget instead
        // of resetting it on a full disk (in concurrent mode `lease.finish()`
        // still preserves every committed byte).
        if let BodyEnd::WriteFailed(e) = end {
            return Attempt::Failed(PdmError::Io(format!("write_at error: {e}")));
        }
        // Bytes that reached the file are never fetched twice: the rest is
        // handed back even when this request ended in an error.
        if written > 0 || self.stopped() {
            return Attempt::Partial { remaining };
        }
        Attempt::Failed(match end {
            BodyEnd::WriteFailed(e) => PdmError::Io(format!("write_at error: {e}")),
            BodyEnd::Idle => PdmError::Timeout(format!("no data for {}s", self.idle.as_secs())),
            BodyEnd::Broken(e) => PdmError::Network(format!("Stream error: {e}")),
            BodyEnd::Ended | BodyEnd::Stopped => {
                PdmError::Network("the body ended before any data".into())
            }
        })
    }

    /// Fetch `want` to the end: retries with backoff, continues after a body
    /// that broke off, and returns as soon as the stop flag is set.
    /// `on_phase` hears `Retrying` before a backoff and `Downloading` after it.
    pub async fn fetch(
        &self,
        url: &str,
        file: &std::fs::File,
        want: Want,
        expected_total: u64,
        on_write: &(dyn Fn(u64, u64) + Sync),
        on_phase: &(dyn Fn(Phase) + Sync),
    ) -> Fetched {
        let file = match file.try_clone() {
            Ok(f) => Arc::new(f),
            Err(e) => return Fetched::Failed(PdmError::Io(e.to_string())),
        };
        let mut buffers = TransferBuffers::new();
        self.fetch_buffered(
            url,
            &file,
            want,
            expected_total,
            &mut buffers,
            on_write,
            on_phase,
        )
        .await
    }

    /// Fetch `want` reusing caller-owned `Arc<std::fs::File>` and `TransferBuffers`.
    pub async fn fetch_buffered(
        &self,
        url: &str,
        file: &Arc<std::fs::File>,
        want: Want,
        expected_total: u64,
        buffers: &mut TransferBuffers,
        on_write: &(dyn Fn(u64, u64) + Sync),
        on_phase: &(dyn Fn(Phase) + Sync),
    ) -> Fetched {
        self.fetch_buffered_with_base(
            url,
            file,
            want,
            expected_total,
            0,
            buffers,
            on_write,
            on_phase,
        )
        .await
    }

    /// Fetch a byte range into a dedicated per-segment file starting at file
    /// offset `0` (subtracting the initial range offset on write). Prevents
    /// multi-GB sparse/zero-filled holes when downloading HLS `#EXT-X-BYTERANGE`
    /// segments on non-sparse filesystems (Windows NTFS, FAT32, exFAT, HFS+).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn fetch_buffered_zero_based(
        &self,
        url: &str,
        file: &Arc<std::fs::File>,
        want: Want,
        expected_total: u64,
        buffers: &mut TransferBuffers,
        on_write: &(dyn Fn(u64, u64) + Sync),
        on_phase: &(dyn Fn(Phase) + Sync),
    ) -> Fetched {
        let write_base = match &want {
            Want::Range(task) => task.offset,
            Want::Whole => 0,
        };
        self.fetch_buffered_with_base(
            url,
            file,
            want,
            expected_total,
            write_base,
            buffers,
            on_write,
            on_phase,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_buffered_with_base(
        &self,
        url: &str,
        file: &Arc<std::fs::File>,
        want: Want,
        expected_total: u64,
        write_base: u64,
        buffers: &mut TransferBuffers,
        on_write: &(dyn Fn(u64, u64) + Sync),
        on_phase: &(dyn Fn(Phase) + Sync),
    ) -> Fetched {
        // A server asked for the whole object has not shown it honors Range,
        // so a broken body starts over instead of asking for the tail.
        let mut whole = want == Want::Whole;
        let mut want = want;
        let mut budget = self.retry_budget();
        // Furthest byte any attempt reached: only passing it is progress, so
        // a body that keeps restarting from 0 cannot retry forever.
        let mut reached = match &want {
            Want::Range(task) => task.offset,
            Want::Whole => 0,
        };
        loop {
            let mut fell_back = false;
            let outcome = self
                .attempt_leased_buffered_with_base(
                    url,
                    file,
                    &want,
                    expected_total,
                    None,
                    write_base,
                    Some(&mut fell_back),
                    buffers,
                    on_write,
                )
                .await;
            if fell_back && !whole {
                // Server ignored our open-ended Range (HTTP 200) and truncated
                // the partial file to byte 0. Switch to Whole mode and reset
                // `reached` so retries never request a stale Range offset into
                // a truncated file and forward progress from 0 refills budget.
                whole = true;
                want = Want::Whole;
                reached = 0;
            }
            let failure = match outcome {
                Attempt::Complete => return Fetched::Complete,
                Attempt::RangeLost => return Fetched::RangeLost,
                Attempt::Refused(code) => return Fetched::Failed(PdmError::Http(code)),
                Attempt::Failed(error) => error,
                Attempt::Partial { remaining } => {
                    if self.stopped() {
                        return Fetched::Stopped;
                    }
                    self.perf.note_stall();
                    let offset = remaining.offset;
                    if !whole {
                        want = Want::Range(remaining);
                    }
                    if offset > reached {
                        reached = offset;
                        budget.reset();
                        continue;
                    }
                    PdmError::Network("the body broke off without new data".into())
                }
            };
            if self.stopped() {
                return Fetched::Stopped;
            }
            let Some(delay) = budget.take() else {
                return Fetched::Failed(PdmError::RetriesExhausted(Box::new(failure)));
            };
            log::warn!("[ProxyDM] transfer failed, retrying in {delay:?}: {failure}");
            self.perf.note_retry();
            on_phase(Phase::Retrying);
            if !self.wait(delay).await {
                return Fetched::Stopped;
            }
            on_phase(Phase::Downloading);
        }
    }
}

struct PendingWrite {
    handle: tokio::task::JoinHandle<(std::io::Result<()>, Vec<u8>)>,
    offset: u64,
    len: u64,
}

async fn complete_pending_write(
    pending: &mut Option<PendingWrite>,
    spare: &mut Vec<u8>,
    lease: Option<&SpanLease>,
    on_write: &(dyn Fn(u64, u64) + Sync),
) -> std::io::Result<(u64, bool)> {
    let Some(pw) = pending.take() else {
        return Ok((0, false));
    };
    let (res, mut recycled) = pw
        .handle
        .await
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    recycled.clear();
    *spare = recycled;
    match res {
        Ok(()) => {
            if let Some(lease) = lease {
                let (committed, done) = lease.commit_write();
                on_write(pw.offset, committed);
                Ok((committed, done))
            } else {
                on_write(pw.offset, pw.len);
                Ok((pw.len, false))
            }
        }
        Err(e) => {
            if let Some(lease) = lease {
                lease.rollback_write();
            }
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn submit_write(
    file: &Arc<std::fs::File>,
    buf: &mut Vec<u8>,
    spare: &mut Vec<u8>,
    pending: &mut Option<PendingWrite>,
    at: u64,
    write_base: u64,
    committed: &mut u64,
    lease: Option<&SpanLease>,
    on_write: &(dyn Fn(u64, u64) + Sync),
) -> std::io::Result<bool> {
    if pending.is_some() {
        let (n, reached_limit) = complete_pending_write(pending, spare, lease, on_write).await?;
        *committed += n;
        if reached_limit {
            buf.clear();
            return Ok(true);
        }
    }
    if buf.is_empty() {
        return Ok(lease.is_some_and(|l| l.limit_end() <= at + *committed));
    }
    let (logical_off, allow) = if let Some(lease) = lease {
        let (off, allow) = lease.begin_write(buf.len());
        if allow == 0 {
            buf.clear();
            return Ok(true);
        }
        (off, allow)
    } else {
        (at + *committed, buf.len())
    };
    let disk_off = logical_off.saturating_sub(write_base);

    let to_write = std::mem::take(buf);
    *buf = std::mem::take(spare);
    buf.clear();

    let f = Arc::clone(file);
    let handle = tokio::task::spawn_blocking(move || {
        let res = write_at(&f, &to_write[..allow], disk_off);
        (res, to_write)
    });
    *pending = Some(PendingWrite {
        handle,
        offset: logical_off,
        len: allow as u64,
    });
    Ok(false)
}

/// How a response body stopped being read.
enum BodyEnd {
    /// The server finished it, or it reached the cap.
    Ended,
    Stopped,
    /// No bytes for the whole idle window.
    Idle,
    Broken(String),
    WriteFailed(std::io::Error),
}

/// `Content-Range: bytes start-end/total` (`total` may be `*`).
/// RFC 9110 §14.4: range unit `bytes` is case-insensitive.
fn parse_content_range(header: &str) -> Option<(u64, u64, Option<u64>)> {
    let trimmed = header.trim();
    if trimmed.len() < 6 || !trimmed[..5].eq_ignore_ascii_case("bytes") {
        return None;
    }
    let after_unit = &trimmed[5..];
    if !after_unit
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_whitespace)
    {
        return None;
    }
    let rest = after_unit.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end: u64 = end.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        s => Some(s.parse().ok()?),
    };
    Some((start, end, total))
}

/// A 206 is usable only when the returned interval sits inside the request
/// and, when we already know the object size, the total matches.
fn validate_content_range(
    requested_start: u64,
    requested_end: u64,
    actual_start: u64,
    actual_end: u64,
    actual_total: Option<u64>,
    expected_total: u64,
) -> bool {
    if actual_start != requested_start || actual_end < actual_start || actual_end > requested_end {
        return false;
    }
    if (actual_end - actual_start).checked_add(1).is_none() {
        return false;
    }
    if let Some(total) = actual_total {
        // RFC 9110 §14.4: last-pos must be strictly less than complete-length.
        if actual_end >= total {
            return false;
        }
        if expected_total > 0 && total != expected_total {
            return false;
        }
    }
    true
}

/// Why waiting for response headers failed. The body is not covered:
/// reqwest's request timeout would abort a multi-gigabyte transfer.
#[derive(Debug)]
pub enum HeaderWait {
    Cancelled,
    TimedOut,
    Failed(String),
}

impl std::fmt::Display for HeaderWait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::TimedOut => f.write_str("timed out waiting for response headers"),
            Self::Failed(msg) => f.write_str(msg),
        }
    }
}

/// Send a request and wait only for the response headers.
pub async fn send_headers(
    req: reqwest::RequestBuilder,
    cancel: Option<&AtomicBool>,
) -> Result<reqwest::Response, HeaderWait> {
    send_headers_notified(req, cancel, None).await
}

/// Send a request and wait only for response headers, waking immediately when
/// `notify` fires alongside `cancel`.
pub async fn send_headers_notified(
    req: reqwest::RequestBuilder,
    cancel: Option<&AtomicBool>,
    notify: Option<&Notify>,
) -> Result<reqwest::Response, HeaderWait> {
    let fut = req.send();
    tokio::pin!(fut);
    let timeout = tokio::time::sleep(std::time::Duration::from_secs(30));
    tokio::pin!(timeout);
    tokio::select! {
        biased;
        _ = until_cancelled_notified(cancel, notify) => Err(HeaderWait::Cancelled),
        result = &mut fut => match result {
            Ok(resp) => Ok(resp),
            Err(e) => {
                let mut msg = e.to_string();
                let mut src = std::error::Error::source(&e);
                while let Some(s) = src {
                    msg.push_str(&format!(": {s}"));
                    src = s.source();
                }
                Err(HeaderWait::Failed(msg))
            }
        },
        _ = &mut timeout => Err(HeaderWait::TimedOut),
    }
}

async fn until_stopped(flag: &AtomicBool, notify: Option<&Notify>) {
    if let Some(notify) = notify {
        loop {
            if flag.load(Ordering::Acquire) {
                return;
            }
            let notified = notify.notified();
            tokio::pin!(notified);
            // Register in Notify's waiter list BEFORE re-checking `flag`, closing
            // the lost-wakeup race when `stop.store(true)` + `notify_waiters()`
            // fires concurrently.
            notified.as_mut().enable();
            if flag.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    } else {
        loop {
            if flag.load(Ordering::Acquire) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

async fn until_cancelled_notified(cancel: Option<&AtomicBool>, notify: Option<&Notify>) {
    let Some(flag) = cancel else {
        std::future::pending::<()>().await;
        return;
    };
    until_stopped(flag, notify).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize};
    use std::sync::Mutex;
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn content_range_accepts_exact_match() {
        assert!(validate_content_range(0, 99, 0, 99, Some(100), 100));
        assert!(validate_content_range(50, 99, 50, 80, Some(100), 100));
    }

    #[test]
    fn content_range_rejects_bad_start_end_and_total() {
        assert!(!validate_content_range(10, 20, 0, 20, Some(100), 100));
        assert!(!validate_content_range(0, 10, 0, 11, Some(100), 100));
        assert!(!validate_content_range(0, 10, 5, 4, Some(100), 100));
        assert!(!validate_content_range(0, 10, 0, 10, Some(99), 100));
    }

    #[test]
    fn content_range_missing_total_ok_when_size_unknown() {
        assert!(validate_content_range(0, 10, 0, 10, None, 0));
        assert!(validate_content_range(0, 10, 0, 10, None, 100));
    }

    #[test]
    fn parse_content_range_star_total() {
        assert_eq!(parse_content_range("bytes 0-9/*"), Some((0, 9, None)));
        assert_eq!(
            parse_content_range("bytes 8-15/100"),
            Some((8, 15, Some(100)))
        );
        assert_eq!(
            parse_content_range("Bytes  8-15/100"),
            Some((8, 15, Some(100)))
        );
        assert_eq!(parse_content_range("BYTES 0-9/*"), Some((0, 9, None)));
        assert_eq!(parse_content_range("bytes0-9/10"), None);
        assert_eq!(parse_content_range("not-a-range"), None);
    }

    #[test]
    fn body_idle_is_thirty_seconds() {
        assert_eq!(BODY_IDLE, Duration::from_secs(30));
    }

    #[test]
    fn a_retry_budget_runs_out_and_refills_on_progress() {
        let mut budget = RetryBudget {
            max: 2,
            left: 2,
            backoff: |attempt| Duration::from_secs(attempt as u64),
        };
        assert_eq!(budget.take(), Some(Duration::from_secs(1)));
        assert_eq!(budget.take(), Some(Duration::from_secs(2)));
        assert_eq!(budget.take(), None);
        budget.reset();
        assert_eq!(budget.take(), Some(Duration::from_secs(1)));
    }

    /// What the origin does with one connection. Connections take the steps
    /// in order; once they run out the origin stops accepting.
    #[derive(Clone)]
    enum Step {
        /// Close without answering.
        Drop,
        /// Answer with this status and no body.
        Status(u16),
        /// 200 with the whole object, whatever was asked.
        Whole,
        /// 200 with the whole object's length, cut off after this many bytes.
        Cut(usize),
        /// 206 with the bytes asked for.
        Range,
        /// 206 limited to this many bytes of what was asked for — an origin
        /// that caps how much one response may carry.
        Slice(usize),
        /// 206, one byte at a time, faster than the idle window.
        Trickle,
        /// 206, a few bytes, then silence while the socket stays open.
        Stall,
        /// 206, a first slice, a pause, then the rest. The pause is long
        /// enough for the client to read the slice and enter the limiter.
        Split { first: usize, gap: Duration },
    }

    /// Byte `i` of the object every step serves.
    fn object(len: u64) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    /// `(start, end)` of the Range header, `end` inclusive when given.
    fn requested_range(req: &str) -> Option<(u64, Option<u64>)> {
        for line in req.lines() {
            let line = line.trim();
            if line.len() < 6 || !line[..6].eq_ignore_ascii_case("range:") {
                continue;
            }
            let spec = line[6..].trim().strip_prefix("bytes=")?;
            let (start, end) = spec.split_once('-')?;
            let end = end.trim();
            return Some((
                start.trim().parse().ok()?,
                if end.is_empty() {
                    None
                } else {
                    Some(end.parse().ok()?)
                },
            ));
        }
        None
    }

    async fn read_http(stream: &mut tokio::net::TcpStream) -> Option<String> {
        let mut total = Vec::new();
        let mut buf = [0u8; 2048];
        loop {
            let n = stream.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                return None;
            }
            total.extend_from_slice(&buf[..n]);
            if total.windows(4).any(|w| w == b"\r\n\r\n") || total.len() > 8192 {
                break;
            }
        }
        Some(String::from_utf8_lossy(&total).into_owned())
    }

    /// A local origin for an object of `total` bytes. Returns its URL and
    /// the number of requests it has answered.
    async fn origin(total: u64, steps: Vec<Step>) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        tokio::spawn(async move {
            for step in steps {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(answer(stream, step, total, seen.clone()));
            }
        });
        (format!("http://127.0.0.1:{port}/file.bin"), hits)
    }

    async fn answer(
        mut stream: tokio::net::TcpStream,
        step: Step,
        total: u64,
        hits: Arc<AtomicUsize>,
    ) {
        let Some(req) = read_http(&mut stream).await else {
            return;
        };
        hits.fetch_add(1, Ordering::Relaxed);
        let body = object(total);
        let (start, end) = match requested_range(&req) {
            Some((start, end)) => (start, end.unwrap_or(total - 1)),
            None => (0, total - 1),
        };
        let slice = &body[start as usize..=end as usize];
        let partial = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            slice.len()
        );
        let whole =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
        match step {
            Step::Drop => return,
            Step::Status(code) => {
                let head = format!(
                    "HTTP/1.1 {code} Status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes()).await;
            }
            Step::Whole => {
                let _ = stream.write_all(whole.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
            Step::Cut(sent) => {
                let _ = stream.write_all(whole.as_bytes()).await;
                let _ = stream.write_all(&body[..sent]).await;
                let _ = stream.flush().await;
                return;
            }
            Step::Range => {
                let _ = stream.write_all(partial.as_bytes()).await;
                let _ = stream.write_all(slice).await;
            }
            Step::Slice(cap) => {
                // A 206 that carries only the first `cap` bytes of the range
                // that was asked for, and says so in its Content-Range.
                let end = (start + cap as u64).saturating_sub(1).min(end).max(start);
                let slice = &body[start as usize..=end as usize];
                let capped = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    slice.len()
                );
                let _ = stream.write_all(capped.as_bytes()).await;
                let _ = stream.write_all(slice).await;
            }
            Step::Trickle => {
                let _ = stream.write_all(partial.as_bytes()).await;
                for byte in slice {
                    if stream.write_all(&[*byte]).await.is_err() {
                        return;
                    }
                    let _ = stream.flush().await;
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
            }
            Step::Stall => {
                let _ = stream.write_all(partial.as_bytes()).await;
                let _ = stream.write_all(&slice[..128.min(slice.len())]).await;
                let _ = stream.flush().await;
                tokio::time::sleep(Duration::from_secs(3)).await;
                return;
            }
            Step::Split { first, gap } => {
                let first = first.min(slice.len());
                let _ = stream.write_all(partial.as_bytes()).await;
                let _ = stream.write_all(&slice[..first]).await;
                let _ = stream.flush().await;
                tokio::time::sleep(gap).await;
                let _ = stream.write_all(&slice[first..]).await;
            }
        }
        let _ = stream.shutdown().await;
    }

    /// A transfer writing into its own temp file, with every write recorded.
    struct Bench {
        transfer: Transfer,
        file: std::fs::File,
        path: std::path::PathBuf,
        /// Bytes written, counting a restart's rewrites again.
        bytes: AtomicU64,
        /// End of the last span written.
        end: AtomicU64,
        phases: Mutex<Vec<Phase>>,
    }

    impl Bench {
        fn new(idle: Duration, bps: u64, max_retries: u32) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let path = std::env::temp_dir().join(format!(
                "pdm_transfer_{}_{}.bin",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .read(true)
                .truncate(true)
                .open(&path)
                .unwrap();
            Self {
                transfer: Transfer {
                    client: reqwest::Client::builder().no_proxy().build().unwrap(),
                    headers: Arc::new(HashMap::new()),
                    user_agent: "pdm-test".into(),
                    limiter: Arc::new(MultiLimiter::new(bps, 0)),
                    stop: Arc::new(AtomicBool::new(false)),
                    stop_notify: None,
                    max_retries,
                    perf: Arc::new(PerfStats::new(0)),
                    idle,
                    backoff: |_| Duration::from_millis(20),
                },
                file,
                path,
                bytes: AtomicU64::new(0),
                end: AtomicU64::new(0),
                phases: Mutex::new(Vec::new()),
            }
        }

        fn on_write(&self) -> impl Fn(u64, u64) + Sync + '_ {
            |offset, len| {
                self.bytes.fetch_add(len, Ordering::Relaxed);
                self.end.store(offset + len, Ordering::Relaxed);
            }
        }

        async fn attempt(&self, url: &str, want: Want, total: u64) -> Attempt {
            self.transfer
                .attempt(url, &self.file, &want, total, &self.on_write())
                .await
        }

        async fn fetch(&self, url: &str, want: Want, total: u64) -> Fetched {
            self.transfer
                .fetch(url, &self.file, want, total, &self.on_write(), &|phase| {
                    self.phases.lock().unwrap().push(phase)
                })
                .await
        }

        fn on_disk(&self) -> Vec<u8> {
            std::fs::read(&self.path).unwrap()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn first(len: u64) -> Want {
        Want::Range(Task {
            offset: 0,
            length: len,
        })
    }

    #[tokio::test]
    async fn slow_but_continuous_body_is_not_a_stall() {
        let total = 25u64;
        let (url, _) = origin(total, vec![Step::Trickle]).await;
        let bench = Bench::new(Duration::from_millis(300), 0, 0);
        let result = bench.attempt(&url, first(total), total).await;
        assert_eq!(result, Attempt::Complete);
        assert_eq!(bench.on_disk(), object(total));
    }

    #[tokio::test]
    async fn silent_body_is_a_stall() {
        let total = 4096u64;
        let (url, _) = origin(total, vec![Step::Stall]).await;
        let bench = Bench::new(Duration::from_millis(400), 0, 0);
        let started = Instant::now();
        let result = bench.attempt(&url, first(total), total).await;
        let elapsed = started.elapsed();
        assert_eq!(
            result,
            Attempt::Partial {
                remaining: Task {
                    offset: 128,
                    length: total - 128,
                }
            },
            "after {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "idle waited {elapsed:?} instead of ~400ms"
        );
    }

    #[tokio::test]
    async fn a_stop_during_a_silent_body_returns_at_once() {
        let total = 4096u64;
        let (url, _) = origin(total, vec![Step::Stall]).await;
        // The real idle window: only the stop flag can end this read early.
        let bench = Bench::new(BODY_IDLE, 0, 0);
        let stop = bench.transfer.stop.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stop.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let result = bench.attempt(&url, first(total), total).await;
        let elapsed = started.elapsed();
        assert_eq!(
            result,
            Attempt::Partial {
                remaining: Task {
                    offset: 128,
                    length: total - 128,
                }
            }
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "stop waited {elapsed:?} on a silent body"
        );
    }

    #[tokio::test]
    async fn limiter_wait_is_not_a_body_stall() {
        let total = 16 * 1024u64;
        let split = Step::Split {
            first: 8 * 1024,
            gap: Duration::from_millis(400),
        };
        let (url, _) = origin(total, vec![split]).await;
        // 8 KiB at 8 KiB/s waits about a second, longer than the 250ms idle.
        let bench = Bench::new(Duration::from_millis(250), 8 * 1024, 0);
        let started = Instant::now();
        let result = bench.attempt(&url, first(total), total).await;
        let elapsed = started.elapsed();
        assert_eq!(
            result,
            Attempt::Complete,
            "throttled read looked like a stall after {elapsed:?}"
        );
        assert_eq!(bench.on_disk(), object(total));
        assert!(
            elapsed > Duration::from_millis(600),
            "limiter did not wait: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn progress_is_visible_before_a_one_megabyte_buffer() {
        let total = 64 * 1024u64;
        let split = Step::Split {
            first: 4096,
            gap: Duration::from_millis(800),
        };
        let (url, _) = origin(total, vec![split]).await;
        let bench = Arc::new(Bench::new(Duration::from_secs(5), 0, 0));
        let running = bench.clone();
        let handle = tokio::spawn(async move { running.attempt(&url, first(total), total).await });
        let started = Instant::now();
        let mut seen = 0u64;
        while started.elapsed() < Duration::from_millis(600) {
            seen = bench.bytes.load(Ordering::Relaxed);
            if seen > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(seen > 0, "no bytes flushed within 600ms");
        assert!(
            seen < total,
            "full file was buffered before any progress: {seen}"
        );
        assert_eq!(handle.await.unwrap(), Attempt::Complete);
    }

    #[tokio::test]
    async fn fetch_retries_a_dropped_connection_until_it_gets_through() {
        let total = 4000u64;
        let (url, hits) = origin(total, vec![Step::Drop, Step::Status(503), Step::Whole]).await;
        let bench = Bench::new(BODY_IDLE, 0, 3);
        assert_eq!(
            bench.fetch(&url, Want::Whole, total).await,
            Fetched::Complete
        );
        assert_eq!(bench.on_disk(), object(total));
        assert_eq!(hits.load(Ordering::Relaxed), 3);
        assert_eq!(
            *bench.phases.lock().unwrap(),
            vec![
                Phase::Retrying,
                Phase::Downloading,
                Phase::Retrying,
                Phase::Downloading
            ]
        );
    }

    #[tokio::test]
    async fn fetch_fails_with_the_last_cause_once_the_budget_is_spent() {
        let total = 4000u64;
        let steps = vec![Step::Status(503), Step::Status(503), Step::Status(503)];
        let (url, hits) = origin(total, steps).await;
        let bench = Bench::new(BODY_IDLE, 0, 2);
        assert_eq!(
            bench.fetch(&url, Want::Whole, total).await,
            Fetched::Failed(PdmError::RetriesExhausted(Box::new(PdmError::Http(503))))
        );
        assert_eq!(hits.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn fetch_does_not_retry_a_refusal() {
        let total = 4000u64;
        let (url, hits) = origin(total, vec![Step::Status(404), Step::Whole]).await;
        let bench = Bench::new(BODY_IDLE, 0, 5);
        assert_eq!(
            bench.fetch(&url, Want::Whole, total).await,
            Fetched::Failed(PdmError::Http(404))
        );
        assert_eq!(hits.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_whole_body_that_breaks_off_starts_over() {
        let total = 4000u64;
        let (url, hits) = origin(total, vec![Step::Cut(1000), Step::Whole]).await;
        let bench = Bench::new(BODY_IDLE, 0, 0);
        assert_eq!(
            bench.fetch(&url, Want::Whole, total).await,
            Fetched::Complete
        );
        assert_eq!(bench.on_disk(), object(total));
        assert_eq!(bench.end.load(Ordering::Relaxed), total);
        assert_eq!(hits.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn a_whole_body_that_never_gets_further_gives_up() {
        let total = 4000u64;
        let steps = vec![Step::Cut(1000), Step::Cut(1000), Step::Cut(900)];
        let (url, hits) = origin(total, steps).await;
        let bench = Bench::new(BODY_IDLE, 0, 1);
        assert!(matches!(
            bench.fetch(&url, Want::Whole, total).await,
            Fetched::Failed(PdmError::RetriesExhausted(_))
        ));
        assert_eq!(hits.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn a_ranged_body_that_breaks_off_asks_for_the_rest() {
        let total = 4096u64;
        let (url, hits) = origin(total, vec![Step::Stall, Step::Range]).await;
        let bench = Bench::new(Duration::from_millis(300), 0, 0);
        assert_eq!(
            bench.fetch(&url, first(total), total).await,
            Fetched::Complete
        );
        assert_eq!(bench.on_disk(), object(total));
        // The second request only carried what the first one left.
        assert_eq!(bench.bytes.load(Ordering::Relaxed), total);
        assert_eq!(hits.load(Ordering::Relaxed), 2);
    }

    fn tail(offset: u64) -> Want {
        Want::Range(Task { offset, length: 0 })
    }

    #[tokio::test]
    async fn an_honored_tail_is_appended_where_it_belongs() {
        let total = 4000u64;
        let (url, _) = origin(total, vec![Step::Range]).await;
        let bench = Bench::new(BODY_IDLE, 0, 0);
        write_at(&bench.file, &object(total)[..1000], 0).unwrap();
        assert_eq!(
            bench.fetch(&url, tail(1000), total).await,
            Fetched::Complete
        );
        assert_eq!(bench.on_disk(), object(total));
        assert_eq!(bench.bytes.load(Ordering::Relaxed), 3000);
    }

    /// An origin that caps one response hands back a slice that stops short of
    /// the object. That is not the end of the tail that was asked for.
    #[tokio::test]
    async fn a_capped_206_slice_is_not_the_whole_tail() {
        let total = 4000u64;
        let (url, _) = origin(total, vec![Step::Slice(1000)]).await;
        let bench = Bench::new(BODY_IDLE, 0, 0);
        write_at(&bench.file, &object(total)[..2000], 0).unwrap();
        // No known total either: the Content-Range is the only place the
        // object's size is stated, and it must not be read as "done".
        assert_eq!(
            bench.attempt(&url, tail(2000), 0).await,
            Attempt::Partial {
                remaining: Task {
                    offset: 3000,
                    length: 0
                }
            }
        );
    }

    #[tokio::test]
    async fn a_capped_206_slice_is_continued_by_fetch() {
        let total = 4000u64;
        let (url, hits) = origin(total, vec![Step::Slice(1000), Step::Range]).await;
        let bench = Bench::new(BODY_IDLE, 0, 0);
        write_at(&bench.file, &object(total)[..2000], 0).unwrap();
        assert_eq!(
            bench.fetch(&url, tail(2000), total).await,
            Fetched::Complete
        );
        assert_eq!(bench.on_disk(), object(total));
        assert_eq!(bench.end.load(Ordering::Relaxed), total);
        assert_eq!(hits.load(Ordering::Relaxed), 2);
        // 1000 from the capped answer plus 1000 for the rest — the tail was
        // never fetched twice.
        assert_eq!(bench.bytes.load(Ordering::Relaxed), 2000);
    }

    #[tokio::test]
    async fn an_ignored_tail_replaces_the_file_from_the_start() {
        let total = 4000u64;
        let (url, _) = origin(total, vec![Step::Whole]).await;
        let bench = Bench::new(BODY_IDLE, 0, 0);
        // Stale bytes past the object's end must not survive the restart.
        write_at(&bench.file, &[0xEE; 6000], 0).unwrap();
        assert_eq!(
            bench.fetch(&url, tail(1000), total).await,
            Fetched::Complete
        );
        assert_eq!(bench.on_disk(), object(total));
        assert_eq!(bench.end.load(Ordering::Relaxed), total);
    }

    #[tokio::test]
    async fn a_bounded_range_answered_with_the_whole_object_is_range_lost() {
        let total = 4000u64;
        let (url, _) = origin(total, vec![Step::Whole]).await;
        let bench = Bench::new(BODY_IDLE, 0, 3);
        let want = Want::Range(Task {
            offset: 1000,
            length: 1000,
        });
        assert_eq!(bench.fetch(&url, want, total).await, Fetched::RangeLost);
        assert_eq!(bench.bytes.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_stop_during_backoff_ends_the_fetch() {
        let total = 4000u64;
        let (url, hits) = origin(total, vec![Step::Status(503), Step::Whole]).await;
        let mut bench = Bench::new(BODY_IDLE, 0, 3);
        bench.transfer.backoff = |_| Duration::from_secs(30);
        let stop = bench.transfer.stop.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stop.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(
            bench.fetch(&url, Want::Whole, total).await,
            Fetched::Stopped
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(hits.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn rate_limited_fast_stream_flushes_progress_well_before_two_mib() {
        // 512 KiB object (< 2 MiB WRITE_BUFFER) served immediately from localhost
        // while rate-limited to 200 KiB/s (~2.5s total). The 250ms timer must not
        // be starved by a perpetually-ready TCP buffer.
        let total = 512 * 1024u64;
        let (url, _) = origin(total, vec![Step::Range]).await;
        let bench = Arc::new(Bench::new(BODY_IDLE, 200 * 1024, 0));
        let running = bench.clone();
        let handle = tokio::spawn(async move { running.attempt(&url, first(total), total).await });

        let started = Instant::now();
        let mut seen = 0u64;
        while started.elapsed() < Duration::from_millis(900) {
            seen = bench.bytes.load(Ordering::Relaxed);
            if seen > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            seen > 0 && seen < total,
            "rate-limited stream must emit incremental progress before completion, got {seen}/{total}"
        );
        assert_eq!(handle.await.unwrap(), Attempt::Complete);
        assert_eq!(bench.on_disk(), object(total));
    }

    #[tokio::test]
    async fn until_stopped_wakes_immediately_without_lost_wakeup() {
        let flag = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let flag_w = flag.clone();
        let notify_w = notify.clone();

        let waiter = tokio::spawn(async move {
            until_stopped(&flag_w, Some(&notify_w)).await;
        });
        tokio::task::yield_now().await;
        flag.store(true, Ordering::Release);
        notify.notify_waiters();

        tokio::time::timeout(Duration::from_millis(250), waiter)
            .await
            .expect("until_stopped must not lose wakeup")
            .unwrap();
    }

    #[tokio::test]
    async fn fetch_buffered_zero_based_writes_byterange_at_offset_zero() {
        let total = 8000u64;
        let (url, hits) = origin(total, vec![Step::Slice(1000), Step::Range]).await;
        let bench = Bench::new(BODY_IDLE, 0, 1);
        let file = Arc::new(bench.file.try_clone().unwrap());
        let mut buffers = TransferBuffers::new();
        let res = bench
            .transfer
            .fetch_buffered_zero_based(
                &url,
                &file,
                Want::Range(Task {
                    offset: 5000,
                    length: 2500,
                }),
                0,
                &mut buffers,
                &bench.on_write(),
                &|_| {},
            )
            .await;
        assert_eq!(res, Fetched::Complete);
        assert_eq!(hits.load(Ordering::Relaxed), 2);
        let on_disk = bench.on_disk();
        assert_eq!(
            on_disk.len(),
            2500,
            "zero-based range write must not leave a 5000-byte leading hole"
        );
        assert_eq!(on_disk, object(total)[5000..7500]);
    }

    #[test]
    fn content_range_rejects_end_ge_total_and_u64_max_span() {
        assert!(!validate_content_range(0, 99, 0, 99, Some(50), 0));
        assert!(!validate_content_range(0, 99, 0, 99, Some(99), 0));
        assert!(!validate_content_range(0, 0, 0, 0, Some(0), 0));
        assert!(!validate_content_range(0, u64::MAX, 0, u64::MAX, None, 0));
    }

    #[tokio::test]
    async fn ignored_tail_that_drops_switches_to_whole_without_corrupting_file() {
        // Resume asks for bytes=1000-. Server ignores Range (200 OK) and drops
        // after 400 bytes (having truncated the partial file to 0). The retry
        // must switch to Whole (no Range header!) and reset `reached` to 0 so
        // it succeeds cleanly even with max_retries = 0 and even if the next
        // server node honors Range.
        let total = 4000u64;
        let (url, hits) = origin(total, vec![Step::Cut(400), Step::Range]).await;
        let bench = Bench::new(BODY_IDLE, 0, 0);
        write_at(&bench.file, &object(total)[..1000], 0).unwrap();

        let res = bench.fetch(&url, tail(1000), total).await;
        assert_eq!(res, Fetched::Complete);
        assert_eq!(hits.load(Ordering::Relaxed), 2);
        // If retry #2 had sent `Range: bytes=400-` or `bytes=1000-`, Step::Range
        // would have sent 206; instead Whole got 206/200 from byte 0 -> exact object.
        assert_eq!(bench.on_disk(), object(total));
    }

    #[tokio::test]
    async fn bounded_range_at_offset_zero_rejects_chunked_200_when_smaller_than_total() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let _ = read_http(&mut stream).await;
            // Chunked 200 OK with NO Content-Length header
            let resp = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nABCD\r\n0\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
        });
        let url = format!("http://127.0.0.1:{port}/chunked.bin");
        let bench = Bench::new(BODY_IDLE, 0, 0);
        // Asking for [0..1000) of a 4000-byte file: a 200 OK must be RangeLost.
        let res = bench
            .attempt(
                &url,
                Want::Range(Task {
                    offset: 0,
                    length: 1000,
                }),
                4000,
            )
            .await;
        assert_eq!(res, Attempt::RangeLost);
    }

    #[test]
    fn transfer_buffers_prepare_grows_exact_and_reclaims_spare() {
        let mut buffers = TransferBuffers::new();
        // Start with a 512 KiB chunk (no spare needed).
        buffers.prepare(512 * 1024, false);
        assert!(buffers.capacities().0 >= 512 * 1024);
        assert_eq!(buffers.capacities().1, 0);

        // Grow to full 2 MiB + spare (would previously under-reserve to 1.5 MiB!).
        buffers.prepare(WRITE_BUFFER, true);
        let (cap_a, cap_s) = buffers.capacities();
        assert!(
            cap_a >= WRITE_BUFFER,
            "active capacity {cap_a} must reach WRITE_BUFFER ({WRITE_BUFFER})"
        );
        assert!(
            cap_s >= WRITE_BUFFER,
            "spare capacity {cap_s} must reach WRITE_BUFFER ({WRITE_BUFFER})"
        );

        // Reusing for a smaller chunk must preserve both capacities with zero churn.
        let ptr_a = buffers.active.as_ptr();
        let ptr_s = buffers.spare.as_ptr();
        buffers.prepare(64 * 1024, false);
        assert_eq!(buffers.active.as_ptr(), ptr_a);
        assert_eq!(buffers.spare.as_ptr(), ptr_s);

        // Simulate post-timer-flush where active was swapped with a 0-cap spare.
        buffers.active = Vec::new();
        buffers.reclaim_larger_spare();
        assert!(buffers.capacities().0 >= WRITE_BUFFER);
    }

    #[tokio::test]
    async fn transfer_buffers_size_from_content_length_and_reuse_across_chunks() {
        let total = 128 * 1024u64;
        let (url, _hits) = origin(total, vec![Step::Whole, Step::Whole]).await;
        let bench = Bench::new(BODY_IDLE, 0, 0);
        let file = Arc::new(bench.file.try_clone().unwrap());
        let mut buffers = TransferBuffers::new();

        let r1 = bench
            .transfer
            .attempt_leased_buffered(&url, &file, &Want::Whole, 0, None, &mut buffers, &|_, _| {})
            .await;
        assert_eq!(r1, Attempt::Complete);
        let (cap_after_first, spare_after_first) = buffers.capacities();
        assert!(
            cap_after_first >= total as usize && cap_after_first < WRITE_BUFFER,
            "128 KiB Whole transfer should size from Content-Length, got active={cap_after_first}"
        );
        assert_eq!(
            spare_after_first, 0,
            "<= 2 MiB transfer should not eagerly allocate 2 MiB spare"
        );
        let ptr_after_first = buffers.active.as_ptr();

        // Second chunk reuses the exact same backing allocation.
        let r2 = bench
            .transfer
            .attempt_leased_buffered(&url, &file, &Want::Whole, 0, None, &mut buffers, &|_, _| {})
            .await;
        assert_eq!(r2, Attempt::Complete);
        assert_eq!(buffers.active.as_ptr(), ptr_after_first);
    }
}
