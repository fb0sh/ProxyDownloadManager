use crate::app::{PdmApp, SettingsDialogState};
use crate::bridge::FolderPickerTarget;
use crate::ui::dialogs::proxy_table;
use crate::ui::theme;
use cpui::{Style, Ui};
use pdm_core::types::FileConflictPolicy;

pub fn render(app: &mut PdmApp, st: &mut SettingsDialogState, ui: &mut Ui<'_>) -> bool {
    let s = app.s();
    let mut close = false;
    let mut do_save = false;
    let mut browse_download_dir = false;
    let mut browse_home_dir = false;

    ui.container(Style::column().w_fill().gap(10))
        .children(|ui| {
            ui.scroll().w_fill().h(410).children(|ui| {
                ui.container(Style::column().w_fill().gap(14).pr(8))
                    .children(|ui| {
                        // ── Download group card ─────────────────────────────────
                        settings_group(ui, s.settings.download, |ui| {
                            ui.container(Style::column().w_fill().gap(4))
                                .children(|ui| {
                                    ui.text(s.settings.download_dir)
                                        .text_size(12)
                                        .font_medium()
                                        .text_color(theme::FG);
                                    ui.container(Style::row().w_fill().gap(6)).children(|ui| {
                                        ui.text_input(&mut st.draft.download_dir).w_fill();
                                        if ui.button(s.settings.browse).outline().small().clicked()
                                        {
                                            browse_download_dir = true;
                                        }
                                    });
                                });

                            ui.container(Style::row().w_fill().items_start().gap(12))
                                .children(|ui| {
                                    ui.container(Style::column().w_fill().gap(4))
                                        .children(|ui| {
                                            ui.text(s.settings.max_threads)
                                                .text_size(12)
                                                .font_medium()
                                                .text_color(theme::FG);
                                            let thread_opts: [(u32, &str); 6] = [
                                                (0, s.new_download.auto),
                                                (4, "4"),
                                                (8, "8"),
                                                (16, "16"),
                                                (32, "32"),
                                                (64, "64"),
                                            ];
                                            ui.select(&mut st.draft.max_connections, &thread_opts)
                                                .w_fill();
                                            ui.text(s.settings.default_threads_hint)
                                                .text_size(11)
                                                .muted();
                                        });

                                    ui.container(Style::column().w_fill().gap(4))
                                        .children(|ui| {
                                            ui.text(s.settings.max_retries)
                                                .text_size(12)
                                                .font_medium()
                                                .text_color(theme::FG);
                                            let retry_opts: [(u32, &str); 5] = [
                                                (3, "3"),
                                                (5, "5"),
                                                (10, "10"),
                                                (20, "20"),
                                                (50, "50"),
                                            ];
                                            ui.select(&mut st.draft.max_retries, &retry_opts)
                                                .w_fill();
                                        });
                                });

                            ui.container(Style::row().w_fill().items_start().gap(12))
                                .children(|ui| {
                                    ui.container(Style::column().w_fill().gap(4))
                                        .children(|ui| {
                                            ui.text(s.settings.max_active)
                                                .text_size(12)
                                                .font_medium()
                                                .text_color(theme::FG);
                                            let active_opts: [(u32, &str); 7] = [
                                                (0, s.settings.unlimited),
                                                (1, "1"),
                                                (2, "2"),
                                                (4, "4"),
                                                (8, "8"),
                                                (16, "16"),
                                                (32, "32"),
                                            ];
                                            ui.select(
                                                &mut st.draft.max_active_downloads,
                                                &active_opts,
                                            )
                                            .w_fill();
                                            ui.text(s.settings.max_active_hint)
                                                .text_size(11)
                                                .muted();
                                        });

                                    ui.container(Style::column().w_fill().gap(4))
                                        .children(|ui| {
                                            ui.text(s.settings.file_conflict)
                                                .text_size(12)
                                                .font_medium()
                                                .text_color(theme::FG);
                                            let conflict_opts = [
                                                (
                                                    FileConflictPolicy::Rename,
                                                    s.settings.conflict_rename,
                                                ),
                                                (
                                                    FileConflictPolicy::Overwrite,
                                                    s.settings.conflict_overwrite,
                                                ),
                                                (FileConflictPolicy::Ask, s.settings.conflict_ask),
                                                (
                                                    FileConflictPolicy::Skip,
                                                    s.settings.conflict_skip,
                                                ),
                                            ];
                                            ui.select(&mut st.draft.file_conflict, &conflict_opts)
                                                .w_fill();
                                        });
                                });
                        });

                        // ── Network group card ──────────────────────────────────
                        settings_group(ui, s.settings.network, |ui| {
                            let mut proxy_names: Vec<String> =
                                st.draft.proxies.keys().cloned().collect();
                            proxy_names.sort();
                            let mut default_proxy_opts: Vec<(String, String)> =
                                Vec::with_capacity(proxy_names.len() + 1);
                            default_proxy_opts.push((String::new(), s.settings.none.to_string()));
                            for name in &proxy_names {
                                default_proxy_opts.push((name.clone(), name.clone()));
                            }

                            ui.container(Style::column().w(260).gap(4)).children(|ui| {
                                ui.text(s.settings.default_proxy)
                                    .text_size(12)
                                    .font_medium()
                                    .text_color(theme::FG);
                                ui.select(&mut st.draft.default_proxy, &default_proxy_opts)
                                    .w_fill();
                            });

                            proxy_table::render(app, st, ui);

                            ui.container(Style::row().w_fill().items_start().gap(12))
                                .children(|ui| {
                                    ui.container(Style::column().w_fill().gap(4))
                                        .children(|ui| {
                                            ui.text(s.settings.global_rate)
                                                .text_size(12)
                                                .font_medium()
                                                .text_color(theme::FG);
                                            if ui
                                                .text_input(&mut st.global_rate_input)
                                                .w_fill()
                                                .changed()
                                            {
                                                if let Ok(v) =
                                                    st.global_rate_input.trim().parse::<u64>()
                                                {
                                                    st.draft.global_rate_limit = v;
                                                }
                                            }
                                        });
                                    ui.container(Style::column().w_fill().gap(4))
                                        .children(|ui| {
                                            ui.text(s.settings.user_agent)
                                                .text_size(12)
                                                .font_medium()
                                                .text_color(theme::FG);
                                            ui.text_input(&mut st.draft.user_agent).w_fill();
                                        });
                                });

                            ui.checkbox(
                                &mut st.draft.danger_accept_invalid_certs,
                                s.settings.tls_skip,
                            );
                        });

                        // ── App group card ──────────────────────────────────────
                        settings_group(ui, s.settings.app, |ui| {
                            ui.container(Style::column().w_fill().gap(4))
                                .children(|ui| {
                                    ui.text(s.settings.home_dir)
                                        .text_size(12)
                                        .font_medium()
                                        .text_color(theme::FG);
                                    ui.container(Style::row().w_fill().gap(6)).children(|ui| {
                                        ui.text_input(&mut st.draft.home_dir).w_fill();
                                        if ui.button(s.settings.browse).outline().small().clicked()
                                        {
                                            browse_home_dir = true;
                                        }
                                    });
                                });

                            ui.checkbox(&mut st.draft.launch_at_startup, s.settings.launch_startup);
                            ui.checkbox(&mut st.draft.silent_startup, s.settings.silent_startup)
                                .disabled(!st.draft.launch_at_startup);

                            ui.container(Style::row().w_fill().items_start().gap(12))
                                .children(|ui| {
                                    ui.container(Style::column().w(200).gap(4)).children(|ui| {
                                        ui.text(s.settings.language)
                                            .text_size(12)
                                            .font_medium()
                                            .text_color(theme::FG);
                                        let lang_opts = [
                                            ("en".to_string(), s.settings.english),
                                            ("zh".to_string(), s.settings.chinese),
                                        ];
                                        ui.select(&mut st.draft.language, &lang_opts).w_fill();
                                    });

                                    ui.container(Style::column().w_fill().gap(4))
                                        .children(|ui| {
                                            ui.text(s.settings.shortcut_label)
                                                .text_size(12)
                                                .font_medium()
                                                .text_color(theme::FG);
                                            ui.text_input(&mut st.draft.global_shortcut).w_fill();
                                            ui.text(s.settings.shortcut_caption)
                                                .text_size(11)
                                                .muted();
                                        });
                                });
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
                    .pt(8)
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
        if let Ok(v) = st.global_rate_input.trim().parse::<u64>() {
            st.draft.global_rate_limit = v;
        }
        match app.save_settings(st.draft.clone()) {
            Ok(()) => close = true,
            Err(e) => st.error = Some(e),
        }
    }

    close
}

/// Winc-style grouped settings card: subtle section title above a soft rounded container.
fn settings_group(ui: &mut Ui<'_>, title: &str, body: impl FnOnce(&mut Ui<'_>)) {
    ui.container(Style::column().w_fill().gap(6))
        .children(|ui| {
            ui.text(title).text_size(11).font_semibold().muted();
            ui.container(
                Style::column()
                    .w_fill()
                    .gap(10)
                    .p(12)
                    .rounded(8)
                    .bg(theme::GROUP_BG)
                    .border(1, theme::BORDER),
            )
            .children(body);
        });
}
