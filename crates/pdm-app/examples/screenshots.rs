use cpui::{App, Context, Offscreen, Ui};
use pdm_app::app::{
    ActiveDialog, DetailsWindowState, NewDownloadState, PdmApp, ProxyTestStatus,
    SettingsDialogState, DETAILS_HEIGHT_OVERVIEW, DETAILS_WIDTH, MAIN_HEIGHT, MAIN_WIDTH,
    NEW_DOWNLOAD_HEIGHT, NEW_DOWNLOAD_WIDTH,
};
use pdm_app::bridge::UiSender;
use pdm_app::file_icon::FileIconService;
use pdm_app::i18n::Lang;
use pdm_app::icon_cache::IconBitmapCache;
use pdm_app::ui::{details, main_window, new_download, theme};
use pdm_core::download_manager::DownloadManager;
use pdm_core::event_bus::EventBus;
use pdm_core::logger::Logger;
use pdm_core::services::network_service::NetworkService;
use pdm_core::services::settings_service::SettingsService;
use pdm_core::state::db::Db;
use pdm_core::state::ledger::ProgressLedger;
use pdm_core::types::{
    DownloadItem, DownloadPart, DownloadStatus, PartStatus, ProbeInfo, ProxyConfig, ProxyProtocol,
    Settings,
};
use pdm_core::worker::WorkerPool;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc;

struct ViewWrapper<'a, F: FnMut(&mut PdmApp, &mut Ui<'_>)> {
    app: &'a mut PdmApp,
    draw: F,
}

impl<F: FnMut(&mut PdmApp, &mut Ui<'_>) + 'static> App for ViewWrapper<'static, F> {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        (self.draw)(self.app, ui);
    }
}

fn save_snapshot_png(path: &Path, snap: &cpui::Snapshot) {
    let file = File::create(path).expect("create png");
    let w = BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, snap.width, snap.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    let mut rgba = Vec::with_capacity(snap.pixels.len() * 4);
    for &px in &snap.pixels {
        let r = ((px >> 16) & 0xff) as u8;
        let g = ((px >> 8) & 0xff) as u8;
        let b = (px & 0xff) as u8;
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    writer.write_image_data(&rgba).expect("write png");
}

fn render_png(
    out_path: &Path,
    width: f32,
    height: f32,
    frames: usize,
    app: &'static mut PdmApp,
    draw: impl FnMut(&mut PdmApp, &mut Ui<'_>) + 'static,
) -> &'static mut PdmApp {
    let mut target = Offscreen::new(width, height, 2.0).expect("offscreen");
    let mut t = theme::light_theme();
    t.motion = 0.0;
    let mut ctx = Context::new(t);
    let mut wrapper = ViewWrapper { app, draw };
    for _ in 0..frames {
        ctx.frame(&mut target, &mut wrapper);
    }
    let snap = target.snapshot();
    save_snapshot_png(out_path, &snap);
    println!(
        "Wrote {} ({}x{})",
        out_path.display(),
        snap.width,
        snap.height
    );
    wrapper.app
}

fn sample_parts(total: u64, fracs: &[f64]) -> Vec<DownloadPart> {
    let n = fracs.len() as u64;
    let step = total / n;
    fracs
        .iter()
        .enumerate()
        .map(|(i, &f)| {
            let start = i as u64 * step;
            let end = if i + 1 == fracs.len() {
                total
            } else {
                start + step
            };
            let len = end - start;
            let downloaded = ((len as f64) * f).round() as u64;
            DownloadPart {
                index: i as u32,
                start,
                end,
                downloaded,
                temp_path: String::new(),
                status: if downloaded >= len {
                    PartStatus::Completed
                } else if downloaded > 0 {
                    PartStatus::Downloading
                } else {
                    PartStatus::Pending
                },
                retries: 0,
            }
        })
        .collect()
}

fn main() {
    let out_dir_buf = std::env::var_os("PDM_SCREENSHOT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("docs/screenshots"));
    let out_dir = out_dir_buf.as_path();
    std::fs::create_dir_all(out_dir).expect("mkdir screenshots out_dir");

    let tmp_dir = std::env::temp_dir().join("pdm_screenshots_tmp");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let mut proxies = HashMap::new();
    proxies.insert(
        "Tokyo-SOCKS5".to_string(),
        ProxyConfig {
            protocol: ProxyProtocol::Socks5,
            host: "127.0.0.1".into(),
            port: 1080,
            username: "user".into(),
            password: "secret".into(),
        },
    );
    proxies.insert(
        "US-HTTP".to_string(),
        ProxyConfig {
            protocol: ProxyProtocol::Http,
            host: "127.0.0.1".into(),
            port: 7890,
            username: String::new(),
            password: String::new(),
        },
    );

    let settings = Settings {
        download_dir: "/home/user/Downloads".into(),
        max_connections: 8,
        max_active_downloads: 4,
        default_proxy: "Tokyo-SOCKS5".into(),
        proxies,
        language: "en".into(),
        global_rate_limit: 10 * 1024 * 1024,
        ..Settings::default()
    };

    pdm_core::state::gob::init_home_dir(tmp_dir.to_string_lossy().to_string());
    let db = Db::new().unwrap();
    let ledger = Arc::new(ProgressLedger::new(db));
    let (event_tx, _event_rx) = mpsc::unbounded_channel();
    let pool = WorkerPool::new(4, event_tx, true, 1, settings.global_rate_limit);
    let network_svc = Arc::new(NetworkService::new(pool.pool_ref()));
    let settings_svc = Arc::new(SettingsService::new());
    let file_icons = Arc::new(FileIconService::new(tmp_dir.join("icons")));
    let bus = Arc::new(EventBus::with_sink(|_| {}));
    let dm = Arc::new(DownloadManager::new(
        ledger.clone(),
        pool,
        Logger::new().unwrap(),
        settings_svc.clone(),
        bus,
    ));
    let (sender, rx) = UiSender::new();

    let mut app = Box::new(PdmApp::new(
        rt.handle().clone(),
        dm,
        ledger,
        settings_svc,
        network_svc,
        file_icons.clone(),
        sender,
        rx,
        None,
        false,
    ));
    app.settings = settings.clone();
    app.lang = Lang::En;
    app.ws_listening = true;

    let total_iso = 4_820_000_000u64;
    let parts_iso = sample_parts(total_iso, &[1.0, 0.94, 0.82, 0.76, 0.61, 0.54, 0.43, 0.28]);
    let dl_iso: u64 = parts_iso.iter().map(|p| p.downloaded).sum();

    let total_vid = 1_420_000_000u64;
    let parts_vid = sample_parts(total_vid, &[1.0, 0.70, 0.45, 0.22]);
    let dl_vid: u64 = parts_vid.iter().map(|p| p.downloaded).sum();

    app.downloads = vec![
        DownloadItem {
            id: 1,
            url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.2-desktop-amd64.iso".into(),
            file_name: "ubuntu-24.04.2-desktop-amd64.iso".into(),
            save_path: "/home/user/Downloads/ubuntu-24.04.2-desktop-amd64.iso".into(),
            total_size: total_iso,
            downloaded: dl_iso,
            status: DownloadStatus::Downloading,
            parts: parts_iso,
            proxy_name: "Tokyo-SOCKS5".into(),
            connections: 8,
            resumable: Some(true),
            content_type: "application/octet-stream".into(),
            ..Default::default()
        },
        DownloadItem {
            id: 2,
            url: "https://cdn.example.org/videos/keynote-4k-hdr.mp4".into(),
            file_name: "keynote-4k-hdr.mp4".into(),
            save_path: "/home/user/Downloads/keynote-4k-hdr.mp4".into(),
            total_size: total_vid,
            downloaded: dl_vid,
            status: DownloadStatus::Downloading,
            parts: parts_vid,
            proxy_name: "US-HTTP".into(),
            connections: 4,
            resumable: Some(true),
            content_type: "video/mp4".into(),
            rate_limit_bps: 5 * 1024 * 1024,
            ..Default::default()
        },
        DownloadItem {
            id: 3,
            url: "https://github.com/rust-lang/rust/archive/refs/tags/1.89.0.tar.gz".into(),
            file_name: "rust-1.89.0-src.tar.gz".into(),
            save_path: "/home/user/Downloads/rust-1.89.0-src.tar.gz".into(),
            total_size: 268_435_456,
            downloaded: 112_000_000,
            status: DownloadStatus::Paused,
            proxy_name: "Tokyo-SOCKS5".into(),
            connections: 8,
            resumable: Some(true),
            content_type: "application/gzip".into(),
            ..Default::default()
        },
        DownloadItem {
            id: 4,
            url: "https://assets.example.com/design-system-v4.pdf".into(),
            file_name: "design-system-v4.pdf".into(),
            save_path: "/home/user/Downloads/design-system-v4.pdf".into(),
            total_size: 48_234_496,
            downloaded: 48_234_496,
            status: DownloadStatus::Completed,
            proxy_name: String::new(),
            connections: 4,
            resumable: Some(true),
            content_type: "application/pdf".into(),
            ..Default::default()
        },
        DownloadItem {
            id: 5,
            url: "https://music.example.org/album-lossless.flac".into(),
            file_name: "album-lossless.flac".into(),
            save_path: "/home/user/Downloads/album-lossless.flac".into(),
            total_size: 620_000_000,
            downloaded: 0,
            status: DownloadStatus::Queued,
            proxy_name: "US-HTTP".into(),
            connections: 0,
            resumable: Some(true),
            content_type: "audio/flac".into(),
            ..Default::default()
        },
        DownloadItem {
            id: 6,
            url: "https://private.example.net/expired-token.zip".into(),
            file_name: "expired-token.zip".into(),
            save_path: "/home/user/Downloads/expired-token.zip".into(),
            total_size: 185_000_000,
            downloaded: 42_000_000,
            status: DownloadStatus::Failed("HTTP 403 Forbidden".into()),
            error_message: "HTTP 403 Forbidden".into(),
            proxy_name: "Tokyo-SOCKS5".into(),
            connections: 8,
            resumable: Some(true),
            content_type: "application/zip".into(),
            ..Default::default()
        },
    ];

    // Preload native file icons synchronously into the bitmap cache
    for item in &app.downloads {
        let req = IconBitmapCache::make_request(item);
        let (id, key, png) = IconBitmapCache::load_png_blocking(&file_icons, &req);
        app.icon_cache.insert_png(id, key, &png);
    }

    // Seed realistic speeds (~24.5 MB/s for ISO, ~4.8 MB/s for MP4)
    let mut base = app.downloads.clone();
    base[0].downloaded = dl_iso.saturating_sub(25_690_000);
    base[1].downloaded = dl_vid.saturating_sub(5_033_000);
    app.speed_tracker.update_at(&base, 0);
    app.speed_tracker.update_at(&app.downloads, 1000);
    app.selection.toggle(1);

    let app_ref: &'static mut PdmApp = Box::leak(app);

    // 1. Main Window
    let app_ref = render_png(
        &out_dir.join("main-window.png"),
        MAIN_WIDTH,
        MAIN_HEIGHT,
        3,
        app_ref,
        |app, ui| main_window::render(app, ui),
    );

    // 2. New Download Window (with probe summary)
    app_ref.new_download = NewDownloadState::new(&settings);
    app_ref.new_download.url =
        "https://releases.ubuntu.com/24.04/ubuntu-24.04.2-desktop-amd64.iso".into();
    app_ref.new_download.filename = "ubuntu-24.04.2-desktop-amd64.iso".into();
    app_ref.new_download.suggested_connections = 8;
    app_ref.new_download.probe = Some(ProbeInfo {
        url: app_ref.new_download.url.clone(),
        final_url: "https://mirror.example.jp/ubuntu/24.04/ubuntu-24.04.2-desktop-amd64.iso".into(),
        file_name: "ubuntu-24.04.2-desktop-amd64.iso".into(),
        file_size: total_iso,
        content_type: "application/x-iso9660-image".into(),
        supports_range: true,
        etag: String::new(),
        last_modified: String::new(),
        suggested_connections: 8,
        is_hls: false,
        hls_variants: vec![],
    });
    let app_ref = render_png(
        &out_dir.join("new-download.png"),
        NEW_DOWNLOAD_WIDTH,
        NEW_DOWNLOAD_HEIGHT,
        3,
        app_ref,
        |app, ui| new_download::render(app, ui),
    );

    // 3. Download Details Window
    app_ref.details = Some(DetailsWindowState::new(1));
    let app_ref = render_png(
        &out_dir.join("details.png"),
        DETAILS_WIDTH,
        DETAILS_HEIGHT_OVERVIEW,
        3,
        app_ref,
        |app, ui| details::render(app, ui),
    );

    // 4. Settings Dialog on Main Window
    let mut st = SettingsDialogState::from_settings(settings);
    st.test_results.insert(
        "Tokyo-SOCKS5".into(),
        ProxyTestStatus::Done {
            ok: true,
            latency_ms: 42,
            error: None,
        },
    );
    st.test_results.insert(
        "US-HTTP".into(),
        ProxyTestStatus::Done {
            ok: true,
            latency_ms: 138,
            error: None,
        },
    );
    app_ref.open_dialog(ActiveDialog::Settings(Box::new(st)));
    let _ = render_png(
        &out_dir.join("settings.png"),
        MAIN_WIDTH,
        MAIN_HEIGHT,
        5,
        app_ref,
        |app, ui| main_window::render(app, ui),
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
