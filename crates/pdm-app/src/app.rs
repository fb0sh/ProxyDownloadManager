use crate::bridge::{DetailsControlKind, FolderPickerTarget, UiMsg, UiSender};
use crate::desktop::{self, APP_ID, SILENT_START_ARG};
use crate::file_icon::FileIconService;
use crate::i18n::{strings, Lang, Strings};
use crate::icon_cache::IconBitmapCache;
use crate::model::format::is_active_status;
use crate::model::headers::{headers_to_rows, new_header_row, rows_to_headers, HeaderRow};
use crate::model::selection::SelectionState;
use crate::model::speed::SpeedTracker;
use crate::model::url::{extract_filename, StatusFilter, TypeFilter};
use crate::ui::theme;
use cpui::{App, AppControl, Appearance, Options, Shortcut, Ui, Window};
use cpui_desktop::{GlobalShortcuts, SingleInstance, Tray, TrayEvent, TrayItem, TrayMenu};
use pdm_core::download_manager::DownloadManager;
use pdm_core::event_bus::CoreEvent;
use pdm_core::services::network_service::NetworkService;
use pdm_core::services::settings_service::SettingsService;
use pdm_core::state::ledger::ProgressLedger;
use pdm_core::types::{
    DownloadItem, DownloadStatus, PendingDownloadRequest, Phase, ProbeInfo, ProxyProtocol, Settings,
};
use pdm_core::update::UpdateInfo;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub const MAIN_WIDTH: f32 = 1040.0;
pub const MAIN_HEIGHT: f32 = 600.0;
pub const NEW_DOWNLOAD_WIDTH: f32 = 600.0;
pub const NEW_DOWNLOAD_HEIGHT: f32 = 508.0;
pub const DETAILS_WIDTH: f32 = 620.0;
pub const DETAILS_HEIGHT_OVERVIEW: f32 = 290.0;
pub const DETAILS_HEIGHT_ADVANCED: f32 = 460.0;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn window_new_download() -> Window {
    Window::named("new-download")
}

pub fn window_details() -> Window {
    Window::named("download-details")
}

fn apply_winc_chrome(opts: Options) -> Options {
    #[cfg(target_os = "macos")]
    {
        opts.integrated_title_bar(true)
    }
    #[cfg(not(target_os = "macos"))]
    {
        opts.decorations(false)
    }
}

pub fn main_window_options(lang: Lang) -> Options {
    let mut opts = apply_winc_chrome(
        Options::new(format!("ProxyDownloadManager {VERSION}"))
            .app_id(APP_ID)
            .size(MAIN_WIDTH, MAIN_HEIGHT)
            .min_size(780.0, 440.0)
            .appearance(Appearance::Light)
            .theme(theme::light_theme())
            .fonts(theme::font_set_for_lang(lang.code())),
    );
    if let Some(icon) = desktop::app_window_icon() {
        opts = opts.icon(icon);
    }
    opts
}

pub fn new_download_window_options(title: &str) -> Options {
    let mut opts = apply_winc_chrome(
        Options::new(title)
            .size(NEW_DOWNLOAD_WIDTH, NEW_DOWNLOAD_HEIGHT)
            .min_size(480.0, 420.0)
            .centered(),
    );
    if let Some(icon) = desktop::app_window_icon() {
        opts = opts.icon(icon);
    }
    opts
}

pub fn details_window_options(title: &str, height: f32) -> Options {
    let mut opts = apply_winc_chrome(
        Options::new(title)
            .size(DETAILS_WIDTH, height)
            .min_size(480.0, DETAILS_HEIGHT_OVERVIEW),
    );
    if let Some(icon) = desktop::app_window_icon() {
        opts = opts.icon(icon);
    }
    opts
}

#[derive(Debug, Clone)]
pub enum ActiveDialog {
    Delete { ids: Vec<u64> },
    Settings(Box<SettingsDialogState>),
    About(AboutDialogState),
    Extension(ExtensionDialogState),
    Log(LogDialogState),
}

#[derive(Debug, Clone)]
pub struct ProxyFormState {
    pub name: String,
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
}

impl Default for ProxyFormState {
    fn default() -> Self {
        Self {
            name: String::new(),
            protocol: ProxyProtocol::Socks5,
            host: "127.0.0.1".to_string(),
            port: "1080".to_string(),
            username: String::new(),
            password: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ProxyTestStatus {
    Testing,
    Done {
        ok: bool,
        latency_ms: u64,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Download,
    Network,
    App,
}

#[derive(Debug, Clone)]
pub struct SettingsDialogState {
    pub tab: SettingsTab,
    pub draft: Settings,
    pub global_rate_input: String,
    pub show_proxy_form: bool,
    pub editing_proxy: Option<String>,
    pub proxy_form: ProxyFormState,
    pub test_results: HashMap<String, ProxyTestStatus>,
    pub error: Option<String>,
}

impl SettingsDialogState {
    pub fn from_settings(settings: Settings) -> Self {
        let global_rate_input = settings.global_rate_limit.to_string();
        Self {
            tab: SettingsTab::Download,
            draft: settings,
            global_rate_input,
            show_proxy_form: false,
            editing_proxy: None,
            proxy_form: ProxyFormState::default(),
            test_results: HashMap::new(),
            error: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AboutDialogState {
    pub proxy_name: String,
    pub checking: bool,
    pub installing: bool,
    pub install_progress: Option<(u64, u64)>,
    pub update_info: Option<UpdateInfo>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExtensionDialogState {
    pub ext_dir: Result<String, String>,
    pub copied: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LogDialogState {
    pub logs: Vec<String>,
    pub loading: bool,
}

#[derive(Debug, Clone)]
pub struct NewDownloadState {
    pub url: String,
    pub filename: String,
    pub auto_filled: bool,
    pub save_path: String,
    pub save_path_touched: bool,
    pub proxy_name: String,
    pub proxy_touched: bool,
    pub connections: u32, // 0 = Auto
    pub connection_touched: bool,
    pub suggested_connections: u32,
    pub header_rows: Vec<HeaderRow>,
    pub show_headers: bool,
    pub headers_paste_open: bool,
    pub headers_paste_buf: String,
    pub selected_variant_uri: String,
    pub probe: Option<ProbeInfo>,
    pub probe_error: Option<String>,
    pub probing: bool,
    pub probe_seq: u64,
    pub last_probe_key: String,
    pub probe_due_at: Option<Instant>,
    pub fallback_origin_url: String,
    pub seen_request_ids: HashSet<String>,
    pub submitting: bool,
    pub submit_error: Option<String>,
}

impl NewDownloadState {
    pub fn new(settings: &Settings) -> Self {
        Self {
            url: String::new(),
            filename: String::new(),
            auto_filled: false,
            save_path: settings.download_dir.clone(),
            save_path_touched: false,
            proxy_name: settings.default_proxy.clone(),
            proxy_touched: false,
            connections: settings.max_connections,
            connection_touched: false,
            suggested_connections: 0,
            header_rows: vec![new_header_row("", "")],
            show_headers: false,
            headers_paste_open: false,
            headers_paste_buf: String::new(),
            selected_variant_uri: String::new(),
            probe: None,
            probe_error: None,
            probing: false,
            probe_seq: 0,
            last_probe_key: String::new(),
            probe_due_at: None,
            fallback_origin_url: String::new(),
            seen_request_ids: HashSet::new(),
            submitting: false,
            submit_error: None,
        }
    }

    pub fn headers_map(&self) -> HashMap<String, String> {
        rows_to_headers(&self.header_rows)
    }

    pub fn current_probe_key(&self) -> String {
        let mut pairs: Vec<(String, String)> = self.headers_map().into_iter().collect();
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        let h_str = pairs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}\n{}\n{}", self.url, self.proxy_name, h_str)
    }

    pub fn apply_url(&mut self, raw_url: String) {
        self.fallback_origin_url.clear();
        self.selected_variant_uri.clear();
        self.submit_error = None;
        self.url = raw_url.clone();
        let fn_guess = extract_filename(&raw_url);
        if !fn_guess.is_empty() {
            self.filename = fn_guess;
            self.auto_filled = true;
        }
        self.schedule_probe_if_needed();
    }

    pub fn apply_request(&mut self, req: PendingDownloadRequest) {
        if !req.request_id.is_empty() {
            if !self.seen_request_ids.insert(req.request_id.clone()) {
                return;
            }
        }
        self.fallback_origin_url =
            if !req.final_url.is_empty() && !req.url.is_empty() && req.final_url != req.url {
                req.url.clone()
            } else {
                String::new()
            };
        self.selected_variant_uri.clear();
        self.submit_error = None;
        let effective = if !req.final_url.is_empty() {
            req.final_url.clone()
        } else {
            req.url.clone()
        };
        self.url = effective.clone();
        if !req.filename.is_empty() {
            self.filename = req.filename.clone();
            self.auto_filled = true;
        } else {
            let fn_guess = extract_filename(&effective);
            if !fn_guess.is_empty() {
                self.filename = fn_guess;
                self.auto_filled = true;
            }
        }
        if !req.proxy_name.is_empty() {
            self.proxy_touched = true;
            self.proxy_name = req.proxy_name.clone();
        }
        if req.connections > 0 {
            self.connection_touched = true;
            self.connections = req.connections;
        }
        let mut next_headers = req.headers;
        if !req.cookies.is_empty() && !next_headers.contains_key("Cookie") {
            next_headers.insert("Cookie".to_string(), req.cookies);
        }
        if !req.referrer.is_empty() && !next_headers.contains_key("Referer") {
            next_headers.insert("Referer".to_string(), req.referrer);
        }
        if !req.user_agent.is_empty() && !next_headers.contains_key("User-Agent") {
            next_headers.insert("User-Agent".to_string(), req.user_agent);
        }
        self.header_rows = headers_to_rows(&next_headers);
        self.schedule_probe_if_needed();
    }

    pub fn schedule_probe_if_needed(&mut self) {
        if !self.url.starts_with("http") {
            self.probe_seq += 1;
            self.probe = None;
            self.probe_error = None;
            self.probing = false;
            self.last_probe_key.clear();
            self.probe_due_at = None;
            return;
        }
        if self.current_probe_key() == self.last_probe_key {
            self.probe_due_at = None;
            return;
        }
        // Invalidate any in-flight probe immediately so stale results returning
        // during the 550ms debounce window cannot overwrite the form or trigger fallback.
        self.probe_seq += 1;
        self.probing = false;
        self.probe = None;
        self.probe_error = None;
        self.probe_due_at = Some(Instant::now() + Duration::from_millis(550));
    }

    pub fn begin_probe(&mut self) -> (u64, String, String, HashMap<String, String>, String) {
        self.probe_seq += 1;
        self.probing = true;
        self.probe_error = None;
        self.probe_due_at = None;
        (
            self.probe_seq,
            self.current_probe_key(),
            self.url.clone(),
            self.headers_map(),
            self.proxy_name.clone(),
        )
    }

    /// Process a completed probe. Returns `true` if a one-shot fallback probe
    /// against `fallback_origin_url` should be triggered immediately.
    pub fn on_probe_result(
        &mut self,
        seq: u64,
        probe_key: String,
        result: Result<ProbeInfo, String>,
    ) -> bool {
        if seq != self.probe_seq || probe_key != self.current_probe_key() {
            return false;
        }
        self.probing = false;
        match result {
            Ok(info) => {
                self.suggested_connections = info.suggested_connections;
                if self.filename.is_empty() || self.auto_filled {
                    if !info.file_name.is_empty() {
                        self.filename = info.file_name.clone();
                        self.auto_filled = true;
                    }
                }
                if !self.selected_variant_uri.is_empty()
                    && !info
                        .hls_variants
                        .iter()
                        .any(|v| v.uri == self.selected_variant_uri)
                {
                    self.selected_variant_uri.clear();
                }
                self.probe = Some(info);
                self.probe_error = None;
                self.last_probe_key = probe_key;
                false
            }
            Err(msg) => {
                if !self.fallback_origin_url.is_empty()
                    && self.fallback_origin_url != self.url
                    && is_ephemeral_auth_error(&msg)
                {
                    let origin = std::mem::take(&mut self.fallback_origin_url);
                    self.url = origin;
                    self.probe = None;
                    self.probe_error = None;
                    self.last_probe_key.clear();
                    return true;
                }
                self.probe = None;
                self.probe_error = Some(msg);
                self.last_probe_key.clear();
                false
            }
        }
    }
}

fn is_ephemeral_auth_error(msg: &str) -> bool {
    for code in ["401", "403", "410"] {
        if let Some(idx) = msg.find(code) {
            let before_ok = idx == 0 || !msg.as_bytes()[idx - 1].is_ascii_digit();
            let after_idx = idx + code.len();
            let after_ok = after_idx == msg.len() || !msg.as_bytes()[after_idx].is_ascii_digit();
            if before_ok && after_ok {
                return true;
            }
        }
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailsTab {
    Overview,
    Advanced,
}

#[derive(Debug, Clone)]
pub struct DetailsWindowState {
    pub download_id: u64,
    pub tab: DetailsTab,
    pub last_applied_height: f32,
    pub header_rows: Vec<HeaderRow>,
    pub headers_seeded_for: Option<u64>,
    pub headers_paste_open: bool,
    pub headers_paste_buf: String,
    pub url_copied_until: Option<Instant>,
    pub busy: bool,
    pub control_busy: Option<&'static str>,
    pub control_error: Option<String>,
}

impl DetailsWindowState {
    pub fn new(download_id: u64) -> Self {
        Self {
            download_id,
            tab: DetailsTab::Overview,
            last_applied_height: DETAILS_HEIGHT_OVERVIEW,
            header_rows: vec![new_header_row("", "")],
            headers_seeded_for: None,
            headers_paste_open: false,
            headers_paste_buf: String::new(),
            url_copied_until: None,
            busy: false,
            control_busy: None,
            control_error: None,
        }
    }

    pub fn switch_to(&mut self, id: u64) {
        if self.download_id != id {
            self.download_id = id;
            self.control_error = None;
            self.control_busy = None;
            self.busy = false;
            self.headers_seeded_for = None;
        }
    }

    pub fn ensure_headers_seeded(&mut self, item: &DownloadItem) {
        if self.headers_seeded_for != Some(item.id) {
            self.headers_seeded_for = Some(item.id);
            self.header_rows = headers_to_rows(&item.headers);
        }
    }
}

pub struct PdmApp {
    pub rt: tokio::runtime::Handle,
    pub dm: Arc<DownloadManager>,
    pub ledger: Arc<ProgressLedger>,
    pub settings_svc: Arc<SettingsService>,
    pub network_svc: Arc<NetworkService>,
    pub file_icons: Arc<FileIconService>,
    pub sender: UiSender,
    rx: mpsc::UnboundedReceiver<UiMsg>,

    pub settings: Settings,
    pub lang: Lang,
    pub downloads: Vec<DownloadItem>,
    pub filter: StatusFilter,
    pub type_filter: TypeFilter,
    pub query: String,
    pub selection: SelectionState,
    pub speed_tracker: SpeedTracker,
    pub icon_cache: IconBitmapCache,

    pub active_dialog: Option<ActiveDialog>,
    pub dialog_just_opened: bool,
    pub new_download: NewDownloadState,
    pub details: Option<DetailsWindowState>,

    // Window & desktop orchestration
    single_instance: Option<SingleInstance>,
    tray: Option<Tray>,
    tray_initialized: bool,
    shortcuts: Option<GlobalShortcuts>,
    registered_shortcut: Option<Shortcut>,
    silent_start: bool,
    initial_main_opened: bool,

    // Queued window commands applied in `App::update`
    pending_open_main: bool,
    pending_open_new_download: bool,
    pending_close_new_download: bool,
    pending_open_details: Option<u64>,
    pending_close_details: bool,
    pending_quit: bool,
    last_speed_tick: Instant,
}

impl PdmApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        rt: tokio::runtime::Handle,
        dm: Arc<DownloadManager>,
        ledger: Arc<ProgressLedger>,
        settings_svc: Arc<SettingsService>,
        network_svc: Arc<NetworkService>,
        file_icons: Arc<FileIconService>,
        sender: UiSender,
        rx: mpsc::UnboundedReceiver<UiMsg>,
        single_instance: Option<SingleInstance>,
        silent_start: bool,
    ) -> Self {
        let settings = settings_svc.get();
        let lang = Lang::from_code(&settings.language);
        let downloads = ledger.list_items().unwrap_or_default();
        let new_download = NewDownloadState::new(&settings);
        let mut speed_tracker = SpeedTracker::new();
        speed_tracker.update(&downloads);

        Self {
            rt,
            dm,
            ledger,
            settings_svc,
            network_svc,
            file_icons,
            sender,
            rx,
            settings,
            lang,
            downloads,
            filter: StatusFilter::All,
            type_filter: TypeFilter::All,
            query: String::new(),
            selection: SelectionState::default(),
            speed_tracker,
            icon_cache: IconBitmapCache::new(),
            active_dialog: None,
            dialog_just_opened: false,
            new_download,
            details: None,
            single_instance,
            tray: None,
            tray_initialized: false,
            shortcuts: None,
            registered_shortcut: None,
            silent_start,
            initial_main_opened: false,
            pending_open_main: false,
            pending_open_new_download: false,
            pending_close_new_download: false,
            pending_open_details: None,
            pending_close_details: false,
            pending_quit: false,
            last_speed_tick: Instant::now(),
        }
    }

    pub fn s(&self) -> &'static Strings {
        strings(self.lang)
    }

    pub fn has_active_downloads(&self) -> bool {
        self.downloads.iter().any(|d| is_active_status(&d.status))
    }

    pub fn request_quit(&mut self) {
        self.pending_quit = true;
        self.sender.wake();
    }

    pub fn open_new_download_window(&mut self, initial_url: Option<String>) {
        self.new_download = NewDownloadState::new(&self.settings);
        if let Some(u) = initial_url {
            if !u.is_empty() {
                self.new_download.apply_url(u);
            }
        }
        self.pending_open_new_download = true;
        self.sender.wake();
    }

    pub fn open_new_download_request(&mut self, req: PendingDownloadRequest) {
        self.new_download = NewDownloadState::new(&self.settings);
        self.new_download.apply_request(req);
        self.pending_open_new_download = true;
        desktop::activate_app();
        self.sender.wake();
    }

    pub fn open_details_window(&mut self, id: u64) {
        match &mut self.details {
            Some(state) => state.switch_to(id),
            None => self.details = Some(DetailsWindowState::new(id)),
        }
        self.pending_open_details = Some(id);
        self.sender.wake();
    }

    pub fn close_details_window(&mut self) {
        self.pending_close_details = true;
        self.sender.wake();
    }

    pub fn close_new_download_window(&mut self) {
        self.pending_close_new_download = true;
        self.sender.wake();
    }

    pub fn open_dialog(&mut self, dialog: ActiveDialog) {
        self.active_dialog = Some(dialog);
        self.dialog_just_opened = true;
    }

    pub fn close_dialog(&mut self) {
        self.active_dialog = None;
        self.dialog_just_opened = false;
    }

    pub fn spawn_probe(&mut self) {
        let (seq, key, url, headers, proxy_name) = self.new_download.begin_probe();
        let dm = self.dm.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let res = dm
                .probe_url(url, headers, proxy_name)
                .await
                .map_err(|e| e.to_string());
            sender.send(UiMsg::ProbeResult {
                seq,
                probe_key: key,
                result: res,
            });
        });
    }

    pub fn spawn_start_download(&mut self, start_paused: bool) {
        let target_url = if !self.new_download.selected_variant_uri.is_empty() {
            self.new_download.selected_variant_uri.clone()
        } else {
            self.new_download.url.clone()
        };
        if target_url.is_empty() || self.new_download.submitting {
            return;
        }
        self.new_download.submitting = true;
        self.new_download.submit_error = None;
        let filename = self.new_download.filename.clone();
        let save_path = self.new_download.save_path.clone();
        let proxy_name = self.new_download.proxy_name.clone();
        let connections = self.new_download.connections;
        let headers = self.new_download.headers_map();
        let dm = self.dm.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let res = dm
                .start_download(
                    target_url,
                    filename,
                    save_path,
                    proxy_name,
                    connections,
                    headers,
                    0,
                    start_paused,
                )
                .await
                .map_err(|e| e.to_string());
            sender.send(UiMsg::DownloadStartedFromDialog { result: res });
        });
    }

    pub fn spawn_pause(&self, id: u64) {
        let dm = self.dm.clone();
        self.rt.spawn(async move {
            if let Err(e) = dm.pause_download(id).await {
                log::error!("[ProxyDM] pause failed id={id}: {e}");
            }
        });
    }

    pub fn spawn_resume(&self, id: u64) {
        let dm = self.dm.clone();
        self.rt.spawn(async move {
            if let Err(e) = dm.resume_download(id).await {
                log::error!("[ProxyDM] resume failed id={id}: {e}");
            }
        });
    }

    pub fn spawn_redownload(&self, id: u64, switch_details: bool) {
        let dm = self.dm.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            match dm.redownload_download(id).await {
                Ok(new_id) if switch_details => {
                    sender.send(UiMsg::DetailsActionResult {
                        id,
                        close_window: false,
                        switch_to_id: Some(new_id),
                        error: None,
                    });
                }
                Ok(_) => {}
                Err(e) => {
                    log::error!("[ProxyDM] redownload failed id={id}: {e}");
                    if switch_details {
                        sender.send(UiMsg::DetailsActionResult {
                            id,
                            close_window: false,
                            switch_to_id: None,
                            error: Some(e.to_string()),
                        });
                    }
                }
            }
        });
    }

    pub fn spawn_delete(&mut self, ids: Vec<u64>, delete_file: bool, close_details: bool) {
        self.selection.remove_ids(&ids);
        let dm = self.dm.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            for id in ids {
                if let Err(e) = dm.delete_download(id, delete_file).await {
                    log::error!("[ProxyDM] delete failed id={id}: {e}");
                } else if close_details {
                    sender.send(UiMsg::DetailsActionResult {
                        id,
                        close_window: true,
                        switch_to_id: None,
                        error: None,
                    });
                }
            }
        });
    }

    pub fn spawn_folder_picker(&self, target: FolderPickerTarget, title: &str, initial: &str) {
        let title = title.to_string();
        let initial = initial.to_string();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let path = desktop::pick_folder_async(title, initial).await;
            sender.send(UiMsg::FolderPicked { target, path });
        });
    }

    pub fn set_global_rate_limit(&mut self, bps: u64) {
        let mut s = self.settings_svc.get();
        s.global_rate_limit = bps;
        if let Err(e) = self.settings_svc.save(&s) {
            log::error!("[ProxyDM] failed to save global rate limit: {e}");
            return;
        }
        self.settings = self.settings_svc.get();
        self.dm.set_global_rate_limit(bps);
    }

    pub fn save_settings(&mut self, new_settings: Settings) -> Result<(), String> {
        let res = self
            .settings_svc
            .save(&new_settings)
            .map_err(|e| e.to_string())?;
        self.settings = self.settings_svc.get();
        self.lang = Lang::from_code(&self.settings.language);
        self.dm
            .set_global_rate_limit(self.settings.global_rate_limit);
        let max_active = self.settings.max_active_downloads;
        let dm = self.dm.clone();
        self.rt.spawn(async move {
            dm.set_max_active_downloads(max_active).await;
        });
        if res.tls_changed {
            self.dm
                .set_danger_accept_invalid_certs(self.settings.danger_accept_invalid_certs);
        }
        if let Err(e) = desktop::sync_autostart(res.launch_at_startup, res.silent_startup) {
            log::error!("[ProxyDM] Failed to sync autostart: {e}");
        }
        if res.shortcut_changed {
            self.apply_global_shortcut(&res.new_shortcut);
        }
        Ok(())
    }

    pub fn spawn_proxy_test(&self, proxy_name: String) {
        let proxy_url = self.settings_svc.resolve_proxy_url(&proxy_name);
        let network = self.network_svc.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            match network.test_proxy(proxy_url.as_deref()).await {
                Ok(val) => {
                    let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                    let latency_ms = val.get("latency_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                    let error = val.get("error").and_then(|v| v.as_str()).map(String::from);
                    sender.send(UiMsg::ProxyTestResult {
                        name: proxy_name,
                        ok,
                        latency_ms,
                        error,
                    });
                }
                Err(e) => {
                    sender.send(UiMsg::ProxyTestResult {
                        name: proxy_name,
                        ok: false,
                        latency_ms: 0,
                        error: Some(e.to_string()),
                    });
                }
            }
        });
    }

    pub fn spawn_update_check(&self, proxy_name: String) {
        let settings = self.settings_svc.clone();
        let network = self.network_svc.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let res = pdm_core::update::check_update(&settings, &network, &proxy_name, VERSION)
                .await
                .map_err(|e| e.to_string());
            sender.send(UiMsg::UpdateCheckResult(res));
        });
    }

    pub fn spawn_install_update(&self, url: String, asset_name: String, proxy_name: String) {
        let settings = self.settings_svc.clone();
        let network = self.network_svc.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let progress_sender = sender.clone();
            let res = crate::self_update::download_and_install_update(
                &settings,
                &network,
                &proxy_name,
                &url,
                &asset_name,
                move |downloaded, total| {
                    progress_sender.send(UiMsg::UpdateInstallProgress { downloaded, total });
                },
            )
            .await;
            sender.send(UiMsg::UpdateInstallResult(res));
        });
    }

    pub fn spawn_read_logs(&self, max_lines: usize) {
        let sender = self.sender.clone();
        self.rt.spawn_blocking(move || {
            let res = pdm_core::logger::read_logs(max_lines);
            sender.send(UiMsg::LogsLoaded(res));
        });
    }

    pub fn spawn_details_control(&mut self, id: u64, kind: DetailsControlKind) {
        if let Some(d) = &mut self.details {
            d.control_error = None;
            d.control_busy = Some(match &kind {
                DetailsControlKind::Proxy(_) => "proxy",
                DetailsControlKind::Connections(_) => "conn",
                DetailsControlKind::RateLimit(_) => "rate",
            });
        }
        let dm = self.dm.clone();
        let sender = self.sender.clone();
        let kind_clone = kind.clone();
        self.rt.spawn(async move {
            let res = match kind_clone {
                DetailsControlKind::Proxy(proxy) => dm.switch_download_proxy(id, proxy).await,
                DetailsControlKind::Connections(n) => dm.set_runtime_connections(id, n).await,
                DetailsControlKind::RateLimit(bps) => dm.set_runtime_rate_limit(id, bps).await,
            }
            .map_err(|e| e.to_string());
            sender.send(UiMsg::DetailsControlResult {
                id,
                kind,
                result: res,
            });
        });
    }

    pub fn spawn_refresh_and_resume(
        &mut self,
        id: u64,
        url: String,
        headers: HashMap<String, String>,
    ) {
        if let Some(d) = &mut self.details {
            d.busy = true;
            d.control_error = None;
        }
        let dm = self.dm.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let res = match dm.refresh_url(id, url, headers).await {
                Ok(()) => dm.resume_download(id).await,
                Err(e) => Err(e),
            };
            sender.send(UiMsg::DetailsActionResult {
                id,
                close_window: false,
                switch_to_id: None,
                error: res.err().map(|e| e.to_string()),
            });
        });
    }

    pub fn ensure_icons_requested(&mut self) {
        for item in &self.downloads {
            if self.icon_cache.needs_fetch(item.id) {
                self.icon_cache.mark_in_flight(item.id);
                let req = IconBitmapCache::make_request(item);
                let svc = self.file_icons.clone();
                let sender = self.sender.clone();
                self.rt.spawn_blocking(move || {
                    let (id, key, png_bytes) = IconBitmapCache::load_png_blocking(&svc, &req);
                    sender.send(UiMsg::IconLoaded { id, key, png_bytes });
                });
            }
        }
    }

    fn reload_downloads_from_ledger(&mut self) {
        if let Ok(items) = self.ledger.list_items() {
            self.downloads = items;
            self.speed_tracker.update(&self.downloads);
            self.ensure_icons_requested();
        }
    }

    fn apply_global_shortcut(&mut self, raw: &str) {
        if let Some(prev) = self.registered_shortcut.take() {
            if let Some(gs) = &self.shortcuts {
                gs.unregister(prev);
            }
        }
        let Some(shortcut) = desktop::parse_shortcut_compat(raw) else {
            return;
        };
        if let Some(gs) = &self.shortcuts {
            match gs.register(shortcut, "Show ProxyDownloadManager") {
                Ok(()) => {
                    self.registered_shortcut = Some(shortcut);
                }
                Err(e) => {
                    log::error!("[ProxyDM] Failed to register global shortcut '{raw}': {e}");
                }
            }
        }
    }

    fn init_desktop_integrations(&mut self, app: &mut AppControl<'_>) {
        if self.tray_initialized {
            return;
        }
        self.tray_initialized = true;
        if let Some(icon) = desktop::tray_icon_bitmap() {
            match Tray::new(APP_ID, &icon) {
                Ok(tray) => {
                    tray.wake_with(app.waker());
                    tray.set_tooltip("ProxyDM");
                    tray.set_menu(
                        &TrayMenu::new()
                            .item(TrayItem::new("show", "Show ProxyDM"))
                            .separator()
                            .item(TrayItem::new("quit", "Quit")),
                    );
                    self.tray = Some(tray);
                }
                Err(e) => {
                    log::warn!("[ProxyDM] Tray unavailable: {e}");
                }
            }
        }
        match GlobalShortcuts::new(APP_ID) {
            Ok(gs) => {
                gs.wake_with(app.waker());
                self.shortcuts = Some(gs);
                let key = self.settings.global_shortcut.clone();
                self.apply_global_shortcut(&key);
            }
            Err(e) => {
                log::warn!("[ProxyDM] GlobalShortcuts unavailable: {e}");
            }
        }
        if let Some(inst) = &self.single_instance {
            inst.wake_with(app.waker());
        }
    }

    fn handle_core_event(&mut self, event: CoreEvent) {
        let s = self.s();
        match event {
            CoreEvent::BrowserDownloadUrl(req) => {
                self.open_new_download_request(req);
            }
            CoreEvent::DownloadCreated(_)
            | CoreEvent::DownloadPaused(_)
            | CoreEvent::DownloadResumed(_)
            | CoreEvent::DownloadCancelled(_) => {
                self.reload_downloads_from_ledger();
            }
            CoreEvent::DownloadDeleted(id) => {
                self.selection.remove_ids(&[id]);
                self.icon_cache.invalidate(id);
                self.reload_downloads_from_ledger();
            }
            CoreEvent::DownloadStarted(id) => {
                self.reload_downloads_from_ledger();
                desktop::send_notification(s.notification.started, &format!("Download #{id}"));
            }
            CoreEvent::DownloadCompleted { id, file_name } => {
                self.icon_cache.invalidate(id);
                self.reload_downloads_from_ledger();
                desktop::send_notification(s.notification.completed, &file_name);
            }
            CoreEvent::DownloadError { message, .. } => {
                self.reload_downloads_from_ledger();
                let preview: String = message.chars().take(100).collect();
                desktop::send_notification(s.download_error.failed, &preview);
            }
            CoreEvent::DownloadProgress { id, .. }
            | CoreEvent::SegmentProgress { id, .. }
            | CoreEvent::PhaseChanged { id, .. } => {
                let mut need_reload = false;
                if let Some(item) = self.downloads.iter_mut().find(|d| d.id == id) {
                    if !apply_live_progress_to_item(item, &event) {
                        if let Ok(Some(fresh)) = self.ledger.get_item(id) {
                            *item = fresh;
                        }
                    }
                } else {
                    need_reload = true;
                }
                if need_reload {
                    self.reload_downloads_from_ledger();
                } else {
                    self.speed_tracker.update(&self.downloads);
                }
            }
        }
    }

    fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                UiMsg::Core(ev) => self.handle_core_event(ev),
                UiMsg::DownloadsRefreshed(items) => {
                    self.downloads = items;
                    self.speed_tracker.update(&self.downloads);
                    self.ensure_icons_requested();
                }
                UiMsg::IconLoaded { id, key, png_bytes } => {
                    self.icon_cache.insert_png(id, key, &png_bytes);
                }
                UiMsg::ProbeResult {
                    seq,
                    probe_key,
                    result,
                } => {
                    if self.new_download.on_probe_result(seq, probe_key, result) {
                        self.spawn_probe();
                    }
                }
                UiMsg::DownloadStartedFromDialog { result } => {
                    self.new_download.submitting = false;
                    match result {
                        Ok(id) => {
                            self.reload_downloads_from_ledger();
                            self.open_details_window(id);
                            self.close_new_download_window();
                        }
                        Err(err) => {
                            self.new_download.submit_error = Some(err);
                        }
                    }
                }
                UiMsg::FolderPicked { target, path } => {
                    if let Some(dir) = path {
                        match target {
                            FolderPickerTarget::NewDownloadSavePath => {
                                self.new_download.save_path_touched = true;
                                self.new_download.save_path = dir;
                            }
                            FolderPickerTarget::SettingsDownloadDir => {
                                if let Some(ActiveDialog::Settings(st)) = &mut self.active_dialog {
                                    st.draft.download_dir = dir;
                                }
                            }
                            FolderPickerTarget::SettingsHomeDir => {
                                if let Some(ActiveDialog::Settings(st)) = &mut self.active_dialog {
                                    st.draft.home_dir = dir;
                                }
                            }
                        }
                    }
                }
                UiMsg::ProxyTestResult {
                    name,
                    ok,
                    latency_ms,
                    error,
                } => {
                    if let Some(ActiveDialog::Settings(st)) = &mut self.active_dialog {
                        st.test_results.insert(
                            name,
                            ProxyTestStatus::Done {
                                ok,
                                latency_ms,
                                error,
                            },
                        );
                    }
                }
                UiMsg::UpdateCheckResult(res) => {
                    if let Some(ActiveDialog::About(st)) = &mut self.active_dialog {
                        st.checking = false;
                        match res {
                            Ok(info) => {
                                st.update_info = Some(info);
                                st.error = None;
                            }
                            Err(e) => {
                                st.error = Some(e);
                            }
                        }
                    }
                }
                UiMsg::UpdateInstallProgress { downloaded, total } => {
                    if let Some(ActiveDialog::About(st)) = &mut self.active_dialog {
                        st.install_progress = Some((downloaded, total));
                    }
                }
                UiMsg::UpdateInstallResult(res) => match res {
                    Ok(relaunch) => {
                        // Release the OS single-instance lock BEFORE spawning the updated binary
                        // so the new process acquires it immediately instead of forwarding back.
                        self.single_instance = None;
                        if let Err(e) = relaunch.spawn() {
                            if let Some(ActiveDialog::About(st)) = &mut self.active_dialog {
                                st.installing = false;
                                st.install_progress = None;
                                st.error = Some(e);
                            }
                        } else {
                            self.request_quit();
                        }
                    }
                    Err(e) => {
                        if let Some(ActiveDialog::About(st)) = &mut self.active_dialog {
                            st.installing = false;
                            st.install_progress = None;
                            st.error = Some(e);
                        }
                    }
                },
                UiMsg::LogsLoaded(res) => {
                    if let Some(ActiveDialog::Log(st)) = &mut self.active_dialog {
                        st.loading = false;
                        st.logs = res.unwrap_or_else(|e| vec![format!("[ERROR] {e}")]);
                    }
                }
                UiMsg::DetailsControlResult { id, result, .. } => {
                    self.reload_downloads_from_ledger();
                    if let Some(d) = &mut self.details {
                        if d.download_id == id {
                            d.control_busy = None;
                            if let Err(err) = result {
                                d.control_error = Some(err);
                            }
                        }
                    }
                }
                UiMsg::DetailsActionResult {
                    id,
                    close_window,
                    switch_to_id,
                    error,
                } => {
                    self.reload_downloads_from_ledger();
                    if apply_details_action_result(
                        &mut self.details,
                        id,
                        close_window,
                        switch_to_id,
                        error,
                    ) {
                        self.close_details_window();
                    }
                }
                UiMsg::OpenNewDownload(req) => match req {
                    Some(r) => self.open_new_download_request(r),
                    None => self.open_new_download_window(None),
                },
            }
        }
    }
}

fn phase_to_status(phase: Phase) -> DownloadStatus {
    match phase {
        Phase::Downloading => DownloadStatus::Downloading,
        Phase::Retrying => DownloadStatus::Retrying,
        Phase::Merging => DownloadStatus::Merging,
    }
}

/// Apply an incremental progress/phase event onto a cached UI `DownloadItem`.
/// Mirrors `ProgressLedger`'s terminal/paused guard so late queued engine events
/// never flip a `Paused`, `Completed`, or `Failed` item back to `Downloading`.
/// Returns `false` if the part layout changed and caller should reload from ledger.
fn apply_live_progress_to_item(item: &mut DownloadItem, event: &CoreEvent) -> bool {
    if matches!(
        item.status,
        DownloadStatus::Paused | DownloadStatus::Completed | DownloadStatus::Failed(_)
    ) {
        return true;
    }
    match event {
        CoreEvent::DownloadProgress {
            downloaded,
            parts,
            reset_to_single,
            ..
        } => {
            item.downloaded = *downloaded;
            if *reset_to_single {
                item.parts = vec![pdm_core::types::DownloadPart {
                    index: 0,
                    start: 0,
                    end: item.total_size,
                    downloaded: parts.first().copied().unwrap_or(*downloaded),
                    temp_path: String::new(),
                    status: pdm_core::types::PartStatus::Downloading,
                    retries: 0,
                }];
            } else if !parts.is_empty() {
                if item.parts.len() == parts.len() {
                    for (p, &d) in item.parts.iter_mut().zip(parts.iter()) {
                        p.downloaded = d;
                    }
                } else {
                    return false;
                }
            }
            if matches!(
                item.status,
                DownloadStatus::Queued | DownloadStatus::Connecting
            ) {
                item.status = DownloadStatus::Downloading;
            }
            true
        }
        CoreEvent::SegmentProgress {
            done, total, phase, ..
        } => {
            item.downloaded = *done;
            item.total_size = *total;
            item.status = phase_to_status(*phase);
            true
        }
        CoreEvent::PhaseChanged { phase, .. } => {
            item.status = phase_to_status(*phase);
            true
        }
        _ => true,
    }
}

/// Apply an async Details window action result only if the window still targets `id`.
/// Returns `true` if the details window should close.
fn apply_details_action_result(
    details: &mut Option<DetailsWindowState>,
    id: u64,
    close_window: bool,
    switch_to_id: Option<u64>,
    error: Option<String>,
) -> bool {
    let Some(d) = details.as_mut() else {
        return false;
    };
    if d.download_id != id {
        return false;
    }
    d.busy = false;
    if let Some(err) = error {
        d.control_error = Some(err);
    }
    if let Some(new_id) = switch_to_id {
        d.switch_to(new_id);
    }
    close_window
}

impl App for PdmApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        self.sender.set_waker(app.waker());
        self.init_desktop_integrations(app);

        // Open main window on initial startup unless `--silent` (and a tray exists)
        if !self.initial_main_opened {
            self.initial_main_opened = true;
            if !self.silent_start || self.tray.is_none() {
                self.pending_open_main = true;
            }
        }

        // Handle macOS Dock reopen
        if app.reopened() {
            self.pending_open_main = true;
        }

        // Handle tray events
        let tray_events: Vec<TrayEvent> = self.tray.iter().flat_map(Tray::events).collect();
        for ev in tray_events {
            match ev {
                TrayEvent::Clicked => {
                    self.pending_open_main = true;
                }
                TrayEvent::Menu(id) if id == "show" => {
                    self.pending_open_main = true;
                }
                TrayEvent::Menu(id) if id == "quit" => {
                    self.pending_quit = true;
                }
                _ => {}
            }
        }

        // Handle global shortcut presses
        if let Some(gs) = &self.shortcuts {
            for ev in gs.events() {
                if let cpui_desktop::Event::Pressed(_) = ev {
                    self.pending_open_main = true;
                }
            }
        }

        // Handle secondary instance activations
        let mut focus_token: Option<String> = None;
        if let Some(inst) = &self.single_instance {
            for act in inst.activations() {
                let silent = act.args().iter().any(|a| a == SILENT_START_ARG);
                if !silent {
                    self.pending_open_main = true;
                    if let Some(tok) = act.activation_token() {
                        focus_token = Some(tok.to_string());
                    }
                }
            }
        }

        // Drain async/core channel
        self.drain_messages();

        // Fire debounced probe if due
        if let Some(due) = self.new_download.probe_due_at {
            if Instant::now() >= due {
                self.spawn_probe();
            }
        }

        // Periodic 1s speed decay tick when downloads are active
        if self.has_active_downloads() && self.last_speed_tick.elapsed() >= Duration::from_secs(1) {
            self.last_speed_tick = Instant::now();
            self.speed_tracker.tick_decay();
        }

        // Apply queued window/app operations
        if std::mem::take(&mut self.pending_quit) {
            let _ = self.ledger.flush();
            log::logger().flush();
            app.quit();
            return;
        }

        if std::mem::take(&mut self.pending_open_main) {
            if app.windows().contains(&Window::MAIN) {
                app.focus_window_with_token(Window::MAIN, focus_token.as_deref());
            } else {
                app.open_window(Window::MAIN, main_window_options(self.lang));
                self.reload_downloads_from_ledger();
            }
        }

        if std::mem::take(&mut self.pending_open_new_download) {
            let w = window_new_download();
            if app.windows().contains(&w) {
                app.focus_window(w);
            } else {
                app.open_window(w, new_download_window_options(self.s().new_download.title));
            }
        }

        if std::mem::take(&mut self.pending_close_new_download) {
            app.close_window(window_new_download());
        }

        if let Some(id) = self.pending_open_details.take() {
            let w = window_details();
            if app.windows().contains(&w) {
                app.focus_window(w);
            } else {
                // Always start a newly opened details window cleanly on Overview at 320px
                // so last_applied_height matches the real OS window size.
                self.details = Some(DetailsWindowState::new(id));
                let title = self
                    .downloads
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.file_name.as_str())
                    .filter(|n| !n.is_empty())
                    .unwrap_or(self.s().properties.title);
                app.open_window(w, details_window_options(title, DETAILS_HEIGHT_OVERVIEW));
            }
        }

        if std::mem::take(&mut self.pending_close_details) {
            self.details = None;
            app.close_window(window_details());
        }

        // If no tray is available and every window closed, quit cleanly.
        if self.tray.is_none() && self.initial_main_opened && app.windows().is_empty() {
            let _ = self.ledger.flush();
            log::logger().flush();
            app.quit();
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        let win = ui.window();
        if win == Window::MAIN {
            crate::ui::main_window::render(self, ui);
        } else if win == window_new_download() {
            crate::ui::new_download::render(self, ui);
        } else if win == window_details() {
            crate::ui::details::render(self, ui);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_probe(name: &str) -> ProbeInfo {
        ProbeInfo {
            url: "https://example.com/a.zip".into(),
            final_url: "https://cdn.example.com/a.zip".into(),
            file_name: name.into(),
            file_size: 1024,
            content_type: "application/zip".into(),
            supports_range: true,
            etag: String::new(),
            last_modified: String::new(),
            suggested_connections: 4,
            is_hls: false,
            hls_variants: vec![],
        }
    }

    #[test]
    fn stale_probe_response_is_ignored() {
        let mut st = NewDownloadState::new(&Settings::default());
        st.apply_url("https://example.com/first.zip".into());
        let (seq1, key1, _, _, _) = st.begin_probe();
        let (seq2, key2, _, _, _) = st.begin_probe();
        assert_ne!(seq1, seq2);

        // Deliver stale seq1 — must be ignored
        assert!(!st.on_probe_result(seq1, key1, Ok(sample_probe("stale.zip"))));
        assert!(st.probing);
        assert!(st.probe.is_none());

        // Deliver current seq2
        assert!(!st.on_probe_result(seq2, key2, Ok(sample_probe("fresh.zip"))));
        assert!(!st.probing);
        assert_eq!(st.filename, "fresh.zip");
    }

    #[test]
    fn expired_signed_final_url_falls_back_once_on_403() {
        let mut st = NewDownloadState::new(&Settings::default());
        st.apply_request(PendingDownloadRequest {
            url: "https://origin.example/dl".into(),
            final_url: "https://cdn.example/signed?exp=1".into(),
            ..Default::default()
        });
        assert_eq!(st.url, "https://cdn.example/signed?exp=1");

        let (seq1, key1, _, _, _) = st.begin_probe();
        let should_reprobe = st.on_probe_result(seq1, key1, Err("HTTP 403 Forbidden".into()));
        assert!(
            should_reprobe,
            "first 403 on signed final_url should fall back"
        );
        assert_eq!(st.url, "https://origin.example/dl");
        assert!(st.fallback_origin_url.is_empty());

        // Second 403 must surface error and NOT loop
        let (seq2, key2, _, _, _) = st.begin_probe();
        let should_reprobe_again = st.on_probe_result(seq2, key2, Err("HTTP 403 Forbidden".into()));
        assert!(!should_reprobe_again);
        assert_eq!(st.probe_error.as_deref(), Some("HTTP 403 Forbidden"));
    }

    #[test]
    fn manual_filename_edit_is_not_overwritten_by_probe() {
        let mut st = NewDownloadState::new(&Settings::default());
        st.apply_url("https://example.com/a.zip".into());
        st.filename = "my-custom-name.zip".into();
        st.auto_filled = false;
        let (seq, key, _, _, _) = st.begin_probe();
        st.on_probe_result(seq, key, Ok(sample_probe("server-name.zip")));
        assert_eq!(st.filename, "my-custom-name.zip");
    }

    #[test]
    fn stale_probe_returning_during_debounce_window_is_ignored() {
        let mut st = NewDownloadState::new(&Settings::default());
        st.apply_url("https://example.com/first.zip".into());
        let (seq1, key1, _, _, _) = st.begin_probe();

        // User edits URL to a second http(s) URL while probe 1 is still in flight
        // (entering the 550ms debounce window before begin_probe runs for URL 2).
        st.apply_url("https://example.com/second.zip".into());
        assert!(!st.probing);

        // Stale probe 1 returns inside the debounce window -> MUST be ignored!
        assert!(!st.on_probe_result(seq1, key1, Ok(sample_probe("first-stale.zip"))));
        assert!(st.probe.is_none());
        assert_eq!(st.filename, "second.zip");
    }

    #[test]
    fn late_progress_event_does_not_unpause_or_mutate_terminal_item() {
        let mut item = DownloadItem {
            id: 7,
            total_size: 1000,
            downloaded: 400,
            status: DownloadStatus::Paused,
            ..Default::default()
        };
        apply_live_progress_to_item(
            &mut item,
            &CoreEvent::DownloadProgress {
                id: 7,
                downloaded: 450,
                parts: vec![450],
                reset_to_single: false,
            },
        );
        assert_eq!(item.status, DownloadStatus::Paused);
        assert_eq!(item.downloaded, 400);

        apply_live_progress_to_item(
            &mut item,
            &CoreEvent::PhaseChanged {
                id: 7,
                phase: Phase::Downloading,
            },
        );
        assert_eq!(item.status, DownloadStatus::Paused);

        item.status = DownloadStatus::Completed;
        apply_live_progress_to_item(
            &mut item,
            &CoreEvent::SegmentProgress {
                id: 7,
                done: 2,
                total: 5,
                phase: Phase::Merging,
            },
        );
        assert_eq!(item.status, DownloadStatus::Completed);
        assert_eq!(item.downloaded, 400);
    }

    #[test]
    fn details_action_close_for_old_id_does_not_close_switched_window() {
        let mut details = Some(DetailsWindowState::new(10));
        details.as_mut().unwrap().switch_to(20);
        let should_close = apply_details_action_result(&mut details, 10, true, None, None);
        assert!(!should_close);
        assert_eq!(details.as_ref().unwrap().download_id, 20);

        let should_close_20 = apply_details_action_result(&mut details, 20, true, None, None);
        assert!(should_close_20);
    }
}
