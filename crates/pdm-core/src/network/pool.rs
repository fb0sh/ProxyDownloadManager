use crate::types::{PdmError, PdmResult};
use reqwest::Proxy;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::RwLock;
use std::time::Duration;

/// Idle sockets are recycled after this long so a host that is no longer
/// active does not hold a socket forever. This is an *idle* pool policy, not a
/// limit on connections a running download may open.
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Idle sockets kept per host. This does not cap active connections: reqwest
/// opens as many as the workers ask for and only the *idle* surplus is dropped.
const POOL_MAX_IDLE_PER_HOST: usize = 128;
const TCP_KEEPALIVE: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// HTTP/2 flow-control windows sized for high-BDP / proxied links (RFC 7540's
/// 64 KiB default caps a 100ms link at ~640 KB/s across all streams combined).
const H2_INITIAL_STREAM_WINDOW: u32 = 4 * 1024 * 1024;
const H2_INITIAL_CONN_WINDOW: u32 = 32 * 1024 * 1024;
const H2_MAX_FRAME_SIZE: u32 = 65_536;
/// Progressive subflow cap: workers 0..3 share Lane 0 (browser-identical single
/// H2 connection, reusing the warm probe socket); higher worker indices open at
/// most 3 extra H2 lanes so per-connection shaping is bypassed without triggering
/// CDN/WAF connection-flood blocks.
const MAX_CLIENT_LANES: usize = 4;
const WORKERS_PER_LANE: usize = 4;

/// One `reqwest::Client` per (network path, lane), shared by probe, every
/// download worker and every retry of that path. Stored in a fixed per-path
/// lane array so cache hits on lanes `0..MAX_CLIENT_LANES` perform zero heap
/// allocations under a shared read lock.
pub struct NetworkPool {
    clients: RwLock<HashMap<String, [Option<reqwest::Client>; MAX_CLIENT_LANES]>>,
    danger_accept_invalid_certs: AtomicBool,
    client_creations: AtomicUsize,
    /// Bumped on every `clear()` / TLS flag change so an in-flight build that
    /// started with an older TLS setting never populates the cache afterward.
    generation: AtomicU64,
}

impl NetworkPool {
    pub fn new(danger_accept_invalid_certs: bool) -> Self {
        Self {
            clients: RwLock::new(HashMap::new()),
            danger_accept_invalid_certs: AtomicBool::new(danger_accept_invalid_certs),
            client_creations: AtomicUsize::new(0),
            generation: AtomicU64::new(0),
        }
    }

    pub fn danger_accept_invalid_certs(&self) -> bool {
        self.danger_accept_invalid_certs.load(Ordering::Acquire)
    }

    pub fn set_danger_accept_invalid_certs(&self, accept: bool) {
        self.danger_accept_invalid_certs
            .store(accept, Ordering::Release);
        self.clear();
    }

    pub fn get_client(&self, proxy_url: Option<&str>) -> PdmResult<reqwest::Client> {
        self.get_or_build(proxy_url, 0)
    }

    /// Return a striped client lane for concurrent Range worker `worker_idx`.
    /// Workers `0..4` always use Lane 0 (`get_client`), preserving warm probe
    /// socket reuse and single-connection behavior; extra lanes (`1..4`) open
    /// progressively only when concurrency exceeds 4.
    pub fn get_lane_client(
        &self,
        proxy_url: Option<&str>,
        worker_idx: u32,
    ) -> PdmResult<reqwest::Client> {
        let lane = (worker_idx as usize / WORKERS_PER_LANE).min(MAX_CLIENT_LANES - 1);
        self.get_or_build(proxy_url, lane)
    }

    fn get_or_build(&self, proxy_url: Option<&str>, lane: usize) -> PdmResult<reqwest::Client> {
        let proxy_url = proxy_url.filter(|s| !s.is_empty());
        let base = proxy_url.unwrap_or("direct");
        let lane = lane.min(MAX_CLIENT_LANES - 1);
        // Fast path: zero-allocation lookup for ANY lane under a shared read lock.
        {
            let map = self.clients.read().unwrap_or_else(|e| e.into_inner());
            if let Some(lanes) = map.get(base) {
                if let Some(client) = &lanes[lane] {
                    return Ok(client.clone());
                }
            }
        }

        // Snapshot generation + TLS setting before building outside the lock.
        let build_gen = self.generation.load(Ordering::Acquire);
        let accept_invalid = self.danger_accept_invalid_certs.load(Ordering::Acquire);

        // Build the TLS/HTTP client OUTSIDE the lock so cache hits and other
        // lookups never stall on root-cert / TLS initialization.
        log::info!(
            "[ProxyDM] pool creating new client for proxy={} lane={}",
            crate::headers::redact_log_cow(base),
            lane
        );
        // Disable automatic environment proxy detection so "Direct" genuinely
        // connects directly and explicit proxies are never mixed with env vars.
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(POOL_MAX_IDLE_PER_HOST)
            .pool_idle_timeout(Some(POOL_IDLE_TIMEOUT))
            .tcp_keepalive(Some(TCP_KEEPALIVE))
            .tcp_nodelay(true)
            .http2_adaptive_window(true)
            .http2_initial_stream_window_size(Some(H2_INITIAL_STREAM_WINDOW))
            .http2_initial_connection_window_size(Some(H2_INITIAL_CONN_WINDOW))
            .http2_max_frame_size(Some(H2_MAX_FRAME_SIZE))
            .connect_timeout(CONNECT_TIMEOUT)
            .https_only(false)
            .danger_accept_invalid_certs(accept_invalid);

        if let Some(proxy_str) = proxy_url {
            let proxy = Proxy::all(proxy_str)
                .map_err(|e| PdmError::ClientBuild(format!("Invalid proxy URL: {}", e)))?;
            log::info!(
                "[ProxyDM] pool applying proxy: {}",
                crate::headers::redact_log_cow(proxy_str)
            );
            builder = builder.proxy(proxy);
        }

        let built = builder
            .build()
            .map_err(|e| PdmError::ClientBuild(e.to_string()))?;

        let mut map = self.clients.write().unwrap_or_else(|e| e.into_inner());
        if self.generation.load(Ordering::Acquire) != build_gen {
            // `clear()` / TLS flag toggle raced with this build — return the
            // freshly built client to the caller without poisoning the cache.
            self.client_creations.fetch_add(1, Ordering::Relaxed);
            return Ok(built);
        }
        let lanes = map
            .entry(base.to_string())
            .or_insert_with(|| std::array::from_fn(|_| None));
        let client = lanes[lane]
            .get_or_insert_with(|| {
                self.client_creations.fetch_add(1, Ordering::Relaxed);
                built
            })
            .clone();
        Ok(client)
    }

    /// Number of `reqwest::Client` instances this pool has ever built. Tests use
    /// it to prove probe, download and retry share one client per network path.
    pub fn client_creation_count(&self) -> usize {
        self.client_creations.load(Ordering::Relaxed)
    }

    /// Number of cached clients (one per distinct network path and lane).
    pub fn cached_client_count(&self) -> usize {
        self.clients
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .flat_map(|lanes| lanes.iter())
            .filter(|c| c.is_some())
            .count()
    }

    /// Clear cached clients so next get_client() rebuilds with current settings
    /// (only settings that change how a Client is constructed, e.g. TLS).
    pub fn clear(&self) {
        let mut map = self.clients.write().unwrap_or_else(|e| e.into_inner());
        self.generation.fetch_add(1, Ordering::AcqRel);
        let count: usize = map
            .values()
            .flat_map(|lanes| lanes.iter())
            .filter(|c| c.is_some())
            .count();
        map.clear();
        log::info!("[ProxyDM] pool cleared {} cached client(s)", count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_proxy_string_shares_direct_client() {
        let pool = NetworkPool::new(false);
        let _a = pool.get_client(None).unwrap();
        let _b = pool.get_client(Some("")).unwrap();
        assert_eq!(pool.client_creation_count(), 1);
    }

    #[test]
    fn invalid_proxy_url_returns_client_build_error() {
        let pool = NetworkPool::new(false);
        let err = pool.get_client(Some("://bad-proxy")).unwrap_err();
        assert!(matches!(err, PdmError::ClientBuild(_)));
    }

    #[test]
    fn toggling_tls_setting_updates_pool_flag_and_clears_clients() {
        let pool = NetworkPool::new(false);
        let _ = pool.get_client(None).unwrap();
        assert_eq!(pool.cached_client_count(), 1);
        assert!(!pool.danger_accept_invalid_certs());

        pool.set_danger_accept_invalid_certs(true);
        assert!(pool.danger_accept_invalid_certs());
        assert_eq!(pool.cached_client_count(), 0);
    }

    #[test]
    fn lane_clients_reuse_cached_entries_across_all_lanes() {
        let pool = NetworkPool::new(false);
        let _l0a = pool.get_lane_client(None, 0).unwrap();
        let _l0b = pool.get_lane_client(None, 3).unwrap();
        assert_eq!(pool.client_creation_count(), 1);
        assert_eq!(pool.cached_client_count(), 1);

        let _l1a = pool.get_lane_client(None, 4).unwrap();
        let _l1b = pool.get_lane_client(None, 7).unwrap();
        let _l3a = pool.get_lane_client(None, 63).unwrap();
        let _l3b = pool.get_lane_client(None, 16).unwrap();
        assert_eq!(pool.client_creation_count(), 3);
        assert_eq!(pool.cached_client_count(), 3);
    }
}
