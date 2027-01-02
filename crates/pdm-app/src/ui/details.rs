use crate::app::{
    DetailsTab, PdmApp, DETAILS_HEIGHT_ADVANCED, DETAILS_HEIGHT_OVERVIEW, DETAILS_WIDTH,
};
use crate::bridge::DetailsControlKind;
use crate::desktop;
use crate::model::format::{
    error_detail, failure_text_ref, format_bytes, format_rate_limit, is_active_status, is_failed,
    is_segment_item, status_label, BytesDisplay, RateLimitDisplay,
};
use crate::model::headers::rows_to_headers;
use crate::model::progress::{
    connection_segments, live_connection_count, overall_percent, ConnectionSegment,
};
use crate::model::runtime_controls::runtime_control_capabilities;
use crate::model::speed::eta_display;
use crate::model::url::compact_url;
use crate::ui::{headers_editor, theme};
use cpui::{IconName, Key, Rect, Sizing, Style, Ui};
use pdm_core::types::DownloadStatus;
use std::rc::Rc;
use std::time::{Duration, Instant};

const CONN_OPTIONS: &[u32] = &[0, 1, 4, 8, 16, 32, 64];
const RATE_OPTIONS: &[u64] = &[
    0,
    256 * 1024,
    1024 * 1024,
    5 * 1024 * 1024,
    10 * 1024 * 1024,
];

fn with_current_u32(base: &[u32], cur: u32) -> Vec<u32> {
    let mut v = base.to_vec();
    if !v.contains(&cur) {
        v.push(cur);
        v.sort_unstable();
    }
    v
}

fn with_current_u64(base: &[u64], cur: u64) -> Vec<u64> {
    let mut v = base.to_vec();
    if !v.contains(&cur) {
        v.push(cur);
        v.sort_unstable();
    }
    v
}

pub fn render(app: &mut PdmApp, ui: &mut Ui<'_>) {
    let s = app.s();
    let Some(download_id) = app.details.as_ref().map(|d| d.download_id) else {
        render_fallback_shell(ui, s.properties.title, s.properties.no_selection);
        if ui.key_pressed(Key::Escape) {
            app.close_details_window();
        }
        return;
    };

    let Some(item_idx) = app.download_index(download_id) else {
        render_fallback_shell(ui, s.properties.title, s.download_table.loading);
        if ui.key_pressed(Key::Escape) {
            app.close_details_window();
        }
        return;
    };

    // Keep stalled download speed decaying in sync with 1s UI repaints
    if is_active_status(&app.downloads[item_idx].status) {
        app.maybe_tick_speed_decay();
        ui.request_repaint_after(Duration::from_secs(1));
    }

    // Pre-refresh cached sorted proxy names before taking an immutable borrow on `app.downloads`
    let _ = app.sorted_proxy_names();

    // Borrow the DownloadItem directly from `app.downloads` (zero deep-clone per frame).
    let item_ref = &app.downloads[item_idx];
    if !item_ref.file_name.is_empty() {
        ui.set_title(&item_ref.file_name);
    }

    // Ensure headers are seeded once per download ID & adjust window height on tab switch
    let (mut tab, url_copied, busy, control_busy, control_error) = {
        let d = app.details.as_mut().unwrap();
        d.ensure_headers_seeded(item_ref);
        let target_h = match d.tab {
            DetailsTab::Overview => DETAILS_HEIGHT_OVERVIEW,
            DetailsTab::Advanced => DETAILS_HEIGHT_ADVANCED,
        };
        if (d.last_applied_height - target_h).abs() > 1.0 {
            d.last_applied_height = target_h;
            ui.set_window_size(DETAILS_WIDTH, target_h);
        }
        let now = Instant::now();
        let copied = d.url_copied_until.is_some_and(|until| now < until);
        if let Some(until) = d.url_copied_until {
            if now < until {
                ui.request_repaint_after(
                    until
                        .saturating_duration_since(now)
                        .max(Duration::from_millis(50)),
                );
            }
        }
        (
            d.tab,
            copied,
            d.busy || d.control_busy.is_some(),
            d.control_busy,
            d.control_error.clone(),
        )
    };
    let prev_tab = tab;

    let item = &app.downloads[item_idx];
    let item_id = item.id;
    let speed_info = app.speed_tracker.speed(item_id);
    let active = is_active_status(&item.status);
    let failed = is_failed(&item.status);
    let completed = matches!(item.status, DownloadStatus::Completed);
    let paused = matches!(item.status, DownloadStatus::Paused);
    let adjustable = !failed && !completed;
    let caps = runtime_control_capabilities(item);
    let segments_mode = is_segment_item(&item.content_type, &item.file_name);
    let progress = overall_percent(item.downloaded, item.total_size, &item.status);

    let (fail_code, fail_msg) = if failed {
        failure_text_ref(&item.status, &item.error_message)
    } else {
        (None, "")
    };
    let status_danger = failed || control_error.is_some();
    let status_text = if control_busy == Some("proxy") {
        s.properties.switching_proxy.to_string()
    } else if let Some(err) = &control_error {
        err.clone()
    } else if failed {
        match fail_code {
            Some(c) => format!("{} · HTTP {c}", s.status.failed),
            None => s.status.failed.to_string(),
        }
    } else {
        format!("{} · {progress}%", status_label(&item.status, s))
    };
    let status_tooltip = if failed {
        let fail_detail = error_detail(fail_code, fail_msg);
        if !fail_detail.is_empty() {
            Some(fail_detail)
        } else if !fail_msg.is_empty() {
            Some(fail_msg.to_string())
        } else {
            None
        }
    } else {
        None
    };

    let live_count = live_connection_count(item);
    let slices = if tab == DetailsTab::Overview {
        Rc::new(connection_segments(
            &item.parts,
            if item.parts.is_empty() { live_count } else { 0 },
            &item.status,
        ))
    } else {
        Rc::new(Vec::new())
    };

    let resume_text = match item.resumable {
        Some(true) => s.properties.supported,
        Some(false) => s.properties.unsupported,
        None => s.properties.unknown,
    };
    let proxy_display = if item.proxy_name.is_empty() {
        s.new_download.no_proxy
    } else {
        item.proxy_name.as_str()
    };

    // Dropdown options for runtime controls (skip all allocations when completed/failed)
    let (proxy_opts, conn_opts, custom_rate_opts) = if adjustable {
        let mut proxy_names: Vec<&str> = app.settings.proxies.keys().map(String::as_str).collect();
        proxy_names.sort_unstable();
        if !item.proxy_name.is_empty() && !proxy_names.contains(&item.proxy_name.as_str()) {
            proxy_names.insert(0, item.proxy_name.as_str());
        }
        let mut proxy_opts: Vec<(String, String)> = Vec::with_capacity(proxy_names.len() + 1);
        proxy_opts.push((String::new(), s.new_download.no_proxy.to_string()));
        for name in proxy_names {
            proxy_opts.push((name.to_string(), name.to_string()));
        }

        let auto_opt = s
            .new_download
            .auto_suggested
            .replace("{n}", &live_count.to_string());
        let conn_opts: Vec<(u32, String)> = with_current_u32(CONN_OPTIONS, item.connections)
            .into_iter()
            .map(|n| {
                let lbl = if n == 0 {
                    auto_opt.clone()
                } else {
                    n.to_string()
                };
                (n, lbl)
            })
            .collect();

        let custom_rate_opts = if RATE_OPTIONS.contains(&item.rate_limit_bps) {
            Vec::new()
        } else {
            with_current_u64(RATE_OPTIONS, item.rate_limit_bps)
                .into_iter()
                .map(|bps| (bps, format_rate_limit(bps, s.rate_limit.unlimited)))
                .collect()
        };
        (proxy_opts, conn_opts, custom_rate_opts)
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let bitmap = app.icon_cache.get(item_id);

    let mut copy_url_clicked = false;
    let mut save_headers_clicked = false;
    let mut new_proxy: Option<String> = None;
    let mut new_conns: Option<u32> = None;
    let mut new_rate: Option<u64> = None;
    let mut open_file_clicked = false;
    let mut open_folder_clicked = false;
    let mut retry_clicked = false;
    let mut close_clicked = false;
    let mut pause_clicked = false;
    let mut resume_clicked = false;
    let mut cancel_clicked = false;

    let bar = ui.title_bar_insets();
    let left_inset = (bar.left - theme::ISLAND_MARGIN).max(14.0);

    // Winc window frame (6px #E9EBEF all around) + floating pure white island card
    ui.container(
        Style::column()
            .w_fill()
            .h_fill()
            .bg(theme::FRAME_BG)
            .p(theme::ISLAND_MARGIN),
    )
    .children(|ui| {
        ui.container(
            Style::column()
                .w_fill()
                .h_fill()
                .rounded(theme::RADIUS_ISLAND)
                .bg(theme::CARD_BG)
                .overflow_hidden(),
        )
        .children(|ui| {
            // Winc integrated draggable top bar inside the white card (40px):
            // segmented tabs + compact URL + Copy + Winc close button
            ui.container(
                Style::row()
                    .w_fill()
                    .h(theme::TOP_BAR_H)
                    .items_center()
                    .pl(left_inset)
                    .pr(10)
                    .gap(8)
                    .border_b(1, theme::BORDER),
            )
            .drag_window()
            .children(|ui| {
                ui.segmented(&mut tab).small().children(|group| {
                    group.item(DetailsTab::Overview, s.headers.tab_overview);
                    group.item(DetailsTab::Advanced, s.headers.tab_advanced);
                });

                let url_resp = ui
                    .text(compact_url(&item.url))
                    .text_size(11.5)
                    .text_color(theme::MUTED_FG)
                    .truncate()
                    .w_fill()
                    .response();
                ui.tooltip(&url_resp, &item.url);

                let copy_lbl = if url_copied {
                    s.properties.copied
                } else {
                    s.properties.copy
                };
                if ui
                    .button(copy_lbl)
                    .outline()
                    .small()
                    .disabled(busy)
                    .clicked()
                {
                    copy_url_clicked = true;
                }

                #[cfg(not(target_os = "macos"))]
                ui.container(Style::row().w(1).h(14).mx(2).bg(theme::BORDER));

                theme::winc_window_controls(ui, false);
            });

            // Main body
            ui.container(Style::column().w_fill().h_fill().px(14).py(12).gap(10))
                .children(|ui| {
                    if tab == DetailsTab::Advanced {
                        if let Some(d) = &mut app.details {
                            headers_editor::render(
                                &mut d.header_rows,
                                &mut d.headers_paste_open,
                                &mut d.headers_paste_buf,
                                busy,
                                s,
                                ui,
                            );
                        }
                        ui.container(Style::row().w_fill().items_center().gap(8))
                            .children(|ui| {
                                if ui
                                    .button(s.headers.save_and_retry)
                                    .primary()
                                    .small()
                                    .disabled(busy || !(paused || failed))
                                    .clicked()
                                {
                                    save_headers_clicked = true;
                                }
                                if let Some(err) = &control_error {
                                    ui.text(err)
                                        .text_size(11)
                                        .text_color(theme::DANGER)
                                        .truncate()
                                        .w_fill();
                                }
                            });
                    } else {
                        // Overview Tab: Winc-style grouped metadata card + 44px FileIcon
                        ui.container(
                            Style::row()
                                .w_fill()
                                .items_center()
                                .gap(12)
                                .px(12)
                                .py(10)
                                .rounded(8)
                                .bg(theme::GROUP_BG)
                                .border(1, theme::BORDER),
                        )
                        .children(|ui| {
                            ui.container(Style::column().w_fill().gap(6))
                                .children(|ui| {
                                    // Row 1
                                    ui.container(Style::row().w_fill().gap(10)).children(|ui| {
                                        meta_field_w(
                                            ui,
                                            196.0,
                                            s.properties.status,
                                            &status_text,
                                            status_danger,
                                            status_tooltip.as_deref(),
                                        );
                                        if segments_mode {
                                            if item.total_size > 0 {
                                                meta_field_display(
                                                    ui,
                                                    s.properties.size,
                                                    TemplateTwoU64(
                                                        s.properties.segments,
                                                        "{done}",
                                                        item.downloaded,
                                                        "{total}",
                                                        item.total_size,
                                                    ),
                                                );
                                            } else {
                                                meta_field(ui, s.properties.size, "—", false, None);
                                            }
                                        } else if item.total_size > 0 {
                                            meta_field_display(
                                                ui,
                                                s.properties.size,
                                                BytesDisplay(item.total_size),
                                            );
                                        } else {
                                            meta_field(ui, s.properties.size, "—", false, None);
                                        }
                                        if active {
                                            meta_field_display(
                                                ui,
                                                s.properties.remain,
                                                eta_display(
                                                    item,
                                                    speed_info
                                                        .as_ref()
                                                        .map(|sp| sp.bps)
                                                        .unwrap_or(0),
                                                ),
                                            );
                                        } else {
                                            meta_field(ui, s.properties.remain, "—", false, None);
                                        }
                                    });
                                    // Row 2
                                    ui.container(Style::row().w_fill().gap(10)).children(|ui| {
                                        if segments_mode {
                                            meta_field_w_display(
                                                ui,
                                                196.0,
                                                s.properties.downloaded,
                                                item.downloaded,
                                            );
                                        } else {
                                            meta_field_w_display(
                                                ui,
                                                196.0,
                                                s.properties.downloaded,
                                                BytesDisplay(item.downloaded),
                                            );
                                        }
                                        if active {
                                            if let Some(sp) = speed_info.as_ref() {
                                                meta_field_display(
                                                    ui,
                                                    s.download_table.speed,
                                                    sp.fmt_display(s.download_row.speed),
                                                );
                                            } else {
                                                meta_field(
                                                    ui,
                                                    s.download_table.speed,
                                                    "—",
                                                    false,
                                                    None,
                                                );
                                            }
                                        } else {
                                            meta_field(
                                                ui,
                                                s.download_table.speed,
                                                "—",
                                                false,
                                                None,
                                            );
                                        }
                                        meta_field(
                                            ui,
                                            s.properties.resume_short,
                                            resume_text,
                                            false,
                                            None,
                                        );
                                    });
                                    // Row 3
                                    ui.container(Style::row().w_fill().gap(10)).children(|ui| {
                                        meta_field_w(
                                            ui,
                                            196.0,
                                            s.properties.proxy,
                                            proxy_display,
                                            false,
                                            None,
                                        );
                                        if item.connections == 0 {
                                            meta_field_display(
                                                ui,
                                                s.properties.conn,
                                                TemplateOneUsize(
                                                    s.properties.auto_live,
                                                    "{n}",
                                                    live_count as usize,
                                                ),
                                            );
                                        } else {
                                            meta_field_display(
                                                ui,
                                                s.properties.conn,
                                                item.connections,
                                            );
                                        }
                                        meta_field_display(
                                            ui,
                                            s.properties.speed_limit,
                                            RateLimitDisplay(
                                                item.rate_limit_bps,
                                                s.rate_limit.unlimited,
                                            ),
                                        );
                                    });
                                });

                            if let Some(bmp) = bitmap {
                                ui.image(bmp).size(44, 44);
                            } else {
                                ui.icon(IconName::File).size(38).text_color(theme::MUTED_FG);
                            }
                        });

                        // Overall Progress Bar
                        ui.container(Style::row().w_fill().items_center().gap(10))
                            .children(|ui| {
                                ui.progress(progress as f64 / 100.0).w_fill();
                                ui.text(format_args!("{progress}%"))
                                    .text_size(11.5)
                                    .font_medium()
                                    .tabular_nums(true)
                                    .text_color(theme::FG);
                            });

                        // Segmented Connection Progress Bar
                        ui.container(Style::column().w_fill().gap(5))
                            .children(|ui| {
                                let seg_count = if slices.is_empty() {
                                    live_count as usize
                                } else {
                                    slices.len()
                                };
                                ui.text(TemplateOneUsize(
                                    s.properties.connection_progress,
                                    "{n}",
                                    seg_count,
                                ))
                                .text_size(11)
                                .font_medium()
                                .text_color(theme::MUTED_FG);
                                render_connection_segments_bar(ui, slices);
                            });
                    }
                });

            // Bottom Control Bar — ALL controls locked to 26px small height!
            ui.container(
                Style::row()
                    .w_fill()
                    .items_center()
                    .gap(6)
                    .px(14)
                    .py(8)
                    .bg(theme::GROUP_BG)
                    .border_t(1, theme::BORDER),
            )
            .children(|ui| {
                if adjustable {
                    let mut p_val = item.proxy_name.clone();
                    if ui
                        .select(&mut p_val, &proxy_opts)
                        .small()
                        .w(148)
                        .disabled(!caps.proxy || control_busy.is_some())
                        .changed()
                    {
                        new_proxy = Some(p_val);
                    }

                    let mut c_val = item.connections;
                    let conn_resp = ui
                        .select(&mut c_val, &conn_opts)
                        .small()
                        .w(84)
                        .disabled(!caps.connections || control_busy.is_some())
                        .response();
                    if conn_resp.changed() {
                        new_conns = Some(c_val);
                    }
                    if !caps.connections {
                        ui.tooltip(&conn_resp, s.properties.connections_locked);
                    }

                    let mut r_val = item.rate_limit_bps;
                    let rate_changed = if custom_rate_opts.is_empty() {
                        let preset_rate_opts = [
                            (0u64, s.rate_limit.unlimited),
                            (256 * 1024, "256 KB/s"),
                            (1024 * 1024, "1 MB/s"),
                            (5 * 1024 * 1024, "5 MB/s"),
                            (10 * 1024 * 1024, "10 MB/s"),
                        ];
                        ui.select(&mut r_val, &preset_rate_opts)
                            .small()
                            .w(108)
                            .disabled(!caps.rate_limit || control_busy.is_some())
                            .changed()
                    } else {
                        ui.select(&mut r_val, &custom_rate_opts)
                            .small()
                            .w(108)
                            .disabled(!caps.rate_limit || control_busy.is_some())
                            .changed()
                    };
                    if rate_changed {
                        new_rate = Some(r_val);
                    }
                }

                ui.spacer();

                if completed {
                    if ui
                        .button(s.download_row.open)
                        .outline()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        open_file_clicked = true;
                    }
                    if ui
                        .button(s.download_row.open_folder)
                        .outline()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        open_folder_clicked = true;
                    }
                } else if failed {
                    if ui
                        .button(s.properties.retry)
                        .outline()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        retry_clicked = true;
                    }
                    if ui
                        .button(s.properties.close)
                        .outline()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        close_clicked = true;
                    }
                } else {
                    if paused {
                        if ui
                            .button(s.toolbar.resume)
                            .outline()
                            .small()
                            .disabled(busy)
                            .clicked()
                        {
                            resume_clicked = true;
                        }
                    } else if ui
                        .button(s.download_row.pause)
                        .outline()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        pause_clicked = true;
                    }
                    if ui
                        .button(s.new_download.cancel)
                        .outline()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        cancel_clicked = true;
                    }
                }
            });
        });
    });

    // Release immutable borrow on `app.downloads` before dispatching mutable actions
    let item_url_for_action = if copy_url_clicked || save_headers_clicked {
        Some(app.downloads[item_idx].url.clone())
    } else {
        None
    };
    let item_save_path_for_action = if open_file_clicked || open_folder_clicked {
        Some(app.downloads[item_idx].save_path.clone())
    } else {
        None
    };

    // Apply interactions
    if tab != prev_tab {
        if let Some(d) = &mut app.details {
            d.tab = tab;
        }
    }
    if copy_url_clicked {
        if let Some(ref url) = item_url_for_action {
            ui.copy_text(url);
        }
        if let Some(d) = &mut app.details {
            d.url_copied_until = Some(Instant::now() + Duration::from_millis(1500));
        }
    }
    if save_headers_clicked {
        if let (Some(d), Some(url)) = (&app.details, item_url_for_action) {
            let headers = rows_to_headers(&d.header_rows);
            app.spawn_refresh_and_resume(item_id, url, headers);
        }
    }
    if let Some(p) = new_proxy {
        app.spawn_details_control(item_id, DetailsControlKind::Proxy(p));
    }
    if let Some(c) = new_conns {
        app.spawn_details_control(item_id, DetailsControlKind::Connections(c));
    }
    if let Some(r) = new_rate {
        app.spawn_details_control(item_id, DetailsControlKind::RateLimit(r));
    }
    if open_file_clicked {
        if let Some(ref path) = item_save_path_for_action {
            if desktop::open_file(path).is_ok() {
                app.close_details_window();
            }
        }
    }
    if open_folder_clicked {
        if let Some(ref path) = item_save_path_for_action {
            if desktop::reveal_in_folder(path).is_ok() {
                app.close_details_window();
            }
        }
    }
    if retry_clicked {
        if let Some(d) = &mut app.details {
            d.busy = true;
            d.control_error = None;
        }
        app.spawn_redownload(item_id, true);
    }
    if close_clicked || ui.key_pressed(Key::Escape) {
        app.close_details_window();
    }
    if pause_clicked {
        app.spawn_pause(item_id);
    }
    if resume_clicked {
        app.spawn_resume(item_id);
    }
    if cancel_clicked {
        if let Some(d) = &mut app.details {
            d.busy = true;
        }
        app.spawn_delete(vec![item_id], false, true);
    }
}

fn render_fallback_shell(ui: &mut Ui<'_>, title: &str, message: &str) {
    let bar = ui.title_bar_insets();
    let left_inset = (bar.left - theme::ISLAND_MARGIN).max(14.0);
    ui.container(
        Style::column()
            .w_fill()
            .h_fill()
            .bg(theme::FRAME_BG)
            .p(theme::ISLAND_MARGIN),
    )
    .children(|ui| {
        ui.container(
            Style::column()
                .w_fill()
                .h_fill()
                .rounded(theme::RADIUS_ISLAND)
                .bg(theme::CARD_BG)
                .overflow_hidden(),
        )
        .children(|ui| {
            ui.container(
                Style::row()
                    .w_fill()
                    .h(theme::TOP_BAR_H)
                    .items_center()
                    .pl(left_inset)
                    .pr(10)
                    .gap(8)
                    .border_b(1, theme::BORDER),
            )
            .drag_window()
            .children(|ui| {
                ui.text(title)
                    .text_size(12.5)
                    .font_semibold()
                    .text_color(theme::FG);
                ui.spacer();
                theme::winc_window_controls(ui, false);
            });
            ui.container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .items_center()
                    .justify_center(),
            )
            .children(|ui| {
                ui.text(message).muted();
            });
        });
    });
}

struct TemplateOneUsize(&'static str, &'static str, usize);

impl std::fmt::Display for TemplateOneUsize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some((before, after)) = self.0.split_once(self.1) {
            write!(f, "{before}{}{after}", self.2)
        } else {
            f.write_str(self.0)
        }
    }
}

struct TemplateTwoU64(&'static str, &'static str, u64, &'static str, u64);

impl std::fmt::Display for TemplateTwoU64 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some((before, rest)) = self.0.split_once(self.1) {
            if let Some((mid, after)) = rest.split_once(self.3) {
                return write!(f, "{before}{}{mid}{}{after}", self.2, self.4);
            }
        }
        write!(f, "{} / {}", self.2, self.4)
    }
}

fn meta_field_display(ui: &mut Ui<'_>, label: &str, value: impl std::fmt::Display) {
    ui.container(
        Style::row()
            .w_fill()
            .items_center()
            .gap(5)
            .overflow_hidden(),
    )
    .children(|ui| {
        ui.text(label).text_size(11.5).text_color(theme::MUTED_FG);
        let resp = ui
            .text(&value)
            .text_size(12)
            .tabular_nums(true)
            .truncate()
            .w_fill()
            .response();
        if resp.hovered() {
            ui.tooltip(&resp, value.to_string());
        }
    });
}

fn meta_field_w_display(ui: &mut Ui<'_>, width: f32, label: &str, value: impl std::fmt::Display) {
    ui.container(
        Style::row()
            .w(width)
            .items_center()
            .gap(5)
            .overflow_hidden(),
    )
    .children(|ui| {
        ui.text(label).text_size(11.5).text_color(theme::MUTED_FG);
        let resp = ui
            .text(&value)
            .text_size(12)
            .tabular_nums(true)
            .truncate()
            .w_fill()
            .response();
        if resp.hovered() {
            ui.tooltip(&resp, value.to_string());
        }
    });
}

fn meta_field(ui: &mut Ui<'_>, label: &str, value: &str, danger: bool, tooltip: Option<&str>) {
    ui.container(
        Style::row()
            .w_fill()
            .items_center()
            .gap(5)
            .overflow_hidden(),
    )
    .children(|ui| {
        ui.text(label).text_size(11.5).text_color(theme::MUTED_FG);
        let elem = ui
            .text(value)
            .text_size(12)
            .tabular_nums(true)
            .truncate()
            .w_fill();
        let resp = if danger {
            elem.text_color(theme::DANGER).response()
        } else {
            elem.response()
        };
        ui.tooltip(&resp, tooltip.unwrap_or(value));
    });
}

fn meta_field_w(
    ui: &mut Ui<'_>,
    width: f32,
    label: &str,
    value: &str,
    danger: bool,
    tooltip: Option<&str>,
) {
    ui.container(
        Style::row()
            .w(width)
            .items_center()
            .gap(5)
            .overflow_hidden(),
    )
    .children(|ui| {
        ui.text(label).text_size(11.5).text_color(theme::MUTED_FG);
        let elem = ui
            .text(value)
            .text_size(12)
            .tabular_nums(true)
            .truncate()
            .w_fill();
        let resp = if danger {
            elem.text_color(theme::DANGER).response()
        } else {
            elem.response()
        };
        ui.tooltip(&resp, tooltip.unwrap_or(value));
    });
}

fn render_connection_segments_bar(ui: &mut Ui<'_>, slices: Rc<Vec<ConnectionSegment>>) {
    let slices_paint = Rc::clone(&slices);
    let resp = ui.canvas(Sizing::FILL, 8).paint(move |p| {
        let (w, h) = p.size();
        if slices_paint.is_empty() || w <= 0.0 {
            p.rounded(Rect::new(0.0, 0.0, w, h), 3.0, theme::SEGMENT_TRACK);
            return;
        }
        let count = slices_paint.len();
        let gap = if count > 32 {
            1.0f32
        } else if count > 16 {
            1.5f32
        } else {
            2.5f32
        };
        let total_gap = gap * (count.saturating_sub(1) as f32);
        let avail_w = (w - total_gap).max(count as f32);
        let total_weight: u64 = slices_paint
            .iter()
            .map(|s| s.weight.max(1))
            .sum::<u64>()
            .max(1);

        let mut x = 0.0f32;
        for (i, sl) in slices_paint.iter().enumerate() {
            if x >= w {
                break;
            }
            let remaining = (w - x).max(0.0);
            let seg_w = if i + 1 == count {
                remaining
            } else {
                (avail_w * (sl.weight.max(1) as f32 / total_weight as f32))
                    .max(1.0)
                    .min(remaining)
            };
            if seg_w <= 0.0 {
                break;
            }
            let track_r = 2.5f32.min(seg_w * 0.5).min(h * 0.5);
            p.rounded(Rect::new(x, 0.0, seg_w, h), track_r, theme::SEGMENT_TRACK);
            let fill_w = (seg_w * (sl.percent as f32 / 100.0)).min(seg_w);
            if fill_w > 0.0 {
                let fill_r = 2.5f32.min(fill_w * 0.5).min(h * 0.5);
                p.rounded(Rect::new(x, 0.0, fill_w, h), fill_r, theme::PRIMARY);
            }
            x += seg_w + gap;
        }
    });

    if resp.hovered() && !slices.is_empty() {
        let tip = slices
            .iter()
            .take(8)
            .map(|sl| {
                if sl.end > sl.start {
                    format!(
                        "#{} ({} – {}): {}%",
                        sl.index,
                        format_bytes(sl.start),
                        format_bytes(sl.end),
                        sl.percent
                    )
                } else {
                    format!("#{}: {}%", sl.index, sl.percent)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        ui.tooltip(&resp, &tip);
    }
}
