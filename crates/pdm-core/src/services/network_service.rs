use crate::network::pool::NetworkPool;
use crate::types::*;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

pub struct NetworkService {
    pool: Arc<NetworkPool>,
}

impl NetworkService {
    pub fn new(pool: Arc<NetworkPool>) -> Self {
        Self { pool }
    }

    /// Stream an update asset URL to `dest` via the configured proxy (or direct),
    /// invoking `on_progress(downloaded, total)` along the way. Removes `dest` on failure.
    pub async fn download_to_file(
        &self,
        url: &str,
        proxy_url: Option<&str>,
        dest: &Path,
        mut on_progress: impl FnMut(u64, u64),
    ) -> PdmResult<u64> {
        let client = self.pool.get_client(proxy_url)?;
        let mut resp = client
            .get(url)
            .header("User-Agent", concat!("ProxyDM/", env!("CARGO_PKG_VERSION")))
            .send()
            .await
            .map_err(|e| PdmError::Other(format!("Failed to download update: {e}")))?;

        if !resp.status().is_success() {
            return Err(PdmError::Other(format!(
                "Update server responded with HTTP {}",
                resp.status()
            )));
        }

        let total = resp.content_length().unwrap_or(0);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| PdmError::Other(format!("Failed to prepare update directory: {e}")))?;
        }

        let result: PdmResult<u64> = async {
            let file = std::fs::File::create(dest)
                .map_err(|e| PdmError::Other(format!("Failed to create temp update file: {e}")))?;
            let mut writer = std::io::BufWriter::with_capacity(64 * 1024, file);
            let mut downloaded: u64 = 0;
            let mut last_reported: u64 = 0;

            on_progress(0, total);
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| PdmError::Other(format!("Update download interrupted: {e}")))?
            {
                writer
                    .write_all(&chunk)
                    .map_err(|e| PdmError::Other(format!("Failed to write update file: {e}")))?;
                downloaded += chunk.len() as u64;
                if downloaded.saturating_sub(last_reported) >= 64 * 1024 {
                    last_reported = downloaded;
                    on_progress(downloaded, total);
                }
            }
            writer
                .flush()
                .map_err(|e| PdmError::Other(format!("Failed to flush update file: {e}")))?;
            drop(writer);

            if downloaded == 0 {
                return Err(PdmError::Other(
                    "Downloaded update file is empty".to_string(),
                ));
            }
            if total > 0 && downloaded != total {
                return Err(PdmError::Other(format!(
                    "Incomplete update download ({downloaded} / {total} bytes)"
                )));
            }
            on_progress(downloaded, total);
            Ok(downloaded)
        }
        .await;

        if result.is_err() {
            let _ = std::fs::remove_file(dest);
        }
        result
    }

    /// Check for application updates from GitHub.
    pub async fn check_update(&self, proxy_url: Option<&str>) -> PdmResult<serde_json::Value> {
        let client = self.pool.get_client(proxy_url)?;

        let resp = client
            .get("https://api.github.com/repos/fb0sh/ProxyDownloadManager/releases/latest")
            .header("User-Agent", concat!("ProxyDM/", env!("CARGO_PKG_VERSION")))
            .header("Accept", "application/vnd.github.v3+json")
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("Failed to check update: {}", e))?;

        if !resp.status().is_success() {
            return Err(PdmError::Other(format!(
                "GitHub API responded with status {}",
                resp.status()
            )));
        }

        let body = resp
            .text()
            .await
            .map_err(|e| format!("Failed to read response: {}", e))?;
        Ok(serde_json::from_str(&body)
            .map_err(|e| format!("Failed to parse release info: {}", e))?)
    }

    /// Test proxy connectivity.
    pub async fn test_proxy(&self, proxy_url: Option<&str>) -> PdmResult<serde_json::Value> {
        let client = self.pool.get_client(proxy_url)?;

        let start = std::time::Instant::now();
        match client
            .get("https://www.google.com")
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
        {
            Ok(resp) => {
                let latency_ms = start.elapsed().as_millis() as u64;
                let ok = resp.status().is_success();
                let status = resp.status().as_u16();
                Ok(serde_json::json!({
                    "ok": ok,
                    "latency_ms": latency_ms,
                    "status": status,
                }))
            }
            Err(e) => {
                let latency_ms = start.elapsed().as_millis() as u64;
                Ok(serde_json::json!({
                    "ok": false,
                    "latency_ms": latency_ms,
                    "error": format!("{}", e),
                }))
            }
        }
    }
}
