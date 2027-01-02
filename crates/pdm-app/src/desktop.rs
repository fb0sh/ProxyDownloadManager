use auto_launch::AutoLaunchBuilder;
use cpui::{Bitmap, Shortcut};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const APP_ID: &str = "com.fb0sh.proxydownloadmanager";
pub const APP_NAME: &str = "proxydownloadmanager";
pub const SILENT_START_ARG: &str = "--silent";
pub const RELEASES_URL: &str = "https://github.com/fb0sh/ProxyDownloadManager/releases/latest";
pub const EDGE_STORE_URL: &str =
    "https://microsoftedge.microsoft.com/addons/detail/proxy-download-manager/pkonhldjchblpjnibhickhkjfbbomgpo";

const EXTENSION_BROWSERS: &[&str] = &["chrome", "edge", "firefox"];
const DEPLOY_STAMP: &str = ".deployed-version";

include!(concat!(env!("OUT_DIR"), "/embedded_extensions.rs"));

#[cfg(any(target_os = "macos", test))]
const MACOS_TRAY_ICON_SIZE: u32 = 36;
#[cfg(any(target_os = "macos", test))]
const MACOS_TRAY_ICON_RGBA: &[u8] = include_bytes!("../icons/tray-icon.rgba");

const APP_ICON_PNG: &[u8] = include_bytes!("../icons/128x128.png");

pub fn app_window_icon() -> Option<Bitmap> {
    static ICON: OnceLock<Option<Bitmap>> = OnceLock::new();
    ICON.get_or_init(|| Bitmap::from_png(APP_ICON_PNG).ok())
        .clone()
}

pub fn tray_icon_bitmap() -> Option<Bitmap> {
    #[cfg(target_os = "macos")]
    {
        // Monochrome black+transparent RGBA is treated as a template image on macOS by cpui-desktop.
        Bitmap::from_rgba(
            MACOS_TRAY_ICON_SIZE,
            MACOS_TRAY_ICON_SIZE,
            MACOS_TRAY_ICON_RGBA.to_vec(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        app_window_icon()
    }
}

/// Hide from Dock on macOS (menu-bar only app).
#[cfg(target_os = "macos")]
pub fn hide_from_dock() {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let cls = objc2::class!(NSApplication);
    let ns_app: *mut AnyObject = unsafe { msg_send![cls, sharedApplication] };
    let _: () = unsafe { msg_send![ns_app, setActivationPolicy: 1i64] };
}

#[cfg(not(target_os = "macos"))]
pub fn hide_from_dock() {}

/// Bring the app to the foreground on macOS when a browser extension triggers a download.
#[cfg(target_os = "macos")]
pub fn activate_app() {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let cls = objc2::class!(NSApplication);
    let ns_app: *mut AnyObject = unsafe { msg_send![cls, sharedApplication] };
    let _: () = unsafe { msg_send![ns_app, activateIgnoringOtherApps: true] };
}

#[cfg(not(target_os = "macos"))]
pub fn activate_app() {}

/// Parse both legacy Tauri shortcut strings (`Ctrl+Alt+J`, `Control+Command+J`,
/// `CmdOrCtrl+Shift+D`) and native CPUI shortcut strings (`mod-shift-j`).
///
/// On non-macOS platforms, `Super`/`Meta`/`Win`/`Command` modifiers are rejected
/// (`None`) instead of silently collapsing to `Ctrl`, which would hijack `Ctrl+J`.
pub fn parse_shortcut_compat(raw: &str) -> Option<Shortcut> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed
        .split(['+', '-'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let mut normalized = Vec::with_capacity(parts.len());
    for (idx, part) in parts.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        let mapped = if idx + 1 < parts.len() {
            match lower.as_str() {
                "ctrl" | "control" => "ctrl",
                "cmd" | "command" | "super" | "meta" | "win" => {
                    #[cfg(target_os = "macos")]
                    {
                        "cmd"
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        log::warn!(
                            "[ProxyDM] Global shortcut '{}' uses Super/Command modifier unsupported by cpui-desktop on this OS; ignoring",
                            raw
                        );
                        return None;
                    }
                }
                "cmdorctrl" | "commandorcontrol" | "mod" => "mod",
                "alt" | "option" => "alt",
                "shift" => "shift",
                other => other,
            }
        } else {
            lower.as_str()
        };
        if !normalized.contains(&mapped.to_string()) {
            normalized.push(mapped.to_string());
        }
    }
    Shortcut::parse(&normalized.join("-"))
}

pub fn app_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(base) = dirs::data_dir() {
            return base.join(APP_ID);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(base) = dirs::data_local_dir().or_else(dirs::data_dir) {
            return base.join(APP_ID);
        }
    }
    pdm_core::state::gob::state_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn icon_cache_dir() -> PathBuf {
    app_data_dir().join("icon-cache-v1")
}

pub fn sync_autostart(launch_at_startup: bool, silent_startup: bool) -> Result<(), String> {
    let mut builder = AutoLaunchBuilder::new();
    builder.set_app_name(APP_NAME);

    let args = if silent_startup {
        vec![SILENT_START_ARG]
    } else {
        Vec::new()
    };
    builder.set_args(&args);

    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;

    #[cfg(target_os = "linux")]
    {
        if let Some(appimage) = std::env::var_os("APPIMAGE").and_then(|p| p.into_string().ok()) {
            builder.set_app_path(&appimage);
        } else {
            builder.set_app_path(&current_exe.display().to_string());
        }
    }

    #[cfg(target_os = "macos")]
    {
        builder.set_use_launch_agent(true);
        let exe_path = current_exe
            .canonicalize()
            .map_err(|e| e.to_string())?
            .display()
            .to_string();
        builder.set_app_path(&exe_path);
    }

    #[cfg(target_os = "windows")]
    builder.set_app_path(&format!("\"{}\"", current_exe.display()));

    let autostart = builder.build().map_err(|e| e.to_string())?;
    if launch_at_startup {
        autostart.enable().map_err(|e| e.to_string())
    } else {
        autostart.disable().map_err(|e| e.to_string())
    }
}

/// Copy bundled chrome/edge/firefox folders into `target_dir` whenever
/// the app version stamp is missing or stale.
pub fn sync_extension_dirs(
    src_dir: &Path,
    target_dir: &Path,
    version: &str,
) -> Result<bool, String> {
    let stamp_path = target_dir.join(DEPLOY_STAMP);
    let current = std::fs::read_to_string(&stamp_path).unwrap_or_default();
    let browsers_present = EXTENSION_BROWSERS
        .iter()
        .all(|name| target_dir.join(name).join("manifest.json").is_file());
    if current.trim() == version && browsers_present {
        return Ok(false);
    }

    std::fs::create_dir_all(target_dir).map_err(|e| e.to_string())?;
    for name in EXTENSION_BROWSERS {
        let src = src_dir.join(name);
        if !src.is_dir() {
            continue;
        }
        let dst = target_dir.join(name);
        let _ = std::fs::remove_dir_all(&dst);
        copy_dir_recursive(&src, &dst)?;
    }
    std::fs::write(&stamp_path, version).map_err(|e| e.to_string())?;
    Ok(true)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            std::fs::copy(&src_path, &dst_path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Locate the bundled `extensions/` directory relative to `exe_path` (or dev workspace).
pub fn find_extensions_source_from(exe_path: &Path, dev_root: Option<&Path>) -> Option<PathBuf> {
    if let Some(exe_dir) = exe_path.parent() {
        // Portable Win/Linux layout: `<exe_dir>/extensions`
        let beside = exe_dir.join("extensions");
        if beside.is_dir() {
            return Some(beside);
        }
        // macOS `.app` layout: `<App>.app/Contents/MacOS/<bin>` -> `../Resources/extensions`
        if let Some(contents_dir) = exe_dir.parent() {
            let mac_res = contents_dir.join("Resources").join("extensions");
            if mac_res.is_dir() {
                return Some(mac_res);
            }
        }
    }
    if let Some(root) = dev_root {
        let dev = root.join("browsers-extension");
        if dev.is_dir() {
            return Some(dev);
        }
    }
    None
}

fn dev_workspace_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

/// Extract embedded chrome/edge/firefox extension files into `target_dir` whenever
/// the version stamp is missing/stale or any browser folder is incomplete.
pub fn sync_embedded_extensions(
    entries: &[(&str, &[u8])],
    target_dir: &Path,
    version: &str,
) -> Result<bool, String> {
    if entries.is_empty() {
        return Err("No embedded browser extensions available".to_string());
    }
    let stamp_path = target_dir.join(DEPLOY_STAMP);
    let current = std::fs::read_to_string(&stamp_path).unwrap_or_default();
    let manifests_present = EXTENSION_BROWSERS
        .iter()
        .all(|name| target_dir.join(name).join("manifest.json").is_file());
    if current.trim() == version && manifests_present {
        return Ok(false);
    }

    std::fs::create_dir_all(target_dir).map_err(|e| e.to_string())?;
    for name in EXTENSION_BROWSERS {
        let dst = target_dir.join(name);
        if dst.exists() {
            let _ = std::fs::remove_dir_all(&dst);
        }
    }

    for (rel, bytes) in entries {
        let rel_path = Path::new(rel);
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("Refusing unsafe embedded extension path: {rel}"));
        }
        let dst = target_dir.join(rel_path);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&dst, bytes).map_err(|e| e.to_string())?;
    }

    std::fs::write(&stamp_path, version).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn deploy_extensions(version: &str) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;

    // If a portable `extensions/` folder sits right beside the executable (e.g. Linux .tar.gz),
    // prefer it on non-macOS so portable directories stay self-contained.
    #[cfg(not(target_os = "macos"))]
    if let Some(beside) = exe.parent().map(|d| d.join("extensions")) {
        if beside.is_dir() {
            return Ok(beside.to_string_lossy().to_string());
        }
    }

    // Otherwise extract/sync the embedded extensions into the user's app data directory
    // (works seamlessly for single-file Windows .exe, macOS .app, and standalone Linux binaries).
    let target_dir = app_data_dir().join("extensions");
    if !EMBEDDED_EXTENSIONS.is_empty() {
        match sync_embedded_extensions(EMBEDDED_EXTENSIONS, &target_dir, version) {
            Ok(true) => log::info!(
                "[ProxyDM] deployed embedded browser extensions v{}",
                version
            ),
            Ok(false) => log::info!("[ProxyDM] browser extensions already at v{}", version),
            Err(e) => {
                log::error!("[ProxyDM] embedded extension sync failed: {}", e);
                return Err(e);
            }
        }
        return Ok(target_dir.to_string_lossy().to_string());
    }

    // Fallback: sync from filesystem resource directory if available
    let src_dir = find_extensions_source_from(&exe, dev_workspace_root().as_deref())
        .ok_or_else(|| "Extensions directory not found".to_string())?;
    sync_extension_dirs(&src_dir, &target_dir, version)?;
    Ok(target_dir.to_string_lossy().to_string())
}

pub fn resolve_extensions_dir(version: &str) -> Result<String, String> {
    deploy_extensions(version)
}

pub fn open_file(path: &str) -> Result<(), String> {
    open::that(path).map_err(|e| e.to_string())
}

pub fn open_url(url: &str) -> Result<(), String> {
    open::that(url).map_err(|e| e.to_string())
}

/// Reveal `file_path` in the OS file manager, falling back to opening its parent folder.
pub fn reveal_in_folder(file_path: &str) -> Result<(), String> {
    let p = Path::new(file_path);
    if p.is_dir() {
        return open::that(p).map_err(|e| e.to_string());
    }
    #[cfg(target_os = "windows")]
    {
        if p.exists() {
            let arg = format!("/select,{}", file_path);
            if std::process::Command::new("explorer.exe")
                .arg(arg)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if p.exists() {
            if std::process::Command::new("open")
                .args(["-R", file_path])
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    let folder = p.parent().unwrap_or(p);
    open::that(folder).map_err(|e| e.to_string())
}

pub fn ensure_notification_icon_at(dir: &Path) -> Option<PathBuf> {
    let path = dir.join("app-icon.png");
    if let Ok(existing) = std::fs::read(&path) {
        if existing == APP_ICON_PNG {
            return Some(path);
        }
    }
    if std::fs::create_dir_all(dir).is_err() {
        return None;
    }
    if std::fs::write(&path, APP_ICON_PNG).is_err() {
        return None;
    }
    Some(path)
}

fn notification_icon_path() -> Option<PathBuf> {
    ensure_notification_icon_at(&app_data_dir())
}

/// Ensure the notification icon file exists on disk (called off the main thread on Linux).
pub fn ensure_notification_icon() {
    #[cfg(target_os = "linux")]
    {
        let _ = notification_icon_path();
    }
}

#[cfg(target_os = "windows")]
static WINDOWS_AUMID_REGISTERED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Register our application identity (AppUserModelID + icon) for OS notifications and
/// Windows taskbar grouping. Must be called before creating the first window on Windows
/// so `SetCurrentProcessExplicitAppUserModelID` takes effect for the whole process.
pub fn register_notification_identity() {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::sync::atomic::Ordering;
        use windows::core::PCWSTR;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ,
        };
        use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

        fn to_wide_null(s: &str) -> Vec<u16> {
            std::ffi::OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        }

        fn wide_as_bytes(w: &[u16]) -> &[u8] {
            // SAFETY: `u16` has no padding bytes and alignment 2 >= 1; reading as `&[u8]` is sound.
            unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) }
        }

        let app_id_w = to_wide_null(APP_ID);
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(app_id_w.as_ptr())) };

        let icon_path = notification_icon_path();
        let subkey = to_wide_null(&format!("Software\\Classes\\AppUserModelId\\{APP_ID}"));
        let mut hkey = HKEY::default();
        let created =
            unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), &mut hkey) };
        if created.0 == 0 {
            let set_sz = |name: &str, value: &str| -> bool {
                let name_w = to_wide_null(name);
                let val_w = to_wide_null(value);
                unsafe {
                    RegSetValueExW(
                        hkey,
                        PCWSTR(name_w.as_ptr()),
                        None,
                        REG_SZ,
                        Some(wide_as_bytes(&val_w)),
                    )
                    .0 == 0
                }
            };
            let ok_name = set_sz("DisplayName", "ProxyDownloadManager");
            let _ = set_sz("IconBackgroundColor", "0");
            if let Some(icon) = icon_path {
                let _ = set_sz("IconUri", &icon.to_string_lossy());
            }
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            if ok_name {
                WINDOWS_AUMID_REGISTERED.store(true, Ordering::Release);
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        // Linux notification icon disk sync is deferred to the background startup thread
        // (`ensure_notification_icon()`) so cold start never blocks on main-thread file I/O.
    }
}

pub fn send_notification(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.summary(&title)
            .body(&body)
            .appname("ProxyDownloadManager");

        #[cfg(target_os = "windows")]
        {
            use std::sync::atomic::Ordering;
            if !WINDOWS_AUMID_REGISTERED.load(Ordering::Acquire) {
                register_notification_identity();
            }
            if WINDOWS_AUMID_REGISTERED.load(Ordering::Acquire) {
                n.app_id(APP_ID);
            }
        }

        #[cfg(target_os = "linux")]
        if let Some(icon) = notification_icon_path() {
            n.icon(&icon.to_string_lossy());
        }

        let _ = n.show();
    });
}

pub async fn pick_folder_async(title: String, initial_dir: String) -> Option<String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(&title);
    if !initial_dir.is_empty() && Path::new(&initial_dir).is_dir() {
        dialog = dialog.set_directory(&initial_dir);
    }
    dialog
        .pick_folder()
        .await
        .map(|handle| handle.path().to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_ext(dir: &Path, browser: &str, body: &str) {
        let p = dir.join(browser);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("manifest.json"), body).unwrap();
    }

    #[test]
    fn sync_copies_on_first_run_and_skips_same_version() {
        let tmp = std::env::temp_dir().join(format!("pdm_ext_sync_{}", std::process::id()));
        let src = tmp.join("src");
        let dst = tmp.join("dst");
        let _ = fs::remove_dir_all(&tmp);
        write_ext(&src, "chrome", r#"{"version":"1"}"#);
        write_ext(&src, "edge", r#"{"version":"1"}"#);
        write_ext(&src, "firefox", r#"{"version":"1"}"#);

        assert!(sync_extension_dirs(&src, &dst, "0.23.0").unwrap());
        assert_eq!(
            fs::read_to_string(dst.join("chrome/manifest.json")).unwrap(),
            r#"{"version":"1"}"#
        );
        assert!(!sync_extension_dirs(&src, &dst, "0.23.0").unwrap());

        write_ext(&src, "chrome", r#"{"version":"2"}"#);
        assert!(sync_extension_dirs(&src, &dst, "0.23.1").unwrap());
        assert_eq!(
            fs::read_to_string(dst.join("chrome/manifest.json")).unwrap(),
            r#"{"version":"2"}"#
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn macos_tray_icon_rgba_matches_dimensions_and_has_opaque_strokes() {
        let expected_bytes = (MACOS_TRAY_ICON_SIZE * MACOS_TRAY_ICON_SIZE * 4) as usize;
        assert_eq!(MACOS_TRAY_ICON_RGBA.len(), expected_bytes);
        let solid_pixels = MACOS_TRAY_ICON_RGBA
            .chunks_exact(4)
            .filter(|px| px[3] == 255)
            .count();
        assert!(
            solid_pixels > 200,
            "expected crisp opaque strokes, got {solid_pixels}"
        );
    }

    #[test]
    fn resolve_extensions_dir_returns_none_when_missing_in_portable_dir() {
        let tmp = std::env::temp_dir().join(format!("pdm_portable_no_ext_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let fake_exe = tmp.join("proxydownloadmanager.exe");
        assert!(find_extensions_source_from(&fake_exe, None).is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parse_shortcut_compat_accepts_cpui_and_legacy_formats() {
        assert!(parse_shortcut_compat("mod-shift-j").is_some());
        assert!(parse_shortcut_compat("Ctrl+Shift+J").is_some());
        assert!(parse_shortcut_compat("Ctrl+Alt+J").is_some());
        assert!(parse_shortcut_compat("").is_none());
    }

    #[test]
    fn ensure_notification_icon_writes_valid_png_idempotently() {
        let tmp = std::env::temp_dir().join(format!("pdm-notif-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let p1 = ensure_notification_icon_at(&tmp).expect("icon written");
        assert!(p1.is_file());
        let bytes = std::fs::read(&p1).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        // Corrupt file and verify it gets restored automatically.
        std::fs::write(&p1, b"bad").unwrap();
        let p2 = ensure_notification_icon_at(&tmp).expect("icon restored");
        assert_eq!(p1, p2);
        assert_eq!(std::fs::read(&p2).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn embedded_extensions_include_all_three_browsers_and_sync_cleanly() {
        assert!(EMBEDDED_EXTENSIONS
            .iter()
            .any(|(p, _)| *p == "chrome/manifest.json"));
        assert!(EMBEDDED_EXTENSIONS
            .iter()
            .any(|(p, _)| *p == "edge/manifest.json"));
        assert!(EMBEDDED_EXTENSIONS
            .iter()
            .any(|(p, _)| *p == "firefox/manifest.json"));

        let tmp = std::env::temp_dir().join(format!("pdm_ext_embed_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        assert!(sync_embedded_extensions(EMBEDDED_EXTENSIONS, &tmp, "0.24.3").unwrap());
        assert!(tmp.join("chrome/manifest.json").is_file());
        assert!(tmp.join("edge/manifest.json").is_file());
        assert!(tmp.join("firefox/manifest.json").is_file());
        // Same version skips re-extraction
        assert!(!sync_embedded_extensions(EMBEDDED_EXTENSIONS, &tmp, "0.24.3").unwrap());
        // Missing manifest triggers recovery even at same version
        fs::remove_file(tmp.join("chrome/manifest.json")).unwrap();
        assert!(sync_embedded_extensions(EMBEDDED_EXTENSIONS, &tmp, "0.24.3").unwrap());
        assert!(tmp.join("chrome/manifest.json").is_file());
        // Rejects path traversal entries
        assert!(sync_embedded_extensions(&[("../evil", b"x")], &tmp, "0.24.4").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn parse_shortcut_compat_rejects_super_on_non_macos_instead_of_collapsing_to_ctrl() {
        // Must NOT silently collapse "Ctrl+Super+J" into global Ctrl+J on Windows/Linux.
        assert!(parse_shortcut_compat("Ctrl+Super+J").is_none());
        assert!(parse_shortcut_compat("Control+Command+J").is_none());
    }
}
