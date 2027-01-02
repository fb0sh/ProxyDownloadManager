mod en;
mod zh;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Zh,
}

impl Lang {
    pub fn from_code(code: &str) -> Self {
        if code.eq_ignore_ascii_case("zh") || code.to_ascii_lowercase().starts_with("zh-") {
            Self::Zh
        } else {
            Self::En
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Zh => "zh",
        }
    }
}

pub fn strings(lang: Lang) -> &'static Strings {
    match lang {
        Lang::En => &en::EN,
        Lang::Zh => &zh::ZH,
    }
}

pub struct Strings {
    pub toolbar: ToolbarStrings,
    pub sidebar: SidebarStrings,
    pub rate_limit: RateLimitStrings,
    pub download_row: DownloadRowStrings,
    pub status: StatusStrings,
    pub download_table: DownloadTableStrings,
    pub properties: PropertiesStrings,
    pub settings: SettingsStrings,
    pub new_download: NewDownloadStrings,
    pub log: LogStrings,
    pub delete: DeleteStrings,
    pub about: AboutStrings,
    pub download_error: DownloadErrorStrings,
    pub notification: NotificationStrings,
    pub extension: ExtensionStrings,
    pub headers: HeadersStrings,
}

pub struct ToolbarStrings {
    pub new: &'static str,
    pub resume: &'static str,
    pub stop: &'static str,
    pub delete: &'static str,
    pub redownload: &'static str,
    pub log: &'static str,
    pub settings: &'static str,
    pub about: &'static str,
    pub extension: &'static str,
    pub quit: &'static str,
    pub tray_show: &'static str,
}

pub struct SidebarStrings {
    pub all: &'static str,
    pub downloading: &'static str,
    pub completed: &'static str,
    pub incomplete: &'static str,
    pub search: &'static str,
    pub type_all: &'static str,
    pub type_archive: &'static str,
    pub type_video: &'static str,
    pub type_audio: &'static str,
    pub type_document: &'static str,
    pub type_other: &'static str,
    pub filter: &'static str,
}

pub struct RateLimitStrings {
    pub unlimited: &'static str,
    pub task_unlimited_under_global: &'static str,
}

pub struct DownloadRowStrings {
    pub open: &'static str,
    pub open_folder: &'static str,
    pub details: &'static str,
    pub speed: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub copy_url: &'static str,
}

pub struct StatusStrings {
    pub connecting: &'static str,
    pub retrying: &'static str,
    pub merging: &'static str,
    pub failed: &'static str,
    pub downloading: &'static str,
    pub paused: &'static str,
    pub completed: &'static str,
    pub queued: &'static str,
    pub ws_offline: &'static str,
}

pub struct DownloadTableStrings {
    pub loading: &'static str,
    pub empty: &'static str,
    pub no_match: &'static str,
    pub file_name: &'static str,
    pub size: &'static str,
    pub status: &'static str,
    pub speed: &'static str,
    pub remain: &'static str,
    pub proxy: &'static str,
}

pub struct PropertiesStrings {
    pub title: &'static str,
    pub size: &'static str,
    pub downloaded: &'static str,
    pub status: &'static str,
    pub proxy: &'static str,
    pub yes: &'static str,
    pub no: &'static str,
    pub unknown: &'static str,
    pub speed_limit: &'static str,
    pub segments: &'static str,
    pub remain: &'static str,
    pub resume_short: &'static str,
    pub supported: &'static str,
    pub unsupported: &'static str,
    pub connection_progress: &'static str,
    pub auto_live: &'static str,
    pub copy: &'static str,
    pub copied: &'static str,
    pub no_selection: &'static str,
    pub close: &'static str,
    pub retry: &'static str,
    pub conn: &'static str,
    pub switching_proxy: &'static str,
    pub connections_locked: &'static str,
    pub control_failed: &'static str,
}

pub struct SettingsStrings {
    pub title: &'static str,
    pub download: &'static str,
    pub network: &'static str,
    pub app: &'static str,
    pub download_dir: &'static str,
    pub browse: &'static str,
    pub max_threads: &'static str,
    pub default_threads_hint: &'static str,
    pub max_active: &'static str,
    pub max_active_hint: &'static str,
    pub unlimited: &'static str,
    pub max_retries: &'static str,
    pub user_agent: &'static str,
    pub home_dir: &'static str,
    pub launch_startup: &'static str,
    pub silent_startup: &'static str,
    pub default_proxy: &'static str,
    pub none: &'static str,
    pub name: &'static str,
    pub r#type: &'static str,
    pub host: &'static str,
    pub port: &'static str,
    pub host_port: &'static str,
    pub remove: &'static str,
    pub edit: &'static str,
    pub test: &'static str,
    pub no_proxy: &'static str,
    pub add_proxy: &'static str,
    pub update_proxy: &'static str,
    pub cancel: &'static str,
    pub save: &'static str,
    pub language: &'static str,
    pub english: &'static str,
    pub chinese: &'static str,
    pub tls_skip: &'static str,
    pub shortcut_label: &'static str,
    pub shortcut_caption: &'static str,
    pub username: &'static str,
    pub password: &'static str,
    pub file_conflict: &'static str,
    pub conflict_rename: &'static str,
    pub conflict_overwrite: &'static str,
    pub conflict_ask: &'static str,
    pub conflict_skip: &'static str,
    pub global_rate: &'static str,
    pub invalid_rate_limit: &'static str,
    pub proxy_name_required: &'static str,
    pub proxy_name_exists: &'static str,
    pub proxy_host_required: &'static str,
    pub proxy_host_invalid: &'static str,
    pub proxy_port_invalid: &'static str,
    pub shortcut_invalid: &'static str,
}

pub struct NewDownloadStrings {
    pub title: &'static str,
    pub url: &'static str,
    pub filename: &'static str,
    pub auto_detect: &'static str,
    pub save_to: &'static str,
    pub proxy: &'static str,
    pub no_proxy: &'static str,
    pub connections: &'static str,
    pub cancel: &'static str,
    pub download: &'static str,
    pub starting: &'static str,
    pub later: &'static str,
    pub probing: &'static str,
    pub size: &'static str,
    pub r#type: &'static str,
    pub range: &'static str,
    pub final_url: &'static str,
    pub browse: &'static str,
    pub probe_idle: &'static str,
    pub probe_failed: &'static str,
    pub probe_failed_hint: &'static str,
    pub direct: &'static str,
    pub auto: &'static str,
    pub auto_suggested: &'static str,
    pub quality: &'static str,
    pub quality_auto: &'static str,
    pub html_trap_warning: &'static str,
    pub queued_badge: &'static str,
}

pub struct LogStrings {
    pub title: &'static str,
    pub entries: &'static str,
    pub refresh: &'static str,
    pub loading: &'static str,
    pub no_entries: &'static str,
}

pub struct DeleteStrings {
    pub title: &'static str,
    pub confirm: &'static str,
    pub confirm_multiple: &'static str,
    pub delete_file: &'static str,
    pub cancel: &'static str,
    pub delete: &'static str,
}

pub struct AboutStrings {
    pub title: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub tech_stack: &'static str,
    pub check_update: &'static str,
    pub checking: &'static str,
    pub up_to_date: &'static str,
    pub download_update: &'static str,
    pub update_and_restart: &'static str,
    pub updating: &'static str,
    pub status_update: &'static str,
    pub status_restart: &'static str,
    pub status_retry: &'static str,
    pub status_update_tip: &'static str,
    pub status_downloading_tip: &'static str,
    pub status_ready_tip: &'static str,
    pub update_direct: &'static str,
    pub update_proxy_default: &'static str,
    pub update_view_details: &'static str,
    pub update_menu_header: &'static str,
    pub update_retry_header: &'static str,
    pub update_failed: &'static str,
    pub release_page: &'static str,
    pub no_proxy: &'static str,
    pub update_check_failed: &'static str,
}

pub struct DownloadErrorStrings {
    pub failed: &'static str,
}

pub struct NotificationStrings {
    pub started: &'static str,
    pub completed: &'static str,
}

pub struct ExtensionStrings {
    pub edge_store_title: &'static str,
    pub edge_store_desc: &'static str,
    pub edge_store_open: &'static str,
    pub edge_store_copy: &'static str,
    pub open_folder: &'static str,
    pub copy: &'static str,
    pub copied: &'static str,
    pub not_found: &'static str,
    pub intro: &'static str,
    pub step1: &'static str,
    pub step2: &'static str,
    pub step3: &'static str,
    pub step4: &'static str,
    pub firefox: &'static str,
    pub ff_step1: &'static str,
    pub ff_step2: &'static str,
    pub ff_step3: &'static str,
    pub ff_note: &'static str,
}

pub struct HeadersStrings {
    pub tab_overview: &'static str,
    pub tab_advanced: &'static str,
    pub title: &'static str,
    pub name: &'static str,
    pub value: &'static str,
    pub add: &'static str,
    pub remove: &'static str,
    pub paste: &'static str,
    pub import: &'static str,
    pub paste_placeholder: &'static str,
    pub hint: &'static str,
    pub save_and_retry: &'static str,
    pub show: &'static str,
    pub hide: &'static str,
    pub sent_note: &'static str,
}
