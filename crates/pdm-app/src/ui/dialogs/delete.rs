use crate::i18n::Strings;
use cpui::{Style, Ui};

/// Returns `Some(None)` on cancel, `Some(Some(delete_file))` on confirm, `None` while open.
pub fn render(ids: &[u64], s: &Strings, ui: &mut Ui<'_>) -> Option<Option<bool>> {
    let mut result = None;
    let msg = if ids.len() == 1 {
        s.delete.confirm.to_string()
    } else {
        s.delete
            .confirm_multiple
            .replace("{count}", &ids.len().to_string())
    };

    ui.container(Style::column().w_fill().gap(14))
        .children(|ui| {
            ui.text(msg);
            ui.container(Style::row().w_fill().justify_end().gap(8))
                .children(|ui| {
                    if ui.button(s.delete.cancel).outline().small().clicked() {
                        result = Some(None);
                    }
                    if ui.button(s.delete.delete).outline().small().clicked() {
                        result = Some(Some(false));
                    }
                    if ui.button(s.delete.delete_file).danger().small().clicked() {
                        result = Some(Some(true));
                    }
                });
        });

    result
}
