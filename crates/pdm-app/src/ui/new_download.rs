use crate::app::PdmApp;
use crate::bridge::FolderPickerTarget;
use crate::model::format::BytesDisplay;
use crate::model::headers::count_valid_headers;
use crate::model::url::{is_html_trap, is_http_url};
use crate::ui::{headers_editor, theme};
use cpui::{IconName, Key, Style, Ui};
use std::borrow::Cow;
use std::time::{Duration, Instant};

const CONN_PRESETS: &[u32] = &[0, 1, 4, 8, 16, 32, 64];

struct TemplateUsize(&'static str, &'static str, usize);

impl std::fmt::Display for TemplateUsize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some((before, after)) = self.0.split_once(self.1) {
            write!(f, "{before}{}{after}", self.2)
        } else {
            f.write_str(self.0)
        }
    }
}

fn connection_options(current: u32, auto_label: &str) -> Vec<(u32, String)> {
    let mut vals = CONN_PRESETS.to_vec();
    if !vals.contains(&current) {
        vals.push(current);
        vals.sort_unstable();
    }
    vals.into_iter()
        .map(|n| {
            let lbl = if n == 0 {
                auto_label.to_string()
            } else {
                n.to_string()
            };
            (n, lbl)
        })
        .collect()
}

pub fn render(app: &mut PdmApp, ui: &mut Ui<'_>) {
    let s = app.s();
    ui.set_title(s.new_download.title);

    // Keep debounce timer ticking until probe fires
    if let Some(due) = app.new_download.probe_due_at {
        let now = Instant::now();
        if now >= due {
            app.spawn_probe();
        } else {
            ui.request_repaint_after(
                due.saturating_duration_since(now)
                    .max(Duration::from_millis(50)),
            );
        }
    }

    // Refresh cached proxy options and HLS variant options before entering the UI tree
    // (zero Vec/String allocations per frame during typing or resizing).
    let _ = app.direct_proxy_select_options();
    let _ = app
        .new_download
        .variant_options(app.lang, s.new_download.quality_auto);

    let auto_label: Cow<'_, str> = if app.new_download.suggested_connections > 0 {
        Cow::Owned(
            TemplateUsize(
                s.new_download.auto_suggested,
                "{n}",
                app.new_download.suggested_connections as usize,
            )
            .to_string(),
        )
    } else {
        Cow::Borrowed(s.new_download.auto)
    };
    let current_conns = app.new_download.connections;
    let custom_conn_options = if CONN_PRESETS.contains(&current_conns) {
        Vec::new()
    } else {
        connection_options(current_conns, &auto_label)
    };

    let html_trap = app.new_download.probe.as_ref().is_some_and(|p| {
        is_html_trap(
            &app.new_download.filename,
            &app.new_download.url,
            &p.content_type,
        )
    });
    let header_count = count_valid_headers(&app.new_download.header_rows);

    let mut url_submitted = false;
    let mut trigger_browse = false;
    let mut submit_paused: Option<bool> = None;
    let mut needs_probe_reschedule = false;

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
            // Winc integrated draggable top bar inside the white card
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
                ui.icon(IconName::DownloadLine)
                    .size(14)
                    .text_color(theme::PRIMARY);
                ui.text(s.new_download.title)
                    .text_size(12.5)
                    .font_semibold()
                    .text_color(theme::FG);
                if !app.pending_new_downloads.is_empty() {
                    ui.container(
                        Style::row()
                            .h(20)
                            .items_center()
                            .px(7)
                            .rounded(5)
                            .bg(theme::PRIMARY.alpha(0.14)),
                    )
                    .children(|ui| {
                        ui.text(TemplateUsize(
                            s.new_download.queued_badge,
                            "{n}",
                            app.pending_new_downloads.len(),
                        ))
                        .text_size(11)
                        .font_medium()
                        .tabular_nums(true)
                        .text_color(theme::PRIMARY);
                    });
                }
                ui.spacer();
                theme::winc_window_controls(ui, false);
            });

            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.container(Style::column().w_fill().gap(10).p(14))
                    .children(|ui| {
                        // URL
                        ui.container(Style::column().w_fill().gap(4))
                            .children(|ui| {
                                ui.text(s.new_download.url)
                                    .text_size(11)
                                    .font_medium()
                                    .text_color(theme::MUTED_FG);
                                let resp = ui
                                    .text_input(&mut app.new_download.url)
                                    .small()
                                    .placeholder("https://example.com/file.zip")
                                    .w_fill()
                                    .response();
                                if resp.changed() {
                                    let new_u = app.new_download.url.clone();
                                    app.new_download.apply_url(new_u);
                                }
                                if resp.submitted() {
                                    url_submitted = true;
                                }
                            });

                        // Filename
                        ui.container(Style::column().w_fill().gap(4))
                            .children(|ui| {
                                ui.text(s.new_download.filename)
                                    .text_size(11)
                                    .font_medium()
                                    .text_color(theme::MUTED_FG);
                                if ui
                                    .text_input(&mut app.new_download.filename)
                                    .small()
                                    .placeholder(s.new_download.auto_detect)
                                    .w_fill()
                                    .changed()
                                {
                                    app.new_download.auto_filled = false;
                                }
                            });

                        // Save to + Browse (exact matched 26px small height!)
                        ui.container(Style::column().w_fill().gap(4))
                            .children(|ui| {
                                ui.text(s.new_download.save_to)
                                    .text_size(11)
                                    .font_medium()
                                    .text_color(theme::MUTED_FG);
                                ui.container(Style::row().w_fill().items_center().gap(6))
                                    .children(|ui| {
                                        if ui
                                            .text_input(&mut app.new_download.save_path)
                                            .small()
                                            .w_fill()
                                            .changed()
                                        {
                                            app.new_download.save_path_touched = true;
                                        }
                                        if ui
                                            .button(s.new_download.browse)
                                            .outline()
                                            .small()
                                            .clicked()
                                        {
                                            trigger_browse = true;
                                        }
                                    });
                            });

                        // Connections + Proxy (2 columns, matched 26px small selects)
                        ui.container(Style::row().w_fill().gap(10)).children(|ui| {
                            ui.container(Style::column().w_fill().gap(4))
                                .children(|ui| {
                                    ui.text(s.new_download.connections)
                                        .text_size(11)
                                        .font_medium()
                                        .text_color(theme::MUTED_FG);
                                    let conn_changed = if custom_conn_options.is_empty() {
                                        let preset_opts = [
                                            (0u32, auto_label.as_ref()),
                                            (1, "1"),
                                            (4, "4"),
                                            (8, "8"),
                                            (16, "16"),
                                            (32, "32"),
                                            (64, "64"),
                                        ];
                                        ui.select(&mut app.new_download.connections, &preset_opts)
                                            .small()
                                            .w_fill()
                                            .changed()
                                    } else {
                                        ui.select(
                                            &mut app.new_download.connections,
                                            &custom_conn_options,
                                        )
                                        .small()
                                        .w_fill()
                                        .changed()
                                    };
                                    if conn_changed {
                                        app.new_download.connection_touched = true;
                                    }
                                });
                            ui.container(Style::column().w_fill().gap(4))
                                .children(|ui| {
                                    ui.text(s.new_download.proxy)
                                        .text_size(11)
                                        .font_medium()
                                        .text_color(theme::MUTED_FG);
                                    let mut proxy_val = app.new_download.proxy_name.clone();
                                    let proxy_changed = {
                                        let proxy_options = app.direct_proxy_select_options();
                                        ui.select(&mut proxy_val, proxy_options)
                                            .small()
                                            .w_fill()
                                            .changed()
                                    };
                                    if proxy_changed {
                                        app.new_download.proxy_name = proxy_val;
                                        app.new_download.proxy_touched = true;
                                        needs_probe_reschedule = true;
                                    }
                                });
                        });

                        // Conditional HLS variant selector
                        let has_variants = app
                            .new_download
                            .probe
                            .as_ref()
                            .is_some_and(|p| p.is_hls && p.hls_variants.len() > 1);
                        if has_variants {
                            ui.container(Style::column().w_fill().gap(4))
                                .children(|ui| {
                                    ui.text(s.new_download.quality)
                                        .text_size(11)
                                        .font_medium()
                                        .text_color(theme::MUTED_FG);
                                    let mut variant_val =
                                        app.new_download.selected_variant_uri.clone();
                                    let variant_changed = {
                                        let opts = app
                                            .new_download
                                            .variant_options(app.lang, s.new_download.quality_auto);
                                        ui.select(&mut variant_val, opts).small().w_fill().changed()
                                    };
                                    if variant_changed {
                                        app.new_download.selected_variant_uri = variant_val;
                                    }
                                });
                        }

                        // Collapsible Request Headers
                        ui.container(Style::column().w_fill().gap(6))
                            .children(|ui| {
                                ui.container(Style::row().w_fill().items_center().gap(8))
                                    .children(|ui| {
                                        ui.text(s.headers.title)
                                            .text_size(11)
                                            .font_medium()
                                            .text_color(theme::MUTED_FG);
                                        let toggle_lbl = if app.new_download.show_headers {
                                            s.headers.hide
                                        } else {
                                            s.headers.show
                                        };
                                        let chevron = if app.new_download.show_headers {
                                            IconName::ChevronUp
                                        } else {
                                            IconName::ChevronDown
                                        };
                                        if ui
                                            .button(toggle_lbl)
                                            .outline()
                                            .small()
                                            .icon_end(chevron)
                                            .clicked()
                                        {
                                            app.new_download.show_headers =
                                                !app.new_download.show_headers;
                                        }
                                        if !app.new_download.show_headers && header_count > 0 {
                                            ui.text(TemplateUsize(
                                                s.headers.sent_note,
                                                "{n}",
                                                header_count,
                                            ))
                                            .text_size(11)
                                            .text_color(theme::DIM_FG)
                                            .truncate()
                                            .w_fill();
                                        }
                                    });

                                if app.new_download.show_headers {
                                    ui.container(
                                        Style::column()
                                            .w_fill()
                                            .p(10)
                                            .rounded(8)
                                            .bg(theme::GROUP_BG)
                                            .border(1, theme::BORDER),
                                    )
                                    .children(|ui| {
                                        let submitting = app.new_download.submitting;
                                        if headers_editor::render(
                                            &mut app.new_download.header_rows,
                                            &mut app.new_download.headers_paste_open,
                                            &mut app.new_download.headers_paste_buf,
                                            submitting,
                                            s,
                                            ui,
                                        ) {
                                            needs_probe_reschedule = true;
                                        }
                                    });
                                }
                            });

                        // Winc-style Probe Summary Group Card with hairline row dividers
                        ui.container(
                            Style::column()
                                .w_fill()
                                .rounded(8)
                                .bg(theme::GROUP_BG)
                                .border(1, theme::BORDER),
                        )
                        .children(|ui| {
                            if !is_http_url(&app.new_download.url)
                                && app.new_download.probe_error.is_none()
                            {
                                ui.container(Style::row().w_fill().px(12).py(10))
                                    .children(|ui| {
                                        ui.text(s.new_download.probe_idle).text_size(12).muted();
                                    });
                            } else if app.new_download.probing
                                || app.new_download.probe_due_at.is_some()
                            {
                                ui.container(Style::row().w_fill().px(12).py(10))
                                    .children(|ui| {
                                        ui.text(s.new_download.probing).text_size(12).muted();
                                    });
                            } else if let Some(info) = &app.new_download.probe {
                                let type_str = if info.content_type.is_empty() {
                                    "—"
                                } else {
                                    info.content_type.as_str()
                                };
                                let range_str = if info.supports_range {
                                    s.properties.yes
                                } else {
                                    s.properties.no
                                };
                                let final_str = if info.final_url.is_empty() {
                                    app.new_download.url.as_str()
                                } else {
                                    info.final_url.as_str()
                                };

                                if info.file_size > 0 {
                                    probe_kv_row_display(
                                        ui,
                                        s.new_download.size,
                                        BytesDisplay(info.file_size),
                                        None,
                                        false,
                                    );
                                } else {
                                    probe_kv_row(ui, s.new_download.size, "—", None, false);
                                }
                                probe_kv_row(ui, s.new_download.r#type, type_str, None, true);
                                probe_kv_row(
                                    ui,
                                    s.new_download.range,
                                    range_str,
                                    Some(if info.supports_range {
                                        theme::SUCCESS
                                    } else {
                                        theme::WARNING
                                    }),
                                    true,
                                );
                                probe_kv_row(ui, s.new_download.final_url, final_str, None, true);

                                if html_trap {
                                    ui.container(
                                        Style::row()
                                            .w_fill()
                                            .px(12)
                                            .py(8)
                                            .rounded_b(7)
                                            .bg(theme::DANGER_BG)
                                            .border_t(1, theme::BORDER),
                                    )
                                    .children(|ui| {
                                        ui.text(s.new_download.html_trap_warning)
                                            .text_size(11.5)
                                            .text_color(theme::DANGER);
                                    });
                                }
                            } else if let Some(err) = &app.new_download.probe_error {
                                ui.container(Style::column().w_fill().gap(4).px(12).py(10))
                                    .children(|ui| {
                                        ui.text(s.new_download.probe_failed)
                                            .text_size(12)
                                            .font_medium();
                                        ui.text(err).text_size(11.5).text_color(theme::DANGER);
                                        ui.text(s.new_download.probe_failed_hint)
                                            .text_size(11)
                                            .muted();
                                    });
                            }
                        });

                        if let Some(err) = &app.new_download.submit_error {
                            ui.text(format_args!("{}: {err}", s.download_error.failed))
                                .text_size(12)
                                .text_color(theme::DANGER);
                        }
                    });
            });

            // Footer Actions (Winc quiet strip)
            let can_submit =
                !app.new_download.url.trim().is_empty() && !app.new_download.submitting;
            ui.container(
                Style::row()
                    .w_fill()
                    .justify_end()
                    .items_center()
                    .gap(8)
                    .px(14)
                    .py(9)
                    .bg(theme::GROUP_BG)
                    .border_t(1, theme::BORDER),
            )
            .children(|ui| {
                if ui
                    .button(s.new_download.later)
                    .outline()
                    .small()
                    .disabled(!can_submit)
                    .clicked()
                {
                    submit_paused = Some(true);
                }
                let dl_lbl = if app.new_download.submitting {
                    s.new_download.starting
                } else {
                    s.new_download.download
                };
                if ui
                    .button(dl_lbl)
                    .primary()
                    .small()
                    .disabled(!can_submit)
                    .clicked()
                {
                    submit_paused = Some(false);
                }
            });
        });
    });

    if needs_probe_reschedule {
        app.new_download.schedule_probe_if_needed();
    }

    if url_submitted && is_http_url(&app.new_download.url) {
        let probed_current = app.new_download.last_probe_key
            == app.new_download.current_probe_key()
            && app.new_download.probe.is_some()
            && !app.new_download.probing;
        if probed_current {
            submit_paused = Some(false);
        } else {
            app.spawn_probe();
        }
    }

    if trigger_browse {
        let initial = app.new_download.save_path.clone();
        app.spawn_folder_picker(
            FolderPickerTarget::NewDownloadSavePath,
            s.new_download.save_to,
            &initial,
        );
    }

    if let Some(paused) = submit_paused {
        app.spawn_start_download(paused);
    } else if ui.key_pressed(Key::Escape) {
        app.advance_or_close_new_download();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_options_preserves_custom_value_sorted() {
        let opts = connection_options(12, "Auto");
        assert!(opts.contains(&(12, "12".into())));
        assert!(opts.windows(2).all(|w| w[0].0 < w[1].0));
    }
}

fn probe_kv_row_display(
    ui: &mut Ui<'_>,
    label: &str,
    value: impl std::fmt::Display,
    color: Option<cpui::Color>,
    divider: bool,
) {
    let mut style = Style::row()
        .w_fill()
        .items_center()
        .gap(10)
        .px(12)
        .py(6)
        .overflow_hidden();
    if divider {
        style = style.border_t(1, theme::BORDER.alpha(0.75));
    }
    ui.container(style).children(|ui| {
        ui.container(Style::row().w(84)).children(|ui| {
            ui.text(label).text_size(11.5).text_color(theme::MUTED_FG);
        });
        let txt = ui
            .text(value)
            .text_size(12)
            .tabular_nums(true)
            .truncate()
            .w_fill();
        if let Some(c) = color {
            txt.text_color(c);
        }
    });
}

fn probe_kv_row(
    ui: &mut Ui<'_>,
    label: &str,
    value: &str,
    color: Option<cpui::Color>,
    divider: bool,
) {
    let mut style = Style::row()
        .w_fill()
        .items_center()
        .gap(10)
        .px(12)
        .py(6)
        .overflow_hidden();
    if divider {
        style = style.border_t(1, theme::BORDER.alpha(0.75));
    }
    ui.container(style).children(|ui| {
        ui.container(Style::row().w(84)).children(|ui| {
            ui.text(label).text_size(11.5).text_color(theme::MUTED_FG);
        });
        let txt = ui
            .text(value)
            .text_size(12)
            .tabular_nums(true)
            .truncate()
            .w_fill();
        let resp = if let Some(c) = color {
            txt.text_color(c).response()
        } else {
            txt.response()
        };
        if value != "—" && value.len() > 24 {
            ui.tooltip(&resp, value);
        }
    });
}
