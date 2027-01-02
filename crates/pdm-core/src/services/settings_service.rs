use crate::config;
use crate::types::*;
use std::sync::Mutex;

pub struct SettingsService {
    settings: Mutex<Settings>,
}

/// Result of saving settings — encodes what Tauri-specific side effects the caller should trigger.
pub struct SettingsSaveResult {
    pub tls_changed: bool,
    pub shortcut_changed: bool,
    pub old_shortcut: String,
    pub new_shortcut: String,
    pub launch_at_startup: bool,
    pub silent_startup: bool,
}

impl SettingsService {
    pub fn new() -> Self {
        let settings = config::load();
        Self {
            settings: Mutex::new(settings),
        }
    }

    /// Start from the given settings without touching the config file.
    #[cfg(test)]
    pub fn with_settings(settings: Settings) -> Self {
        Self {
            settings: Mutex::new(settings),
        }
    }

    pub fn get(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn reload(&self) {
        let loaded = config::load();
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        *s = loaded;
    }

    /// Save settings to disk and update the in-memory cache directly without
    /// re-reading and re-parsing the TOML file from disk.
    /// Returns change flags so the caller can handle Tauri-specific side effects (autostart, shortcuts).
    pub fn save(&self, new_settings: &Settings) -> PdmResult<SettingsSaveResult> {
        let (tls_changed, shortcut_changed, old_shortcut) = {
            let old = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            (
                old.danger_accept_invalid_certs != new_settings.danger_accept_invalid_certs,
                old.global_shortcut != new_settings.global_shortcut,
                old.global_shortcut.clone(),
            )
        };

        config::save(new_settings)?;
        {
            let mut cached = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            *cached = new_settings.clone();
        }

        Ok(SettingsSaveResult {
            tls_changed,
            shortcut_changed,
            old_shortcut,
            new_shortcut: new_settings.global_shortcut.clone(),
            launch_at_startup: new_settings.launch_at_startup,
            silent_startup: new_settings.silent_startup,
        })
    }

    /// Resolve a proxy name to a URL using cached settings (without cloning `Settings`).
    pub fn resolve_proxy_url(&self, proxy_name: &str) -> Option<String> {
        if proxy_name.is_empty() {
            return None;
        }
        let settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        resolve_proxy_url_from(proxy_name, &settings)
    }

    /// Build the user-agent fallback list: configured UA + browser defaults.
    pub fn build_user_agents(&self) -> Vec<String> {
        let settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        build_user_agents_list(&settings.user_agent)
    }
}

/// Build the user-agent fallback list from a configured user-agent string.
fn build_user_agents_list(user_agent: &str) -> Vec<String> {
    vec![
        user_agent.to_string(),
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36".to_string(),
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36".to_string(),
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:127.0) Gecko/20100101 Firefox/127.0".to_string(),
    ]
}

/// Resolve a proxy name to a URL using the given settings.
pub(crate) fn resolve_proxy_url_from(proxy_name: &str, settings: &Settings) -> Option<String> {
    if proxy_name.is_empty() {
        return None;
    }
    let proxy = settings.proxies.get(proxy_name)?;
    Some(proxy_url(proxy))
}

pub fn proxy_url(proxy: &ProxyConfig) -> String {
    let protocol = match proxy.protocol {
        ProxyProtocol::Http => "http",
        ProxyProtocol::Https => "https",
        // Use `socks5h` so DNS resolution happens on the proxy side (RFC 1928
        // ATYP=0x03 domain name), preventing local DNS poisoning and allowing
        // proxy domain routing rules (e.g. Clash/Mihomo) to match. Raw IP
        // targets are still sent as socket addresses by hyper-util's SocksV5.
        ProxyProtocol::Socks5 => "socks5h",
    };
    let raw_host = proxy.host.trim();
    let host = if raw_host.contains(':') && !(raw_host.starts_with('[') && raw_host.ends_with(']'))
    {
        std::borrow::Cow::Owned(format!("[{raw_host}]"))
    } else {
        std::borrow::Cow::Borrowed(raw_host)
    };
    if proxy.username.is_empty() {
        format!("{}://{}:{}", protocol, host, proxy.port)
    } else {
        let user = urlencoding_minimal(&proxy.username);
        let pass = urlencoding_minimal(&proxy.password);
        format!("{}://{}:{}@{}:{}", protocol, user, pass, host, proxy.port)
    }
}

fn urlencoding_minimal(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_proxy_url_empty() {
        let settings = Settings::default();
        assert!(resolve_proxy_url_from("", &settings).is_none());
    }

    #[test]
    fn test_resolve_proxy_url_missing() {
        let settings = Settings::default();
        assert!(resolve_proxy_url_from("nonexistent", &settings).is_none());
    }

    #[test]
    fn test_settings_service_roundtrip() {
        let svc = SettingsService::new();
        let s = svc.get();
        assert!(!s.download_dir.is_empty());
    }

    #[test]
    fn proxy_url_includes_auth() {
        let p = ProxyConfig {
            protocol: ProxyProtocol::Http,
            host: "127.0.0.1".into(),
            port: 8080,
            username: "user".into(),
            password: "p@ss".into(),
        };
        let url = proxy_url(&p);
        assert!(url.starts_with("http://user:"));
        assert!(url.contains("127.0.0.1:8080"));
        assert!(!url.contains("p@ss"));
        assert!(url.contains("%40"));
    }

    #[test]
    fn proxy_url_brackets_bare_ipv6_and_trims_host() {
        let bare = ProxyConfig {
            protocol: ProxyProtocol::Socks5,
            host: " ::1 ".into(),
            port: 1080,
            username: String::new(),
            password: String::new(),
        };
        assert_eq!(proxy_url(&bare), "socks5h://[::1]:1080");

        let bracketed = ProxyConfig {
            protocol: ProxyProtocol::Http,
            host: "[2001:db8::1]".into(),
            port: 8080,
            username: "u".into(),
            password: "p".into(),
        };
        assert_eq!(proxy_url(&bracketed), "http://u:p@[2001:db8::1]:8080");
    }

    #[test]
    fn socks5_proxy_url_uses_remote_dns_scheme() {
        let p = ProxyConfig {
            protocol: ProxyProtocol::Socks5,
            host: "127.0.0.1".into(),
            port: 7890,
            username: String::new(),
            password: String::new(),
        };
        assert_eq!(proxy_url(&p), "socks5h://127.0.0.1:7890");
    }
}
