mod about;
mod delete;
mod extension;
mod log;
mod proxy_table;
mod settings;

use crate::app::{ActiveDialog, PdmApp};
use cpui::Ui;

const MODAL_KEY: &str = "pdm-main-modal";

pub fn render(app: &mut PdmApp, ui: &mut Ui<'_>) {
    if app.dialog_just_opened {
        app.dialog_just_opened = false;
        ui.open_dialog(MODAL_KEY);
    }

    if ui.dialog_dismissed(MODAL_KEY) {
        app.close_dialog();
        return;
    }

    let Some(dialog) = app.active_dialog.take() else {
        return;
    };

    let s = app.s();
    let (title, width) = match &dialog {
        ActiveDialog::Delete { .. } => (s.delete.title, 440.0),
        ActiveDialog::Settings(_) => (s.settings.title, 740.0),
        ActiveDialog::About(_) => (s.about.title, 460.0),
        ActiveDialog::Extension(_) => (s.toolbar.extension, 520.0),
        ActiveDialog::Log(_) => (s.log.title, 720.0),
    };

    let mut close_requested = false;
    let mut dialog = dialog;

    ui.dialog(MODAL_KEY)
        .title(title)
        .w(width)
        .children(|ui| match &mut dialog {
            ActiveDialog::Delete { ids } => {
                if let Some(delete_file) = delete::render(ids, s, ui) {
                    if let Some(del_file) = delete_file {
                        app.spawn_delete(ids.clone(), del_file, false);
                    }
                    close_requested = true;
                }
            }
            ActiveDialog::Settings(st) => {
                if settings::render(app, st, ui) {
                    close_requested = true;
                }
            }
            ActiveDialog::About(st) => {
                if about::render(app, st, ui) {
                    close_requested = true;
                }
            }
            ActiveDialog::Extension(st) => {
                if extension::render(st, s, ui) {
                    close_requested = true;
                }
            }
            ActiveDialog::Log(st) => {
                if log::render(app, st, ui) {
                    close_requested = true;
                }
            }
        });

    if close_requested {
        ui.close_dialog(MODAL_KEY);
        app.close_dialog();
    } else if app.active_dialog.is_none() {
        app.active_dialog = Some(dialog);
    }
}
