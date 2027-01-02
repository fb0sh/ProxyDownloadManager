use crate::app::{LogDialogState, PdmApp};
use crate::ui::theme;
use cpui::{Style, Ui};

pub fn render(app: &mut PdmApp, st: &mut LogDialogState, ui: &mut Ui<'_>) -> bool {
    let s = app.s();
    let mut do_refresh = false;

    ui.container(Style::column().w_fill().gap(8))
        .children(|ui| {
            ui.container(
                Style::row()
                    .w_fill()
                    .items_center()
                    .justify_between()
                    .pb(8)
                    .border_b(1, theme::BORDER),
            )
            .children(|ui| {
                ui.text(format_args!("{} {}", st.logs.len(), s.log.entries))
                    .text_size(12)
                    .muted();
                let btn_label = if st.loading {
                    s.log.loading
                } else {
                    s.log.refresh
                };
                if ui
                    .button(btn_label)
                    .outline()
                    .small()
                    .disabled(st.loading)
                    .clicked()
                {
                    do_refresh = true;
                }
            });

            ui.scroll()
                .w_fill()
                .h(380)
                .bg_muted()
                .bordered()
                .rounded_md()
                .children(|ui| {
                    ui.container(Style::column().w_fill().p(10).gap(2))
                        .children(|ui| {
                            if st.logs.is_empty() {
                                ui.text(s.log.no_entries).mono().text_size(12).muted();
                            } else {
                                ui.text(st.joined_body.as_str())
                                    .mono()
                                    .text_size(12)
                                    .selectable();
                            }
                        });
                });
        });

    if do_refresh {
        st.loading = true;
        app.spawn_read_logs(50);
    }

    false
}
