use crate::app::{
    DetailsTab, PdmApp, DETAILS_HEIGHT_ADVANCED, DETAILS_HEIGHT_OVERVIEW, DETAILS_WIDTH,
};
use crate::bridge::DetailsControlKind;
use crate::desktop;
use crate::model::format::{
    error_detail, failure_text, format_bytes, format_rate_limit, is_active_status, is_failed,
    is_segment_item, status_label,
};
use crate::model::headers::rows_to_headers;
use crate::model::progress::{
    connection_segments, live_connection_count, overall_percent, ConnectionSegment,
};
use crate::model::runtime_controls::runtime_control_capabilities;
use crate::model::speed::compute_eta;
use crate::model::url::compact_url;
use crate::ui::main_window::winc_segment_tab;
use crate::ui::{headers_editor, theme};
use cpui::{IconName, Rect, Sizing, Style, Ui};
use pdm_core::types::DownloadStatus;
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
        ui.container(
            Style::column()
                .w_fill()
                .h_fill()
                .bg(theme::FRAME_BG)
                .items_center()
                .justify_center(),
        )
        .children(|ui| {
            ui.text("No download selected").muted();
        });
        return;
    };

    let Some(item) = app.downloads.iter().find(|d| d.id == download_id).cloned() else {
        ui.container(
            Style::column()
                .w_fill()
                .h_fill()
                .bg(theme::FRAME_BG)
                .items_center()
                .justify_center(),
        )
        .children(|ui| {
            ui.text(s.download_table.loading).muted();
        });
        return;
    };

    if !item.file_name.is_empty() {
        ui.set_title(&item.file_name);
    }

    if is_active_status(&item.status) {
        ui.request_repaint_after(Duration::from_secs(1));
    }

    // Ensure headers are seeded once per download ID & adjust window height on tab switch
    let (tab, url_copied, busy, control_busy, control_error) = {
        let d = app.details.as_mut().unwrap();
        d.ensure_headers_seeded(&item);
        let target_h = match d.tab {
            DetailsTab::Overview => DETAILS_HEIGHT_OVERVIEW,
            DetailsTab::Advanced => DETAILS_HEIGHT_ADVANCED,
        };
        if (d.last_applied_height - target_h).abs() > 1.0 {
            d.last_applied_height = target_h;
            ui.set_window_size(DETAILS_WIDTH, target_h);
        }
        let copied = d
            .url_copied_until
            .is_some_and(|until| Instant::now() < until);
        if copied {
            ui.request_repaint_after(Duration::from_millis(400));
        }
        (
            d.tab,
            copied,
            d.busy || d.control_busy.is_some(),
            d.control_busy,
            d.control_error.clone(),
        )
    };

    let speed_info = app.speed_tracker.speed(item.id);
    let active = is_active_status(&item.status);
    let failed = is_failed(&item.status);
    let completed = matches!(item.status, DownloadStatus::Completed);
    let paused = matches!(item.status, DownloadStatus::Paused);
    let adjustable = !failed && !completed;
    let caps = runtime_control_capabilities(&item);
    let segments_mode = is_segment_item(&item.content_type, &item.file_name);
    let progress = overall_percent(item.downloaded, item.total_size, &item.status);

    let (fail_code, fail_msg) = failure_text(&item.status, &item.error_message);
    let fail_detail = error_detail(fail_code, &fail_msg);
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
        if !fail_detail.is_empty() {
            Some(fail_detail)
        } else if !fail_msg.is_empty() {
            Some(fail_msg)
        } else {
            None
        }
    } else {
        None
    };

    let live_count = live_connection_count(&item);
    let conn_label = if item.connections == 0 {
        s.properties
            .auto_live
            .replace("{n}", &live_count.to_string())
    } else {
        item.connections.to_string()
    };
    let slices = connection_segments(
        &item.parts,
        if item.parts.is_empty() { live_count } else { 0 },
        &item.status,
    );

    let size_text = if segments_mode {
        if item.total_size > 0 {
            s.properties
                .segments
                .replace("{done}", &item.downloaded.to_string())
                .replace("{total}", &item.total_size.to_string())
        } else {
            "—".to_string()
        }
    } else if item.total_size > 0 {
        format_bytes(item.total_size)
    } else {
        "—".to_string()
    };
    let downloaded_text = if segments_mode {
        item.downloaded.to_string()
    } else {
        format_bytes(item.downloaded)
    };
    let remain_text = if active {
        speed_info
            .as_ref()
            .map(|sp| compute_eta(&item, sp.bps))
            .unwrap_or_else(|| "—".to_string())
    } else {
        "—".to_string()
    };
    let speed_text = if active {
        speed_info
            .as_ref()
            .map(|sp| sp.display(s.download_row.speed))
            .unwrap_or_else(|| "—".to_string())
    } else {
        "—".to_string()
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
    let rate_display = format_rate_limit(item.rate_limit_bps, s.rate_limit.unlimited);

    // Dropdown options for runtime controls
    let mut proxy_names: Vec<String> = app.settings.proxies.keys().cloned().collect();
    proxy_names.sort();
    if !item.proxy_name.is_empty() && !proxy_names.contains(&item.proxy_name) {
        proxy_names.insert(0, item.proxy_name.clone());
    }
    let mut proxy_opts: Vec<(String, String)> = Vec::with_capacity(proxy_names.len() + 1);
    proxy_opts.push((String::new(), s.new_download.no_proxy.to_string()));
    for name in &proxy_names {
        proxy_opts.push((name.clone(), name.clone()));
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

    let rate_opts: Vec<(u64, String)> = with_current_u64(RATE_OPTIONS, item.rate_limit_bps)
        .into_iter()
        .map(|bps| (bps, format_rate_limit(bps, s.rate_limit.unlimited)))
        .collect();

    let bitmap = app.icon_cache.get(item.id).cloned();

    let mut switch_tab: Option<DetailsTab> = None;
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

    // Winc window frame + floating island card
    ui.container(Style::column().w_fill().h_fill().bg(theme::FRAME_BG).p(10))
        .children(|ui| {
            ui.container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .rounded(10)
                    .bg(theme::CARD_BG)
                    .border(1, theme::CARD_BORDER)
                    .overflow_hidden(),
            )
            .children(|ui| {
                // Main body
                ui.container(
                    Style::column()
                        .w_fill()
                        .h_fill()
                        .px(14)
                        .pt(12)
                        .pb(10)
                        .gap(10),
                )
                .children(|ui| {
                    // Top bar: Compact URL + Copy + Winc Segmented Tabs
                    ui.container(Style::row().w_fill().items_center().gap(8))
                        .children(|ui| {
                            ui.container(
                                Style::row()
                                    .items_center()
                                    .gap(2)
                                    .p(2)
                                    .rounded(7)
                                    .bg(theme::SEGMENT_TRACK),
                            )
                            .children(|ui| {
                                if winc_segment_tab(
                                    ui,
                                    s.headers.tab_overview,
                                    None,
                                    tab == DetailsTab::Overview,
                                ) {
                                    switch_tab = Some(DetailsTab::Overview);
                                }
                                if winc_segment_tab(
                                    ui,
                                    s.headers.tab_advanced,
                                    None,
                                    tab == DetailsTab::Advanced,
                                ) {
                                    switch_tab = Some(DetailsTab::Advanced);
                                }
                            });

                            let url_resp = ui
                                .text(compact_url(&item.url))
                                .text_size(12)
                                .muted()
                                .truncate()
                                .w_fill()
                                .response();
                            ui.tooltip(&url_resp, &item.url);

                            let copy_lbl = if url_copied { "OK" } else { s.properties.copy };
                            if ui
                                .button(copy_lbl)
                                .outline()
                                .small()
                                .disabled(busy)
                                .clicked()
                            {
                                copy_url_clicked = true;
                            }
                        });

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
                                    .disabled(busy)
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
                        // Overview Tab: Winc-style grouped metadata card + 52px FileIcon
                        ui.container(
                            Style::row()
                                .w_fill()
                                .items_center()
                                .gap(12)
                                .p(10)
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
                                            215.0,
                                            s.properties.status,
                                            &status_text,
                                            failed,
                                            status_tooltip.as_deref(),
                                        );
                                        meta_field(ui, s.properties.size, &size_text, false, None);
                                        meta_field(
                                            ui,
                                            s.properties.remain,
                                            &remain_text,
                                            false,
                                            None,
                                        );
                                    });
                                    // Row 2
                                    ui.container(Style::row().w_fill().gap(10)).children(|ui| {
                                        meta_field_w(
                                            ui,
                                            215.0,
                                            s.properties.downloaded,
                                            &downloaded_text,
                                            false,
                                            None,
                                        );
                                        meta_field(
                                            ui,
                                            s.download_table.speed,
                                            &speed_text,
                                            false,
                                            None,
                                        );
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
                                            215.0,
                                            s.properties.proxy,
                                            proxy_display,
                                            false,
                                            None,
                                        );
                                        meta_field(ui, s.properties.conn, &conn_label, false, None);
                                        meta_field(
                                            ui,
                                            s.properties.speed_limit,
                                            &rate_display,
                                            false,
                                            None,
                                        );
                                    });
                                });

                            if let Some(bmp) = &bitmap {
                                ui.image(bmp).size(48, 48);
                            } else {
                                ui.icon(IconName::File).size(42).text_color(theme::MUTED_FG);
                            }
                        });

                        // Overall Progress Bar
                        ui.container(Style::row().w_fill().items_center().gap(10))
                            .children(|ui| {
                                ui.progress(progress as f64 / 100.0).w_fill();
                                ui.text(format!("{progress}%"))
                                    .text_size(12)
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
                                ui.text(
                                    s.properties
                                        .connection_progress
                                        .replace("{n}", &seg_count.to_string()),
                                )
                                .text_size(11)
                                .font_medium()
                                .muted();
                                render_connection_segments_bar(ui, &slices);
                            });
                    }
                });

                // Bottom Control Bar (Winc quiet strip inside card)
                ui.container(
                    Style::row()
                        .w_fill()
                        .items_center()
                        .gap(6)
                        .px(12)
                        .py(8)
                        .bg(theme::GROUP_BG)
                        .border_t(1, theme::BORDER),
                )
                .children(|ui| {
                    if adjustable {
                        let mut p_val = item.proxy_name.clone();
                        if ui
                            .select(&mut p_val, &proxy_opts)
                            .w(170)
                            .disabled(!caps.proxy || control_busy.is_some())
                            .changed()
                        {
                            new_proxy = Some(p_val);
                        }

                        let mut c_val = item.connections;
                        let conn_resp = ui
                            .select(&mut c_val, &conn_opts)
                            .w(92)
                            .disabled(!caps.connections || control_busy.is_some())
                            .response();
                        if conn_resp.changed() {
                            new_conns = Some(c_val);
                        }
                        if !caps.connections {
                            ui.tooltip(&conn_resp, s.properties.connections_locked);
                        }

                        let mut r_val = item.rate_limit_bps;
                        if ui
                            .select(&mut r_val, &rate_opts)
                            .w(122)
                            .disabled(!caps.rate_limit || control_busy.is_some())
                            .changed()
                        {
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

    // Apply interactions
    if let Some(next_tab) = switch_tab {
        if let Some(d) = &mut app.details {
            d.tab = next_tab;
        }
    }
    if copy_url_clicked {
        ui.copy_text(&item.url);
        if let Some(d) = &mut app.details {
            d.url_copied_until = Some(Instant::now() + Duration::from_millis(1500));
        }
    }
    if save_headers_clicked {
        if let Some(d) = &app.details {
            let headers = rows_to_headers(&d.header_rows);
            app.spawn_refresh_and_resume(item.id, item.url.clone(), headers);
        }
    }
    if let Some(p) = new_proxy {
        app.spawn_details_control(item.id, DetailsControlKind::Proxy(p));
    }
    if let Some(c) = new_conns {
        app.spawn_details_control(item.id, DetailsControlKind::Connections(c));
    }
    if let Some(r) = new_rate {
        app.spawn_details_control(item.id, DetailsControlKind::RateLimit(r));
    }
    if open_file_clicked && desktop::open_file(&item.save_path).is_ok() {
        app.close_details_window();
    }
    if open_folder_clicked && desktop::reveal_in_folder(&item.save_path).is_ok() {
        app.close_details_window();
    }
    if retry_clicked {
        if let Some(d) = &mut app.details {
            d.busy = true;
            d.control_error = None;
        }
        app.spawn_redownload(item.id, true);
    }
    if close_clicked {
        app.close_details_window();
    }
    if pause_clicked {
        app.spawn_pause(item.id);
    }
    if resume_clicked {
        app.spawn_resume(item.id);
    }
    if cancel_clicked {
        if let Some(d) = &mut app.details {
            d.busy = true;
        }
        app.spawn_delete(vec![item.id], false, true);
    }
}

fn meta_field(ui: &mut Ui<'_>, label: &str, value: &str, danger: bool, tooltip: Option<&str>) {
    ui.container(Style::row().w_fill().gap(5).overflow_hidden())
        .children(|ui| {
            ui.text(label).text_size(12).muted();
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
    ui.container(Style::row().w(width).gap(5).overflow_hidden())
        .children(|ui| {
            ui.text(label).text_size(12).muted();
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

fn render_connection_segments_bar(ui: &mut Ui<'_>, slices: &[ConnectionSegment]) {
    let slices_owned = slices.to_vec();
    let tip = if slices_owned.is_empty() {
        String::new()
    } else {
        slices_owned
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
            .join("\n")
    };

    let resp = ui.canvas(Sizing::FILL, 10).paint(move |p| {
        let (w, h) = p.size();
        if slices_owned.is_empty() || w <= 0.0 {
            p.rounded(Rect::new(0.0, 0.0, w, h), 3.0, theme::SEGMENT_TRACK);
            return;
        }
        let gap = 2.0f32;
        let count = slices_owned.len();
        let total_gap = gap * (count.saturating_sub(1) as f32);
        let avail_w = (w - total_gap).max(count as f32);
        let total_weight: u64 = slices_owned
            .iter()
            .map(|s| s.weight.max(1))
            .sum::<u64>()
            .max(1);

        let mut x = 0.0f32;
        for (i, sl) in slices_owned.iter().enumerate() {
            let seg_w = if i + 1 == count {
                (w - x).max(1.0)
            } else {
                (avail_w * (sl.weight.max(1) as f32 / total_weight as f32)).max(1.0)
            };
            p.rounded(Rect::new(x, 0.0, seg_w, h), 2.5, theme::SEGMENT_TRACK);
            let fill_w = seg_w * (sl.percent as f32 / 100.0);
            if fill_w > 0.0 {
                p.rounded(Rect::new(x, 0.0, fill_w, h), 2.5, theme::PRIMARY);
            }
            x += seg_w + gap;
        }
    });

    if !tip.is_empty() {
        ui.tooltip(&resp, &tip);
    }
}
