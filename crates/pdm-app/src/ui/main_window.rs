use crate::app::{
    AboutDialogState, ActiveDialog, AppUpdateState, ExtensionDialogState, LogDialogState, PdmApp,
    SettingsDialogState, VERSION,
};
use crate::desktop;
use crate::model::format::{
    failure_text_ref, format_bytes, format_rate_limit, is_active_status, is_failed, status_label,
    BytesDisplay, RateLimitDisplay, SizeCellDisplay,
};
use crate::model::progress::overall_percent;
use crate::model::speed::eta_display;
use crate::model::url::{StatusFilter, TypeFilter};
use crate::ui::theme;
use cpui::{Align, IconName, Key, LineCap, Path, Shortcut, Side, StrokeStyle, Style, Ui};
use pdm_core::types::{DownloadItem, DownloadStatus};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::Duration;

const COL_CHECK_W: f32 = 30.0;
const COL_SIZE_W: f32 = 144.0;
const COL_STATUS_W: f32 = 176.0;
const COL_SPEED_W: f32 = 96.0;
const COL_REMAIN_W: f32 = 96.0;
const COL_PROXY_W: f32 = 104.0;
const ROW_SLOT_H: f32 = 37.0;

const GLOBAL_RATE_PRESETS: &[u64] = &[
    0,
    256 * 1024,
    1024 * 1024,
    5 * 1024 * 1024,
    10 * 1024 * 1024,
];

fn global_rate_options(current: u64, unlimited: &str) -> Vec<(u64, String)> {
    let mut vals = GLOBAL_RATE_PRESETS.to_vec();
    if !vals.contains(&current) {
        vals.push(current);
        vals.sort_unstable();
    }
    vals.into_iter()
        .map(|bps| (bps, format_rate_limit(bps, unlimited)))
        .collect()
}

#[derive(Debug)]
enum RowAction {
    Click {
        id: u64,
        shift: bool,
        command: bool,
    },
    ToggleCheck(u64),
    DoubleClick {
        id: u64,
        completed: bool,
        save_path: String,
    },
    Resume(u64),
    Pause(u64),
    OpenFile(String),
    OpenFolder(String),
    Redownload(u64),
    CopyUrl(String),
    Details(u64),
    Delete(u64),
}

pub fn render(app: &mut PdmApp, ui: &mut Ui<'_>) {
    let s = app.s();
    let counts = app.refresh_main_filter_cache();
    if counts.active > 0 && app.speed_tracker.has_pending_decay() {
        app.maybe_tick_speed_decay();
        if app.speed_tracker.has_pending_decay() {
            ui.request_repaint_after(Duration::from_secs(1));
        }
    }
    let _ = app.sorted_proxy_names();

    let total_bps = app.speed_tracker.total_bps();
    let mut has_downloading_selected = false;
    let mut has_paused_selected = false;
    if !app.selection.is_empty() {
        for &id in &app.selection.selected {
            if let Some(d) = app.download_by_id(id) {
                if is_active_status(&d.status) {
                    has_downloading_selected = true;
                } else if matches!(d.status, DownloadStatus::Paused) {
                    has_paused_selected = true;
                }
                if has_downloading_selected && has_paused_selected {
                    break;
                }
            }
        }
    }
    let has_deletable = !app.selection.is_empty();

    let mut open_new = false;
    let mut resume_selected = false;
    let mut pause_selected = false;
    let mut delete_selected = false;
    let mut toggle_select_all = false;
    let mut select_all_visible = false;
    let mut clear_selection = false;
    let mut open_log = false;
    let mut open_settings = false;
    let mut open_extension = false;
    let mut open_about = false;
    let mut quit_clicked = false;
    let mut new_global_rate: Option<u64> = None;
    let mut update_pill_action: Option<UpdatePillAction> = None;
    let mut search_resp: Option<cpui::Response> = None;

    let bar = ui.title_bar_insets();
    let left_inset = (bar.left - theme::ISLAND_MARGIN).max(12.0);

    // Winc window frame: 6px #E9EBEF margin on top/left/right, 26px status bar on bottom
    ui.container(
        Style::column()
            .w_fill()
            .h_fill()
            .bg(theme::FRAME_BG)
            .pt(theme::ISLAND_MARGIN)
            .px(theme::ISLAND_MARGIN),
    )
    .children(|ui| {
        // ── Winc Floating White Island Card (starts 6px from top, NO harsh outer border) ──
        ui.container(
            Style::column()
                .w_fill()
                .h_fill()
                .rounded(theme::RADIUS_ISLAND)
                .bg(theme::CARD_BG)
                .overflow_hidden(),
        )
        .children(|ui| {
            // ── 1. Winc Integrated Top Bar INSIDE the white island card (40px) ──
            // `.drag_window()` natively handles OS drag/snap, title-bar double-click
            // (maximize/restore on Windows/Linux, System Settings action on macOS),
            // and right-click system window menu — do NOT add a manual double-click
            // toggle here or it will fire twice in the same frame and snap back.
            ui.container(
                Style::row()
                    .w_fill()
                    .h(theme::TOP_BAR_H)
                    .items_center()
                    .pl(left_inset)
                    .pr(10)
                    .gap(8),
            )
            .drag_window()
            .children(|ui| {
                // App mark + title
                ui.icon(IconName::DownloadLine)
                    .size(15)
                    .text_color(theme::PRIMARY);
                ui.text("ProxyDownloadManager")
                    .text_size(12.5)
                    .font_semibold()
                    .text_color(theme::FG);

                // Subtle vertical separator
                ui.container(Style::row().w(1).h(14).mx(4).bg(theme::BORDER));

                // Winc-style top-bar segmented filter pills (26px)
                ui.segmented(&mut app.filter).small().children(|group| {
                    group
                        .item(StatusFilter::All, s.sidebar.all)
                        .badge(counts.all);
                    group
                        .item(StatusFilter::Downloading, s.sidebar.downloading)
                        .badge(counts.downloading);
                    group
                        .item(StatusFilter::Completed, s.sidebar.completed)
                        .badge(counts.completed);
                    group
                        .item(StatusFilter::Incomplete, s.sidebar.incomplete)
                        .badge(counts.incomplete);
                });

                ui.spacer();

                // Quiet Winc right-side utility icon buttons (hover pill + tooltip)
                if theme::winc_icon_btn(ui, IconName::FileText, s.toolbar.log, 26.0) {
                    open_log = true;
                }
                if theme::winc_icon_btn(ui, IconName::Globe, s.toolbar.extension, 26.0) {
                    open_extension = true;
                }
                if theme::winc_icon_btn(ui, IconName::Info, s.toolbar.about, 26.0) {
                    open_about = true;
                }
                if theme::winc_icon_btn(ui, IconName::Gear, s.toolbar.settings, 26.0) {
                    open_settings = true;
                }

                #[cfg(not(target_os = "macos"))]
                ui.container(Style::row().w(1).h(14).mx(2).bg(theme::BORDER));

                // Winc native-style window controls (— □ ×) inside the top-right of the card
                theme::winc_window_controls(ui, true);
            });

            // ── 2. Unified Action + Search Bar (all 26px small controls) ────
            ui.container(
                Style::row()
                    .w_fill()
                    .items_center()
                    .gap(4)
                    .px(12)
                    .pt(2)
                    .pb(9)
                    .border_b(1, theme::BORDER),
            )
            .children(|ui| {
                if ui
                    .button(s.toolbar.new)
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .clicked()
                {
                    open_new = true;
                }

                ui.container(Style::row().w(1).h(16).mx(4).bg(theme::BORDER));

                if ui
                    .button(s.toolbar.resume)
                    .ghost()
                    .small()
                    .icon(IconName::Play)
                    .disabled(!has_paused_selected)
                    .clicked()
                {
                    resume_selected = true;
                }
                if ui
                    .button(s.download_row.pause)
                    .ghost()
                    .small()
                    .icon(IconName::Pause)
                    .disabled(!has_downloading_selected)
                    .clicked()
                {
                    pause_selected = true;
                }
                if ui
                    .button(s.toolbar.delete)
                    .ghost()
                    .small()
                    .icon(IconName::Trash)
                    .disabled(!has_deletable)
                    .clicked()
                {
                    delete_selected = true;
                }

                ui.container(Style::row().w(1).h(16).mx(4).bg(theme::BORDER));

                // Global rate limit selector (zero-alloc on preset values; includes custom Settings values)
                ui.container(Style::row().items_center().gap(5))
                    .children(|ui| {
                        ui.icon(IconName::Timer)
                            .size(13)
                            .text_color(theme::MUTED_FG);
                        let mut rate = app.settings.global_rate_limit;
                        let changed = if GLOBAL_RATE_PRESETS.contains(&rate) {
                            let preset_opts = [
                                (0u64, s.rate_limit.unlimited),
                                (256 * 1024, "256 KB/s"),
                                (1024 * 1024, "1 MB/s"),
                                (5 * 1024 * 1024, "5 MB/s"),
                                (10 * 1024 * 1024, "10 MB/s"),
                            ];
                            ui.select(&mut rate, &preset_opts).small().w(108).changed()
                        } else {
                            let rate_options = global_rate_options(rate, s.rate_limit.unlimited);
                            ui.select(&mut rate, &rate_options).small().w(108).changed()
                        };
                        if changed {
                            new_global_rate = Some(rate);
                        }
                    });

                ui.spacer();

                search_resp = Some(
                    ui.text_input(&mut app.query)
                        .small()
                        .icon(IconName::Search)
                        .placeholder(s.sidebar.search)
                        .w(196)
                        .clearable()
                        .response(),
                );

                let type_label = type_filter_label(app.type_filter, s);
                let trigger = ui
                    .button(type_label)
                    .outline()
                    .small()
                    .icon(IconName::Filter)
                    .icon_end(IconName::ChevronDown)
                    .response();
                ui.dropdown_menu(&trigger).children(|ui| {
                    for kind in TypeFilter::ALL {
                        let lbl = type_filter_label(kind, s);
                        if ui.menu_item(lbl).clicked() {
                            app.type_filter = kind;
                        }
                    }
                });
            });

            // ── 3. Download Table (Winc clean list with virtualized rounded inset rows) ─
            let filtered_len = app.filtered_indices().len();
            if filtered_len == 0 {
                let msg = if app.downloads.is_empty() {
                    s.download_table.empty
                } else {
                    s.download_table.no_match
                };
                ui.container(
                    Style::column()
                        .w_fill()
                        .h_fill()
                        .items_center()
                        .justify_center()
                        .p(32),
                )
                .children(|ui| {
                    ui.empty(msg).icon(IconName::DownloadLine);
                });
            } else {
                let mut row_action: Option<RowAction> = None;

                // Subtle Table Column Header (O(1) selection checks; `refresh_main_filter_cache`
                // guarantees `selection.selected` is a subset of `filtered_ids`).
                let mut all_checked = app.selection.all_selected(app.filtered_ids());
                let indeterminate = !all_checked && !app.selection.is_empty();
                ui.container(
                    Style::row()
                        .w_fill()
                        .h(30)
                        .items_center()
                        .px(12)
                        .border_b(1, theme::BORDER.alpha(0.75)),
                )
                .children(|ui| {
                    ui.container(Style::row().w(COL_CHECK_W).items_center())
                        .children(|ui| {
                            if ui
                                .checkbox(&mut all_checked, "")
                                .indeterminate(indeterminate)
                                .changed()
                            {
                                toggle_select_all = true;
                            }
                        });
                    ui.container(Style::row().w_fill().px(6)).children(|ui| {
                        ui.text(s.download_table.file_name)
                            .text_size(11)
                            .font_medium()
                            .text_color(theme::DIM_FG);
                    });
                    for (w, title) in [
                        (COL_SIZE_W, s.download_table.size),
                        (COL_STATUS_W, s.download_table.status),
                        (COL_SPEED_W, s.download_table.speed),
                        (COL_REMAIN_W, s.download_table.remain),
                        (COL_PROXY_W, s.download_table.proxy),
                    ] {
                        ui.container(Style::row().w(w).px(6)).children(|ui| {
                            ui.text(title)
                                .text_size(11)
                                .font_medium()
                                .text_color(theme::DIM_FG);
                        });
                    }
                });

                // Virtualized Table Rows: only visible rows are built, laid out, and painted
                // (O(visible) instead of O(N) on large download lists).
                let shift_held = ui.input().shift;
                let cmd_held = ui.input().command;
                let app_ro: &PdmApp = &*app;
                let indices = app_ro.filtered_indices();
                let ids = app_ro.filtered_ids();
                ui.list(indices.len())
                    .row_height(ROW_SLOT_H)
                    .style(Style::column().w_fill().h_fill().py(4))
                    .row_key(|row| ids[row])
                    .show(|ui, row| {
                        let Some(&idx) = indices.get(row) else {
                            return;
                        };
                        let Some(item) = app_ro.downloads.get(idx) else {
                            return;
                        };
                        let id = item.id;
                        let selected = app_ro.selection.contains(id);
                        let speed_info = app_ro.speed_tracker.speed(id);
                        let bitmap = app_ro.icon_cache.get(id);
                        if let Some(act) = render_download_row(
                            ui,
                            item,
                            selected,
                            speed_info.as_ref(),
                            bitmap,
                            shift_held,
                            cmd_held,
                            s,
                        ) {
                            row_action = Some(act);
                        }
                    });

                if let Some(act) = row_action {
                    match act {
                        RowAction::ToggleCheck(id) => app.selection.toggle(id),
                        RowAction::Click { id, shift, command } => {
                            app.click_visible_row(id, shift, command);
                        }
                        RowAction::DoubleClick {
                            id,
                            completed,
                            save_path,
                        } => {
                            if completed {
                                let _ = desktop::open_file(&save_path);
                            } else {
                                app.open_details_window(id);
                            }
                        }
                        RowAction::Resume(id) => app.spawn_resume(id),
                        RowAction::Pause(id) => app.spawn_pause(id),
                        RowAction::OpenFile(path) => {
                            let _ = desktop::open_file(&path);
                        }
                        RowAction::OpenFolder(path) => {
                            let _ = desktop::reveal_in_folder(&path);
                        }
                        RowAction::Redownload(id) => app.spawn_redownload(id, false),
                        RowAction::CopyUrl(url) => ui.copy_text(&url),
                        RowAction::Details(id) => app.open_details_window(id),
                        RowAction::Delete(id) => {
                            app.open_dialog(ActiveDialog::Delete { ids: vec![id] });
                        }
                    }
                }
            }
        });

        // ── 4. Winc Quiet Bottom Status Bar (26px directly on #E9EBEF frame) ──
        ui.container(
            Style::row()
                .w_fill()
                .h(theme::STATUS_BAR_H)
                .items_center()
                .px(8)
                .gap(14),
        )
        .children(|ui| {
            ui.text(format_args!(
                "{} {}  ·  {} {}",
                counts.all, s.sidebar.all, counts.downloading, s.sidebar.downloading
            ))
            .text_size(11)
            .tabular_nums(true)
            .text_color(theme::MUTED_FG);

            let (_, ws_resp) = ui
                .container(Style::row().items_center().gap(5))
                .children_with_response(|ui| {
                    let dot_color = if app.ws_listening {
                        theme::SUCCESS
                    } else {
                        theme::DANGER
                    };
                    ui.container(Style::row().w(6).h(6).rounded(3).bg(dot_color));
                    ui.text("127.0.0.1:18999")
                        .text_size(11)
                        .tabular_nums(true)
                        .text_color(if app.ws_listening {
                            theme::DIM_FG
                        } else {
                            theme::DANGER
                        });
                });
            if !app.ws_listening {
                ui.tooltip(&ws_resp, s.status.ws_offline);
            }

            ui.spacer();

            let default_proxy = if app.settings.default_proxy.is_empty() {
                s.new_download.direct
            } else {
                app.settings.default_proxy.as_str()
            };
            let (_, proxy_resp) = ui
                .container(
                    Style::row()
                        .items_center()
                        .gap(4)
                        .max_w(140)
                        .overflow_hidden(),
                )
                .children_with_response(|ui| {
                    ui.icon(IconName::Globe).size(11).text_color(theme::DIM_FG);
                    let txt = ui
                        .text(default_proxy)
                        .text_size(11)
                        .text_color(theme::MUTED_FG)
                        .truncate();
                    if default_proxy.len() > 16 {
                        txt.w(120);
                    }
                });
            if default_proxy.len() > 16 {
                ui.tooltip(&proxy_resp, default_proxy);
            }

            ui.container(Style::row().items_center().gap(4))
                .children(|ui| {
                    ui.icon(IconName::Timer).size(11).text_color(theme::DIM_FG);
                    ui.text(RateLimitDisplay(
                        app.settings.global_rate_limit,
                        s.rate_limit.unlimited,
                    ))
                    .text_size(11)
                    .tabular_nums(true)
                    .text_color(theme::MUTED_FG);
                });

            let speed_color = if total_bps > 0 {
                theme::PRIMARY
            } else {
                theme::DIM_FG
            };
            ui.text(format_args!(
                "↓ {}{}",
                BytesDisplay(total_bps),
                s.download_row.speed
            ))
            .text_size(11)
            .font_medium()
            .tabular_nums(true)
            .text_color(speed_color);

            // Winc-style status bar update pill:
            // [↓ 更新] -> click picker (Direct / Proxies / View details) -> [◯ 42%] -> [↻ 重启更新]
            if let Some(act) = render_status_update_pill(
                ui,
                &app.app_update,
                app.sorted_proxy_names_ref(),
                &app.settings.default_proxy,
                s,
            ) {
                update_pill_action = Some(act);
            }

            ui.text(format_args!("v{VERSION}"))
                .text_size(10.5)
                .tabular_nums(true)
                .text_color(theme::DIM_FG);

            if theme::winc_icon_btn(ui, IconName::LogOut, s.toolbar.quit, 20.0) {
                quit_clicked = true;
            }
        });
    });

    // Main-window keyboard shortcuts (only when no modal dialog is open and unclaimed by inputs)
    if app.active_dialog.is_none() {
        if ui.shortcut_pressed(Shortcut::command('n')) {
            open_new = true;
        }
        if ui.shortcut_pressed(Shortcut::command('f')) {
            if let Some(ref resp) = search_resp {
                ui.focus(resp);
            }
        }
        if ui.key_pressed(Key::SelectAll) {
            select_all_visible = true;
        }
        if (ui.key_pressed(Key::Delete) || ui.key_pressed(Key::Backspace)) && has_deletable {
            delete_selected = true;
        }
        if ui.key_pressed(Key::Escape) && has_deletable {
            clear_selection = true;
        }
    }

    if toggle_select_all {
        app.toggle_select_all_visible();
    }
    if select_all_visible {
        app.select_all_visible();
    }
    if clear_selection {
        app.selection.clear();
    }

    // Apply toolbar & status bar actions after layout borrow completes
    if let Some(act) = update_pill_action {
        match act {
            UpdatePillAction::StartDownload { proxy_name } => {
                app.start_update_download(Some(proxy_name));
            }
            UpdatePillAction::Restart => app.apply_ready_update_and_restart(),
            UpdatePillAction::OpenAbout => open_about = true,
        }
    }
    if let Some(bps) = new_global_rate {
        app.set_global_rate_limit(bps);
    }
    if open_new {
        app.open_new_download_window(None);
    }
    if resume_selected {
        let ids: Vec<u64> = app
            .selection
            .selected
            .iter()
            .copied()
            .filter(|&id| {
                app.download_by_id(id)
                    .is_some_and(|d| matches!(d.status, DownloadStatus::Paused))
            })
            .collect();
        for id in ids {
            app.spawn_resume(id);
        }
    }
    if pause_selected {
        let ids: Vec<u64> = app
            .selection
            .selected
            .iter()
            .copied()
            .filter(|&id| {
                app.download_by_id(id)
                    .is_some_and(|d| is_active_status(&d.status))
            })
            .collect();
        for id in ids {
            app.spawn_pause(id);
        }
    }
    if delete_selected {
        let ids = app.selection.ids_vec();
        if !ids.is_empty() {
            app.open_dialog(ActiveDialog::Delete { ids });
        }
    }
    if open_log {
        app.open_dialog(ActiveDialog::Log(LogDialogState {
            logs: Vec::new(),
            joined_body: String::new(),
            loading: true,
        }));
        app.spawn_read_logs(50);
    }
    if open_settings {
        let st = SettingsDialogState::from_settings(app.settings_svc.get());
        app.open_dialog(ActiveDialog::Settings(Box::new(st)));
    }
    if open_extension {
        let ext_dir = desktop::resolve_extensions_dir(VERSION);
        app.open_dialog(ActiveDialog::Extension(ExtensionDialogState {
            ext_dir,
            copied: false,
            edge_link_copied: false,
        }));
    }
    if open_about {
        let is_valid = |p: &str| p.is_empty() || app.settings.proxies.contains_key(p);
        let proxy_name = app
            .app_update
            .active_proxy_name()
            .filter(|p| is_valid(p))
            .map(str::to_string)
            .unwrap_or_else(|| {
                if is_valid(&app.settings.default_proxy) {
                    app.settings.default_proxy.clone()
                } else {
                    String::new()
                }
            });
        app.open_dialog(ActiveDialog::About(AboutDialogState { proxy_name }));
    }
    if quit_clicked {
        app.request_quit();
    }

    // ── 5. Active Modal Dialogs ─────────────────────────────────────────────
    crate::ui::dialogs::render(app, ui);
}

#[allow(clippy::too_many_arguments)]
fn render_download_row(
    ui: &mut Ui<'_>,
    item: &DownloadItem,
    selected: bool,
    speed: Option<&crate::model::speed::SpeedInfo>,
    bitmap: Option<&cpui::Bitmap>,
    shift_held: bool,
    cmd_held: bool,
    s: &crate::i18n::Strings,
) -> Option<RowAction> {
    let live = is_active_status(&item.status);
    let completed = matches!(item.status, DownloadStatus::Completed);
    let paused = matches!(item.status, DownloadStatus::Paused);

    let mut result: Option<RowAction> = None;
    ui.container(Style::column().w_fill().h(ROW_SLOT_H).px(6).pb(1))
        .children(|ui| {
            let mut style = Style::row()
                .w_fill()
                .h(36)
                .items_center()
                .px(6)
                .rounded(theme::RADIUS_ROW);
            if selected {
                style = style.bg(theme::ROW_SELECTED);
            }

            let mut check_toggled = false;
            let (_, row_resp) = ui
                .container(style)
                .hover(|s| if selected { s } else { s.bg(theme::ROW_HOVER) })
                .children_with_response(|ui| {
                    // Checkbox column
                    ui.container(Style::row().w(COL_CHECK_W).items_center())
                        .children(|ui| {
                            let mut chk = selected;
                            if ui.checkbox(&mut chk, "").changed() {
                                check_toggled = true;
                            }
                        });

                    // FileName + native OS file icon
                    ui.container(
                        Style::row()
                            .w_fill()
                            .items_center()
                            .gap(8)
                            .px(6)
                            .overflow_hidden(),
                    )
                    .children(|ui| {
                        if let Some(bmp) = bitmap {
                            ui.image(bmp).size(17, 17);
                        } else {
                            ui.icon(IconName::File).size(15).text_color(theme::MUTED_FG);
                        }
                        let name_resp = ui
                            .text(&item.file_name)
                            .font_medium()
                            .truncate()
                            .w_fill()
                            .response();
                        if item.file_name.len() > 36 {
                            ui.tooltip(&name_resp, &item.file_name);
                        }
                    });

                    // Size (zero-alloc Display formatting)
                    ui.container(Style::row().w(COL_SIZE_W).px(6).overflow_hidden())
                        .children(|ui| {
                            ui.text(SizeCellDisplay(item, s))
                                .text_size(12)
                                .tabular_nums(true)
                                .text_color(theme::MUTED_FG)
                                .truncate()
                                .w_fill();
                        });

                    // Status (flat container: `gap(8)` for progress bar + pct, `gap(6)` for dot + label)
                    let status_gap = if is_active_status(&item.status)
                        && !matches!(
                            item.status,
                            DownloadStatus::Connecting
                                | DownloadStatus::Retrying
                                | DownloadStatus::Merging
                        )
                        && item.total_size > 0
                    {
                        8
                    } else {
                        6
                    };
                    ui.container(
                        Style::row()
                            .w(COL_STATUS_W)
                            .items_center()
                            .gap(status_gap)
                            .px(6)
                            .overflow_hidden(),
                    )
                    .children(|ui| {
                        render_status_cell(ui, item, s);
                    });

                    // Speed (zero-alloc Display formatting)
                    ui.container(Style::row().w(COL_SPEED_W).px(6).overflow_hidden())
                        .children(|ui| {
                            if live {
                                if let Some(sp) = speed {
                                    ui.text(sp.fmt_display(s.download_row.speed))
                                        .text_size(12)
                                        .tabular_nums(true)
                                        .text_color(theme::FG)
                                        .truncate()
                                        .w_fill();
                                } else {
                                    ui.text("—")
                                        .text_size(12)
                                        .tabular_nums(true)
                                        .text_color(theme::DIM_FG);
                                }
                            } else {
                                ui.text("—")
                                    .text_size(12)
                                    .tabular_nums(true)
                                    .text_color(theme::DIM_FG);
                            }
                        });

                    // Remain (ETA, zero-alloc Display formatting)
                    ui.container(Style::row().w(COL_REMAIN_W).px(6).overflow_hidden())
                        .children(|ui| {
                            if live {
                                ui.text(eta_display(item, speed.map(|sp| sp.bps).unwrap_or(0)))
                                    .text_size(12)
                                    .tabular_nums(true)
                                    .text_color(theme::MUTED_FG)
                                    .truncate()
                                    .w_fill();
                            } else {
                                ui.text("—")
                                    .text_size(12)
                                    .tabular_nums(true)
                                    .text_color(theme::DIM_FG);
                            }
                        });

                    // Proxy
                    let proxy_text = if item.proxy_name.is_empty() {
                        "—"
                    } else {
                        item.proxy_name.as_str()
                    };
                    ui.container(Style::row().w(COL_PROXY_W).px(6).overflow_hidden())
                        .children(|ui| {
                            let resp = ui
                                .text(proxy_text)
                                .text_size(12)
                                .text_color(if item.proxy_name.is_empty() {
                                    theme::DIM_FG
                                } else {
                                    theme::MUTED_FG
                                })
                                .truncate()
                                .w_fill()
                                .response();
                            if item.proxy_name.len() > 12 {
                                ui.tooltip(&resp, item.proxy_name.as_str());
                            }
                        });
                });

            // Right-click context menu
            let mut menu_action: Option<RowAction> = None;
            ui.context_menu(&row_resp).children(|ui| {
                if paused && ui.menu_item(s.download_row.resume).clicked() {
                    menu_action = Some(RowAction::Resume(item.id));
                }
                if live && ui.menu_item(s.download_row.pause).clicked() {
                    menu_action = Some(RowAction::Pause(item.id));
                }
                if completed && ui.menu_item(s.download_row.open).clicked() {
                    menu_action = Some(RowAction::OpenFile(item.save_path.clone()));
                }
                if ui.menu_item(s.download_row.open_folder).clicked() {
                    menu_action = Some(RowAction::OpenFolder(item.save_path.clone()));
                }
                if ui.menu_item(s.toolbar.redownload).clicked() {
                    menu_action = Some(RowAction::Redownload(item.id));
                }
                if ui.menu_item(s.download_row.copy_url).clicked() {
                    menu_action = Some(RowAction::CopyUrl(item.url.clone()));
                }
                if ui.menu_item(s.download_row.details).clicked() {
                    menu_action = Some(RowAction::Details(item.id));
                }
                ui.menu_separator();
                if ui.menu_item(s.toolbar.delete).danger().clicked() {
                    menu_action = Some(RowAction::Delete(item.id));
                }
            });

            if menu_action.is_some() {
                result = menu_action;
            } else if check_toggled {
                result = Some(RowAction::ToggleCheck(item.id));
            } else if row_resp.double_clicked() {
                result = Some(RowAction::DoubleClick {
                    id: item.id,
                    completed,
                    save_path: item.save_path.clone(),
                });
            } else if row_resp.clicked() {
                result = Some(RowAction::Click {
                    id: item.id,
                    shift: shift_held,
                    command: cmd_held,
                });
            }
        });
    result
}

fn render_status_cell(ui: &mut Ui<'_>, item: &DownloadItem, s: &crate::i18n::Strings) {
    let pct = overall_percent(item.downloaded, item.total_size, &item.status);
    match &item.status {
        DownloadStatus::Connecting => {
            status_dot_label(ui, theme::PRIMARY, s.status.connecting);
        }
        DownloadStatus::Retrying | DownloadStatus::Merging => {
            let label = status_label(&item.status, s);
            if item.total_size > 0 {
                status_dot_display(ui, theme::WARNING, format_args!("{label} · {pct}%"));
            } else {
                status_dot_label(ui, theme::WARNING, label);
            }
        }
        DownloadStatus::Completed => {
            status_dot_label(ui, theme::SUCCESS, s.status.completed);
        }
        DownloadStatus::Paused => {
            status_dot_label(ui, theme::WARNING, s.status.paused);
        }
        DownloadStatus::Queued => {
            status_dot_label(ui, theme::DIM_FG, s.status.queued);
        }
        status if is_failed(status) => {
            let (code, message) = failure_text_ref(status, &item.error_message);
            ui.container(Style::row().w(6).h(6).rounded(3).bg(theme::DANGER));
            let resp = match code {
                Some(c) => ui
                    .text(format_args!("{} · HTTP {c}", s.status.failed))
                    .text_size(12)
                    .text_color(theme::DANGER)
                    .truncate()
                    .w_fill()
                    .response(),
                None => ui
                    .text(s.status.failed)
                    .text_size(12)
                    .text_color(theme::DANGER)
                    .truncate()
                    .w_fill()
                    .response(),
            };
            if !message.is_empty() {
                ui.tooltip(&resp, message);
            }
        }
        status if is_active_status(status) && item.total_size > 0 => {
            ui.progress(pct as f64 / 100.0).w(86);
            ui.text(format_args!("{pct}%"))
                .text_size(11)
                .tabular_nums(true)
                .text_color(theme::MUTED_FG);
        }
        status => {
            ui.text(status_label(status, s))
                .text_size(12)
                .muted()
                .truncate()
                .w_fill();
        }
    }
}

fn status_dot_label(ui: &mut Ui<'_>, dot: cpui::Color, label: &str) {
    status_dot_display(ui, dot, label);
}

fn status_dot_display(ui: &mut Ui<'_>, dot: cpui::Color, label: impl std::fmt::Display) {
    ui.container(Style::row().w(6).h(6).rounded(3).bg(dot));
    ui.text(label)
        .text_size(12)
        .text_color(theme::MUTED_FG)
        .truncate()
        .w_fill();
}

fn type_filter_label(kind: TypeFilter, s: &crate::i18n::Strings) -> &'static str {
    match kind {
        TypeFilter::All => s.sidebar.type_all,
        TypeFilter::Archive => s.sidebar.type_archive,
        TypeFilter::Video => s.sidebar.type_video,
        TypeFilter::Audio => s.sidebar.type_audio,
        TypeFilter::Document => s.sidebar.type_document,
        TypeFilter::Other => s.sidebar.type_other,
    }
}

#[derive(Debug, Clone)]
enum UpdatePillAction {
    StartDownload { proxy_name: String },
    Restart,
    OpenAbout,
}

/// Winc-style status bar update pill (bottom-right on `#E9EBEF`):
/// - `Available`: soft blue pill `[ ↓ 更新 ]`, click opens Direct / Proxy picker dropdown
/// - `Downloading`: soft blue pill `[ ◯ 42% ]` with circular progress ring & route tooltip
/// - `Ready`: solid blue pill `[ ↻ 重启更新 ]`, click swaps & relaunches
/// - `Failed` (with release info): soft red pill `[ ↻ 重试 ]`, click opens same Direct / Proxy picker
fn render_status_update_pill(
    ui: &mut Ui<'_>,
    state: &AppUpdateState,
    sorted_proxy_names: &[String],
    default_proxy: &str,
    s: &crate::i18n::Strings,
) -> Option<UpdatePillAction> {
    match state {
        AppUpdateState::Available { info, .. } => {
            let (_, resp) = ui
                .container(
                    Style::row()
                        .h(20)
                        .items_center()
                        .gap(4)
                        .px(7)
                        .rounded(5)
                        .bg(theme::PRIMARY.alpha(0.14)),
                )
                .hover(|st| st.bg(theme::PRIMARY.alpha(0.22)))
                .children_with_response(|ui| {
                    ui.icon(IconName::DownloadLine)
                        .size(11)
                        .text_color(theme::PRIMARY);
                    ui.text(s.about.status_update)
                        .text_size(11)
                        .font_medium()
                        .text_color(theme::PRIMARY);
                });
            let (menu_open, action) = render_update_picker_menu(
                ui,
                &resp,
                s.about.update_menu_header,
                &info.latest_version,
                sorted_proxy_names,
                default_proxy,
                s,
            );
            if !menu_open && resp.hovered() {
                let tip = s
                    .about
                    .status_update_tip
                    .replace("{v}", &info.latest_version);
                ui.tooltip(&resp, &tip);
            }
            action
        }
        AppUpdateState::Downloading {
            info,
            proxy_name,
            downloaded,
            total,
            percent,
        } => {
            let pct = *percent;
            let (_, resp) = ui
                .container(
                    Style::row()
                        .h(20)
                        .min_w(54)
                        .items_center()
                        .gap(5)
                        .px(7)
                        .rounded(5)
                        .bg(theme::PRIMARY.alpha(0.14)),
                )
                .children_with_response(|ui| {
                    draw_progress_ring(ui, pct);
                    ui.text(format_args!("{pct}%"))
                        .text_size(11)
                        .font_medium()
                        .tabular_nums(true)
                        .text_color(theme::PRIMARY);
                });
            if resp.hovered() {
                let via = if proxy_name.is_empty() {
                    s.new_download.direct
                } else {
                    proxy_name.as_str()
                };
                let tip = s
                    .about
                    .status_downloading_tip
                    .replace("{v}", &info.latest_version)
                    .replace("{via}", via)
                    .replace("{done}", &format_bytes(*downloaded))
                    .replace(
                        "{total}",
                        &if *total > 0 {
                            format_bytes(*total)
                        } else {
                            "—".to_string()
                        },
                    );
                ui.tooltip(&resp, &tip);
            }
            None
        }
        AppUpdateState::Ready { info, .. } => {
            let (_, resp) = ui
                .container(
                    Style::row()
                        .h(20)
                        .items_center()
                        .gap(4)
                        .px(8)
                        .rounded(5)
                        .bg(theme::PRIMARY),
                )
                .hover(|st| st.bg(theme::PRIMARY.mix(theme::FG, 0.12)))
                .children_with_response(|ui| {
                    ui.icon(IconName::Refresh)
                        .size(11)
                        .text_color(theme::PRIMARY_FG);
                    ui.text(s.about.status_restart)
                        .text_size(11)
                        .font_medium()
                        .text_color(theme::PRIMARY_FG);
                });
            if resp.hovered() {
                let tip = s
                    .about
                    .status_ready_tip
                    .replace("{v}", &info.latest_version);
                ui.tooltip(&resp, &tip);
            }
            resp.clicked().then_some(UpdatePillAction::Restart)
        }
        AppUpdateState::Failed {
            info: Some(info),
            error,
            ..
        } => {
            let (_, resp) = ui
                .container(
                    Style::row()
                        .h(20)
                        .items_center()
                        .gap(4)
                        .px(7)
                        .rounded(5)
                        .bg(theme::DANGER.alpha(0.18)),
                )
                .hover(|st| st.bg(theme::DANGER.alpha(0.27)))
                .children_with_response(|ui| {
                    ui.icon(IconName::Refresh)
                        .size(11)
                        .text_color(theme::DANGER);
                    ui.text(s.about.status_retry)
                        .text_size(11)
                        .font_medium()
                        .text_color(theme::DANGER);
                });
            let (menu_open, action) = render_update_picker_menu(
                ui,
                &resp,
                s.about.update_retry_header,
                &info.latest_version,
                sorted_proxy_names,
                default_proxy,
                s,
            );
            if !menu_open {
                ui.tooltip(&resp, error);
            }
            action
        }
        _ => None,
    }
}

/// Shared Direct / Proxy dropdown picker attached to the status bar update/retry pill.
/// Returns `(menu_is_open, chosen_action)`.
fn render_update_picker_menu(
    ui: &mut Ui<'_>,
    trigger: &cpui::Response,
    header_template: &str,
    latest_version: &str,
    sorted_proxy_names: &[String],
    default_proxy: &str,
    s: &crate::i18n::Strings,
) -> (bool, Option<UpdatePillAction>) {
    let mut action: Option<UpdatePillAction> = None;
    let open = ui
        .dropdown_menu(trigger)
        .side(Side::Top)
        .align(Align::End)
        .children(|ui| {
            let header = header_template.replace("{v}", latest_version);
            ui.menu_label(header);
            if ui
                .menu_item(s.about.update_direct)
                .icon(IconName::DownloadLine)
                .clicked()
            {
                action = Some(UpdatePillAction::StartDownload {
                    proxy_name: String::new(),
                });
            }

            for name in sorted_proxy_names {
                let clicked = if !default_proxy.is_empty() && name.as_str() == default_proxy {
                    let label = s.about.update_proxy_default.replace("{name}", name);
                    ui.menu_item(label).icon(IconName::Globe).clicked()
                } else {
                    ui.menu_item(name.as_str()).icon(IconName::Globe).clicked()
                };
                if clicked {
                    action = Some(UpdatePillAction::StartDownload {
                        proxy_name: name.clone(),
                    });
                }
            }

            ui.menu_separator();
            if ui
                .menu_item(s.about.update_view_details)
                .icon(IconName::Info)
                .clicked()
            {
                action = Some(UpdatePillAction::OpenAbout);
            }
        })
        .is_some();
    (open, action)
}

/// 12×12 Winc-style circular progress ring drawn on a CPUI canvas.
fn draw_progress_ring(ui: &mut Ui<'_>, percent: u8) {
    let frac = (percent as f32 / 100.0).clamp(0.0, 1.0);
    ui.canvas(12, 12).paint(move |p| {
        let center = (6.0, 6.0);
        let radius = 4.4;
        // Track ring
        p.circle(center, radius, 1.5, theme::PRIMARY.alpha(0.25));
        // Clockwise progress arc starting from 12 o'clock
        if frac > 0.005 {
            let sweep = (TAU * frac).min(TAU - 0.001);
            let mut path = Path::new();
            path.arc(center, radius, -FRAC_PI_2, -FRAC_PI_2 + sweep);
            p.stroke_path(
                &path,
                StrokeStyle::new(1.6).cap(LineCap::Round),
                theme::PRIMARY,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_rate_options_inserts_custom_rate_in_sorted_order() {
        let presets = global_rate_options(0, "Unlimited");
        assert_eq!(presets.len(), GLOBAL_RATE_PRESETS.len());
        assert_eq!(presets[0], (0, "Unlimited".to_string()));

        let custom_2mb = 2 * 1024 * 1024;
        let with_custom = global_rate_options(custom_2mb, "Unlimited");
        assert_eq!(with_custom.len(), GLOBAL_RATE_PRESETS.len() + 1);
        assert!(with_custom.contains(&(custom_2mb, "2 MB/s".to_string())));
        assert!(with_custom.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
