use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Bucket {
    last_check: Instant,
    allowance: f64,
}

/// Cache-line aligned wrapper separating hot lockless `bps` reads from
/// contended `Mutex<Bucket>` writes when a rate limit is active.
#[repr(align(64))]
struct PaddedBucket(Mutex<Bucket>);

pub struct RateLimiter {
    bps: AtomicU64,
    bucket: PaddedBucket,
}

impl RateLimiter {
    pub fn new(bps: u64) -> Self {
        Self {
            bps: AtomicU64::new(bps),
            bucket: PaddedBucket(Mutex::new(Bucket {
                last_check: Instant::now(),
                allowance: 0.0,
            })),
        }
    }

    pub fn set_bps(&self, bps: u64) {
        self.bps.store(bps, Ordering::Relaxed);
        let mut b = self.bucket.0.lock().unwrap_or_else(|e| e.into_inner());
        b.allowance = 0.0;
        b.last_check = Instant::now();
    }

    #[inline]
    pub fn bps(&self) -> u64 {
        self.bps.load(Ordering::Relaxed)
    }

    pub async fn wait_n(&self, n: u64) {
        let mut remaining = n as f64;
        while remaining > 0.0 {
            let bps = self.bps.load(Ordering::Relaxed);
            if bps == 0 {
                return;
            }
            let sleep_secs = {
                let mut bucket = self.bucket.0.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let elapsed = now.duration_since(bucket.last_check).as_secs_f64();
                bucket.last_check = now;
                bucket.allowance += elapsed * (bps as f64);
                let cap = bps as f64 * 0.25;
                if bucket.allowance > cap {
                    bucket.allowance = cap;
                }
                let take = bucket.allowance.min(remaining);
                bucket.allowance -= take;
                remaining -= take;
                if remaining <= 0.0 {
                    return;
                }
                (remaining / (bps as f64)).clamp(0.001, 0.25)
            };
            tokio::time::sleep(Duration::from_secs_f64(sleep_secs)).await;
        }
    }
}

pub struct MultiLimiter {
    pub global: std::sync::Arc<RateLimiter>,
    pub per_download: std::sync::Arc<RateLimiter>,
}

impl MultiLimiter {
    pub fn new(global_bps: u64, download_bps: u64) -> Self {
        Self {
            global: std::sync::Arc::new(RateLimiter::new(global_bps)),
            per_download: std::sync::Arc::new(RateLimiter::new(download_bps)),
        }
    }

    pub fn with_global(global: std::sync::Arc<RateLimiter>, download_bps: u64) -> Self {
        Self {
            global,
            per_download: std::sync::Arc::new(RateLimiter::new(download_bps)),
        }
    }

    pub fn set_global_bps(&self, bps: u64) {
        self.global.set_bps(bps);
    }

    pub fn set_download_bps(&self, bps: u64) {
        self.per_download.set_bps(bps);
    }

    #[inline]
    pub fn is_unlimited(&self) -> bool {
        (self.global.bps() | self.per_download.bps()) == 0
    }

    /// Recommended token acquisition batch size to reduce `Mutex<Bucket>`
    /// contention across concurrent workers while keeping throttling smooth.
    /// Targets ~62.5 ms of the effective rate, clamped to [4 KiB, 256 KiB].
    #[inline]
    pub fn batch_bytes(&self) -> u64 {
        let g = self.global.bps();
        let d = self.per_download.bps();
        if (g | d) == 0 {
            return 0;
        }
        let effective = match (g, d) {
            (0, x) | (x, 0) => x,
            (a, b) => a.min(b),
        };
        (effective / 16).clamp(4 * 1024, 256 * 1024)
    }

    pub async fn wait_n(&self, n: u64) {
        let g = self.global.bps() > 0;
        let d = self.per_download.bps() > 0;
        match (g, d) {
            (false, false) => {}
            (true, false) => self.global.wait_n(n).await,
            (false, true) => self.per_download.wait_n(n).await,
            // Wait concurrently so both buckets replenish in parallel instead of
            // stacking sequentially (which previously halved effective speed).
            (true, true) => {
                tokio::join!(self.global.wait_n(n), self.per_download.wait_n(n));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_rate_limiter_no_limit() {
        let limiter = RateLimiter::new(0);
        limiter.wait_n(10_000_000).await;
    }

    #[tokio::test]
    async fn test_multi_limiter_no_limit() {
        let limiter = MultiLimiter::new(0, 0);
        limiter.wait_n(1000).await;
    }

    #[tokio::test]
    async fn test_multi_limiter_partial_limit() {
        let limiter = MultiLimiter::new(100_000, 0);
        limiter.wait_n(1).await;
    }

    #[tokio::test]
    async fn test_set_bps_runtime() {
        let limiter = RateLimiter::new(0);
        limiter.set_bps(1024);
        assert_eq!(limiter.bps(), 1024);
        limiter.set_bps(0);
        limiter.wait_n(1_000_000).await;
    }

    #[tokio::test]
    async fn set_bps_zero_does_not_keep_the_old_allowance() {
        let limiter = RateLimiter::new(256 * 1024);
        limiter.wait_n(1024).await;
        limiter.set_bps(0);
        let start = Instant::now();
        limiter.wait_n(10 * 1024 * 1024).await;
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "unlimited wait took {:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn test_wait_n_respects_bps() {
        let limiter = RateLimiter::new(80_000);
        let start = Instant::now();
        limiter.wait_n(40_000).await;
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(350),
            "expected throttle, got {:?}",
            elapsed
        );
    }

    #[tokio::test]
    async fn multi_limiter_concurrent_buckets_do_not_halve_speed() {
        // Both global and per-download set to 80 KB/s: waiting for 40 KB should
        // take ~500ms (single effective 80 KB/s rate), NOT ~875ms+ from stacking.
        let limiter = MultiLimiter::new(80_000, 80_000);
        let start = Instant::now();
        limiter.wait_n(40_000).await;
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(350) && elapsed < Duration::from_millis(750),
            "dual 80 KB/s limits should throttle to ~500ms, got {:?}",
            elapsed
        );
    }

    #[test]
    fn multi_limiter_unlimited_fast_path_and_batch_sizing() {
        let limiter = MultiLimiter::new(0, 0);
        assert!(limiter.is_unlimited());
        assert_eq!(limiter.batch_bytes(), 0);

        limiter.set_global_bps(1_048_576);
        assert!(!limiter.is_unlimited());
        assert_eq!(limiter.batch_bytes(), 65_536);

        limiter.set_download_bps(16_384);
        assert_eq!(limiter.batch_bytes(), 4 * 1024);

        limiter.set_global_bps(0);
        limiter.set_download_bps(0);
        assert!(limiter.is_unlimited());
        assert_eq!(limiter.batch_bytes(), 0);
    }
}
