use crate::app::{PdmApp, SettingsDialogState, SettingsTab};
use crate::bridge::FolderPickerTarget;
use crate::desktop;
use crate::ui::dialogs::proxy_table;
use crate::ui::theme;
use cpui::{IconName, Style, Ui};
use pdm_core::types::FileConflictPolicy;

fn select_u32_options(
    presets: &[u32],
    current: u32,
    zero_label: Option<&str>,
) -> Vec<(u32, String)> {
    let mut vals = presets.to_vec();
    if !vals.contains(&current) {
        vals.push(current);
        vals.sort_unstable();
    }
    vals.into_iter()
        .map(|v| {
            let lbl = if v == 0 {
                zero_label.unwrap_or("0").to_string()
            } else {
                v.to_string()
            };
            (v, lbl)
        })
        .collect()
}

pub fn render(app: &mut PdmApp, st: &mut SettingsDialogState, ui: &mut Ui<'_>) -> bool {
    let s = app.s();
    let mut close = false;
    let mut do_save = false;
    let mut browse_download_dir = false;
    let mut browse_home_dir = false;

    ui.container(Style::column().w_fill().gap(12))
        .children(|ui| {
            // Winc-style two-pane Settings: slim left category sidebar + clean grouped rows on right
            ui.container(Style::row().w_fill().h(380).gap(14))
                .children(|ui| {
                    // ── Left Sidebar Navigation ──────────────────────────
                    ui.container(
                        Style::column()
                            .w(148)
                            .h_fill()
                            .gap(2)
                            .pr(12)
                            .border_r(1, theme::BORDER),
                    )
                    .children(|ui| {
                        let nav_items = [
                            (
                                SettingsTab::Download,
                                IconName::DownloadLine,
                                s.settings.download,
                            ),
                            (SettingsTab::Network, IconName::Globe, s.settings.network),
                            (SettingsTab::App, IconName::Settings, s.settings.app),
                        ];
                        for (tab, icon, label) in nav_items {
                            let active = st.tab == tab;
                            let mut style = Style::row()
                                .w_fill()
                                .h(30)
                                .items_center()
                                .gap(8)
                                .px(10)
                                .rounded(6);
                            if active {
                                style = style.bg(theme::NAV_ACTIVE);
                            }
                            let (_, resp) = ui
                                .container(style)
                                .hover(|s| if active { s } else { s.bg(theme::ROW_HOVER) })
                                .children_with_response(|ui| {
                                    ui.icon(icon).size(14).text_color(if active {
                                        theme::FG
                                    } else {
                                        theme::MUTED_FG
                                    });
                                    let txt = ui.text(label).text_size(12.5);
                                    if active {
                                        txt.font_medium().text_color(theme::FG);
                                    } else {
                                        txt.text_color(theme::MUTED_FG);
                                    }
                                });
                            if resp.clicked() {
                                st.tab = tab;
                            }
                        }
                    });

                    // ── Right Content Pane ───────────────────────────────
                    ui.scroll().w_fill().h_fill().children(|ui| {
                        ui.container(Style::column().w_fill().gap(14).pr(4))
                            .children(|ui| match st.tab {
                                SettingsTab::Download => {
                                    // Path card
                                    winc_group(ui, s.settings.download_dir, |ui| {
                                        ui.container(
                                            Style::row()
                                                .w_fill()
                                                .items_center()
                                                .gap(8)
                                                .px(12)
                                                .py(10),
                                        )
                                        .children(|ui| {
                                            ui.text_input(&mut st.draft.download_dir)
                                                .small()
                                                .w_fill();
                                            if ui
                                                .button(s.settings.browse)
                                                .outline()
                                                .small()
                                                .clicked()
                                            {
                                                browse_download_dir = true;
                                            }
                                        });
                                    });

                                    // Engine / concurrency grouped rows
                                    winc_group(ui, s.settings.download, |ui| {
                                        winc_setting_row(
                                            ui,
                                            s.settings.max_threads,
                                            Some(s.settings.default_threads_hint),
                                            false,
                                            |ui| {
                                                const THREAD_PRESETS: &[u32] =
                                                    &[0, 4, 8, 16, 32, 64];
                                                if THREAD_PRESETS
                                                    .contains(&st.draft.max_connections)
                                                {
                                                    let opts = [
                                                        (0u32, s.new_download.auto),
                                                        (4, "4"),
                                                        (8, "8"),
                                                        (16, "16"),
                                                        (32, "32"),
                                                        (64, "64"),
                                                    ];
                                                    ui.select(&mut st.draft.max_connections, &opts)
                                                        .small()
                                                        .w(128);
                                                } else {
                                                    let thread_opts = select_u32_options(
                                                        THREAD_PRESETS,
                                                        st.draft.max_connections,
                                                        Some(s.new_download.auto),
                                                    );
                                                    ui.select(
                                                        &mut st.draft.max_connections,
                                                        &thread_opts,
                                                    )
                                                    .small()
                                                    .w(128);
                                                }
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.max_active,
                                            Some(s.settings.max_active_hint),
                                            true,
                                            |ui| {
                                                const ACTIVE_PRESETS: &[u32] =
                                                    &[0, 1, 2, 4, 8, 16, 32];
                                                if ACTIVE_PRESETS
                                                    .contains(&st.draft.max_active_downloads)
                                                {
                                                    let opts = [
                                                        (0u32, s.settings.unlimited),
                                                        (1, "1"),
                                                        (2, "2"),
                                                        (4, "4"),
                                                        (8, "8"),
                                                        (16, "16"),
                                                        (32, "32"),
                                                    ];
                                                    ui.select(
                                                        &mut st.draft.max_active_downloads,
                                                        &opts,
                                                    )
                                                    .small()
                                                    .w(128);
                                                } else {
                                                    let active_opts = select_u32_options(
                                                        ACTIVE_PRESETS,
                                                        st.draft.max_active_downloads,
                                                        Some(s.settings.unlimited),
                                                    );
                                                    ui.select(
                                                        &mut st.draft.max_active_downloads,
                                                        &active_opts,
                                                    )
                                                    .small()
                                                    .w(128);
                                                }
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.max_retries,
                                            None,
                                            true,
                                            |ui| {
                                                const RETRY_PRESETS: &[u32] = &[3, 5, 10, 20, 50];
                                                if RETRY_PRESETS.contains(&st.draft.max_retries) {
                                                    let opts = [
                                                        (3u32, "3"),
                                                        (5, "5"),
                                                        (10, "10"),
                                                        (20, "20"),
                                                        (50, "50"),
                                                    ];
                                                    ui.select(&mut st.draft.max_retries, &opts)
                                                        .small()
                                                        .w(128);
                                                } else {
                                                    let retry_opts = select_u32_options(
                                                        RETRY_PRESETS,
                                                        st.draft.max_retries,
                                                        None,
                                                    );
                                                    ui.select(
                                                        &mut st.draft.max_retries,
                                                        &retry_opts,
                                                    )
                                                    .small()
                                                    .w(128);
                                                }
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.file_conflict,
                                            None,
                                            true,
                                            |ui| {
                                                let conflict_opts = [
                                                    (
                                                        FileConflictPolicy::Rename,
                                                        s.settings.conflict_rename,
                                                    ),
                                                    (
                                                        FileConflictPolicy::Overwrite,
                                                        s.settings.conflict_overwrite,
                                                    ),
                                                    (
                                                        FileConflictPolicy::Ask,
                                                        s.settings.conflict_ask,
                                                    ),
                                                    (
                                                        FileConflictPolicy::Skip,
                                                        s.settings.conflict_skip,
                                                    ),
                                                ];
                                                ui.select(
                                                    &mut st.draft.file_conflict,
                                                    &conflict_opts,
                                                )
                                                .small()
                                                .w(128);
                                            },
                                        );
                                    });
                                }

                                SettingsTab::Network => {
                                    let mut proxy_names: Vec<String> =
                                        st.draft.proxies.keys().cloned().collect();
                                    proxy_names.sort();
                                    let mut default_proxy_opts: Vec<(String, String)> =
                                        Vec::with_capacity(proxy_names.len() + 1);
                                    default_proxy_opts
                                        .push((String::new(), s.settings.none.to_string()));
                                    for name in &proxy_names {
                                        default_proxy_opts.push((name.clone(), name.clone()));
                                    }

                                    winc_group(ui, s.settings.default_proxy, |ui| {
                                        winc_setting_row(
                                            ui,
                                            s.settings.default_proxy,
                                            None,
                                            false,
                                            |ui| {
                                                ui.select(
                                                    &mut st.draft.default_proxy,
                                                    &default_proxy_opts,
                                                )
                                                .small()
                                                .w(170);
                                            },
                                        );
                                    });

                                    proxy_table::render(app, st, ui);

                                    winc_group(ui, s.settings.network, |ui| {
                                        winc_setting_row(
                                            ui,
                                            s.settings.global_rate,
                                            None,
                                            false,
                                            |ui| {
                                                if ui
                                                    .text_input(&mut st.global_rate_input)
                                                    .small()
                                                    .w(150)
                                                    .changed()
                                                {
                                                    match parse_global_rate_input(
                                                        &st.global_rate_input,
                                                    ) {
                                                        Ok(v) => {
                                                            st.draft.global_rate_limit = v;
                                                            st.error = None;
                                                        }
                                                        Err(()) => {
                                                            st.error = Some(
                                                                s.settings
                                                                    .invalid_rate_limit
                                                                    .to_string(),
                                                            );
                                                        }
                                                    }
                                                }
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.user_agent,
                                            None,
                                            true,
                                            |ui| {
                                                ui.text_input(&mut st.draft.user_agent)
                                                    .small()
                                                    .w(240);
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.tls_skip,
                                            None,
                                            true,
                                            |ui| {
                                                ui.switch(
                                                    &mut st.draft.danger_accept_invalid_certs,
                                                    "",
                                                )
                                                .small();
                                            },
                                        );
                                    });
                                }

                                SettingsTab::App => {
                                    winc_group(ui, s.settings.home_dir, |ui| {
                                        ui.container(
                                            Style::row()
                                                .w_fill()
                                                .items_center()
                                                .gap(8)
                                                .px(12)
                                                .py(10),
                                        )
                                        .children(|ui| {
                                            ui.text_input(&mut st.draft.home_dir).small().w_fill();
                                            if ui
                                                .button(s.settings.browse)
                                                .outline()
                                                .small()
                                                .clicked()
                                            {
                                                browse_home_dir = true;
                                            }
                                        });
                                    });

                                    winc_group(ui, s.settings.app, |ui| {
                                        winc_setting_row(
                                            ui,
                                            s.settings.language,
                                            None,
                                            false,
                                            |ui| {
                                                let lang_opts = [
                                                    ("en".to_string(), s.settings.english),
                                                    ("zh".to_string(), s.settings.chinese),
                                                ];
                                                ui.select(&mut st.draft.language, &lang_opts)
                                                    .small()
                                                    .w(140);
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.launch_startup,
                                            None,
                                            true,
                                            |ui| {
                                                ui.switch(&mut st.draft.launch_at_startup, "")
                                                    .small();
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.silent_startup,
                                            None,
                                            true,
                                            |ui| {
                                                ui.switch(&mut st.draft.silent_startup, "")
                                                    .small()
                                                    .disabled(!st.draft.launch_at_startup);
                                            },
                                        );
                                        winc_setting_row(
                                            ui,
                                            s.settings.shortcut_label,
                                            Some(s.settings.shortcut_caption),
                                            true,
                                            |ui| {
                                                if ui
                                                    .text_input(&mut st.draft.global_shortcut)
                                                    .small()
                                                    .w(170)
                                                    .changed()
                                                {
                                                    st.error = None;
                                                }
                                            },
                                        );
                                    });
                                }
                            });
                    });
                });

            if let Some(err) = &st.error {
                ui.text(err).text_size(12).text_color(theme::DANGER);
            }

            ui.container(
                Style::row()
                    .w_fill()
                    .justify_end()
                    .gap(8)
                    .pt(10)
                    .border_t(1, theme::BORDER),
            )
            .children(|ui| {
                if ui.button(s.settings.cancel).outline().small().clicked() {
                    close = true;
                }
                if ui.button(s.settings.save).primary().small().clicked() {
                    do_save = true;
                }
            });
        });

    if browse_download_dir {
        app.spawn_folder_picker(
            FolderPickerTarget::SettingsDownloadDir,
            s.settings.download_dir,
            &st.draft.download_dir,
        );
    }
    if browse_home_dir {
        app.spawn_folder_picker(
            FolderPickerTarget::SettingsHomeDir,
            s.settings.home_dir,
            &st.draft.home_dir,
        );
    }

    if do_save {
        let trimmed_shortcut = st.draft.global_shortcut.trim().to_string();
        if !trimmed_shortcut.is_empty()
            && desktop::parse_shortcut_compat(&trimmed_shortcut).is_none()
        {
            st.error = Some(s.settings.shortcut_invalid.to_string());
        } else {
            match parse_global_rate_input(&st.global_rate_input) {
                Ok(v) => {
                    st.draft.global_rate_limit = v;
                    st.draft.download_dir = st.draft.download_dir.trim().to_string();
                    st.draft.home_dir = st.draft.home_dir.trim().to_string();
                    st.draft.user_agent = st.draft.user_agent.trim().to_string();
                    st.draft.global_shortcut = trimmed_shortcut;
                    st.error = None;
                    match app.save_settings(st.draft.clone()) {
                        Ok(()) => close = true,
                        Err(e) => st.error = Some(e),
                    }
                }
                Err(()) => {
                    st.error = Some(s.settings.invalid_rate_limit.to_string());
                }
            }
        }
    }

    close
}

/// Parse the Global Rate Limit text field: empty string means `0` (unlimited);
/// any non-numeric or negative value returns `Err(())`.
pub fn parse_global_rate_input(raw: &str) -> Result<u64, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    trimmed.parse::<u64>().map_err(|_| ())
}

/// Winc-style grouped settings block: quiet dim heading above a soft rounded card.
fn winc_group(ui: &mut Ui<'_>, title: &str, body: impl FnOnce(&mut Ui<'_>)) {
    ui.container(Style::column().w_fill().gap(5))
        .children(|ui| {
            ui.text(title)
                .text_size(11)
                .font_medium()
                .text_color(theme::DIM_FG);
            ui.container(
                Style::column()
                    .w_fill()
                    .rounded(8)
                    .bg(theme::GROUP_BG)
                    .border(1, theme::BORDER),
            )
            .children(body);
        });
}

/// Winc-style horizontal setting row: title + optional description on the left, compact control on the right.
fn winc_setting_row(
    ui: &mut Ui<'_>,
    label: &str,
    description: Option<&str>,
    divider: bool,
    control: impl FnOnce(&mut Ui<'_>),
) {
    let mut style = Style::row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(16)
        .px(12)
        .py(9);
    if divider {
        style = style.border_t(1, theme::BORDER.alpha(0.75));
    }
    ui.container(style).children(|ui| {
        ui.container(Style::column().w_fill().gap(2))
            .children(|ui| {
                ui.text(label).text_size(12.5).text_color(theme::FG);
                if let Some(desc) = description {
                    ui.text(desc).text_size(11).text_color(theme::MUTED_FG);
                }
            });
        control(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_global_rate_input_handles_empty_zero_valid_and_invalid() {
        assert_eq!(parse_global_rate_input(""), Ok(0));
        assert_eq!(parse_global_rate_input("   "), Ok(0));
        assert_eq!(parse_global_rate_input("0"), Ok(0));
        assert_eq!(parse_global_rate_input("1048576"), Ok(1_048_576));
        assert_eq!(parse_global_rate_input(" 512 "), Ok(512));
        assert_eq!(parse_global_rate_input("-10"), Err(()));
        assert_eq!(parse_global_rate_input("10MB"), Err(()));
    }

    #[test]
    fn select_u32_options_preserves_custom_value_sorted() {
        let opts = select_u32_options(&[0, 4, 8, 16], 12, Some("Auto"));
        assert_eq!(
            opts,
            vec![
                (0, "Auto".into()),
                (4, "4".into()),
                (8, "8".into()),
                (12, "12".into()),
                (16, "16".into()),
            ]
        );
    }
}
