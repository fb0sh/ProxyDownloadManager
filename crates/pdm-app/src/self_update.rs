use pdm_core::services::network_service::NetworkService;
use pdm_core::services::settings_service::SettingsService;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const AFTER_UPDATE_ARG: &str = "--after-update";

#[derive(Debug, Clone)]
pub struct RelaunchTarget {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl RelaunchTarget {
    pub fn spawn(&self) -> Result<(), String> {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args);
        cmd.spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to launch updated app: {e}"))
    }
}

/// Verified downloaded update waiting on disk until the user clicks "Restart".
#[derive(Debug, Clone)]
pub enum StagedPayload {
    /// Windows `.exe` or Linux extracted binary ready to swap with `current_exe`.
    Binary {
        current_exe: PathBuf,
        staged_binary: PathBuf,
        expected_magic: &'static [u8],
        cleanup_dir: Option<PathBuf>,
    },
    /// macOS extracted `.app` bundle ready to swap with `current_app`.
    MacAppBundle {
        current_app: PathBuf,
        staged_app: PathBuf,
        cleanup_dir: PathBuf,
    },
}

#[derive(Debug, Clone)]
pub struct StagedUpdate {
    pub payload: StagedPayload,
}

impl StagedUpdate {
    /// Atomically swap the staged update into place (moving the running executable/bundle to `.old`)
    /// and return the relaunch command for the main thread to spawn after dropping `SingleInstance`.
    pub fn apply_and_relaunch(&self) -> Result<RelaunchTarget, String> {
        match &self.payload {
            StagedPayload::Binary {
                current_exe,
                staged_binary,
                expected_magic,
                cleanup_dir,
            } => {
                replace_binary_in_place(current_exe, staged_binary, Some(expected_magic))?;
                if let Some(dir) = cleanup_dir {
                    let _ = fs::remove_dir_all(dir);
                }
                Ok(RelaunchTarget {
                    program: current_exe.clone(),
                    args: vec![AFTER_UPDATE_ARG.to_string()],
                })
            }
            StagedPayload::MacAppBundle {
                current_app,
                staged_app,
                cleanup_dir,
            } => {
                replace_dir_in_place(current_app, staged_app)?;
                let _ = fs::remove_dir_all(cleanup_dir);
                Ok(RelaunchTarget {
                    program: PathBuf::from("/usr/bin/open"),
                    args: vec![
                        "-n".to_string(),
                        current_app.to_string_lossy().to_string(),
                        "--args".to_string(),
                        AFTER_UPDATE_ARG.to_string(),
                    ],
                })
            }
        }
    }

    /// Clean up temporary staged files if the user exits without applying the update.
    pub fn cleanup_staging(&self) {
        match &self.payload {
            StagedPayload::Binary {
                staged_binary,
                cleanup_dir,
                ..
            } => {
                let _ = fs::remove_file(staged_binary);
                if let Some(dir) = cleanup_dir {
                    let _ = fs::remove_dir_all(dir);
                }
            }
            StagedPayload::MacAppBundle { cleanup_dir, .. } => {
                let _ = fs::remove_dir_all(cleanup_dir);
            }
        }
    }
}

/// Returns `<path>.old` preserving the existing extension (e.g. `app.exe` -> `app.exe.old`).
pub fn old_backup_path(path: &Path) -> PathBuf {
    let mut os: OsString = path.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

/// If `exe` resides inside a macOS `<Name>.app/Contents/MacOS/<bin>`, returns `<Name>.app`.
pub fn macos_app_bundle_for_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if !app_dir.extension()?.to_str()?.eq_ignore_ascii_case("app") {
        return None;
    }
    Some(app_dir.to_path_buf())
}

/// Best-effort cleanup of `<current_exe>.old` (and `<App>.app.old` on macOS) left behind
/// by a previous self-update. When `wait_retries` is true (`--after-update`), retries briefly
/// while the exiting old process releases its executable file lock on Windows.
pub fn cleanup_old_backup(current_exe: &Path, wait_retries: bool) {
    let mut targets = vec![old_backup_path(current_exe)];
    if let Some(app_bundle) = macos_app_bundle_for_exe(current_exe) {
        targets.push(old_backup_path(&app_bundle));
    }

    let attempts = if wait_retries { 30 } else { 1 };
    for target in targets {
        for attempt in 0..attempts {
            if !target.exists() {
                break;
            }
            let res = if target.is_dir() {
                fs::remove_dir_all(&target)
            } else {
                fs::remove_file(&target)
            };
            if res.is_ok() {
                log::info!(
                    "[ProxyDM] Cleaned up previous version backup: {}",
                    target.display()
                );
                break;
            }
            if attempt + 1 < attempts {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Validate that `path` starts with the expected executable magic bytes for the current OS,
/// protecting against HTML error pages or truncated downloads.
pub fn verify_magic(path: &Path, expected_magic: &[u8]) -> Result<(), String> {
    let mut file = fs::File::open(path).map_err(|e| format!("Cannot read update file: {e}"))?;
    let mut buf = vec![0u8; expected_magic.len()];
    file.read_exact(&mut buf)
        .map_err(|_| "Downloaded update file is too small or truncated".to_string())?;
    if buf.as_slice() != expected_magic {
        return Err("Downloaded file is not a valid executable for this platform".to_string());
    }
    Ok(())
}

/// Atomically replace `current_exe` with `new_binary` using the `.old` rename dance:
/// 1. Remove any stale `<current_exe>.old`
/// 2. Rename `current_exe` -> `<current_exe>.old` (permitted on Windows even while running)
/// 3. Rename `new_binary` -> `current_exe` (rolls back on failure)
pub fn replace_binary_in_place(
    current_exe: &Path,
    new_binary: &Path,
    expected_magic: Option<&[u8]>,
) -> Result<PathBuf, String> {
    if !new_binary.is_file() {
        return Err("Downloaded update binary is missing".to_string());
    }
    if let Some(magic) = expected_magic {
        verify_magic(new_binary, magic)?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        fs::set_permissions(new_binary, perms)
            .map_err(|e| format!("Failed to mark update binary executable: {e}"))?;
    }

    let backup = old_backup_path(current_exe);
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }

    fs::rename(current_exe, &backup)
        .map_err(|e| format!("Failed to move current executable aside: {e}"))?;

    if let Err(e) = fs::rename(new_binary, current_exe) {
        let _ = fs::rename(&backup, current_exe);
        return Err(format!("Failed to install new executable: {e}"));
    }

    Ok(current_exe.to_path_buf())
}

/// Atomically swap a macOS `.app` bundle directory using the `.old` rename dance with rollback.
pub fn replace_dir_in_place(current_dir: &Path, new_dir: &Path) -> Result<PathBuf, String> {
    if !new_dir.is_dir() {
        return Err("Extracted app bundle is missing".to_string());
    }
    let backup = old_backup_path(current_dir);
    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }

    fs::rename(current_dir, &backup)
        .map_err(|e| format!("Failed to move current app bundle aside: {e}"))?;

    if let Err(e) = fs::rename(new_dir, current_dir) {
        let _ = fs::rename(&backup, current_dir);
        return Err(format!("Failed to install new app bundle: {e}"));
    }

    Ok(current_dir.to_path_buf())
}

/// Fail-fast validation before downloading so unsupported release assets or non-bundle macOS
/// installs do not waste bandwidth downloading a multi-megabyte archive.
pub fn validate_stage_prerequisites(current_exe: &Path, asset_name: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let _ = current_exe;
        if !asset_name.ends_with(".exe") {
            return Err(format!("Unsupported Windows update asset: {asset_name}"));
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        if !asset_name.ends_with(".app.zip") {
            return Err(format!("Unsupported macOS update asset: {asset_name}"));
        }
        macos_app_bundle_for_exe(current_exe)
            .ok_or_else(|| "In-app update requires running from ProxyDM.app".to_string())?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = current_exe;
        if !asset_name.ends_with(".tar.gz") {
            return Err(format!("Unsupported Linux update asset: {asset_name}"));
        }
        Ok(())
    }
}

/// Download and verify the release asset into a same-volume staging location WITHOUT replacing
/// the running executable yet (Winc two-phase flow: download -> Ready -> user clicks Restart).
pub async fn download_and_stage_update(
    settings: &SettingsService,
    network: &NetworkService,
    proxy_name: &str,
    url: &str,
    asset_name: &str,
    on_progress: impl FnMut(u64, u64),
) -> Result<StagedUpdate, String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Cannot determine executable path: {e}"))?;
    validate_stage_prerequisites(&current_exe, asset_name)?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "Cannot determine executable directory".to_string())?;
    let proxy_url = settings.resolve_proxy_url(proxy_name);

    // Stage download in the same directory so `rename` is guaranteed same-filesystem atomic.
    let pid = std::process::id();
    let stage_file = exe_dir.join(format!(".proxydm-update-{pid}.download"));
    let _ = fs::remove_file(&stage_file);

    if let Err(e) = network
        .download_to_file(url, proxy_url.as_deref(), &stage_file, on_progress)
        .await
    {
        let _ = fs::remove_file(&stage_file);
        return Err(e.to_string());
    }

    let staged = verify_and_prepare_stage(&current_exe, exe_dir, &stage_file, asset_name);
    if staged.is_err() {
        let _ = fs::remove_file(&stage_file);
    }
    staged
}

fn verify_and_prepare_stage(
    current_exe: &Path,
    exe_dir: &Path,
    stage_file: &Path,
    asset_name: &str,
) -> Result<StagedUpdate, String> {
    #[cfg(target_os = "windows")]
    {
        let _ = exe_dir;
        if !asset_name.ends_with(".exe") {
            return Err(format!("Unsupported Windows update asset: {asset_name}"));
        }
        verify_magic(stage_file, b"MZ")?;
        Ok(StagedUpdate {
            payload: StagedPayload::Binary {
                current_exe: current_exe.to_path_buf(),
                staged_binary: stage_file.to_path_buf(),
                expected_magic: b"MZ",
                cleanup_dir: None,
            },
        })
    }

    #[cfg(target_os = "macos")]
    {
        let _ = exe_dir;
        if !asset_name.ends_with(".app.zip") {
            return Err(format!("Unsupported macOS update asset: {asset_name}"));
        }
        let app_bundle = macos_app_bundle_for_exe(current_exe)
            .ok_or_else(|| "In-app update requires running from ProxyDM.app".to_string())?;
        let bundle_parent = app_bundle
            .parent()
            .ok_or_else(|| "Cannot determine .app parent directory".to_string())?;
        let unpack_dir = bundle_parent.join(format!(".proxydm-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&unpack_dir);
        fs::create_dir_all(&unpack_dir).map_err(|e| format!("Failed to create unpack dir: {e}"))?;

        let status = Command::new("/usr/bin/ditto")
            .args(["-xk"])
            .arg(stage_file)
            .arg(&unpack_dir)
            .status()
            .map_err(|e| format!("Failed to run ditto: {e}"))?;
        let _ = fs::remove_file(stage_file);
        if !status.success() {
            let _ = fs::remove_dir_all(&unpack_dir);
            return Err("Failed to unzip macOS update archive".to_string());
        }

        let new_app = find_app_bundle(&unpack_dir).ok_or_else(|| {
            let _ = fs::remove_dir_all(&unpack_dir);
            "No .app bundle found inside update archive".to_string()
        })?;
        Ok(StagedUpdate {
            payload: StagedPayload::MacAppBundle {
                current_app: app_bundle,
                staged_app: new_app,
                cleanup_dir: unpack_dir,
            },
        })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if !asset_name.ends_with(".tar.gz") {
            return Err(format!("Unsupported Linux update asset: {asset_name}"));
        }
        let unpack_dir = exe_dir.join(format!(".proxydm-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&unpack_dir);
        fs::create_dir_all(&unpack_dir).map_err(|e| format!("Failed to create unpack dir: {e}"))?;

        let status = Command::new("tar")
            .args(["-xzf"])
            .arg(stage_file)
            .arg("-C")
            .arg(&unpack_dir)
            .status()
            .map_err(|e| format!("Failed to run tar: {e}"))?;
        let _ = fs::remove_file(stage_file);
        if !status.success() {
            let _ = fs::remove_dir_all(&unpack_dir);
            return Err("Failed to extract Linux update archive".to_string());
        }

        let new_bin = find_binary_named(&unpack_dir, "proxydm")
            .or_else(|| find_binary_named(&unpack_dir, "proxydownloadmanager"))
            .ok_or_else(|| {
                let _ = fs::remove_dir_all(&unpack_dir);
                "Updated binary not found inside tar.gz archive".to_string()
            })?;
        if let Err(e) = verify_magic(&new_bin, b"\x7fELF") {
            let _ = fs::remove_dir_all(&unpack_dir);
            return Err(e);
        }
        Ok(StagedUpdate {
            payload: StagedPayload::Binary {
                current_exe: current_exe.to_path_buf(),
                staged_binary: new_bin,
                expected_magic: b"\x7fELF",
                cleanup_dir: Some(unpack_dir),
            },
        })
    }
}

#[cfg(target_os = "macos")]
fn find_app_bundle(dir: &Path) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() && path.extension().and_then(|s| s.to_str()) == Some("app") {
            return Some(path);
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn find_binary_named(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_file() && path.file_name().and_then(|s| s.to_str()) == Some(name) {
            return Some(path);
        }
        if ft.is_dir() {
            if let Some(found) = find_binary_named(&path, name) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_backup_path_appends_dot_old() {
        assert_eq!(
            old_backup_path(Path::new("/tmp/proxydownloadmanager.exe")),
            PathBuf::from("/tmp/proxydownloadmanager.exe.old")
        );
        assert_eq!(
            old_backup_path(Path::new("/Applications/ProxyDownloadManager.app")),
            PathBuf::from("/Applications/ProxyDownloadManager.app.old")
        );
    }

    #[test]
    fn staged_update_applies_swaps_and_cleanup_removes_old() {
        let tmp = std::env::temp_dir().join(format!("pdm_self_update_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let cur = tmp.join("proxydownloadmanager.exe");
        let new_bin = tmp.join("proxydownloadmanager.exe.download");
        fs::write(&cur, b"MZ-old-version").unwrap();
        fs::write(&new_bin, b"MZ-new-version").unwrap();

        let staged = StagedUpdate {
            payload: StagedPayload::Binary {
                current_exe: cur.clone(),
                staged_binary: new_bin.clone(),
                expected_magic: b"MZ",
                cleanup_dir: None,
            },
        };
        let target = staged.apply_and_relaunch().unwrap();
        assert_eq!(target.program, cur);
        assert_eq!(target.args, vec![AFTER_UPDATE_ARG.to_string()]);
        assert_eq!(fs::read(&cur).unwrap(), b"MZ-new-version");
        assert_eq!(fs::read(old_backup_path(&cur)).unwrap(), b"MZ-old-version");
        assert!(!new_bin.exists());

        cleanup_old_backup(&cur, false);
        assert!(!old_backup_path(&cur).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn replace_binary_rejects_html_or_invalid_magic_without_touching_current() {
        let tmp = std::env::temp_dir().join(format!("pdm_self_update_bad_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let cur = tmp.join("proxydownloadmanager.exe");
        let bad = tmp.join("proxydownloadmanager.exe.new");
        fs::write(&cur, b"MZ-good").unwrap();
        fs::write(&bad, b"<html>404 Not Found</html>").unwrap();

        let err = replace_binary_in_place(&cur, &bad, Some(b"MZ")).unwrap_err();
        assert!(err.contains("not a valid executable"));
        assert_eq!(fs::read(&cur).unwrap(), b"MZ-good");
        assert!(!old_backup_path(&cur).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn macos_app_bundle_detection_works() {
        let exe =
            Path::new("/Applications/ProxyDownloadManager.app/Contents/MacOS/proxydownloadmanager");
        assert_eq!(
            macos_app_bundle_for_exe(exe),
            Some(PathBuf::from("/Applications/ProxyDownloadManager.app"))
        );
        assert_eq!(
            macos_app_bundle_for_exe(Path::new("/usr/local/bin/proxydownloadmanager")),
            None
        );
    }

    #[test]
    fn validate_stage_prerequisites_rejects_mismatched_assets() {
        let exe = Path::new("/tmp/proxydownloadmanager");
        assert!(validate_stage_prerequisites(exe, "README.txt").is_err());
        #[cfg(all(unix, not(target_os = "macos")))]
        assert!(validate_stage_prerequisites(exe, "pdm-linux-amd64.tar.gz").is_ok());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn find_binary_named_skips_symlinks_and_avoids_cycles() {
        let tmp = std::env::temp_dir().join(format!("pdm_self_update_sym_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let sub = tmp.join("nested");
        fs::create_dir_all(&sub).unwrap();
        // Create a symlink cycle back to tmp and a symlink pretending to be the binary
        std::os::unix::fs::symlink(&tmp, sub.join("loop")).unwrap();
        let decoy = tmp.join("decoy");
        fs::write(&decoy, b"\x7fELF").unwrap();
        std::os::unix::fs::symlink(&decoy, tmp.join("proxydownloadmanager")).unwrap();
        // Symlinked binary must be ignored and loop must not stack-overflow
        assert!(find_binary_named(&tmp, "proxydownloadmanager").is_none());

        let real = sub.join("proxydownloadmanager");
        fs::write(&real, b"\x7fELF").unwrap();
        assert_eq!(find_binary_named(&tmp, "proxydownloadmanager"), Some(real));

        let _ = fs::remove_dir_all(&tmp);
    }
}
