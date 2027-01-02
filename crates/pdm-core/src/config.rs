use crate::types::Settings;
use crate::types::{PdmError, PdmResult};
use std::path::PathBuf;

fn config_path() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".ProxyDM/ProxyDM.toml")
}

pub fn load() -> Settings {
    let path = config_path();
    if !path.exists() {
        let settings = Settings::default();
        save(&settings).ok();
        return settings;
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => {
            log::error!("[ProxyDM] Failed to read config at {:?}: {}", path, e);
            return Settings::default();
        }
    };
    match toml::from_str(&content) {
        Ok(s) => s,
        Err(e) => {
            log::error!(
                "[ProxyDM] Failed to parse config at {:?}: {}. Using defaults.",
                path,
                e
            );
            Settings::default()
        }
    }
}

pub fn save(settings: &Settings) -> PdmResult<()> {
    let path = config_path();
    save_to_path(&path, settings)?;
    log::info!("[ProxyDM] config saved to {:?}", path);
    Ok(())
}

fn save_to_path(path: &std::path::Path, settings: &Settings) -> PdmResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| PdmError::Config(e.to_string()))?;
    }
    let content = toml::to_string(settings).map_err(|e| PdmError::Config(e.to_string()))?;
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("toml.{}.{}.tmp", std::process::id(), seq));
    if let Err(e) = std::fs::write(&tmp, &content) {
        let _ = std::fs::remove_file(&tmp);
        return Err(PdmError::Config(e.to_string()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(PdmError::Config(e.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_toml_roundtrip() {
        let mut s = Settings::default();
        s.max_connections = 16;
        s.max_retries = 5;
        s.user_agent = "TestAgent/1.0".to_string();
        s.proxies.insert(
            "p1".to_string(),
            crate::types::ProxyConfig {
                protocol: crate::types::ProxyProtocol::Socks5,
                host: "127.0.0.1".to_string(),
                port: 1080,
                username: String::new(),
                password: String::new(),
            },
        );

        let toml_str = toml::to_string(&s).unwrap();
        let back: Settings = toml::from_str(&toml_str).unwrap();
        assert_eq!(back.max_connections, 16);
        assert_eq!(back.max_retries, 5);
        assert_eq!(back.user_agent, "TestAgent/1.0");
        assert_eq!(back.proxies.len(), 1);
        assert_eq!(back.proxies["p1"].host, "127.0.0.1");
    }

    #[test]
    fn test_settings_missing_silent_startup_defaults_enabled() {
        let toml_str = toml::to_string(&Settings::default()).unwrap();
        let without_silent = toml_str
            .lines()
            .filter(|line| !line.starts_with("silent_startup"))
            .collect::<Vec<_>>()
            .join("\n");

        let back: Settings = toml::from_str(&without_silent).unwrap();
        assert!(back.silent_startup);
    }

    #[test]
    fn missing_global_rate_limit_is_unlimited() {
        let toml_str = toml::to_string(&Settings::default()).unwrap();
        let without = toml_str
            .lines()
            .filter(|line| !line.starts_with("global_rate_limit"))
            .collect::<Vec<_>>()
            .join("\n");
        let back: Settings = toml::from_str(&without).unwrap();
        assert_eq!(back.global_rate_limit, 0);
        assert_eq!(back.max_retries, Settings::default().max_retries);
    }

    #[test]
    fn saved_global_rate_limit_is_kept() {
        let mut s = Settings::default();
        s.global_rate_limit = 262144;
        let back: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.global_rate_limit, 262144);
    }

    #[test]
    fn test_settings_default_serializable() {
        let s = Settings::default();
        let toml_str = toml::to_string(&s).unwrap();
        assert!(toml_str.contains("max_connections"));
        assert!(toml_str.contains("download_dir"));
    }

    #[test]
    fn save_to_path_writes_atomically_without_leaving_temp_files() {
        let dir = std::env::temp_dir().join(format!("pdm_cfg_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("ProxyDM.toml");
        let mut s = Settings::default();
        s.max_connections = 12;
        save_to_path(&path, &s).unwrap();
        let loaded: Settings = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(loaded.max_connections, 12);
        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(entries.len(), 1, "no stale .tmp files should remain");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
