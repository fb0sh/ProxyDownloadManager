use crate::app::{AboutDialogState, AppUpdateState, PdmApp, VERSION};
use crate::desktop;
use crate::model::format::BytesDisplay;
use crate::ui::theme;
use cpui::{IconName, Style, Ui};

pub fn render(app: &mut PdmApp, st: &mut AboutDialogState, ui: &mut Ui<'_>) -> bool {
    let s = app.s();
    let mut trigger_check = false;
    let mut start_download = false;
    let mut do_restart = false;
    let mut manual_download_url: Option<String> = None;

    let default_proxy = app.settings.default_proxy.clone();
    let proxy_names = app.sorted_proxy_names();
    let mut proxy_options: Vec<(String, String)> = Vec::with_capacity(proxy_names.len() + 1);
    proxy_options.push((String::new(), s.about.no_proxy.to_string()));
    for name in proxy_names {
        let label = if !default_proxy.is_empty() && name == &default_proxy {
            s.about.update_proxy_default.replace("{name}", name)
        } else {
            name.clone()
        };
        proxy_options.push((name.clone(), label));
    }

    let checking = matches!(app.app_update, AppUpdateState::Checking { .. });
    let downloading = matches!(app.app_update, AppUpdateState::Downloading { .. });
    let busy = checking || downloading;

    ui.container(Style::column().w_fill().gap(10))
        .children(|ui| {
            ui.container(Style::column().w_fill().items_center().gap(4))
                .children(|ui| {
                    ui.text("ProxyDownloadManager")
                        .text_size(16)
                        .font_semibold();
                    ui.text(format_args!("{} {VERSION}", s.about.version))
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
                    let btn_label = if checking {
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

            match &app.app_update {
                AppUpdateState::UpToDate => {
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
                }
                AppUpdateState::Available { info, .. }
                | AppUpdateState::Downloading { info, .. }
                | AppUpdateState::Ready { info, .. }
                | AppUpdateState::Failed {
                    info: Some(info), ..
                } => {
                    ui.container(
                        Style::column()
                            .w_fill()
                            .gap(8)
                            .p(10)
                            .rounded(6)
                            .bg(theme::GROUP_BG)
                            .border(1, theme::BORDER),
                    )
                    .children(|ui| {
                        ui.text(format_args!(
                            "{} {} → {}",
                            s.about.version, info.current_version, info.latest_version
                        ))
                        .font_semibold();

                        match &app.app_update {
                            AppUpdateState::Ready { .. } => {
                                if ui
                                    .button(s.about.status_restart)
                                    .primary()
                                    .small()
                                    .icon(IconName::Refresh)
                                    .clicked()
                                {
                                    do_restart = true;
                                }
                            }
                            AppUpdateState::Downloading {
                                proxy_name,
                                downloaded,
                                total,
                                percent,
                                ..
                            } => {
                                let via = if proxy_name.is_empty() {
                                    s.new_download.direct
                                } else {
                                    proxy_name.as_str()
                                };
                                ui.container(Style::column().w_fill().gap(4))
                                    .children(|ui| {
                                        if *total > 0 {
                                            ui.progress(*percent as f64 / 100.0).w_fill();
                                        }
                                        if *total > 0 {
                                            ui.text(format_args!(
                                                "{} {}%  ·  {} / {}  ·  {}",
                                                s.about.updating,
                                                percent,
                                                BytesDisplay(*downloaded),
                                                BytesDisplay(*total),
                                                via
                                            ))
                                            .text_size(11.5)
                                            .tabular_nums(true)
                                            .text_color(theme::MUTED_FG);
                                        } else {
                                            ui.text(format_args!(
                                                "{} {}  ·  {}",
                                                s.about.updating,
                                                BytesDisplay(*downloaded),
                                                via
                                            ))
                                            .text_size(11.5)
                                            .tabular_nums(true)
                                            .text_color(theme::MUTED_FG);
                                        }
                                    });
                            }
                            _ => {
                                if let Some(rec) = info.assets.iter().find(|a| a.recommended) {
                                    ui.container(Style::column().w_fill().gap(6))
                                        .children(|ui| {
                                            let name_resp = ui
                                                .text(&rec.name)
                                                .mono()
                                                .text_size(11.5)
                                                .text_color(theme::MUTED_FG)
                                                .truncate()
                                                .w_fill()
                                                .response();
                                            ui.tooltip(&name_resp, &rec.name);
                                            ui.container(
                                                Style::row().w_fill().items_center().gap(6),
                                            )
                                            .children(
                                                |ui| {
                                                    if ui
                                                        .button(s.about.update_and_restart)
                                                        .primary()
                                                        .small()
                                                        .icon(IconName::DownloadLine)
                                                        .disabled(busy)
                                                        .clicked()
                                                    {
                                                        start_download = true;
                                                    }
                                                    if ui
                                                        .button(s.about.download_update)
                                                        .outline()
                                                        .small()
                                                        .disabled(busy)
                                                        .clicked()
                                                    {
                                                        manual_download_url = Some(rec.url.clone());
                                                    }
                                                },
                                            );
                                        });
                                }
                            }
                        }

                        if let AppUpdateState::Failed { error, .. } = &app.app_update {
                            ui.text(format_args!("{}: {error}", s.about.update_failed))
                                .text_size(11.5)
                                .text_color(theme::DANGER);
                        }

                        for asset in info.assets.iter().filter(|a| !a.recommended) {
                            if ui
                                .button(&asset.name)
                                .outline()
                                .small()
                                .w_fill()
                                .disabled(busy)
                                .clicked()
                            {
                                manual_download_url = Some(asset.url.clone());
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
                AppUpdateState::Failed {
                    info: None, error, ..
                } => {
                    ui.text(format_args!("{}: {error}", s.about.update_check_failed))
                        .text_size(12)
                        .text_color(theme::DANGER);
                }
                AppUpdateState::Idle | AppUpdateState::Checking { .. } => {}
            }
        });

    if trigger_check {
        app.spawn_update_check(st.proxy_name.clone(), false);
    }

    if start_download {
        app.start_update_download(Some(st.proxy_name.clone()));
    }

    if do_restart {
        app.apply_ready_update_and_restart();
        return app.is_quitting();
    }

    if let Some(url) = manual_download_url {
        app.open_new_download_window(Some(url));
        return true;
    }

    false
}
