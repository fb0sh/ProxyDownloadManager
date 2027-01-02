use std::path::PathBuf;
use std::sync::OnceLock;

static HOME_DIR: OnceLock<String> = OnceLock::new();

/// Initialize the home directory. Call once at startup from lib.rs.
pub fn init_home_dir(home: String) {
    let _ = HOME_DIR.set(home);
}

/// Get the configured home directory, falling back to ~/.ProxyDM.
fn home_dir() -> String {
    // Tests share this OnceLock across threads. Pin it before the first read
    // so one test cannot create `{id}.pdm` under ~/.ProxyDM and another test's
    // init_test_home() make finalize look in the empty test temp dir.
    #[cfg(test)]
    init_test_home();
    HOME_DIR.get().cloned().unwrap_or_else(|| {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        home.join(".ProxyDM").to_string_lossy().to_string()
    })
}

/// Point the shared home at a per-process temp dir so tests never touch the
/// user's real ~/.ProxyDM state (they delete gob files by id). First caller
/// wins the OnceLock; production sets it from settings in lib.rs instead.
#[cfg(test)]
pub fn init_test_home() {
    let dir = std::env::temp_dir().join(format!("pdm_test_home_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let _ = HOME_DIR.set(dir.to_string_lossy().to_string());
}

pub fn state_dir() -> PathBuf {
    PathBuf::from(home_dir()).join("state")
}

/// Partial downloads live here, one file per id: `{home}/temp/{id}.pdm`.
pub fn temp_dir() -> PathBuf {
    PathBuf::from(home_dir()).join("temp")
}

pub fn detail_path(id: u64) -> PathBuf {
    state_dir().join(format!("detail-{}.json", id))
}

#[cfg(test)]
pub fn pending_path() -> PathBuf {
    PathBuf::from(home_dir()).join("pending_new_download.json")
}

pub fn save_state(id: u64, state: &crate::types::DownloadState) -> Result<(), String> {
    let path = detail_path(id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    if let Err(e) = std::fs::write(&tmp, json) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

pub fn load_state(id: u64) -> Result<Option<crate::types::DownloadState>, String> {
    let path = detail_path(id);
    let json = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let state: crate::types::DownloadState =
        serde_json::from_str(&json).map_err(|e| e.to_string())?;
    Ok(Some(state))
}

pub fn delete_state(id: u64) -> Result<(), String> {
    let path = detail_path(id);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
pub fn write_pending_request(req: &crate::types::PendingDownloadRequest) -> Result<(), String> {
    let path = pending_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(req).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
pub fn take_pending_request() -> Result<Option<crate::types::PendingDownloadRequest>, String> {
    let path = pending_path();
    if !path.exists() {
        return Ok(None);
    }
    let json = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    std::fs::remove_file(&path).ok();
    let req: crate::types::PendingDownloadRequest =
        serde_json::from_str(&json).map_err(|e| e.to_string())?;
    Ok(Some(req))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Task;

    fn sample_state(id: u64) -> crate::types::DownloadState {
        crate::types::DownloadState {
            url: format!("https://example.com/file{}.zip", id),
            id,
            file_name: format!("file{}.zip", id),
            save_path: format!("/tmp/file{}.zip", id),
            total_size: 1000,
            downloaded: 500,
            tasks: vec![Task {
                offset: 500,
                length: 500,
            }],
            proxy_name: "".to_string(),
            workers: 4,
        }
    }

    #[test]
    fn test_save_and_load_state() {
        init_test_home();
        let state = sample_state(1);
        save_state(1, &state).unwrap();
        let loaded = load_state(1).unwrap().unwrap();
        assert_eq!(loaded.id, 1);
        assert_eq!(loaded.total_size, 1000);
        assert_eq!(loaded.downloaded, 500);
        delete_state(1).unwrap();
    }

    #[test]
    fn test_load_nonexistent() {
        init_test_home();
        let r = load_state(9999).unwrap();
        assert!(r.is_none());
    }

    #[test]
    fn test_delete_nonexistent() {
        init_test_home();
        delete_state(9999).unwrap();
    }

    #[test]
    fn test_pending_request_roundtrip() {
        init_test_home();
        let req = crate::types::PendingDownloadRequest {
            url: "https://example.com/file.zip".to_string(),
            filename: "file.zip".to_string(),
            proxy_name: "my-proxy".to_string(),
            connections: 8,
            ..Default::default()
        };
        write_pending_request(&req).unwrap();
        let taken = take_pending_request().unwrap().unwrap();
        assert_eq!(taken.url, "https://example.com/file.zip");
        assert_eq!(taken.connections, 8);
        let again = take_pending_request().unwrap();
        assert!(again.is_none());
    }
}
