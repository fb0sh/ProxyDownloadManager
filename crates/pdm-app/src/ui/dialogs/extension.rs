use crate::app::ExtensionDialogState;
use crate::desktop::{self, EDGE_STORE_URL, RELEASES_URL};
use crate::i18n::Strings;
use crate::ui::theme;
use cpui::{IconName, Style, Ui};

pub fn render(st: &mut ExtensionDialogState, s: &Strings, ui: &mut Ui<'_>) -> bool {
    let mut close = false;

    ui.container(Style::column().w_fill().gap(10))
        .children(|ui| {
            // Microsoft Edge Add-ons Store card (recommended one-click install)
            ui.container(
                Style::column()
                    .w_fill()
                    .gap(6)
                    .p(10)
                    .rounded(6)
                    .bg(theme::GROUP_BG)
                    .border(1, theme::BORDER),
            )
            .children(|ui| {
                ui.text(s.extension.edge_store_title).font_semibold();
                ui.text(s.extension.edge_store_desc).text_size(12).muted();
                ui.container(Style::row().gap(8)).children(|ui| {
                    if ui
                        .button(s.extension.edge_store_open)
                        .primary()
                        .small()
                        .icon(IconName::ExternalLink)
                        .clicked()
                    {
                        let _ = desktop::open_url(EDGE_STORE_URL);
                    }
                    let copy_label = if st.edge_link_copied {
                        s.extension.copied
                    } else {
                        s.extension.edge_store_copy
                    };
                    if ui
                        .button(copy_label)
                        .outline()
                        .small()
                        .icon(IconName::Copy)
                        .clicked()
                    {
                        ui.copy_text(EDGE_STORE_URL);
                        st.edge_link_copied = true;
                    }
                });
                ui.text(EDGE_STORE_URL)
                    .mono()
                    .text_size(11)
                    .text_color(theme::PRIMARY)
                    .selectable();
            });

            match &st.ext_dir {
                Ok(dir) => {
                    ui.text(s.extension.intro);
                    ui.container(Style::row().gap(8)).children(|ui| {
                        if ui
                            .button(s.extension.open_folder)
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .clicked()
                        {
                            let _ = desktop::open_file(dir);
                            close = true;
                        }
                        let copy_label = if st.copied {
                            s.extension.copied
                        } else {
                            s.extension.copy
                        };
                        if ui
                            .button(copy_label)
                            .outline()
                            .small()
                            .icon(IconName::Copy)
                            .clicked()
                        {
                            ui.copy_text(dir);
                            st.copied = true;
                        }
                    });
                    ui.text(dir).mono().text_size(11).muted().selectable();
                }
                Err(_) => {
                    ui.text(s.extension.not_found).text_color(theme::WARNING);
                    if ui
                        .button(s.about.release_page)
                        .outline()
                        .small()
                        .icon(IconName::ExternalLink)
                        .clicked()
                    {
                        let _ = desktop::open_url(RELEASES_URL);
                    }
                }
            }

            ui.container(Style::column().gap(3).pl(8)).children(|ui| {
                ui.text(format_args!("1. {}", s.extension.step1)).muted();
                ui.text(format_args!("2. {}", s.extension.step2)).muted();
                ui.text(format_args!("3. {}", s.extension.step3)).muted();
                ui.text(format_args!("4. {}", s.extension.step4)).muted();
            });

            ui.text(s.extension.firefox).font_semibold();
            ui.container(Style::column().gap(3).pl(8)).children(|ui| {
                ui.text(format_args!("1. {}", s.extension.ff_step1)).muted();
                ui.text(format_args!("2. {}", s.extension.ff_step2)).muted();
                ui.text(format_args!("3. {}", s.extension.ff_step3)).muted();
            });

            ui.text(s.extension.ff_note).text_size(12).muted();
        });

    close
}
