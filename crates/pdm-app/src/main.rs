#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cpui_desktop::{Acquired, SingleInstance};
use pdm_app::app::{main_window_options, PdmApp, VERSION};
use pdm_app::bridge::{UiMsg, UiSender};
use pdm_app::desktop::{self, APP_ID, SILENT_START_ARG};
use pdm_app::file_icon::FileIconService;
use pdm_app::i18n::Lang;
use pdm_app::self_update::{self, AFTER_UPDATE_ARG};
use pdm_core::download_manager::DownloadManager;
use pdm_core::event_bus::{CoreEvent, EventBus};
use pdm_core::logger::Logger;
use pdm_core::services::network_service::NetworkService;
use pdm_core::services::settings_service::SettingsService;
use pdm_core::state::db::Db;
use pdm_core::state::ledger::ProgressLedger;
use pdm_core::types::{Event, PendingDownloadRequest};
use pdm_core::worker::WorkerPool;
use pdm_core::ws::server::WsServer;
use std::sync::Arc;
use tokio::sync::mpsc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let silent_start = std::env::args().any(|arg| arg == SILENT_START_ARG);
    let after_update = std::env::args().any(|arg| arg == AFTER_UPDATE_ARG);

    let single_instance = {
        let max_attempts = if after_update { 30 } else { 1 };
        let mut held = None;
        for attempt in 0..max_attempts {
            match SingleInstance::acquire(APP_ID) {
                Ok(Acquired::Held(inst)) => {
                    held = Some(inst);
                    break;
                }
                Ok(Acquired::Forwarded) => {
                    if attempt + 1 < max_attempts {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        continue;
                    }
                    return Ok(());
                }
                Err(e) => {
                    eprintln!("[ProxyDM] SingleInstance unavailable ({e}), continuing");
                    break;
                }
            }
        }
        held
    };

    let settings_svc = Arc::new(SettingsService::new());
    let settings = settings_svc.get();
    let lang = Lang::from_code(&settings.language);

    // Initialize home_dir BEFORE init_log() so global `log::*` writes to the configured
    // home directory (matching `Logger::new()` and `read_logs()`).
    pdm_core::state::gob::init_home_dir(settings.home_dir.clone());
    pdm_core::logger::init_log();
    log::info!("ProxyDownloadManager v{} starting (CPUI)", VERSION);

    // Register AppUserModelID + notification icon before creating windows (Windows requires
    // SetCurrentProcessExplicitAppUserModelID prior to window creation so Toasts show our
    // ProxyDM icon instead of falling back to PowerShell).
    desktop::register_notification_identity();

    #[cfg(target_os = "macos")]
    desktop::hide_from_dock();

    // Defer non-critical startup I/O off the main thread so the window opens immediately.
    {
        let launch_at_startup = settings.launch_at_startup;
        let silent_startup = settings.silent_startup;
        std::thread::spawn(move || {
            if let Ok(cur_exe) = std::env::current_exe() {
                self_update::cleanup_old_backup(&cur_exe, after_update);
            }
            desktop::ensure_notification_icon();
            if let Err(e) = desktop::deploy_extensions(VERSION) {
                log::error!("[ProxyDM] Failed to deploy browser extensions: {e}");
            }
            if launch_at_startup {
                if let Err(e) = desktop::sync_autostart(launch_at_startup, silent_startup) {
                    log::warn!("[ProxyDM] autostart sync failed: {e}");
                }
            }
        });
    }

    let db = Db::new().expect("Failed to initialize database");
    let next_id_start = db.max_id().unwrap_or(0) + 1;
    let ledger = Arc::new(ProgressLedger::new(db));

    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<Event>();
    let (request_tx, mut request_rx) = mpsc::unbounded_channel::<PendingDownloadRequest>();
    let (ui_sender, ui_rx) = UiSender::new();

    let worker_pool = WorkerPool::new(
        settings.max_active_downloads,
        event_tx.clone(),
        settings.danger_accept_invalid_certs,
        next_id_start,
        settings.global_rate_limit,
    );
    let logger = Logger::new().expect("Failed to initialize logger");
    let network_svc = Arc::new(NetworkService::new(worker_pool.pool_ref()));
    let file_icons = Arc::new(FileIconService::new(desktop::icon_cache_dir()));

    let bus_sender = ui_sender.clone();
    let bus = Arc::new(EventBus::with_sink(move |ev| {
        bus_sender.send(UiMsg::Core(ev));
    }));

    let dm = Arc::new(DownloadManager::new(
        ledger.clone(),
        worker_pool,
        logger,
        settings_svc.clone(),
        bus.clone(),
    ));

    // Crash recovery for stale "downloading" rows
    let recovered = ledger.recover_stale_downloads();
    if recovered > 0 {
        log::info!(
            "[ProxyDM] Crash recovery: {} interrupted download(s) marked paused",
            recovered
        );
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create Tokio runtime");
    let rt_handle = rt.handle().clone();
    ui_sender.attach_runtime(rt_handle.clone());

    // Engine event pump
    {
        let dm = dm.clone();
        rt.spawn(async move {
            while let Some(ev) = event_rx.recv().await {
                dm.handle_event(ev);
            }
        });
    }

    // Browser extension WebSocket request forwarder
    {
        let bus = bus.clone();
        rt.spawn(async move {
            while let Some(req) = request_rx.recv().await {
                log::info!(
                    "[ProxyDM consumer] Received browser request: id={} url={}",
                    req.request_id,
                    req.url
                );
                bus.emit(CoreEvent::BrowserDownloadUrl(req));
            }
        });
    }

    // Periodic progress flush loop (every 3s)
    {
        let ledger = ledger.clone();
        rt.spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let flushed = ledger.flush();
                if flushed > 0 {
                    log::debug!("[ProxyDM] Flushed {} progress entries to DB", flushed);
                }
            }
        });
    }

    // Winc-style background update checker: 5s after startup, then every 24h
    {
        let sender = ui_sender.clone();
        rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            loop {
                sender.send(UiMsg::AutoCheckUpdate);
                tokio::time::sleep(std::time::Duration::from_secs(86_400)).await;
            }
        });
    }

    // Local WebSocket server for browser extensions (127.0.0.1:18999)
    {
        let ws_sender = ui_sender.clone();
        std::thread::spawn(move || {
            let server = WsServer::new(event_tx, request_tx);
            match server.start("127.0.0.1:18999") {
                Ok(()) => ws_sender.send(UiMsg::WsServerStatus(true)),
                Err(e) => {
                    log::error!("WS server error: {e}");
                    ws_sender.send(UiMsg::WsServerStatus(false));
                }
            }
        });
    }

    let app = PdmApp::new(
        rt_handle,
        dm,
        ledger,
        settings_svc,
        network_svc,
        file_icons,
        ui_sender,
        ui_rx,
        single_instance,
        silent_start,
    );

    cpui::run_in_background(main_window_options(lang), app)?;
    drop(rt);
    Ok(())
}
