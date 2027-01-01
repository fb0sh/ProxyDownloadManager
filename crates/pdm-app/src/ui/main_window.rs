use crate::app::{
    AboutDialogState, ActiveDialog, ExtensionDialogState, LogDialogState, PdmApp,
    SettingsDialogState, VERSION,
};
use crate::desktop;
use crate::model::filter::{apply_filter, filter_counts};
use crate::model::format::{
    failure_text, format_bytes, format_rate_limit, format_size_cell, is_active_status, is_failed,
    status_label,
};
use crate::model::progress::overall_percent;
use crate::model::speed::compute_eta;
use crate::model::url::{StatusFilter, TypeFilter};
use crate::ui::theme;
use cpui::{IconName, Style, Ui};
use pdm_core::types::{DownloadItem, DownloadStatus};
use std::time::Duration;

const COL_CHECK_W: f32 = 30.0;
const COL_SIZE_W: f32 = 144.0;
const COL_STATUS_W: f32 = 176.0;
const COL_SPEED_W: f32 = 96.0;
const COL_REMAIN_W: f32 = 96.0;
const COL_PROXY_W: f32 = 104.0;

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
    app.ensure_icons_requested();
    if app.has_active_downloads() {
        ui.request_repaint_after(Duration::from_secs(1));
    }

    let s = app.s();
    let counts = filter_counts(&app.downloads);
    let filtered_ids: Vec<u64> =
        apply_filter(&app.downloads, app.filter, &app.query, app.type_filter)
            .into_iter()
            .map(|d| d.id)
            .collect();
    // Prune any selection that is no longer visible under the active filter/search/type
    app.selection.retain_visible(&filtered_ids);

    let has_downloading_selected = app
        .downloads
        .iter()
        .any(|d| app.selection.contains(d.id) && is_active_status(&d.status));
    let has_paused_selected = app
        .downloads
        .iter()
        .any(|d| app.selection.contains(d.id) && matches!(d.status, DownloadStatus::Paused));
    let has_deletable = !app.selection.is_empty();

    let total_bps: u64 = app
        .downloads
        .iter()
        .filter(|d| is_active_status(&d.status))
        .filter_map(|d| app.speed_tracker.speed(d.id))
        .map(|sp| sp.bps)
        .sum();

    let mut open_new = false;
    let mut resume_selected = false;
    let mut pause_selected = false;
    let mut delete_selected = false;
    let mut open_log = false;
    let mut open_settings = false;
    let mut open_extension = false;
    let mut open_about = false;
    let mut quit_clicked = false;
    let mut new_global_rate: Option<u64> = None;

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
            let (_, top_resp) = ui
                .container(
                    Style::row()
                        .w_fill()
                        .h(theme::TOP_BAR_H)
                        .items_center()
                        .pl(left_inset)
                        .pr(10)
                        .gap(8),
                )
                .drag_window()
                .children_with_response(|ui| {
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
            if top_resp.double_clicked() {
                ui.set_window_maximized(!ui.window_maximized());
            }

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

                // Global rate limit selector
                ui.container(Style::row().items_center().gap(5))
                    .children(|ui| {
                        ui.icon(IconName::Timer)
                            .size(13)
                            .text_color(theme::MUTED_FG);
                        let mut rate = app.settings.global_rate_limit;
                        let rate_options: [(u64, &str); 5] = [
                            (0, s.rate_limit.unlimited),
                            (256 * 1024, "256 KB/s"),
                            (1024 * 1024, "1 MB/s"),
                            (5 * 1024 * 1024, "5 MB/s"),
                            (10 * 1024 * 1024, "10 MB/s"),
                        ];
                        if ui.select(&mut rate, &rate_options).small().w(108).changed() {
                            new_global_rate = Some(rate);
                        }
                    });

                ui.spacer();

                ui.text_input(&mut app.query)
                    .small()
                    .icon(IconName::Search)
                    .placeholder(s.sidebar.search)
                    .w(196)
                    .clearable();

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

            // ── 3. Download Table (Winc clean list with rounded inset rows) ─
            let filtered_ids: Vec<u64> =
                apply_filter(&app.downloads, app.filter, &app.query, app.type_filter)
                    .into_iter()
                    .map(|d| d.id)
                    .collect();
            app.selection.retain_visible(&filtered_ids);

            if filtered_ids.is_empty() {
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

                // Subtle Table Column Header
                let mut all_checked = app.selection.all_selected(&filtered_ids);
                let indeterminate = !all_checked && app.selection.any_selected(&filtered_ids);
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
                                app.selection.toggle_select_all(&filtered_ids);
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

                // Scrollable Table Rows (Winc rounded inset pill rows)
                let shift_held = ui.input().shift;
                let cmd_held = ui.input().command;
                ui.scroll().w_fill().h_fill().children(|ui| {
                    ui.container(Style::column().w_fill().py(4).px(6).gap(1))
                        .children(|ui| {
                            for &id in &filtered_ids {
                                let Some(item) = app.downloads.iter().find(|d| d.id == id) else {
                                    continue;
                                };
                                let selected = app.selection.contains(id);
                                let speed_info = app.speed_tracker.speed(id);
                                let bitmap = app.icon_cache.get(id);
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
                            }
                        });
                });

                if let Some(act) = row_action {
                    match act {
                        RowAction::ToggleCheck(id) => app.selection.toggle(id),
                        RowAction::Click { id, shift, command } => {
                            app.selection.click_row(id, &filtered_ids, shift, command);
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
            ui.text(format!(
                "{} {}  ·  {} {}",
                counts.all, s.sidebar.all, counts.downloading, s.sidebar.downloading
            ))
            .text_size(11)
            .tabular_nums(true)
            .text_color(theme::MUTED_FG);

            ui.container(Style::row().items_center().gap(5))
                .children(|ui| {
                    ui.container(Style::row().w(6).h(6).rounded(3).bg(theme::SUCCESS));
                    ui.text("127.0.0.1:18999")
                        .text_size(11)
                        .tabular_nums(true)
                        .text_color(theme::DIM_FG);
                });

            ui.spacer();

            let default_proxy = if app.settings.default_proxy.is_empty() {
                s.new_download.direct
            } else {
                app.settings.default_proxy.as_str()
            };
            ui.container(Style::row().items_center().gap(4))
                .children(|ui| {
                    ui.icon(IconName::Globe).size(11).text_color(theme::DIM_FG);
                    ui.text(default_proxy)
                        .text_size(11)
                        .text_color(theme::MUTED_FG);
                });

            let rate_lbl =
                format_rate_limit(app.settings.global_rate_limit, s.rate_limit.unlimited);
            ui.container(Style::row().items_center().gap(4))
                .children(|ui| {
                    ui.icon(IconName::Timer).size(11).text_color(theme::DIM_FG);
                    ui.text(rate_lbl)
                        .text_size(11)
                        .tabular_nums(true)
                        .text_color(theme::MUTED_FG);
                });

            let speed_lbl = if total_bps > 0 {
                format!("↓ {}{}", format_bytes(total_bps), s.download_row.speed)
            } else {
                format!("↓ 0 B{}", s.download_row.speed)
            };
            let speed_color = if total_bps > 0 {
                theme::PRIMARY
            } else {
                theme::DIM_FG
            };
            ui.text(speed_lbl)
                .text_size(11)
                .font_medium()
                .tabular_nums(true)
                .text_color(speed_color);

            ui.text(format!("v{VERSION}"))
                .text_size(10.5)
                .tabular_nums(true)
                .text_color(theme::DIM_FG);

            if theme::winc_icon_btn(ui, IconName::LogOut, s.toolbar.quit, 20.0) {
                quit_clicked = true;
            }
        });
    });

    // Apply toolbar actions after layout borrow completes
    if let Some(bps) = new_global_rate {
        app.set_global_rate_limit(bps);
    }
    if open_new {
        app.open_new_download_window(None);
    }
    if resume_selected {
        let ids: Vec<u64> = app
            .downloads
            .iter()
            .filter(|d| app.selection.contains(d.id) && matches!(d.status, DownloadStatus::Paused))
            .map(|d| d.id)
            .collect();
        for id in ids {
            app.spawn_resume(id);
        }
    }
    if pause_selected {
        let ids: Vec<u64> = app
            .downloads
            .iter()
            .filter(|d| app.selection.contains(d.id) && is_active_status(&d.status))
            .map(|d| d.id)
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
        }));
    }
    if open_about {
        app.open_dialog(ActiveDialog::About(AboutDialogState::default()));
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

    ui.key(item.id, |ui| {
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
                    ui.text(&item.file_name).font_medium().truncate().w_fill();
                });

                // Size
                let size_text = format_size_cell(item, s);
                ui.container(Style::row().w(COL_SIZE_W).px(6).overflow_hidden())
                    .children(|ui| {
                        ui.text(size_text)
                            .text_size(12)
                            .tabular_nums(true)
                            .text_color(theme::MUTED_FG)
                            .truncate();
                    });

                // Status
                ui.container(
                    Style::row()
                        .w(COL_STATUS_W)
                        .items_center()
                        .gap(8)
                        .px(6)
                        .overflow_hidden(),
                )
                .children(|ui| {
                    render_status_cell(ui, item, s);
                });

                // Speed
                let speed_text = if live {
                    speed
                        .map(|sp| sp.display(s.download_row.speed))
                        .unwrap_or_else(|| "—".to_string())
                } else {
                    "—".to_string()
                };
                ui.container(Style::row().w(COL_SPEED_W).px(6).overflow_hidden())
                    .children(|ui| {
                        ui.text(speed_text)
                            .text_size(12)
                            .tabular_nums(true)
                            .text_color(if live && speed.is_some() {
                                theme::FG
                            } else {
                                theme::DIM_FG
                            })
                            .truncate();
                    });

                // Remain (ETA)
                let remain_text = if live {
                    compute_eta(item, speed.map(|sp| sp.bps).unwrap_or(0))
                } else {
                    "—".to_string()
                };
                ui.container(Style::row().w(COL_REMAIN_W).px(6).overflow_hidden())
                    .children(|ui| {
                        ui.text(remain_text)
                            .text_size(12)
                            .tabular_nums(true)
                            .text_color(if live { theme::MUTED_FG } else { theme::DIM_FG })
                            .truncate();
                    });

                // Proxy
                let proxy_text = if item.proxy_name.is_empty() {
                    "—"
                } else {
                    item.proxy_name.as_str()
                };
                ui.container(Style::row().w(COL_PROXY_W).px(6).overflow_hidden())
                    .children(|ui| {
                        ui.text(proxy_text)
                            .text_size(12)
                            .text_color(if item.proxy_name.is_empty() {
                                theme::DIM_FG
                            } else {
                                theme::MUTED_FG
                            })
                            .truncate();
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
            return menu_action;
        }
        if check_toggled {
            return Some(RowAction::ToggleCheck(item.id));
        }
        if row_resp.double_clicked() {
            return Some(RowAction::DoubleClick {
                id: item.id,
                completed,
                save_path: item.save_path.clone(),
            });
        }
        if row_resp.clicked() {
            return Some(RowAction::Click {
                id: item.id,
                shift: shift_held,
                command: cmd_held,
            });
        }
        None
    })
}

fn render_status_cell(ui: &mut Ui<'_>, item: &DownloadItem, s: &crate::i18n::Strings) {
    let pct = overall_percent(item.downloaded, item.total_size, &item.status);
    match &item.status {
        DownloadStatus::Connecting => {
            status_dot_label(ui, theme::PRIMARY, s.status.connecting);
        }
        DownloadStatus::Retrying | DownloadStatus::Merging => {
            let label = status_label(&item.status, s);
            let txt = if item.total_size > 0 {
                format!("{label} · {pct}%")
            } else {
                label.to_string()
            };
            status_dot_label(ui, theme::WARNING, &txt);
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
            let (code, message) = failure_text(status, &item.error_message);
            let label = match code {
                Some(c) => format!("{} · HTTP {c}", s.status.failed),
                None => s.status.failed.to_string(),
            };
            ui.container(Style::row().items_center().gap(6))
                .children(|ui| {
                    ui.container(Style::row().w(6).h(6).rounded(3).bg(theme::DANGER));
                    let resp = ui
                        .text(label)
                        .text_size(12)
                        .text_color(theme::DANGER)
                        .response();
                    if !message.is_empty() {
                        ui.tooltip(&resp, &message);
                    }
                });
        }
        status if is_active_status(status) && item.total_size > 0 => {
            ui.progress(pct as f64 / 100.0).w(86);
            ui.text(format!("{pct}%"))
                .text_size(11)
                .tabular_nums(true)
                .text_color(theme::MUTED_FG);
        }
        status => {
            ui.text(status_label(status, s)).text_size(12).muted();
        }
    }
}

fn status_dot_label(ui: &mut Ui<'_>, dot: cpui::Color, label: &str) {
    ui.container(Style::row().items_center().gap(6))
        .children(|ui| {
            ui.container(Style::row().w(6).h(6).rounded(3).bg(dot));
            ui.text(label).text_size(12).text_color(theme::MUTED_FG);
        });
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
