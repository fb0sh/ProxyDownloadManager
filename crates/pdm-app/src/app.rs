use crate::bridge::{DetailsControlKind, FolderPickerTarget, UiMsg, UiSender};
use crate::desktop::{self, APP_ID, SILENT_START_ARG};
use crate::file_icon::FileIconService;
use crate::i18n::{strings, Lang, Strings};
use crate::icon_cache::IconBitmapCache;
use crate::model::filter::{
    apply_filter_indices_into, filter_counts, status_filter_bucket, FilterCounts,
};
use crate::model::format::is_active_status;
use crate::model::headers::{headers_to_rows, new_header_row, rows_to_headers, HeaderRow};
use crate::model::progress::{connection_segments, ConnectionSegment};
use crate::model::selection::SelectionState;
use crate::model::speed::SpeedTracker;
use crate::model::url::{extract_filename, is_http_url, StatusFilter, TypeFilter};
use crate::ui::theme;
use cpui::{App, AppControl, Appearance, Options, Shortcut, Ui, Window};
use cpui_desktop::{GlobalShortcuts, SingleInstance, Tray, TrayEvent, TrayItem, TrayMenu};
use pdm_core::download_manager::DownloadManager;
use pdm_core::event_bus::CoreEvent;
use pdm_core::services::network_service::NetworkService;
use pdm_core::services::settings_service::SettingsService;
use pdm_core::state::ledger::ProgressLedger;
use pdm_core::types::{
    DownloadItem, DownloadStatus, HlsVariantInfo, PendingDownloadRequest, Phase, ProbeInfo,
    ProxyProtocol, Settings,
};
use pdm_core::update::UpdateInfo;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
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

pub const NEW_DOWNLOAD_CASCADE_STEP: f32 = 28.0;
pub const NEW_DOWNLOAD_CASCADE_SLOTS: u64 = 6;
pub const NEW_DOWNLOAD_TOPMOST_PULSE_MS: u64 = 200;

pub fn window_new_download(dialog_id: u64) -> Window {
    Window::named(("new-download", dialog_id))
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
            .min_size(860.0, 440.0)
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
            .centered()
            .focused(true)
            // Start briefly topmost so Windows/Linux place browser-triggered popups
            // in front of Chrome/Edge despite OS foreground-focus locks; `new_download::render`
            // releases `always_on_top` after `NEW_DOWNLOAD_TOPMOST_PULSE_MS`.
            .always_on_top(true),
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
            .min_size(580.0, DETAILS_HEIGHT_OVERVIEW),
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
    pub error: Option<String>,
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
            error: None,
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
}

/// Shared application update lifecycle (drives both Winc-style status bar pill and About dialog).
#[derive(Debug, Clone, Default)]
pub enum AppUpdateState {
    #[default]
    Idle,
    Checking {
        silent: bool,
    },
    UpToDate,
    Available {
        info: UpdateInfo,
        proxy_name: String,
    },
    Downloading {
        info: UpdateInfo,
        proxy_name: String,
        downloaded: u64,
        total: u64,
        percent: u8,
    },
    Ready {
        info: UpdateInfo,
        proxy_name: String,
        staged: crate::self_update::StagedUpdate,
    },
    Failed {
        info: Option<UpdateInfo>,
        proxy_name: String,
        error: String,
    },
}

impl AppUpdateState {
    /// Returns the proxy name (empty string = Direct) associated with the active update, if any.
    pub fn active_proxy_name(&self) -> Option<&str> {
        match self {
            Self::Available { proxy_name, .. }
            | Self::Downloading { proxy_name, .. }
            | Self::Ready { proxy_name, .. }
            | Self::Failed { proxy_name, .. } => Some(proxy_name.as_str()),
            _ => None,
        }
    }

    /// Guard and enter checking state. Returns `true` if a network check should be dispatched.
    pub fn begin_check(&mut self, silent: bool) -> bool {
        if matches!(
            self,
            Self::Checking { .. } | Self::Downloading { .. } | Self::Ready { .. }
        ) {
            return false;
        }
        if !silent {
            *self = Self::Checking { silent: false };
        } else if matches!(self, Self::Idle | Self::UpToDate) {
            *self = Self::Checking { silent: true };
        }
        true
    }

    /// Apply a completed update check result.
    pub fn apply_check_result(
        &mut self,
        silent: bool,
        proxy_name: String,
        result: Result<UpdateInfo, String>,
    ) {
        if matches!(self, Self::Downloading { .. } | Self::Ready { .. }) {
            return;
        }
        match result {
            Ok(info) => {
                if info.has_update {
                    *self = Self::Available { info, proxy_name };
                } else {
                    *self = Self::UpToDate;
                }
            }
            Err(error) => {
                if silent {
                    if matches!(self, Self::Checking { .. }) {
                        *self = Self::Idle;
                    }
                } else {
                    *self = Self::Failed {
                        info: None,
                        proxy_name,
                        error,
                    };
                }
            }
        }
    }

    /// Transition from `Available` or `Failed { info: Some(_) }` into `Downloading`.
    /// Passing `Some("")` selects direct download; `Some("ProxyName")` selects that proxy;
    /// `None` keeps the previous proxy choice.
    /// Returns `Ok((asset_url, asset_name, effective_proxy))`, `Err(Some(release_url))` when
    /// no recommended asset exists, or `Err(None)` when the current state cannot start downloading.
    pub fn begin_download(
        &mut self,
        proxy_override: Option<String>,
    ) -> Result<(String, String, String), Option<String>> {
        let (info, default_proxy) = match self {
            Self::Available { info, proxy_name } => (info.clone(), proxy_name.clone()),
            Self::Failed {
                info: Some(info),
                proxy_name,
                ..
            } => (info.clone(), proxy_name.clone()),
            _ => return Err(None),
        };
        let Some(rec) = info.assets.iter().find(|a| a.recommended).cloned() else {
            return Err(Some(info.release_url));
        };
        let proxy_name = proxy_override.unwrap_or(default_proxy);
        *self = Self::Downloading {
            info,
            proxy_name: proxy_name.clone(),
            downloaded: 0,
            total: 0,
            percent: 0,
        };
        Ok((rec.url, rec.name, proxy_name))
    }

    /// Apply byte progress while in `Downloading`.
    pub fn apply_download_progress(&mut self, downloaded: u64, total: u64) {
        if let Self::Downloading {
            downloaded: d,
            total: t,
            percent,
            ..
        } = self
        {
            *d = downloaded;
            *t = total;
            *percent = if total > 0 {
                ((downloaded.saturating_mul(100)) / total).min(100) as u8
            } else {
                0
            };
        }
    }

    /// Apply the staged download result, transitioning `Downloading` to `Ready` or `Failed`.
    pub fn apply_stage_result(&mut self, result: Result<crate::self_update::StagedUpdate, String>) {
        let prev = std::mem::replace(self, Self::Idle);
        let (info, proxy_name) = match prev {
            Self::Downloading {
                info, proxy_name, ..
            } => (info, proxy_name),
            other => {
                *self = other;
                if let Ok(staged) = result {
                    staged.cleanup_staging();
                }
                return;
            }
        };
        match result {
            Ok(staged) => {
                *self = Self::Ready {
                    info,
                    proxy_name,
                    staged,
                };
            }
            Err(error) => {
                *self = Self::Failed {
                    info: Some(info),
                    proxy_name,
                    error,
                };
            }
        }
    }

    /// Clean up any staged files on disk if an unapplied update is sitting in `Ready`,
    /// resetting state to `Idle`. Safe to call on shutdown; no-op after `apply_and_relaunch`.
    pub fn cleanup_staging_if_ready(&mut self) {
        if matches!(self, Self::Ready { .. }) {
            if let Self::Ready { staged, .. } = std::mem::replace(self, Self::Idle) {
                staged.cleanup_staging();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExtensionDialogState {
    pub ext_dir: Result<String, String>,
    pub copied: bool,
    pub edge_link_copied: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LogDialogState {
    pub logs: Vec<String>,
    pub joined_body: String,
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
    cached_variant_options: Vec<(String, String)>,
    cached_variant_lang: Option<Lang>,
    pub probe_error: Option<String>,
    pub probing: bool,
    pub probe_seq: u64,
    pub last_probe_key: String,
    pub probe_due_at: Option<Instant>,
    pub fallback_origin_url: String,
    pub submit_seq: u64,
    pub submitting: bool,
    pub submit_error: Option<String>,
    /// Release `always_on_top` once this deadline passes (topmost pulse for foregrounding).
    pub topmost_until: Option<Instant>,
    /// Re-apply `always_on_top(true)` on next frame when re-focusing an existing open window.
    pub pending_raise_topmost: bool,
    /// One-shot IDM-style cascade offset applied after initial centered placement.
    pub cascade_offset_px: f32,
}

impl NewDownloadState {
    pub fn new(settings: &Settings) -> Self {
        let proxy_name = if !settings.default_proxy.is_empty()
            && settings.proxies.contains_key(&settings.default_proxy)
        {
            settings.default_proxy.clone()
        } else {
            String::new()
        };
        Self {
            url: String::new(),
            filename: String::new(),
            auto_filled: false,
            save_path: settings.download_dir.clone(),
            save_path_touched: false,
            proxy_name,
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
            cached_variant_options: Vec::new(),
            cached_variant_lang: None,
            probe_error: None,
            probing: false,
            probe_seq: 0,
            last_probe_key: String::new(),
            probe_due_at: None,
            fallback_origin_url: String::new(),
            submit_seq: 0,
            submitting: false,
            submit_error: None,
            topmost_until: None,
            pending_raise_topmost: false,
            cascade_offset_px: 0.0,
        }
    }

    pub fn cancel_pending_probe(&mut self) {
        self.probe_seq += 1;
        self.probing = false;
        self.probe_due_at = None;
    }

    pub fn invalidate_variant_options_cache(&mut self) {
        self.cached_variant_options.clear();
        self.cached_variant_lang = None;
    }

    /// Cached HLS quality dropdown options (rebuilt only when probe results or language change).
    pub fn variant_options(&mut self, lang: Lang, auto_label: &str) -> &[(String, String)] {
        let Some(p) = &self.probe else {
            self.invalidate_variant_options_cache();
            return &[];
        };
        if !p.is_hls || p.hls_variants.len() <= 1 {
            self.invalidate_variant_options_cache();
            return &[];
        }
        if self.cached_variant_lang != Some(lang) || self.cached_variant_options.is_empty() {
            self.cached_variant_options.clear();
            self.cached_variant_options
                .reserve(p.hls_variants.len() + 1);
            self.cached_variant_options
                .push((String::new(), auto_label.to_string()));
            for v in &p.hls_variants {
                self.cached_variant_options
                    .push((v.uri.clone(), format_hls_variant_label(v)));
            }
            self.cached_variant_lang = Some(lang);
        }
        &self.cached_variant_options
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
        format!("{}\n{}\n{}", self.url.trim(), self.proxy_name, h_str)
    }

    pub fn apply_url(&mut self, raw_url: String) {
        self.fallback_origin_url.clear();
        self.selected_variant_uri.clear();
        self.submit_error = None;
        self.url = raw_url;
        let fn_guess = extract_filename(&self.url);
        if !fn_guess.is_empty() {
            if self.filename.is_empty() || self.auto_filled {
                self.filename = fn_guess;
                self.auto_filled = true;
            }
        } else if self.auto_filled {
            self.filename.clear();
        }
        self.schedule_probe_if_needed();
    }

    pub fn apply_request(&mut self, req: PendingDownloadRequest) {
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
        if !req.cookies.is_empty() && !has_header_ci(&next_headers, "Cookie") {
            next_headers.insert("Cookie".to_string(), req.cookies);
        }
        if !req.referrer.is_empty() && !has_header_ci(&next_headers, "Referer") {
            next_headers.insert("Referer".to_string(), req.referrer);
        }
        if !req.user_agent.is_empty() && !has_header_ci(&next_headers, "User-Agent") {
            next_headers.insert("User-Agent".to_string(), req.user_agent);
        }
        self.header_rows = headers_to_rows(&next_headers);
        self.schedule_probe_if_needed();
    }

    pub fn schedule_probe_if_needed(&mut self) {
        if !is_http_url(&self.url) {
            self.probe_seq += 1;
            self.probe = None;
            self.invalidate_variant_options_cache();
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
        self.invalidate_variant_options_cache();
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
            self.url.trim().to_string(),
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
            Ok(mut info) => {
                if info.hls_variants.len() > 1 {
                    info.hls_variants
                        .sort_by(|a, b| b.bandwidth.cmp(&a.bandwidth));
                }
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
                self.invalidate_variant_options_cache();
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
                    self.invalidate_variant_options_cache();
                    self.probe_error = None;
                    self.last_probe_key.clear();
                    return true;
                }
                self.probe = None;
                self.invalidate_variant_options_cache();
                self.probe_error = Some(msg);
                self.last_probe_key.clear();
                false
            }
        }
    }
}

fn format_hls_variant_label(v: &HlsVariantInfo) -> String {
    let mut parts = Vec::new();
    if !v.resolution.is_empty() {
        parts.push(v.resolution.clone());
    }
    if v.bandwidth > 0 {
        parts.push(format!("{:.1} Mbps", v.bandwidth as f64 / 1_000_000.0));
    }
    if parts.is_empty() && !v.codecs.is_empty() {
        parts.push(v.codecs.clone());
    }
    if parts.is_empty() {
        "Variant".to_string()
    } else {
        parts.join(" · ")
    }
}

fn has_header_ci(headers: &HashMap<String, String>, name: &str) -> bool {
    headers.keys().any(|k| k.eq_ignore_ascii_case(name))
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct DetailsSegmentsKey {
    id: u64,
    downloaded: u64,
    total_size: u64,
    parts_len: usize,
    parts_hash: u64,
    live_count: u32,
    completed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DetailsProxyOptsKey {
    proxies_rev: u64,
    lang: Lang,
    current_proxy: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DetailsConnOptsKey {
    lang: Lang,
    connections: u32,
    live_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DetailsRateOptsKey {
    lang: Lang,
    rate_limit_bps: u64,
}

#[derive(Debug, Clone)]
pub struct DetailsWindowState {
    pub download_id: u64,
    pub tab: DetailsTab,
    pub last_applied_height: f32,
    pub last_window_title: String,
    pub header_rows: Vec<HeaderRow>,
    pub headers_seeded_for: Option<u64>,
    pub headers_paste_open: bool,
    pub headers_paste_buf: String,
    pub url_copied_until: Option<Instant>,
    pub busy: bool,
    pub control_busy: Option<&'static str>,
    pub control_error: Option<String>,
    segments_key: Option<DetailsSegmentsKey>,
    segments_cache: Rc<Vec<ConnectionSegment>>,
    proxy_opts_key: Option<DetailsProxyOptsKey>,
    proxy_opts_cache: Vec<(String, String)>,
    conn_opts_key: Option<DetailsConnOptsKey>,
    conn_opts_cache: Vec<(u32, String)>,
    rate_opts_key: Option<DetailsRateOptsKey>,
    rate_opts_cache: Vec<(u64, String)>,
}

impl DetailsWindowState {
    pub fn new(download_id: u64) -> Self {
        Self {
            download_id,
            tab: DetailsTab::Overview,
            last_applied_height: DETAILS_HEIGHT_OVERVIEW,
            last_window_title: String::new(),
            header_rows: vec![new_header_row("", "")],
            headers_seeded_for: None,
            headers_paste_open: false,
            headers_paste_buf: String::new(),
            url_copied_until: None,
            busy: false,
            control_busy: None,
            control_error: None,
            segments_key: None,
            segments_cache: Rc::new(Vec::new()),
            proxy_opts_key: None,
            proxy_opts_cache: Vec::new(),
            conn_opts_key: None,
            conn_opts_cache: Vec::new(),
            rate_opts_key: None,
            rate_opts_cache: Vec::new(),
        }
    }

    pub fn switch_to(&mut self, id: u64) {
        if self.download_id != id {
            self.download_id = id;
            self.control_error = None;
            self.control_busy = None;
            self.busy = false;
            self.headers_seeded_for = None;
            self.url_copied_until = None;
            self.headers_paste_open = false;
            self.headers_paste_buf.clear();
            self.segments_key = None;
        }
    }

    pub fn ensure_headers_seeded(&mut self, item: &DownloadItem) {
        if self.headers_seeded_for != Some(item.id) {
            self.headers_seeded_for = Some(item.id);
            self.header_rows = headers_to_rows(&item.headers);
        }
    }

    /// Cached connection segment bar data (recomputed only when bytes/parts/status change,
    /// avoiding per-frame `Vec` + `Rc` allocations during hover, mouse move, and window resize).
    pub fn cached_segments(
        &mut self,
        item: &DownloadItem,
        live_count: u32,
    ) -> Rc<Vec<ConnectionSegment>> {
        let parts_hash = item.parts.iter().fold(0u64, |acc, p| {
            acc.wrapping_mul(31)
                .wrapping_add(p.downloaded)
                .wrapping_mul(31)
                .wrapping_add(p.end.saturating_sub(p.start))
        });
        let key = DetailsSegmentsKey {
            id: item.id,
            downloaded: item.downloaded,
            total_size: item.total_size,
            parts_len: item.parts.len(),
            parts_hash,
            live_count,
            completed: matches!(item.status, DownloadStatus::Completed),
        };
        if self.segments_key.as_ref() != Some(&key) {
            let next = connection_segments(
                &item.parts,
                if item.parts.is_empty() { live_count } else { 0 },
                &item.status,
            );
            self.segments_cache = Rc::new(next);
            self.segments_key = Some(key);
        }
        Rc::clone(&self.segments_cache)
    }

    /// Refresh cached proxy/connection/rate dropdown options in place only when inputs change.
    #[allow(clippy::too_many_arguments)]
    pub fn refresh_control_option_caches(
        &mut self,
        proxies_rev: u64,
        sorted_proxy_names: &[String],
        current_proxy: &str,
        connections: u32,
        live_count: u32,
        rate_limit_bps: u64,
        lang: Lang,
        s: &Strings,
        conn_presets: &[u32],
        rate_presets: &[u64],
    ) {
        let proxy_dirty = self.proxy_opts_key.as_ref().is_none_or(|k| {
            k.proxies_rev != proxies_rev || k.lang != lang || k.current_proxy != current_proxy
        });
        if proxy_dirty {
            self.proxy_opts_cache.clear();
            self.proxy_opts_cache.reserve(sorted_proxy_names.len() + 2);
            self.proxy_opts_cache
                .push((String::new(), s.new_download.no_proxy.to_string()));
            if !current_proxy.is_empty()
                && !sorted_proxy_names
                    .iter()
                    .any(|p| p.as_str() == current_proxy)
            {
                self.proxy_opts_cache
                    .push((current_proxy.to_string(), current_proxy.to_string()));
            }
            for name in sorted_proxy_names {
                self.proxy_opts_cache.push((name.clone(), name.clone()));
            }
            self.proxy_opts_key = Some(DetailsProxyOptsKey {
                proxies_rev,
                lang,
                current_proxy: current_proxy.to_string(),
            });
        }

        let conn_key = DetailsConnOptsKey {
            lang,
            connections,
            live_count,
        };
        if self.conn_opts_key.as_ref() != Some(&conn_key) {
            let mut vals = conn_presets.to_vec();
            if !vals.contains(&connections) {
                vals.push(connections);
                vals.sort_unstable();
            }
            let auto_opt = s
                .new_download
                .auto_suggested
                .replace("{n}", &live_count.to_string());
            self.conn_opts_cache.clear();
            self.conn_opts_cache.reserve(vals.len());
            for n in vals {
                let lbl = if n == 0 {
                    auto_opt.clone()
                } else {
                    n.to_string()
                };
                self.conn_opts_cache.push((n, lbl));
            }
            self.conn_opts_key = Some(conn_key);
        }

        let rate_key = DetailsRateOptsKey {
            lang,
            rate_limit_bps,
        };
        if self.rate_opts_key.as_ref() != Some(&rate_key) {
            self.rate_opts_cache.clear();
            if !rate_presets.contains(&rate_limit_bps) {
                let mut vals = rate_presets.to_vec();
                vals.push(rate_limit_bps);
                vals.sort_unstable();
                self.rate_opts_cache.reserve(vals.len());
                for bps in vals {
                    self.rate_opts_cache.push((
                        bps,
                        crate::model::format::format_rate_limit(bps, s.rate_limit.unlimited),
                    ));
                }
            }
            self.rate_opts_key = Some(rate_key);
        }
    }

    pub fn cached_proxy_opts(&self) -> &[(String, String)] {
        &self.proxy_opts_cache
    }

    pub fn cached_conn_opts(&self) -> &[(u32, String)] {
        &self.conn_opts_cache
    }

    pub fn cached_custom_rate_opts(&self) -> &[(u64, String)] {
        &self.rate_opts_cache
    }
}

#[derive(Debug, Default)]
pub struct MainWindowFilterCache {
    counts_rev: u64,
    filter_rev: u64,
    downloads_len: usize,
    filter: StatusFilter,
    type_filter: TypeFilter,
    query: String,
    counts: FilterCounts,
    filtered_indices: Vec<usize>,
    filtered_ids: Vec<u64>,
    initialized: bool,
    #[cfg(test)]
    counts_recomputes: u64,
    #[cfg(test)]
    list_recomputes: u64,
}

impl MainWindowFilterCache {
    pub fn refresh(
        &mut self,
        downloads: &[DownloadItem],
        counts_rev: u64,
        filter_rev: u64,
        filter: StatusFilter,
        type_filter: TypeFilter,
        query: &str,
    ) -> (FilterCounts, &[usize], &[u64], bool) {
        let len_changed = self.downloads_len != downloads.len();
        let counts_dirty = !self.initialized || self.counts_rev != counts_rev || len_changed;
        if counts_dirty {
            self.counts = filter_counts(downloads);
            self.counts_rev = counts_rev;
            #[cfg(test)]
            {
                self.counts_recomputes += 1;
            }
        }

        let list_dirty = !self.initialized
            || self.filter_rev != filter_rev
            || len_changed
            || self.filter != filter
            || self.type_filter != type_filter
            || self.query != query;
        if list_dirty {
            apply_filter_indices_into(
                downloads,
                filter,
                query,
                type_filter,
                &mut self.filtered_indices,
            );
            self.filtered_ids.clear();
            self.filtered_ids.reserve(self.filtered_indices.len());
            for &idx in &self.filtered_indices {
                self.filtered_ids.push(downloads[idx].id);
            }
            self.filter_rev = filter_rev;
            self.filter = filter;
            self.type_filter = type_filter;
            self.query.clear();
            self.query.push_str(query);
            #[cfg(test)]
            {
                self.list_recomputes += 1;
            }
        }

        self.downloads_len = downloads.len();
        self.initialized = true;
        (
            self.counts,
            &self.filtered_indices,
            &self.filtered_ids,
            list_dirty,
        )
    }

    pub fn indices(&self) -> &[usize] {
        &self.filtered_indices
    }

    pub fn ids(&self) -> &[u64] {
        &self.filtered_ids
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
    pub(crate) sorted_proxy_names: Vec<String>,
    proxies_rev: u64,
    proxy_direct_opts_key: Option<(u64, Lang)>,
    pub(crate) proxy_direct_opts: Vec<(String, String)>,
    pub lang: Lang,
    pub downloads: Vec<DownloadItem>,
    id_to_index: HashMap<u64, usize>,
    counts_rev: u64,
    filter_rev: u64,
    filter_cache: MainWindowFilterCache,
    pub filter: StatusFilter,
    pub type_filter: TypeFilter,
    pub query: String,
    pub selection: SelectionState,
    pub speed_tracker: SpeedTracker,
    pub icon_cache: IconBitmapCache,

    pub active_dialog: Option<ActiveDialog>,
    pub dialog_just_opened: bool,
    pub new_downloads: HashMap<u64, NewDownloadState>,
    new_download_windows: HashMap<Window, u64>,
    next_new_download_id: u64,
    new_download_cascade_slot: u64,
    seen_request_ids: HashSet<String>,
    seen_request_order: VecDeque<String>,
    next_submit_seq: u64,
    pub details: Option<DetailsWindowState>,
    pub app_update: AppUpdateState,
    pub ws_listening: bool,

    // Window & desktop orchestration
    single_instance: Option<SingleInstance>,
    tray: Option<Tray>,
    tray_initialized: bool,
    deferred_desktop_init: bool,
    waker_installed: bool,
    in_update: bool,
    shortcuts: Option<GlobalShortcuts>,
    registered_shortcut: Option<Shortcut>,
    silent_start: bool,
    initial_main_opened: bool,
    main_opened_once: bool,
    main_window_open: bool,
    details_window_open: bool,

    // Queued window commands applied in `App::update`
    pending_open_main: bool,
    pending_open_new_downloads: Vec<u64>,
    pending_close_new_downloads: Vec<u64>,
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
        sender.attach_runtime(rt.clone());
        let settings = settings_svc.get();
        let mut sorted_proxy_names: Vec<String> = settings.proxies.keys().cloned().collect();
        sorted_proxy_names.sort_unstable();
        let lang = Lang::from_code(&settings.language);
        let downloads = ledger.list_items().unwrap_or_default();
        let id_to_index: HashMap<u64, usize> = downloads
            .iter()
            .enumerate()
            .map(|(idx, d)| (d.id, idx))
            .collect();
        let mut speed_tracker = SpeedTracker::new();
        speed_tracker.update(&downloads);

        let mut app = Self {
            rt,
            dm,
            ledger,
            settings_svc,
            network_svc,
            file_icons,
            sender,
            rx,
            settings,
            sorted_proxy_names,
            proxies_rev: 1,
            proxy_direct_opts_key: None,
            proxy_direct_opts: Vec::new(),
            lang,
            downloads,
            id_to_index,
            counts_rev: 1,
            filter_rev: 1,
            filter_cache: MainWindowFilterCache::default(),
            filter: StatusFilter::All,
            type_filter: TypeFilter::All,
            query: String::new(),
            selection: SelectionState::default(),
            speed_tracker,
            icon_cache: IconBitmapCache::new(),
            active_dialog: None,
            dialog_just_opened: false,
            new_downloads: HashMap::new(),
            new_download_windows: HashMap::new(),
            next_new_download_id: 1,
            new_download_cascade_slot: 0,
            seen_request_ids: HashSet::new(),
            seen_request_order: VecDeque::new(),
            next_submit_seq: 1,
            details: None,
            app_update: AppUpdateState::Idle,
            ws_listening: false,
            single_instance,
            tray: None,
            tray_initialized: false,
            deferred_desktop_init: false,
            waker_installed: false,
            in_update: false,
            shortcuts: None,
            registered_shortcut: None,
            silent_start,
            initial_main_opened: false,
            main_opened_once: false,
            main_window_open: false,
            details_window_open: false,
            pending_open_main: false,
            pending_open_new_downloads: Vec::new(),
            pending_close_new_downloads: Vec::new(),
            pending_open_details: None,
            pending_close_details: false,
            pending_quit: false,
            last_speed_tick: Instant::now(),
        };
        app.ensure_icons_requested();
        app
    }

    pub fn s(&self) -> &'static Strings {
        strings(self.lang)
    }

    fn wake_if_outside_update(&self) {
        if !self.in_update {
            self.sender.wake();
        }
    }

    pub fn download_index(&self, id: u64) -> Option<usize> {
        if let Some(&idx) = self.id_to_index.get(&id) {
            if self.downloads.get(idx).is_some_and(|d| d.id == id) {
                return Some(idx);
            }
        }
        self.downloads.iter().position(|d| d.id == id)
    }

    pub fn download_by_id(&self, id: u64) -> Option<&DownloadItem> {
        self.download_index(id)
            .and_then(|idx| self.downloads.get(idx))
    }

    pub fn refresh_main_filter_cache(&mut self) -> FilterCounts {
        let (counts, _indices, ids, dirty) = self.filter_cache.refresh(
            &self.downloads,
            self.counts_rev,
            self.filter_rev,
            self.filter,
            self.type_filter,
            &self.query,
        );
        if dirty {
            self.selection.retain_visible(ids);
        }
        counts
    }

    pub fn filtered_indices(&self) -> &[usize] {
        self.filter_cache.indices()
    }

    pub fn filtered_ids(&self) -> &[u64] {
        self.filter_cache.ids()
    }

    pub fn toggle_select_all_visible(&mut self) {
        self.selection.toggle_select_all(self.filter_cache.ids());
    }

    pub fn select_all_visible(&mut self) {
        self.selection.select_all(self.filter_cache.ids());
    }

    pub fn click_visible_row(&mut self, id: u64, shift: bool, command: bool) {
        self.selection
            .click_row(id, self.filter_cache.ids(), shift, command);
    }

    /// Returns cached sorted proxy names, refreshing in place only if `settings.proxies` changed.
    pub fn sorted_proxy_names(&mut self) -> &[String] {
        let stale = self.sorted_proxy_names.len() != self.settings.proxies.len()
            || self
                .sorted_proxy_names
                .iter()
                .any(|k| !self.settings.proxies.contains_key(k));
        if stale {
            self.sorted_proxy_names.clear();
            self.sorted_proxy_names
                .extend(self.settings.proxies.keys().cloned());
            self.sorted_proxy_names.sort_unstable();
            self.proxies_rev = self.proxies_rev.wrapping_add(1);
        }
        &self.sorted_proxy_names
    }

    pub fn proxies_rev(&self) -> u64 {
        self.proxies_rev
    }

    pub fn sorted_proxy_names_ref(&self) -> &[String] {
        &self.sorted_proxy_names
    }

    /// Cached `(value, label)` options for `Direct + sorted proxies` dropdowns
    /// (zero allocations per frame in New Download window).
    pub fn direct_proxy_select_options(&mut self) -> &[(String, String)] {
        let _ = self.sorted_proxy_names();
        let key = (self.proxies_rev, self.lang);
        if self.proxy_direct_opts_key != Some(key) {
            let direct_label = self.s().new_download.direct;
            self.proxy_direct_opts.clear();
            self.proxy_direct_opts
                .reserve(self.sorted_proxy_names.len() + 1);
            self.proxy_direct_opts
                .push((String::new(), direct_label.to_string()));
            for name in &self.sorted_proxy_names {
                self.proxy_direct_opts.push((name.clone(), name.clone()));
            }
            self.proxy_direct_opts_key = Some(key);
        }
        &self.proxy_direct_opts
    }

    fn rebuild_download_index(&mut self) {
        self.id_to_index.clear();
        self.id_to_index.reserve(self.downloads.len());
        for (idx, item) in self.downloads.iter().enumerate() {
            self.id_to_index.insert(item.id, idx);
        }
        self.counts_rev = self.counts_rev.wrapping_add(1);
        self.filter_rev = self.filter_rev.wrapping_add(1);
    }

    pub fn has_active_downloads(&self) -> bool {
        self.downloads.iter().any(|d| is_active_status(&d.status))
    }

    pub fn is_quitting(&self) -> bool {
        self.pending_quit
    }

    /// Run periodic 1s speed decay so stalled downloads decay to `—` even when
    /// no progress events arrive (and CPUI's `request_repaint_after` invokes `ui()`
    /// without invoking `App::update`).
    pub fn maybe_tick_speed_decay(&mut self) {
        if self.last_speed_tick.elapsed() >= Duration::from_secs(1) {
            self.last_speed_tick = Instant::now();
            if self.speed_tracker.has_pending_decay() {
                self.speed_tracker.tick_decay();
            }
        }
    }

    pub fn request_quit(&mut self) {
        self.app_update.cleanup_staging_if_ready();
        self.pending_quit = true;
        self.wake_if_outside_update();
    }

    pub fn open_new_download_window(&mut self, initial_url: Option<String>) {
        let trimmed_url = initial_url.filter(|u| !u.trim().is_empty());
        // Manual blank "+ New" / hotkey: reuse an existing open blank window if one exists
        // so double-clicking "+ New" doesn't spawn redundant empty forms.
        if trimmed_url.is_none() {
            if let Some((&existing_id, st)) = self.new_downloads.iter_mut().find(|(_, st)| {
                st.url.trim().is_empty() && st.filename.is_empty() && !st.submitting
            }) {
                st.topmost_until =
                    Some(Instant::now() + Duration::from_millis(NEW_DOWNLOAD_TOPMOST_PULSE_MS));
                st.pending_raise_topmost = true;
                if !self.pending_open_new_downloads.contains(&existing_id) {
                    self.pending_open_new_downloads.push(existing_id);
                }
                desktop::activate_app();
                self.wake_if_outside_update();
                return;
            }
        }

        let mut st = NewDownloadState::new(&self.settings);
        if let Some(u) = trimmed_url {
            st.apply_url(u);
        }
        let dialog_id = register_new_download_dialog(
            &mut self.new_downloads,
            &mut self.new_download_windows,
            &mut self.next_new_download_id,
            &mut self.new_download_cascade_slot,
            &mut self.next_submit_seq,
            st,
        );
        self.pending_open_new_downloads.push(dialog_id);
        desktop::activate_app();
        self.wake_if_outside_update();
    }

    pub fn open_new_download_request(&mut self, req: PendingDownloadRequest) {
        if let Some(dialog_id) = open_independent_new_download_request(
            &mut self.new_downloads,
            &mut self.new_download_windows,
            &mut self.next_new_download_id,
            &mut self.new_download_cascade_slot,
            &mut self.seen_request_ids,
            &mut self.seen_request_order,
            &mut self.next_submit_seq,
            &self.settings,
            req,
        ) {
            self.pending_open_new_downloads.push(dialog_id);
            desktop::activate_app();
            self.wake_if_outside_update();
        }
    }

    pub fn open_details_window(&mut self, id: u64) {
        match &mut self.details {
            Some(state) => state.switch_to(id),
            None => self.details = Some(DetailsWindowState::new(id)),
        }
        self.pending_open_details = Some(id);
        self.wake_if_outside_update();
    }

    pub fn close_details_window(&mut self) {
        self.pending_close_details = true;
        self.wake_if_outside_update();
    }

    pub fn close_new_download_window(&mut self, dialog_id: u64) {
        if let Some(st) = self.new_downloads.get_mut(&dialog_id) {
            st.cancel_pending_probe();
        }
        self.pending_open_new_downloads
            .retain(|&id| id != dialog_id);
        if !self.pending_close_new_downloads.contains(&dialog_id) {
            self.pending_close_new_downloads.push(dialog_id);
        }
        self.wake_if_outside_update();
    }

    pub fn open_dialog(&mut self, dialog: ActiveDialog) {
        self.active_dialog = Some(dialog);
        self.dialog_just_opened = true;
    }

    pub fn close_dialog(&mut self) {
        self.active_dialog = None;
        self.dialog_just_opened = false;
    }

    pub fn spawn_probe(&mut self, dialog_id: u64) {
        let Some(st) = self.new_downloads.get_mut(&dialog_id) else {
            return;
        };
        let (seq, key, url, headers, proxy_name) = st.begin_probe();
        let dm = self.dm.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let res = dm
                .probe_url(url, headers, proxy_name)
                .await
                .map_err(|e| e.to_string());
            sender.send(UiMsg::ProbeResult {
                dialog_id,
                seq,
                probe_key: key,
                result: res,
            });
        });
    }

    pub fn spawn_start_download(&mut self, dialog_id: u64, start_paused: bool) {
        let Some(st) = self.new_downloads.get_mut(&dialog_id) else {
            return;
        };
        let raw_target = if !st.selected_variant_uri.is_empty() {
            st.selected_variant_uri.trim()
        } else {
            st.url.trim()
        };
        if raw_target.is_empty() || st.submitting {
            return;
        }
        let target_url = raw_target.to_string();
        st.submitting = true;
        st.submit_error = None;
        let submit_seq = st.submit_seq;
        let filename = st.filename.clone();
        let save_path = st.save_path.clone();
        let proxy_name = st.proxy_name.clone();
        let connections = st.connections;
        let headers = st.headers_map();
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
            sender.send(UiMsg::DownloadStartedFromDialog {
                dialog_id,
                submit_seq,
                result: res,
            });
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
                match dm.delete_download(id, delete_file).await {
                    Ok(()) if close_details => {
                        sender.send(UiMsg::DetailsActionResult {
                            id,
                            close_window: true,
                            switch_to_id: None,
                            error: None,
                        });
                    }
                    Ok(()) => {}
                    Err(e) => {
                        log::error!("[ProxyDM] delete failed id={id}: {e}");
                        if close_details {
                            sender.send(UiMsg::DetailsActionResult {
                                id,
                                close_window: false,
                                switch_to_id: None,
                                error: Some(e.to_string()),
                            });
                        }
                    }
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
        let prev_lang = self.lang;
        let res = self
            .settings_svc
            .save(&new_settings)
            .map_err(|e| e.to_string())?;
        self.settings = self.settings_svc.get();
        self.sorted_proxy_names.clear();
        self.sorted_proxy_names
            .extend(self.settings.proxies.keys().cloned());
        self.sorted_proxy_names.sort_unstable();
        self.proxies_rev = self.proxies_rev.wrapping_add(1);
        self.lang = Lang::from_code(&self.settings.language);
        if self.lang != prev_lang {
            self.refresh_tray_menu();
        }
        // Sync untouched fields across all open New Download windows and clear any deleted proxy selection
        for st in self.new_downloads.values_mut() {
            if !st.save_path_touched {
                st.save_path = self.settings.download_dir.clone();
            }
            if !st.connection_touched {
                st.connections = self.settings.max_connections;
            }
            let prev_proxy = st.proxy_name.clone();
            if !st.proxy_touched {
                st.proxy_name = if !self.settings.default_proxy.is_empty()
                    && self
                        .settings
                        .proxies
                        .contains_key(&self.settings.default_proxy)
                {
                    self.settings.default_proxy.clone()
                } else {
                    String::new()
                };
            } else if !st.proxy_name.is_empty()
                && !self.settings.proxies.contains_key(&st.proxy_name)
            {
                st.proxy_name.clear();
            }
            if st.proxy_name != prev_proxy {
                st.schedule_probe_if_needed();
            }
        }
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

    pub fn spawn_update_check(&mut self, proxy_name: String, silent: bool) {
        if !self.app_update.begin_check(silent) {
            return;
        }
        let settings = self.settings_svc.clone();
        let network = self.network_svc.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let res = pdm_core::update::check_update(&settings, &network, &proxy_name, VERSION)
                .await
                .map_err(|e| e.to_string());
            sender.send(UiMsg::UpdateCheckResult {
                silent,
                proxy_name,
                result: res,
            });
        });
    }

    pub fn start_update_download(&mut self, proxy_override: Option<String>) {
        let (asset_url, asset_name, proxy_name) =
            match self.app_update.begin_download(proxy_override) {
                Ok(parts) => parts,
                Err(Some(release_url)) => {
                    let _ = desktop::open_url(&release_url);
                    return;
                }
                Err(None) => return,
            };

        let settings = self.settings_svc.clone();
        let network = self.network_svc.clone();
        let sender = self.sender.clone();
        self.rt.spawn(async move {
            let progress_sender = sender.clone();
            let mut last_emit: Option<Instant> = None;
            let res = crate::self_update::download_and_stage_update(
                &settings,
                &network,
                &proxy_name,
                &asset_url,
                &asset_name,
                move |downloaded, total| {
                    let is_boundary = downloaded == 0 || (total > 0 && downloaded >= total);
                    let due = last_emit.is_none_or(|t| t.elapsed() >= Duration::from_millis(60));
                    if is_boundary || due {
                        last_emit = Some(Instant::now());
                        progress_sender.send(UiMsg::UpdateDownloadProgress { downloaded, total });
                    }
                },
            )
            .await;
            sender.send(UiMsg::UpdateStageResult(res));
        });
    }

    pub fn apply_ready_update_and_restart(&mut self) {
        let state = std::mem::replace(&mut self.app_update, AppUpdateState::Idle);
        let AppUpdateState::Ready {
            info,
            proxy_name,
            staged,
        } = state
        else {
            self.app_update = state;
            return;
        };
        match staged.apply_and_relaunch() {
            Ok(relaunch) => {
                // Flush pending progress & logs and release single-instance lock
                // BEFORE spawning the updated process so it opens a clean DB.
                let _ = self.ledger.flush();
                log::logger().flush();
                self.single_instance = None;
                if let Err(e) = relaunch.spawn() {
                    self.app_update = AppUpdateState::Failed {
                        info: Some(info),
                        proxy_name,
                        error: e,
                    };
                } else {
                    self.pending_quit = true;
                    self.sender.wake();
                }
            }
            Err(e) => {
                staged.cleanup_staging();
                self.app_update = AppUpdateState::Failed {
                    info: Some(info),
                    proxy_name,
                    error: e,
                };
            }
        }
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
        let mut batch = Vec::new();
        for item in &self.downloads {
            if self.icon_cache.needs_fetch(item.id) {
                self.icon_cache.mark_in_flight(item.id);
                batch.push(IconBitmapCache::make_request(item));
            }
        }
        if batch.is_empty() {
            return;
        }
        let svc = self.file_icons.clone();
        let decoder = self.icon_cache.shared_decoder();
        let sender = self.sender.clone();
        self.rt.spawn_blocking(move || {
            // Decode PNGs into CPUI `Bitmap`s completely off the UI thread, and deliver the
            // first viewport-sized chunk immediately so visible rows show icons right away
            // without waiting for hundreds of off-screen rows.
            const FIRST_CHUNK: usize = 24;
            const NEXT_CHUNK: usize = 48;
            let mut idx = 0;
            while idx < batch.len() {
                let chunk_size = if idx == 0 { FIRST_CHUNK } else { NEXT_CHUNK };
                let end = (idx + chunk_size).min(batch.len());
                let results: Vec<_> = batch[idx..end]
                    .iter()
                    .filter_map(|req| decoder.load_bitmap_blocking(&svc, req))
                    .collect();
                if !results.is_empty() {
                    sender.send(UiMsg::IconsLoaded(results));
                }
                idx = end;
            }
        });
    }

    fn ensure_icon_requested_for(&mut self, idx: usize) {
        let Some(item) = self.downloads.get(idx) else {
            return;
        };
        if !self.icon_cache.needs_fetch(item.id) {
            return;
        }
        self.icon_cache.mark_in_flight(item.id);
        let req = IconBitmapCache::make_request(item);
        let svc = self.file_icons.clone();
        let decoder = self.icon_cache.shared_decoder();
        let sender = self.sender.clone();
        self.rt.spawn_blocking(move || {
            if let Some(entry) = decoder.load_bitmap_blocking(&svc, &req) {
                sender.send(UiMsg::IconsLoaded(vec![entry]));
            }
        });
    }

    fn reload_downloads_from_ledger(&mut self) {
        if let Ok(items) = self.ledger.list_items() {
            self.downloads = items;
            self.rebuild_download_index();
            self.speed_tracker.update(&self.downloads);
            self.ensure_icons_requested();
        }
    }

    fn upsert_download_from_ledger(&mut self, id: u64) {
        match self.ledger.get_item(id) {
            Ok(Some(fresh)) => {
                if let Some(idx) = self.download_index(id) {
                    let prev_bucket = status_filter_bucket(&self.downloads[idx].status);
                    let next_bucket = status_filter_bucket(&fresh.status);
                    let bucket_changed = prev_bucket != next_bucket;
                    let name_changed = self.downloads[idx].file_name != fresh.file_name;
                    let url_changed = self.downloads[idx].url != fresh.url;
                    if name_changed {
                        self.icon_cache.invalidate(id);
                    }
                    self.downloads[idx] = fresh;
                    self.speed_tracker.update_one(&self.downloads[idx]);
                    if bucket_changed {
                        self.counts_rev = self.counts_rev.wrapping_add(1);
                    }
                    if bucket_changed || name_changed || url_changed {
                        self.filter_rev = self.filter_rev.wrapping_add(1);
                    }
                    self.ensure_icon_requested_for(idx);
                } else {
                    self.speed_tracker.update_one(&fresh);
                    self.downloads.push(fresh);
                    self.rebuild_download_index();
                    self.ensure_icon_requested_for(self.downloads.len() - 1);
                }
            }
            Ok(None) => self.remove_download_local(id),
            Err(_) => self.reload_downloads_from_ledger(),
        }
    }

    fn remove_download_local(&mut self, id: u64) {
        self.selection.remove_ids(&[id]);
        self.icon_cache.invalidate(id);
        self.speed_tracker.remove(id);
        if self.details.as_ref().is_some_and(|d| d.download_id == id) {
            self.close_details_window();
        }
        if let Some(idx) = self.download_index(id) {
            self.downloads.remove(idx);
            self.rebuild_download_index();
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

    fn refresh_tray_menu(&self) {
        if let Some(tray) = &self.tray {
            let s = self.s();
            tray.set_menu(
                &TrayMenu::new()
                    .item(TrayItem::new("show", s.toolbar.tray_show))
                    .separator()
                    .item(TrayItem::new("quit", s.toolbar.quit)),
            );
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
                    self.tray = Some(tray);
                    self.refresh_tray_menu();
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
            CoreEvent::DownloadCreated(id)
            | CoreEvent::DownloadPaused(id)
            | CoreEvent::DownloadResumed(id)
            | CoreEvent::DownloadCancelled(id) => {
                self.upsert_download_from_ledger(id);
            }
            CoreEvent::DownloadDeleted(id) => {
                self.remove_download_local(id);
            }
            CoreEvent::DownloadStarted(id) => {
                self.upsert_download_from_ledger(id);
                let label = self
                    .download_by_id(id)
                    .map(|d| d.file_name.as_str())
                    .filter(|n| !n.is_empty());
                match label {
                    Some(name) => desktop::send_notification(s.notification.started, name),
                    None => desktop::send_notification(
                        s.notification.started,
                        &format!("Download #{id}"),
                    ),
                }
            }
            CoreEvent::DownloadCompleted { id, file_name } => {
                self.icon_cache.invalidate(id);
                self.upsert_download_from_ledger(id);
                desktop::send_notification(s.notification.completed, &file_name);
            }
            CoreEvent::DownloadError { id, message, .. } => {
                self.upsert_download_from_ledger(id);
                let preview: String = message.chars().take(100).collect();
                desktop::send_notification(s.download_error.failed, &preview);
            }
            CoreEvent::DownloadProgress { id, .. }
            | CoreEvent::SegmentProgress { id, .. }
            | CoreEvent::PhaseChanged { id, .. } => {
                if let Some(idx) = self.download_index(id) {
                    let prev_bucket = status_filter_bucket(&self.downloads[idx].status);
                    let in_place_ok = apply_live_progress_to_item(&mut self.downloads[idx], &event);
                    let mut name_or_url_changed = false;
                    if !in_place_ok {
                        if let Ok(Some(fresh)) = self.ledger.get_item(id) {
                            name_or_url_changed = self.downloads[idx].file_name != fresh.file_name
                                || self.downloads[idx].url != fresh.url;
                            if self.downloads[idx].file_name != fresh.file_name {
                                self.icon_cache.invalidate(id);
                            }
                            self.downloads[idx] = fresh;
                            self.ensure_icon_requested_for(idx);
                        }
                    }
                    let next_bucket = status_filter_bucket(&self.downloads[idx].status);
                    let bucket_changed = prev_bucket != next_bucket;
                    if bucket_changed {
                        self.counts_rev = self.counts_rev.wrapping_add(1);
                    }
                    if bucket_changed || name_or_url_changed {
                        self.filter_rev = self.filter_rev.wrapping_add(1);
                    }
                    self.speed_tracker.update_one(&self.downloads[idx]);
                } else {
                    self.upsert_download_from_ledger(id);
                }
            }
        }
    }

    fn drain_messages(&mut self) {
        self.sender.clear_wake_pending();
        let Ok(first) = self.rx.try_recv() else {
            return;
        };
        let mut raw = Vec::new();
        raw.push(first);
        while let Ok(msg) = self.rx.try_recv() {
            raw.push(msg);
        }
        let coalesced = coalesce_ui_msgs(raw);
        for msg in coalesced {
            self.handle_ui_msg(msg);
        }
    }

    fn handle_ui_msg(&mut self, msg: UiMsg) {
        match msg {
            UiMsg::Core(ev) => self.handle_core_event(ev),
            UiMsg::DownloadsRefreshed(items) => {
                self.downloads = items;
                self.rebuild_download_index();
                self.speed_tracker.update(&self.downloads);
                self.ensure_icons_requested();
            }
            UiMsg::IconsLoaded(batch) => {
                self.icon_cache.insert_decoded_batch(batch);
            }
            UiMsg::WsServerStatus(listening) => {
                self.ws_listening = listening;
            }
            UiMsg::ProbeResult {
                dialog_id,
                seq,
                probe_key,
                result,
            } => {
                if let Some(st) = self.new_downloads.get_mut(&dialog_id) {
                    if st.on_probe_result(seq, probe_key, result) {
                        self.spawn_probe(dialog_id);
                    }
                }
            }
            UiMsg::DownloadStartedFromDialog {
                dialog_id,
                submit_seq,
                result,
            } => {
                if let Some(st) = self.new_downloads.get_mut(&dialog_id) {
                    let outcome = apply_submit_result(st, submit_seq, result);
                    match outcome {
                        SubmitOutcome::Started {
                            id,
                            matched_current,
                        } => {
                            self.upsert_download_from_ledger(id);
                            self.open_details_window(id);
                            if matched_current {
                                self.close_new_download_window(dialog_id);
                            }
                        }
                        SubmitOutcome::Failed | SubmitOutcome::Stale => {}
                    }
                } else if let Ok(id) = result {
                    self.upsert_download_from_ledger(id);
                }
            }
            UiMsg::FolderPicked { target, path } => {
                if let Some(dir) = path {
                    match target {
                        FolderPickerTarget::NewDownloadSavePath(dialog_id) => {
                            if let Some(st) = self.new_downloads.get_mut(&dialog_id) {
                                st.save_path_touched = true;
                                st.save_path = dir;
                            }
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
                    if st.draft.proxies.contains_key(&name)
                        && matches!(st.test_results.get(&name), Some(ProxyTestStatus::Testing))
                    {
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
            }
            UiMsg::AutoCheckUpdate => {
                if matches!(
                    self.app_update,
                    AppUpdateState::Idle | AppUpdateState::UpToDate
                ) {
                    let proxy = self.settings.default_proxy.clone();
                    self.spawn_update_check(proxy, true);
                }
            }
            UiMsg::UpdateCheckResult {
                silent,
                proxy_name,
                result,
            } => {
                self.app_update
                    .apply_check_result(silent, proxy_name, result);
            }
            UiMsg::UpdateDownloadProgress { downloaded, total } => {
                self.app_update.apply_download_progress(downloaded, total);
            }
            UiMsg::UpdateStageResult(res) => {
                self.app_update.apply_stage_result(res);
            }
            UiMsg::LogsLoaded(res) => {
                if let Some(ActiveDialog::Log(st)) = &mut self.active_dialog {
                    st.loading = false;
                    st.logs = res.unwrap_or_else(|e| vec![format!("[ERROR] {e}")]);
                    st.joined_body = st.logs.join("\n");
                }
            }
            UiMsg::DetailsControlResult { id, result, .. } => {
                self.upsert_download_from_ledger(id);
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
                self.upsert_download_from_ledger(id);
                if let Some(new_id) = switch_to_id {
                    self.upsert_download_from_ledger(new_id);
                }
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

/// Coalesce redundant progress updates within a drained message burst while strictly preserving
/// causal ordering across lifecycle events (`DownloadPaused`, `DownloadCompleted`, etc.).
fn coalesce_ui_msgs(raw: Vec<UiMsg>) -> Vec<UiMsg> {
    if raw.len() <= 1 {
        return raw;
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut pending_progress: Vec<(u64, CoreEvent)> = Vec::new();
    let mut pending_update_progress: Option<(u64, u64)> = None;

    let flush_progress = |pending: &mut Vec<(u64, CoreEvent)>, out: &mut Vec<UiMsg>| {
        for (_, ev) in pending.drain(..) {
            out.push(UiMsg::Core(ev));
        }
    };

    for msg in raw {
        match msg {
            UiMsg::Core(ev @ CoreEvent::DownloadProgress { id, .. }) => {
                if let Some((_, existing)) = pending_progress
                    .iter_mut()
                    .rev()
                    .find(|(eid, e)| *eid == id && matches!(e, CoreEvent::DownloadProgress { .. }))
                {
                    if let (
                        CoreEvent::DownloadProgress {
                            downloaded: prev_downloaded,
                            parts: prev_parts,
                            reset_to_single: prev_reset,
                            ..
                        },
                        CoreEvent::DownloadProgress {
                            downloaded,
                            parts,
                            reset_to_single: new_reset,
                            ..
                        },
                    ) = (existing, ev)
                    {
                        *prev_downloaded = downloaded;
                        *prev_parts = parts;
                        *prev_reset |= new_reset;
                    }
                } else {
                    pending_progress.push((id, ev));
                }
            }
            UiMsg::Core(ev @ CoreEvent::SegmentProgress { id, .. }) => {
                if let Some((_, existing)) = pending_progress
                    .iter_mut()
                    .rev()
                    .find(|(eid, e)| *eid == id && matches!(e, CoreEvent::SegmentProgress { .. }))
                {
                    *existing = ev;
                } else {
                    pending_progress.push((id, ev));
                }
            }
            UiMsg::UpdateDownloadProgress { downloaded, total } => {
                pending_update_progress = Some((downloaded, total));
            }
            other => {
                flush_progress(&mut pending_progress, &mut out);
                if matches!(
                    other,
                    UiMsg::UpdateStageResult(_) | UiMsg::UpdateCheckResult { .. }
                ) {
                    if let Some((downloaded, total)) = pending_update_progress.take() {
                        out.push(UiMsg::UpdateDownloadProgress { downloaded, total });
                    }
                }
                out.push(other);
            }
        }
    }

    flush_progress(&mut pending_progress, &mut out);
    if let Some((downloaded, total)) = pending_update_progress.take() {
        out.push(UiMsg::UpdateDownloadProgress { downloaded, total });
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubmitOutcome {
    Started { id: u64, matched_current: bool },
    Failed,
    Stale,
}

const MAX_SEEN_REQUEST_IDS: usize = 512;

/// Allocate a new independent New Download window entry with a unique `dialog_id`,
/// fresh `submit_seq`, IDM-style cascade offset, and foreground topmost pulse.
fn register_new_download_dialog(
    dialogs: &mut HashMap<u64, NewDownloadState>,
    window_map: &mut HashMap<Window, u64>,
    next_dialog_id: &mut u64,
    cascade_slot: &mut u64,
    next_submit_seq: &mut u64,
    mut st: NewDownloadState,
) -> u64 {
    if dialogs.is_empty() {
        *cascade_slot = 0;
    }
    let dialog_id = *next_dialog_id;
    *next_dialog_id = next_dialog_id.wrapping_add(1).max(1);
    *next_submit_seq = next_submit_seq.wrapping_add(1);
    st.submit_seq = *next_submit_seq;
    st.topmost_until = Some(Instant::now() + Duration::from_millis(NEW_DOWNLOAD_TOPMOST_PULSE_MS));
    st.cascade_offset_px =
        ((*cascade_slot % NEW_DOWNLOAD_CASCADE_SLOTS) as f32) * NEW_DOWNLOAD_CASCADE_STEP;
    *cascade_slot = cascade_slot.wrapping_add(1);
    let win = window_new_download(dialog_id);
    dialogs.insert(dialog_id, st);
    window_map.insert(win, dialog_id);
    dialog_id
}

/// Create a dedicated independent New Download window state for `req` (IDM style: every
/// download request opens its own dialog immediately rather than queuing behind an open one).
/// Deduplicates by `request_id` across a bounded window of recent requests.
/// Returns `Some(dialog_id)` if a new dialog was created, `None` if deduplicated.
#[allow(clippy::too_many_arguments)]
fn open_independent_new_download_request(
    dialogs: &mut HashMap<u64, NewDownloadState>,
    window_map: &mut HashMap<Window, u64>,
    next_dialog_id: &mut u64,
    cascade_slot: &mut u64,
    seen_request_ids: &mut HashSet<String>,
    seen_request_order: &mut VecDeque<String>,
    next_submit_seq: &mut u64,
    settings: &Settings,
    req: PendingDownloadRequest,
) -> Option<u64> {
    if !req.request_id.is_empty() {
        if !seen_request_ids.insert(req.request_id.clone()) {
            return None;
        }
        seen_request_order.push_back(req.request_id.clone());
        while seen_request_order.len() > MAX_SEEN_REQUEST_IDS {
            if let Some(evicted) = seen_request_order.pop_front() {
                seen_request_ids.remove(&evicted);
            }
        }
    }
    let mut st = NewDownloadState::new(settings);
    st.apply_request(req);
    sanitize_new_download_proxy(&mut st, settings);
    Some(register_new_download_dialog(
        dialogs,
        window_map,
        next_dialog_id,
        cascade_slot,
        next_submit_seq,
        st,
    ))
}

/// Ensure a browser request's `proxy_name` refers to a currently configured proxy;
/// if it references a deleted/unknown proxy, fall back to a valid default proxy or direct.
fn sanitize_new_download_proxy(st: &mut NewDownloadState, settings: &Settings) {
    if !st.proxy_name.is_empty() && !settings.proxies.contains_key(&st.proxy_name) {
        st.proxy_name = if !settings.default_proxy.is_empty()
            && settings.proxies.contains_key(&settings.default_proxy)
        {
            settings.default_proxy.clone()
        } else {
            String::new()
        };
        st.proxy_touched = false;
        st.schedule_probe_if_needed();
    }
}

/// Correlate an async `start_download` completion against `current.submit_seq` so a late
/// response from an earlier form never clobbers or closes a newer request.
fn apply_submit_result(
    current: &mut NewDownloadState,
    submit_seq: u64,
    result: Result<u64, String>,
) -> SubmitOutcome {
    let matched_current = submit_seq == current.submit_seq;
    if matched_current {
        current.submitting = false;
    }
    match result {
        Ok(id) => SubmitOutcome::Started {
            id,
            matched_current,
        },
        Err(err) => {
            if matched_current {
                current.submit_error = Some(err);
                SubmitOutcome::Failed
            } else {
                SubmitOutcome::Stale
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
        if !self.waker_installed {
            self.sender.set_waker(app.waker());
            self.waker_installed = true;
        }
        self.in_update = true;

        // Cold-start responsiveness: on interactive launch (`!silent_start`), open `Window::MAIN`
        // on the very first update BEFORE initializing OS Tray / GlobalShortcuts (which can block
        // 50-300ms on Linux D-Bus / XDG Portal), deferring tray/shortcuts to the next wake.
        if !self.initial_main_opened {
            self.initial_main_opened = true;
            if self.silent_start {
                self.init_desktop_integrations(app);
                if self.tray.is_none() {
                    self.pending_open_main = true;
                }
            } else {
                self.pending_open_main = true;
                self.deferred_desktop_init = true;
            }
        } else if std::mem::take(&mut self.deferred_desktop_init) {
            self.init_desktop_integrations(app);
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

        // Detect user closing the Main window while a modal dialog was open so reopening
        // never leaves an invisible `active_dialog` blocking main-window keyboard shortcuts.
        let main_is_open = app.windows().contains(&Window::MAIN);
        if self.main_window_open && !main_is_open && !self.pending_open_main {
            self.close_dialog();
        }
        self.main_window_open = main_is_open;

        // Detect user closing any New Download window (e.g. via OS × button):
        // cancel its pending debounced probe and drop its per-window state.
        let open_windows = app.windows();
        let closed_dialog_ids: Vec<u64> = self
            .new_downloads
            .keys()
            .copied()
            .filter(|id| {
                !open_windows.contains(&window_new_download(*id))
                    && !self.pending_open_new_downloads.contains(id)
            })
            .collect();
        for dialog_id in closed_dialog_ids {
            if let Some(mut st) = self.new_downloads.remove(&dialog_id) {
                st.cancel_pending_probe();
            }
            self.new_download_windows
                .remove(&window_new_download(dialog_id));
        }
        if self.new_downloads.is_empty() {
            self.new_download_cascade_slot = 0;
        }

        // Detect user closing the Details window via OS × button and clear stale state.
        let det_win = window_details();
        let det_is_open = open_windows.contains(&det_win);
        if self.details_window_open && !det_is_open && self.pending_open_details.is_none() {
            self.details = None;
            self.details_window_open = false;
        } else {
            self.details_window_open = det_is_open;
        }

        // Drain async/core channel
        self.drain_messages();

        // Fire debounced probes across all open New Download windows
        let now = Instant::now();
        let due_probes: Vec<u64> = self
            .new_downloads
            .iter()
            .filter_map(|(&dialog_id, st)| {
                st.probe_due_at
                    .is_some_and(|due| now >= due)
                    .then_some(dialog_id)
            })
            .collect();
        for dialog_id in due_probes {
            self.spawn_probe(dialog_id);
        }

        // Periodic 1s speed decay tick when downloads are active
        self.maybe_tick_speed_decay();

        // Apply queued window/app operations
        if std::mem::take(&mut self.pending_quit) {
            self.in_update = false;
            self.app_update.cleanup_staging_if_ready();
            let _ = self.ledger.flush();
            log::logger().flush();
            app.quit();
            return;
        }

        if std::mem::take(&mut self.pending_open_main) {
            desktop::activate_app();
            if app.windows().contains(&Window::MAIN) {
                app.focus_window_with_token(Window::MAIN, focus_token.as_deref());
            } else {
                self.close_dialog();
                app.open_window(Window::MAIN, main_window_options(self.lang));
                if self.main_opened_once {
                    self.reload_downloads_from_ledger();
                } else {
                    self.main_opened_once = true;
                }
            }
            self.main_window_open = true;
        }

        let to_open = std::mem::take(&mut self.pending_open_new_downloads);
        if !to_open.is_empty() {
            desktop::activate_app();
            let title = self.s().new_download.title;
            for dialog_id in to_open {
                if !self.new_downloads.contains_key(&dialog_id) {
                    continue;
                }
                let w = window_new_download(dialog_id);
                if app.windows().contains(&w) {
                    app.focus_window(w);
                } else {
                    app.open_window(w, new_download_window_options(title));
                    app.focus_window(w);
                }
            }
        }

        let to_close = std::mem::take(&mut self.pending_close_new_downloads);
        for dialog_id in to_close {
            if let Some(mut st) = self.new_downloads.remove(&dialog_id) {
                st.cancel_pending_probe();
            }
            let w = window_new_download(dialog_id);
            self.new_download_windows.remove(&w);
            app.close_window(w);
        }
        if self.new_downloads.is_empty() {
            self.new_download_cascade_slot = 0;
        }

        if let Some(id) = self.pending_open_details.take() {
            let w = window_details();
            if app.windows().contains(&w) {
                app.focus_window(w);
            } else {
                // Always start a newly opened details window cleanly on Overview
                // so last_applied_height matches the real OS window size.
                self.details = Some(DetailsWindowState::new(id));
                let title = self
                    .download_by_id(id)
                    .map(|d| d.file_name.as_str())
                    .filter(|n| !n.is_empty())
                    .unwrap_or(self.s().properties.title);
                app.open_window(w, details_window_options(title, DETAILS_HEIGHT_OVERVIEW));
            }
            self.details_window_open = true;
        }

        if std::mem::take(&mut self.pending_close_details) {
            self.details = None;
            self.details_window_open = false;
            app.close_window(window_details());
        }

        // If desktop integrations are deferred from initial window open, wake once right after
        // the main window has been created so Tray & GlobalShortcuts register immediately.
        if self.deferred_desktop_init {
            self.sender.wake();
        }

        // If no tray is available and every window closed, quit cleanly.
        let any_window_open =
            self.main_window_open || !self.new_downloads.is_empty() || self.details_window_open;
        if self.tray_initialized
            && self.tray.is_none()
            && self.initial_main_opened
            && !any_window_open
            && app.windows().is_empty()
        {
            self.app_update.cleanup_staging_if_ready();
            let _ = self.ledger.flush();
            log::logger().flush();
            app.quit();
        }
        self.in_update = false;
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        let win = ui.window();
        if win == Window::MAIN {
            crate::ui::main_window::render(self, ui);
        } else if let Some(&dialog_id) = self.new_download_windows.get(&win) {
            crate::ui::new_download::render(self, ui, dialog_id);
        } else if win == window_details() {
            crate::ui::details::render(self, ui);
        }
    }
}

impl Drop for PdmApp {
    fn drop(&mut self) {
        self.app_update.cleanup_staging_if_ready();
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

    fn sample_update_info(has_update: bool, with_recommended: bool) -> UpdateInfo {
        let assets = if with_recommended {
            vec![pdm_core::update::AssetInfo {
                name: "proxydownloadmanager-linux-amd64.tar.gz".into(),
                url: "https://github.com/example/releases/download/v0.25.0/pdm.tar.gz".into(),
                recommended: true,
            }]
        } else {
            vec![pdm_core::update::AssetInfo {
                name: "source.zip".into(),
                url: "https://github.com/example/releases/download/v0.25.0/source.zip".into(),
                recommended: false,
            }]
        };
        UpdateInfo {
            has_update,
            current_version: "0.24.4".into(),
            latest_version: "0.25.0".into(),
            release_notes: "Highlights".into(),
            release_url: "https://github.com/example/releases/tag/v0.25.0".into(),
            assets,
        }
    }

    fn dummy_staged_update() -> crate::self_update::StagedUpdate {
        crate::self_update::StagedUpdate {
            payload: crate::self_update::StagedPayload::Binary {
                current_exe: std::path::PathBuf::from("/nonexistent/cur"),
                staged_binary: std::path::PathBuf::from("/nonexistent/new"),
                expected_magic: b"\x7fELF",
                cleanup_dir: None,
            },
        }
    }

    #[test]
    fn update_choose_direct_vs_proxy_from_available() {
        let mut st = AppUpdateState::Idle;
        assert!(st.begin_check(true));
        st.apply_check_result(
            true,
            "Tokyo-SOCKS5".into(),
            Ok(sample_update_info(true, true)),
        );
        assert!(matches!(
            &st,
            AppUpdateState::Available { proxy_name, .. } if proxy_name == "Tokyo-SOCKS5"
        ));

        // User picks Direct download from dropdown (explicit empty proxy_name)
        let (url, name, via) = st.begin_download(Some(String::new())).unwrap();
        assert!(url.ends_with("pdm.tar.gz"));
        assert_eq!(name, "proxydownloadmanager-linux-amd64.tar.gz");
        assert_eq!(via, "");
        assert!(matches!(
            &st,
            AppUpdateState::Downloading { proxy_name, percent: 0, .. } if proxy_name.is_empty()
        ));

        // Progress updates and reaches 50%, then 100%
        st.apply_download_progress(3_750_000, 7_500_000);
        assert!(matches!(
            &st,
            AppUpdateState::Downloading { percent: 50, .. }
        ));
        st.apply_download_progress(8_000_000, 7_500_000);
        assert!(matches!(
            &st,
            AppUpdateState::Downloading { percent: 100, .. }
        ));
    }

    #[test]
    fn update_retry_switches_from_direct_to_proxy_and_stages_ready() {
        let mut st = AppUpdateState::Available {
            info: sample_update_info(true, true),
            proxy_name: String::new(),
        };
        // Start via Direct
        let (_, _, via1) = st.begin_download(Some(String::new())).unwrap();
        assert_eq!(via1, "");

        // Direct download fails (e.g. GitHub blocked)
        st.apply_stage_result(Err("connection reset".into()));
        assert!(matches!(
            &st,
            AppUpdateState::Failed {
                info: Some(_),
                proxy_name,
                error,
            } if proxy_name.is_empty() && error == "connection reset"
        ));

        // User clicks [Retry] pill and switches to Tokyo-SOCKS5
        let (_, _, via2) = st.begin_download(Some("Tokyo-SOCKS5".into())).unwrap();
        assert_eq!(via2, "Tokyo-SOCKS5");
        assert!(matches!(
            &st,
            AppUpdateState::Downloading { proxy_name, .. } if proxy_name == "Tokyo-SOCKS5"
        ));

        // Download succeeds -> Ready (preserves proxy_name)
        st.apply_stage_result(Ok(dummy_staged_update()));
        assert!(matches!(
            &st,
            AppUpdateState::Ready { proxy_name, .. } if proxy_name == "Tokyo-SOCKS5"
        ));
        assert_eq!(st.active_proxy_name(), Some("Tokyo-SOCKS5"));
        // Cannot start another check or download once Ready
        assert!(!st.begin_check(false));
        assert_eq!(st.begin_download(Some(String::new())), Err(None));
    }

    #[test]
    fn update_silent_vs_manual_check_error_handling() {
        // Silent check error from Idle quietly returns to Idle (no red error pill)
        let mut st = AppUpdateState::Idle;
        assert!(st.begin_check(true));
        assert!(matches!(st, AppUpdateState::Checking { silent: true }));
        st.apply_check_result(true, String::new(), Err("network offline".into()));
        assert!(matches!(st, AppUpdateState::Idle));

        // Manual check error surfaces Failed { info: None } for About dialog
        assert!(st.begin_check(false));
        assert!(matches!(st, AppUpdateState::Checking { silent: false }));
        st.apply_check_result(false, "US-HTTP".into(), Err("403 rate limited".into()));
        assert!(matches!(
            &st,
            AppUpdateState::Failed {
                info: None,
                proxy_name,
                error,
            } if proxy_name == "US-HTTP" && error == "403 rate limited"
        ));

        // Silent check failure while already Available must NOT clobber Available
        let mut avail = AppUpdateState::Available {
            info: sample_update_info(true, true),
            proxy_name: "Tokyo-SOCKS5".into(),
        };
        assert!(avail.begin_check(true));
        avail.apply_check_result(true, "Tokyo-SOCKS5".into(), Err("timeout".into()));
        assert!(matches!(avail, AppUpdateState::Available { .. }));
    }

    #[test]
    fn update_download_without_recommended_asset_returns_release_url() {
        let mut st = AppUpdateState::Available {
            info: sample_update_info(true, false),
            proxy_name: String::new(),
        };
        assert_eq!(
            st.begin_download(Some("Tokyo-SOCKS5".into())),
            Err(Some(
                "https://github.com/example/releases/tag/v0.25.0".into()
            ))
        );
        // State stays Available
        assert!(matches!(st, AppUpdateState::Available { .. }));
    }

    #[test]
    fn update_cleanup_staging_if_ready_removes_staged_file_on_quit() {
        let tmp =
            std::env::temp_dir().join(format!("pdm_update_cleanup_quit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let staged_file = tmp.join(".proxydm-update-staged.download");
        std::fs::write(&staged_file, b"payload").unwrap();
        assert!(staged_file.exists());

        let mut st = AppUpdateState::Ready {
            info: sample_update_info(true, true),
            proxy_name: String::new(),
            staged: crate::self_update::StagedUpdate {
                payload: crate::self_update::StagedPayload::Binary {
                    current_exe: tmp.join("app"),
                    staged_binary: staged_file.clone(),
                    expected_magic: b"\x7fELF",
                    cleanup_dir: None,
                },
            },
        };
        st.cleanup_staging_if_ready();
        assert!(matches!(st, AppUpdateState::Idle));
        assert!(!staged_file.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dual_browser_requests_open_independent_cascaded_windows_and_deduplicate_request_ids() {
        let settings = Settings::default();
        let mut dialogs = HashMap::new();
        let mut window_map = HashMap::new();
        let mut next_dialog_id = 1u64;
        let mut cascade_slot = 0u64;
        let mut seen = HashSet::new();
        let mut seen_order = VecDeque::new();
        let mut next_seq = 0u64;

        let req1 = PendingDownloadRequest {
            request_id: "req-1".into(),
            url: "https://cdn.example/video.mp4".into(),
            filename: "video.mp4".into(),
            ..Default::default()
        };
        let req2 = PendingDownloadRequest {
            request_id: "req-2".into(),
            url: "https://cdn.example/audio.m4a".into(),
            filename: "audio.m4a".into(),
            ..Default::default()
        };

        // Request #1 opens its own window at cascade offset 0 with topmost pulse
        let id1 = open_independent_new_download_request(
            &mut dialogs,
            &mut window_map,
            &mut next_dialog_id,
            &mut cascade_slot,
            &mut seen,
            &mut seen_order,
            &mut next_seq,
            &settings,
            req1.clone(),
        )
        .expect("req1 opens dialog");
        assert_eq!(dialogs[&id1].url, "https://cdn.example/video.mp4");
        assert_eq!(dialogs[&id1].cascade_offset_px, 0.0);
        assert!(dialogs[&id1].topmost_until.is_some());

        // Request #2 opens a SECOND independent window simultaneously (IDM style), cascaded by 28px
        let id2 = open_independent_new_download_request(
            &mut dialogs,
            &mut window_map,
            &mut next_dialog_id,
            &mut cascade_slot,
            &mut seen,
            &mut seen_order,
            &mut next_seq,
            &settings,
            req2,
        )
        .expect("req2 opens independent dialog");
        assert_ne!(id1, id2);
        assert_ne!(window_new_download(id1), window_new_download(id2));
        assert_eq!(dialogs.len(), 2);
        assert_eq!(window_map.len(), 2);
        assert_eq!(dialogs[&id1].url, "https://cdn.example/video.mp4");
        assert_eq!(dialogs[&id2].url, "https://cdn.example/audio.m4a");
        assert_eq!(dialogs[&id2].cascade_offset_px, NEW_DOWNLOAD_CASCADE_STEP);
        assert!(dialogs[&id2].topmost_until.is_some());

        // Duplicate request_id #1 is ignored without spawning a 3rd window
        assert!(open_independent_new_download_request(
            &mut dialogs,
            &mut window_map,
            &mut next_dialog_id,
            &mut cascade_slot,
            &mut seen,
            &mut seen_order,
            &mut next_seq,
            &settings,
            req1,
        )
        .is_none());
        assert_eq!(dialogs.len(), 2);

        // Window options default to focused + always_on_top for immediate foregrounding
        let opts = new_download_window_options("New Download");
        assert!(opts.always_on_top);
        assert!(opts.focused);
    }

    #[test]
    fn stale_submit_result_does_not_close_or_clobber_newer_new_download_form() {
        let settings = Settings::default();
        let mut current = NewDownloadState::new(&settings);
        current.submit_seq = 2;
        current.url = "https://cdn.example/second.zip".into();
        current.submitting = false;

        // Late Ok(id=42) from seq 1 must report matched_current=false
        assert_eq!(
            apply_submit_result(&mut current, 1, Ok(42)),
            SubmitOutcome::Started {
                id: 42,
                matched_current: false,
            }
        );
        assert!(current.submit_error.is_none());

        // Late Err from seq 1 must NOT overwrite seq 2's submit_error
        assert_eq!(
            apply_submit_result(&mut current, 1, Err("old timeout".into())),
            SubmitOutcome::Stale
        );
        assert!(current.submit_error.is_none());

        // Matching seq 2 Ok clears submitting and signals matched_current=true
        current.submitting = true;
        assert_eq!(
            apply_submit_result(&mut current, 2, Ok(43)),
            SubmitOutcome::Started {
                id: 43,
                matched_current: true,
            }
        );
        assert!(!current.submitting);
    }

    #[test]
    fn cancel_pending_probe_stops_debounced_probe_on_close() {
        let mut st = NewDownloadState::new(&Settings::default());
        st.apply_url("https://example.com/archive.tar.gz".into());
        assert!(st.probe_due_at.is_some());
        let old_seq = st.probe_seq;
        st.cancel_pending_probe();
        assert!(st.probe_due_at.is_none());
        assert!(!st.probing);
        assert_ne!(st.probe_seq, old_seq);
    }

    #[test]
    fn apply_request_deduplicates_headers_case_insensitively() {
        let mut st = NewDownloadState::new(&Settings::default());
        let mut hdrs = HashMap::new();
        hdrs.insert("cookie".into(), "session=1".into());
        hdrs.insert("referer".into(), "https://orig.example/".into());
        hdrs.insert("user-agent".into(), "CustomUA/1.0".into());
        st.apply_request(PendingDownloadRequest {
            url: "https://cdn.example/file.zip".into(),
            cookies: "session=dup".into(),
            referrer: "https://dup.example/".into(),
            user_agent: "DupUA/2.0".into(),
            headers: hdrs,
            ..Default::default()
        });
        let map = st.headers_map();
        assert_eq!(map.len(), 3, "lowercase headers must not be duplicated");
        assert_eq!(map.get("cookie").map(String::as_str), Some("session=1"));
        assert_eq!(
            map.get("referer").map(String::as_str),
            Some("https://orig.example/")
        );
        assert_eq!(
            map.get("user-agent").map(String::as_str),
            Some("CustomUA/1.0")
        );
    }

    #[test]
    fn apply_url_clears_stale_auto_filled_filename_and_handles_whitespace() {
        let mut st = NewDownloadState::new(&Settings::default());
        st.apply_url("  https://example.com/first.zip\n".into());
        assert_eq!(st.filename, "first.zip");
        assert!(st.auto_filled);
        assert!(st.probe_due_at.is_some());
        let (_, _, probe_url, _, _) = st.begin_probe();
        assert_eq!(probe_url, "https://example.com/first.zip");

        // Changing to an extension-less URL clears stale auto-filled filename
        st.apply_url("https://example.com/download?id=99".into());
        assert_eq!(st.filename, "");

        // Manual filename is preserved when changing URL
        st.filename = "custom.bin".into();
        st.auto_filled = false;
        st.apply_url("https://example.com/other.tar.gz".into());
        assert_eq!(st.filename, "custom.bin");
    }

    #[test]
    fn new_download_state_ignores_dangling_default_proxy() {
        let settings = Settings {
            default_proxy: "DeletedProxy".into(),
            ..Settings::default()
        };
        let st = NewDownloadState::new(&settings);
        assert!(st.proxy_name.is_empty());
    }

    #[test]
    fn details_switch_to_resets_transient_copy_and_paste_state() {
        let mut det = DetailsWindowState::new(1);
        det.url_copied_until = Some(Instant::now() + Duration::from_secs(1));
        det.headers_paste_open = true;
        det.headers_paste_buf = "Cookie: a=1".into();
        det.switch_to(2);
        assert_eq!(det.download_id, 2);
        assert!(det.url_copied_until.is_none());
        assert!(!det.headers_paste_open);
        assert!(det.headers_paste_buf.is_empty());
    }

    #[test]
    fn seen_request_ids_evicts_oldest_past_cap() {
        let settings = Settings::default();
        let mut dialogs = HashMap::new();
        let mut window_map = HashMap::new();
        let mut next_dialog_id = 1u64;
        let mut cascade_slot = 0u64;
        let mut seen = HashSet::new();
        let mut seen_order = VecDeque::new();
        let mut next_seq = 0u64;

        for i in 0..(MAX_SEEN_REQUEST_IDS + 5) {
            let req = PendingDownloadRequest {
                request_id: format!("req-{i}"),
                url: format!("https://example.com/{i}.bin"),
                ..Default::default()
            };
            let id = open_independent_new_download_request(
                &mut dialogs,
                &mut window_map,
                &mut next_dialog_id,
                &mut cascade_slot,
                &mut seen,
                &mut seen_order,
                &mut next_seq,
                &settings,
                req,
            )
            .expect("request opens dialog");
            dialogs.remove(&id);
            window_map.remove(&window_new_download(id));
        }
        assert_eq!(seen.len(), MAX_SEEN_REQUEST_IDS);
        assert_eq!(seen_order.len(), MAX_SEEN_REQUEST_IDS);
        assert!(!seen.contains("req-0"));
        assert!(seen.contains(&format!("req-{}", MAX_SEEN_REQUEST_IDS + 4)));
    }

    #[test]
    fn browser_request_with_deleted_proxy_falls_back_to_valid_default() {
        let mut settings = Settings {
            default_proxy: "ValidProxy".into(),
            ..Settings::default()
        };
        settings.proxies.insert(
            "ValidProxy".into(),
            pdm_core::types::ProxyConfig {
                protocol: ProxyProtocol::Socks5,
                host: "127.0.0.1".into(),
                port: 1080,
                username: String::new(),
                password: String::new(),
            },
        );
        let mut dialogs = HashMap::new();
        let mut window_map = HashMap::new();
        let mut next_dialog_id = 1u64;
        let mut cascade_slot = 0u64;
        let mut seen = HashSet::new();
        let mut seen_order = VecDeque::new();
        let mut next_seq = 0u64;

        let req = PendingDownloadRequest {
            request_id: "req-dangling".into(),
            url: "https://example.com/a.zip".into(),
            proxy_name: "DeletedProxy".into(),
            ..Default::default()
        };
        let id = open_independent_new_download_request(
            &mut dialogs,
            &mut window_map,
            &mut next_dialog_id,
            &mut cascade_slot,
            &mut seen,
            &mut seen_order,
            &mut next_seq,
            &settings,
            req,
        )
        .expect("request opens dialog");
        assert_eq!(dialogs[&id].proxy_name, "ValidProxy");
        assert!(!dialogs[&id].proxy_touched);
    }

    #[test]
    fn probe_sorts_hls_variants_descending_and_supports_uppercase_http() {
        let mut st = NewDownloadState::new(&Settings::default());
        st.apply_url("HTTPS://example.com/master.m3u8".into());
        assert!(st.probe_due_at.is_some());
        let (seq, key, _, _, _) = st.begin_probe();
        let mut info = sample_probe("master.m3u8");
        info.is_hls = true;
        info.hls_variants = vec![
            pdm_core::types::HlsVariantInfo {
                uri: "low.m3u8".into(),
                bandwidth: 1_000_000,
                resolution: "640x360".into(),
                codecs: String::new(),
            },
            pdm_core::types::HlsVariantInfo {
                uri: "high.m3u8".into(),
                bandwidth: 8_000_000,
                resolution: "1920x1080".into(),
                codecs: String::new(),
            },
        ];
        st.on_probe_result(seq, key, Ok(info));
        let variants = &st.probe.as_ref().unwrap().hls_variants;
        assert_eq!(variants[0].uri, "high.m3u8");
        assert_eq!(variants[1].uri, "low.m3u8");
    }

    #[test]
    fn filter_cache_skips_recompute_on_progress_ticks_and_skips_counts_on_search() {
        let mut downloads: Vec<DownloadItem> = (0..200)
            .map(|i| DownloadItem {
                id: i + 1,
                file_name: format!("file-{i}.zip"),
                url: format!("https://example.com/file-{i}.zip"),
                total_size: 10_000,
                downloaded: 0,
                status: if i == 0 {
                    DownloadStatus::Connecting
                } else {
                    DownloadStatus::Completed
                },
                ..Default::default()
            })
            .collect();

        let mut cache = MainWindowFilterCache::default();
        let mut counts_rev = 1u64;
        let mut filter_rev = 1u64;

        let (counts, _, _, dirty) = cache.refresh(
            &downloads,
            counts_rev,
            filter_rev,
            StatusFilter::All,
            TypeFilter::All,
            "",
        );
        assert!(dirty);
        assert_eq!(counts.all, 200);
        assert_eq!(counts.active, 1);
        assert_eq!(cache.counts_recomputes, 1);
        assert_eq!(cache.list_recomputes, 1);

        // Simulate 100 progress ticks + intra-active phase transitions (Connecting -> Downloading -> Retrying -> Merging)
        for tick in 1..=100u64 {
            let prev_bucket = status_filter_bucket(&downloads[0].status);
            let ev = match tick {
                1 => CoreEvent::PhaseChanged {
                    id: 1,
                    phase: Phase::Downloading,
                },
                50 => CoreEvent::PhaseChanged {
                    id: 1,
                    phase: Phase::Retrying,
                },
                90 => CoreEvent::PhaseChanged {
                    id: 1,
                    phase: Phase::Merging,
                },
                _ => CoreEvent::DownloadProgress {
                    id: 1,
                    downloaded: tick * 100,
                    parts: vec![],
                    reset_to_single: false,
                },
            };
            assert!(apply_live_progress_to_item(&mut downloads[0], &ev));
            if status_filter_bucket(&downloads[0].status) != prev_bucket {
                counts_rev += 1;
                filter_rev += 1;
            }
            let (_, _, _, tick_dirty) = cache.refresh(
                &downloads,
                counts_rev,
                filter_rev,
                StatusFilter::All,
                TypeFilter::All,
                "",
            );
            assert!(
                !tick_dirty,
                "progress/phase ticks must not dirty filter cache"
            );
        }
        assert_eq!(cache.counts_recomputes, 1);
        assert_eq!(cache.list_recomputes, 1);

        // Typing a search query recomputes ONLY the filtered list, NOT filter_counts()
        let (_, indices, _, search_dirty) = cache.refresh(
            &downloads,
            counts_rev,
            filter_rev,
            StatusFilter::All,
            TypeFilter::All,
            "file-42",
        );
        assert!(search_dirty);
        assert_eq!(indices, &[42]);
        assert_eq!(
            cache.counts_recomputes, 1,
            "search query must not recompute filter_counts"
        );
        assert_eq!(cache.list_recomputes, 2);
    }

    #[test]
    fn coalesce_ui_msgs_collapses_progress_bursts_and_preserves_lifecycle_order() {
        let raw = vec![
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: 100,
                parts: vec![50, 50],
                reset_to_single: false,
            }),
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 2,
                downloaded: 200,
                parts: vec![200],
                reset_to_single: false,
            }),
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: 300,
                parts: vec![300],
                reset_to_single: true,
            }),
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: 450,
                parts: vec![450],
                reset_to_single: false,
            }),
            UiMsg::Core(CoreEvent::DownloadPaused(1)),
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: 500,
                parts: vec![500],
                reset_to_single: false,
            }),
            UiMsg::UpdateDownloadProgress {
                downloaded: 64_000,
                total: 1_000_000,
            },
            UiMsg::UpdateDownloadProgress {
                downloaded: 512_000,
                total: 1_000_000,
            },
        ];

        let coalesced = coalesce_ui_msgs(raw);
        assert_eq!(coalesced.len(), 5);
        assert!(matches!(
            &coalesced[0],
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: 450,
                reset_to_single: true,
                ..
            })
        ));
        assert!(matches!(
            &coalesced[1],
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 2,
                downloaded: 200,
                ..
            })
        ));
        assert!(matches!(
            &coalesced[2],
            UiMsg::Core(CoreEvent::DownloadPaused(1))
        ));
        assert!(matches!(
            &coalesced[3],
            UiMsg::Core(CoreEvent::DownloadProgress {
                id: 1,
                downloaded: 500,
                ..
            })
        ));
        assert!(matches!(
            &coalesced[4],
            UiMsg::UpdateDownloadProgress {
                downloaded: 512_000,
                total: 1_000_000
            }
        ));
    }

    #[test]
    fn details_window_caches_segments_rc_across_unchanged_frames() {
        let mut det = DetailsWindowState::new(1);
        let mut item = DownloadItem {
            id: 1,
            total_size: 1000,
            downloaded: 400,
            status: DownloadStatus::Downloading,
            parts: vec![pdm_core::types::DownloadPart {
                index: 0,
                start: 0,
                end: 1000,
                downloaded: 400,
                temp_path: String::new(),
                status: pdm_core::types::PartStatus::Downloading,
                retries: 0,
            }],
            ..Default::default()
        };

        let s1 = det.cached_segments(&item, 1);
        let s2 = det.cached_segments(&item, 1);
        assert!(
            Rc::ptr_eq(&s1, &s2),
            "unchanged item must reuse cached Rc<Vec<ConnectionSegment>>"
        );
        assert_eq!(s1[0].percent, 40);

        item.downloaded = 750;
        item.parts[0].downloaded = 750;
        let s3 = det.cached_segments(&item, 1);
        assert!(!Rc::ptr_eq(&s1, &s3));
        assert_eq!(s3[0].percent, 75);
    }
}
