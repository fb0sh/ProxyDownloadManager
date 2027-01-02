use crate::services::network_service::NetworkService;
use crate::services::settings_service::SettingsService;
use crate::types::error::PdmError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssetInfo {
    pub name: String,
    pub url: String,
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateInfo {
    pub latest_version: String,
    pub current_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub release_notes: String,
    pub assets: Vec<AssetInfo>,
}

#[derive(Deserialize)]
pub(crate) struct GithubRelease {
    pub tag_name: String,
    pub html_url: String,
    pub body: Option<String>,
    pub assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
pub(crate) struct GithubAsset {
    pub name: String,
    pub browser_download_url: String,
}

fn split_semver(v: &str) -> (Vec<u32>, Option<&str>) {
    let v = v.trim();
    let v = v
        .strip_prefix('v')
        .or_else(|| v.strip_prefix('V'))
        .unwrap_or(v);
    let without_build = v.split('+').next().unwrap_or(v);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p)),
        Some((c, _)) => (c, None),
        None => (without_build, None),
    };
    let parts = core
        .split('.')
        .map(|s| s.parse::<u32>().unwrap_or(0))
        .collect();
    (parts, pre)
}

pub fn compare_versions(a: &str, b: &str) -> i32 {
    let (a_parts, a_pre) = split_semver(a);
    let (b_parts, b_pre) = split_semver(b);
    let max_len = a_parts.len().max(b_parts.len());
    for i in 0..max_len {
        let a_val = a_parts.get(i).copied().unwrap_or(0);
        let b_val = b_parts.get(i).copied().unwrap_or(0);
        if a_val > b_val {
            return 1;
        }
        if a_val < b_val {
            return -1;
        }
    }
    // SemVer §11: stable release has higher precedence than a prerelease of the same core version.
    match (a_pre, b_pre) {
        (None, None) => 0,
        (None, Some(_)) => 1,
        (Some(_), None) => -1,
        (Some(ap), Some(bp)) => {
            for (ai, bi) in ap.split('.').zip(bp.split('.')) {
                let ord = match (ai.parse::<u32>(), bi.parse::<u32>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                    (Err(_), Err(_)) => ai.cmp(bi),
                };
                if ord != std::cmp::Ordering::Equal {
                    return if ord.is_gt() { 1 } else { -1 };
                }
            }
            match ap.split('.').count().cmp(&bp.split('.').count()) {
                std::cmp::Ordering::Greater => 1,
                std::cmp::Ordering::Less => -1,
                std::cmp::Ordering::Equal => 0,
            }
        }
    }
}

pub fn platform_suffix_for(os: &str, arch: &str) -> &'static str {
    match (os, arch) {
        ("windows", _) => ".exe",
        ("macos", "aarch64") => "-macos-aarch64.app.zip",
        ("macos", _) => "-macos-x86_64.app.zip",
        _ => "-linux-x64.tar.gz",
    }
}

pub fn current_platform_suffix() -> &'static str {
    platform_suffix_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub async fn check_update(
    settings: &SettingsService,
    network: &NetworkService,
    proxy_name: &str,
    current_version: &str,
) -> Result<UpdateInfo, PdmError> {
    let proxy_url = settings.resolve_proxy_url(proxy_name);
    let release_value: serde_json::Value = network.check_update(proxy_url.as_deref()).await?;
    let release: GithubRelease = serde_json::from_value(release_value)
        .map_err(|e| PdmError::Other(format!("Failed to parse release info: {}", e)))?;

    let current_version = if current_version.starts_with('v') {
        current_version.to_string()
    } else {
        format!("v{}", current_version)
    };
    let latest_version = release.tag_name.clone();
    let has_update = compare_versions(&latest_version, &current_version) > 0;

    let platform_suffix = current_platform_suffix();
    let assets: Vec<AssetInfo> = release
        .assets
        .into_iter()
        .map(|a| {
            let recommended = a.name.ends_with(platform_suffix);
            AssetInfo {
                name: a.name,
                url: a.browser_download_url,
                recommended,
            }
        })
        .collect();

    Ok(UpdateInfo {
        latest_version,
        current_version,
        has_update,
        release_url: release.html_url,
        release_notes: release.body.unwrap_or_default(),
        assets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_platform_suffix_matches_portable_artifacts() {
        assert_eq!(platform_suffix_for("windows", "x86_64"), ".exe");
        assert!("proxydm.exe".ends_with(platform_suffix_for("windows", "x86_64")));
        assert!("proxydownloadmanager-0.25.2-windows-x64.exe"
            .ends_with(platform_suffix_for("windows", "x86_64")));
        assert_eq!(
            platform_suffix_for("macos", "aarch64"),
            "-macos-aarch64.app.zip"
        );
        assert_eq!(
            platform_suffix_for("macos", "x86_64"),
            "-macos-x86_64.app.zip"
        );
        assert_eq!(platform_suffix_for("linux", "x86_64"), "-linux-x64.tar.gz");
    }

    #[test]
    fn test_compare_versions() {
        assert_eq!(compare_versions("v0.24.0", "v0.23.0"), 1);
        assert_eq!(compare_versions("0.23.0", "v0.23.0"), 0);
        assert_eq!(compare_versions("v0.22.9", "v0.23.0"), -1);
    }

    #[test]
    fn test_compare_versions_handles_prerelease_and_build_metadata() {
        assert_eq!(compare_versions("v0.25.0-rc.1", "v0.25.0"), -1);
        assert_eq!(compare_versions("v0.25.0", "v0.25.0-rc.1"), 1);
        assert_eq!(compare_versions("v0.25.0-rc.2", "v0.25.0-rc.1"), 1);
        assert_eq!(compare_versions("v0.25.0-beta.1", "v0.25.0-rc.1"), -1);
        assert_eq!(compare_versions("v0.25.0+build.42", "v0.25.0"), 0);
    }
}
