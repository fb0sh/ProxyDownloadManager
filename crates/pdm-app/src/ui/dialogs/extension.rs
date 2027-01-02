use crate::app::ExtensionDialogState;
use crate::desktop::{self, RELEASES_URL};
use crate::i18n::Strings;
use crate::ui::theme;
use cpui::{IconName, Style, Ui};

pub fn render(st: &mut ExtensionDialogState, s: &Strings, ui: &mut Ui<'_>) -> bool {
    let mut close = false;

    ui.container(Style::column().w_fill().gap(10))
        .children(|ui| {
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
