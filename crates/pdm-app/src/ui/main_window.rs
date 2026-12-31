use crate::app::{
    AboutDialogState, ActiveDialog, ExtensionDialogState, LogDialogState, PdmApp,
    SettingsDialogState, VERSION,
};
use crate::desktop;
use crate::model::filter::{apply_filter, filter_counts};
use crate::model::format::{
    failure_text, format_size_cell, is_active_status, is_failed, status_label,
};
use crate::model::progress::overall_percent;
use crate::model::speed::compute_eta;
use crate::model::url::{StatusFilter, TypeFilter};
use crate::ui::theme;
use cpui::{IconName, Style, Ui};
use pdm_core::types::{DownloadItem, DownloadStatus};
use std::time::Duration;

const COL_CHECK_W: f32 = 34.0;
const COL_SIZE_W: f32 = 140.0;
const COL_STATUS_W: f32 = 180.0;
const COL_SPEED_W: f32 = 96.0;
const COL_REMAIN_W: f32 = 96.0;
const COL_PROXY_W: f32 = 96.0;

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

    ui.container(Style::column().w_fill().h_fill().bg(theme::BG))
        .children(|ui| {
            // ── 1. Top Toolbar ──────────────────────────────────────────────
            ui.container(
                Style::row()
                    .w_fill()
                    .items_center()
                    .gap(6)
                    .px(8)
                    .py(6)
                    .bg(theme::MUTED_BG)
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
                if ui
                    .button(s.toolbar.resume)
                    .outline()
                    .small()
                    .icon(IconName::Play)
                    .disabled(!has_paused_selected)
                    .clicked()
                {
                    resume_selected = true;
                }
                if ui
                    .button(s.download_row.pause)
                    .outline()
                    .small()
                    .icon(IconName::Stop)
                    .disabled(!has_downloading_selected)
                    .clicked()
                {
                    pause_selected = true;
                }
                if ui
                    .button(s.toolbar.delete)
                    .danger()
                    .small()
                    .icon(IconName::Trash)
                    .disabled(!has_deletable)
                    .clicked()
                {
                    delete_selected = true;
                }

                // Global rate limit selector
                ui.container(Style::row().items_center().gap(6).ml(8))
                    .children(|ui| {
                        ui.icon(IconName::Timer)
                            .size(15)
                            .text_color(theme::MUTED_FG);
                        let mut rate = app.settings.global_rate_limit;
                        let rate_options: [(u64, &str); 5] = [
                            (0, s.rate_limit.unlimited),
                            (256 * 1024, "256 KB/s"),
                            (1024 * 1024, "1 MB/s"),
                            (5 * 1024 * 1024, "5 MB/s"),
                            (10 * 1024 * 1024, "10 MB/s"),
                        ];
                        if ui.select(&mut rate, &rate_options).w(120).changed() {
                            new_global_rate = Some(rate);
                        }
                    });

                ui.spacer();

                if ui
                    .button(s.toolbar.log)
                    .ghost()
                    .small()
                    .icon(IconName::FileText)
                    .clicked()
                {
                    open_log = true;
                }
                if ui
                    .button(s.toolbar.settings)
                    .ghost()
                    .small()
                    .icon(IconName::Gear)
                    .clicked()
                {
                    open_settings = true;
                }
                if ui
                    .button(s.toolbar.extension)
                    .ghost()
                    .small()
                    .icon(IconName::Globe)
                    .clicked()
                {
                    open_extension = true;
                }
                if ui
                    .button(s.toolbar.about)
                    .ghost()
                    .small()
                    .icon(IconName::Info)
                    .clicked()
                {
                    open_about = true;
                }
                if ui
                    .button(s.toolbar.quit)
                    .ghost()
                    .small()
                    .icon(IconName::LogOut)
                    .clicked()
                {
                    quit_clicked = true;
                }
            });

            // ── 2. Filter Bar ───────────────────────────────────────────────
            let counts = filter_counts(&app.downloads);
            ui.container(
                Style::row()
                    .w_fill()
                    .items_center()
                    .gap(6)
                    .px(8)
                    .py(6)
                    .border_b(1, theme::BORDER),
            )
            .children(|ui| {
                let filters = [
                    (StatusFilter::All, s.sidebar.all, counts.all),
                    (
                        StatusFilter::Downloading,
                        s.sidebar.downloading,
                        counts.downloading,
                    ),
                    (
                        StatusFilter::Completed,
                        s.sidebar.completed,
                        counts.completed,
                    ),
                    (
                        StatusFilter::Incomplete,
                        s.sidebar.incomplete,
                        counts.incomplete,
                    ),
                ];
                for (id, label, n) in filters {
                    let active = app.filter == id;
                    let text = format!("{label} {n}");
                    let btn = if active {
                        ui.button(text).primary().small()
                    } else {
                        ui.button(text).ghost().small()
                    };
                    if btn.clicked() {
                        app.filter = id;
                    }
                }

                ui.spacer();

                ui.text_input(&mut app.query)
                    .placeholder(s.sidebar.search)
                    .w(180)
                    .clearable();

                let type_label = type_filter_label(app.type_filter, s);
                let trigger = ui
                    .button(format!("{}: {type_label}", s.sidebar.filter))
                    .ghost()
                    .small()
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

            // ── 3. Download Table ───────────────────────────────────────────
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
                        .p(24),
                )
                .children(|ui| {
                    ui.text(msg).muted();
                });
            } else {
                let mut row_action: Option<RowAction> = None;

                // Sticky Table Header
                let mut all_checked = app.selection.all_selected(&filtered_ids);
                let indeterminate = !all_checked && app.selection.any_selected(&filtered_ids);
                ui.container(
                    Style::row()
                        .w_fill()
                        .items_center()
                        .px(8)
                        .py(6)
                        .bg(theme::MUTED_BG)
                        .border_b(1, theme::BORDER),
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
                    ui.container(Style::row().w_fill().px(4)).children(|ui| {
                        ui.text(s.download_table.file_name)
                            .text_size(11)
                            .font_semibold()
                            .muted();
                    });
                    for (w, title) in [
                        (COL_SIZE_W, s.download_table.size),
                        (COL_STATUS_W, s.download_table.status),
                        (COL_SPEED_W, s.download_table.speed),
                        (COL_REMAIN_W, s.download_table.remain),
                        (COL_PROXY_W, s.download_table.proxy),
                    ] {
                        ui.container(Style::row().w(w).px(4)).children(|ui| {
                            ui.text(title).text_size(11).font_semibold().muted();
                        });
                    }
                });

                // Scrollable Table Rows
                let shift_held = ui.input().shift;
                let cmd_held = ui.input().command;
                ui.scroll().w_fill().h_fill().children(|ui| {
                    ui.container(Style::column().w_fill()).children(|ui| {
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

    // ── 4. Active Modal Dialogs ─────────────────────────────────────────────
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
            .items_center()
            .px(8)
            .py(6)
            .border_b(1, theme::BORDER);
        if selected {
            style = style.bg(theme::ROW_SELECTED);
        }
        if live {
            style = style.border_l(3, theme::PRIMARY);
        }

        let mut check_toggled = false;
        let (_, row_resp) = ui
            .container(style)
            .hover(|s| s.bg(theme::ROW_HOVER))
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
                        .px(4)
                        .overflow_hidden(),
                )
                .children(|ui| {
                    if let Some(bmp) = bitmap {
                        ui.image(bmp).size(18, 18);
                    } else {
                        ui.icon(IconName::File).size(16).text_color(theme::MUTED_FG);
                    }
                    ui.text(&item.file_name).font_medium().truncate().w_fill();
                });

                // Size
                let size_text = format_size_cell(item, s);
                ui.container(Style::row().w(COL_SIZE_W).px(4).overflow_hidden())
                    .children(|ui| {
                        ui.text(size_text).tabular_nums(true).truncate();
                    });

                // Status
                ui.container(
                    Style::row()
                        .w(COL_STATUS_W)
                        .items_center()
                        .gap(8)
                        .px(4)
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
                ui.container(Style::row().w(COL_SPEED_W).px(4).overflow_hidden())
                    .children(|ui| {
                        ui.text(speed_text).tabular_nums(true).truncate();
                    });

                // Remain (ETA)
                let remain_text = if live {
                    compute_eta(item, speed.map(|sp| sp.bps).unwrap_or(0))
                } else {
                    "—".to_string()
                };
                ui.container(Style::row().w(COL_REMAIN_W).px(4).overflow_hidden())
                    .children(|ui| {
                        ui.text(remain_text).tabular_nums(true).truncate();
                    });

                // Proxy
                let proxy_text = if item.proxy_name.is_empty() {
                    "—"
                } else {
                    item.proxy_name.as_str()
                };
                ui.container(Style::row().w(COL_PROXY_W).px(4).overflow_hidden())
                    .children(|ui| {
                        ui.text(proxy_text).muted().truncate();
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
            ui.text(s.status.connecting);
        }
        DownloadStatus::Retrying | DownloadStatus::Merging => {
            let label = status_label(&item.status, s);
            if item.total_size > 0 {
                ui.text(format!("{label} · {pct}%")).tabular_nums(true);
            } else {
                ui.text(label);
            }
        }
        status if is_failed(status) => {
            let (code, message) = failure_text(status, &item.error_message);
            let label = match code {
                Some(c) => format!("{} · HTTP {c}", s.status.failed),
                None => s.status.failed.to_string(),
            };
            let resp = ui.text(label).text_color(theme::DANGER).response();
            if !message.is_empty() {
                ui.tooltip(&resp, &message);
            }
        }
        status if is_active_status(status) && item.total_size > 0 => {
            ui.progress(pct as f64 / 100.0).w(80);
            ui.text(format!("{pct}%")).text_size(12).tabular_nums(true);
        }
        status => {
            ui.text(status_label(status, s));
        }
    }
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
