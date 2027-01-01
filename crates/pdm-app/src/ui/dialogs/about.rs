use crate::app::{AboutDialogState, PdmApp, VERSION};
use crate::desktop;
use crate::model::format::format_bytes;
use crate::ui::theme;
use cpui::{IconName, Style, Ui};

pub fn render(app: &mut PdmApp, st: &mut AboutDialogState, ui: &mut Ui<'_>) -> bool {
    let s = app.s();
    let mut trigger_check = false;
    let mut install_req: Option<(String, String)> = None;
    let mut download_url: Option<String> = None;

    let mut proxy_names: Vec<String> = app.settings.proxies.keys().cloned().collect();
    proxy_names.sort();
    let mut proxy_options: Vec<(String, String)> = Vec::with_capacity(proxy_names.len() + 1);
    proxy_options.push((String::new(), s.about.no_proxy.to_string()));
    for name in &proxy_names {
        proxy_options.push((name.clone(), name.clone()));
    }

    let busy = st.checking || st.installing;

    ui.container(Style::column().w_fill().gap(10))
        .children(|ui| {
            ui.container(Style::column().w_fill().items_center().gap(4))
                .children(|ui| {
                    ui.text("ProxyDownloadManager")
                        .text_size(16)
                        .font_semibold();
                    ui.text(format!("{} {VERSION}", s.about.version))
                        .text_size(12)
                        .muted();
                    ui.text(s.about.description).text_size(12).muted();
                    ui.text(s.about.tech_stack).text_size(12).muted();
                });

            ui.container(Style::row().w_fill().items_center().gap(8))
                .children(|ui| {
                    ui.select(&mut st.proxy_name, &proxy_options)
                        .small()
                        .disabled(busy)
                        .w_fill();
                    let btn_label = if st.checking {
                        s.about.checking
                    } else {
                        s.about.check_update
                    };
                    if ui
                        .button(btn_label)
                        .outline()
                        .small()
                        .icon(IconName::Refresh)
                        .disabled(busy)
                        .clicked()
                    {
                        trigger_check = true;
                    }
                });

            if let Some(info) = &st.update_info {
                if !info.has_update {
                    ui.container(
                        Style::row()
                            .w_fill()
                            .p(8)
                            .rounded(6)
                            .bg(theme::SUCCESS_BG)
                            .border(1, theme::SUCCESS.alpha(0.4)),
                    )
                    .children(|ui| {
                        ui.text(s.about.up_to_date).text_color(theme::SUCCESS);
                    });
                } else {
                    ui.container(
                        Style::column()
                            .w_fill()
                            .gap(8)
                            .p(10)
                            .rounded(6)
                            .bg(theme::WARNING_BG)
                            .border(1, theme::WARNING.alpha(0.4)),
                    )
                    .children(|ui| {
                        ui.text(format!(
                            "{} {} → {}",
                            s.about.version, info.current_version, info.latest_version
                        ))
                        .font_semibold();

                        if let Some(rec) = info.assets.iter().find(|a| a.recommended) {
                            let primary_lbl = if st.installing {
                                s.about.updating.to_string()
                            } else {
                                format!("{} ({})", s.about.update_and_restart, rec.name)
                            };
                            ui.container(Style::row().w_fill().items_center().gap(6))
                                .children(|ui| {
                                    if ui
                                        .button(primary_lbl)
                                        .primary()
                                        .small()
                                        .disabled(busy)
                                        .clicked()
                                    {
                                        install_req = Some((rec.url.clone(), rec.name.clone()));
                                    }
                                    if ui
                                        .button(s.about.download_update)
                                        .outline()
                                        .small()
                                        .disabled(busy)
                                        .clicked()
                                    {
                                        download_url = Some(rec.url.clone());
                                    }
                                });
                        }

                        if st.installing {
                            if let Some((done, total)) = st.install_progress {
                                let frac = if total > 0 {
                                    (done as f64 / total as f64).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                ui.container(Style::column().w_fill().gap(4))
                                    .children(|ui| {
                                        if total > 0 {
                                            ui.progress(frac).w_fill();
                                        }
                                        let msg = if total > 0 {
                                            format!(
                                                "{} {} / {}",
                                                s.about.updating,
                                                format_bytes(done),
                                                format_bytes(total)
                                            )
                                        } else {
                                            format!("{} {}", s.about.updating, format_bytes(done))
                                        };
                                        ui.text(msg)
                                            .text_size(11.5)
                                            .tabular_nums(true)
                                            .text_color(theme::MUTED_FG);
                                    });
                            }
                        }

                        for asset in info.assets.iter().filter(|a| !a.recommended) {
                            if ui
                                .button(&asset.name)
                                .outline()
                                .small()
                                .disabled(busy)
                                .clicked()
                            {
                                download_url = Some(asset.url.clone());
                            }
                        }
                        if !info.release_notes.is_empty() {
                            ui.scroll()
                                .w_fill()
                                .h(120)
                                .bg_muted()
                                .rounded_sm()
                                .children(|ui| {
                                    ui.container(Style::column().p(8)).children(|ui| {
                                        ui.text(&info.release_notes).mono().text_size(12);
                                    });
                                });
                        }
                        if ui.button(s.about.release_page).link().small().clicked() {
                            let _ = desktop::open_url(&info.release_url);
                        }
                    });
                }
            }

            if let Some(err) = &st.error {
                ui.text(format!("{}: {err}", s.about.update_check_failed))
                    .text_size(12)
                    .text_color(theme::DANGER);
            }
        });

    if trigger_check {
        st.checking = true;
        st.error = None;
        app.spawn_update_check(st.proxy_name.clone());
    }

    if let Some((url, name)) = install_req {
        st.installing = true;
        st.install_progress = Some((0, 0));
        st.error = None;
        app.spawn_install_update(url, name, st.proxy_name.clone());
    }

    if let Some(url) = download_url {
        app.open_new_download_window(Some(url));
        return true;
    }

    false
}
