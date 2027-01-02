use crate::i18n::Strings;
use crate::model::headers::{import_pasted_headers, new_header_row, HeaderRow};
use cpui::{Style, Ui};

/// Reusable HTTP request headers editor (used by both New Download and Download Details).
/// Returns `true` if `rows` was mutated.
pub fn render(
    rows: &mut Vec<HeaderRow>,
    paste_open: &mut bool,
    paste_buf: &mut String,
    disabled: bool,
    s: &Strings,
    ui: &mut Ui<'_>,
) -> bool {
    let mut changed = false;
    let mut remove_id: Option<u64> = None;
    let mut add_row = false;
    let mut do_import = false;

    ui.container(Style::column().w_fill().gap(8))
        .children(|ui| {
            ui.scroll().w_fill().max_h(160).children(|ui| {
                ui.container(Style::column().w_fill().gap(6).pr(4))
                    .children(|ui| {
                        for row in rows.iter_mut() {
                            ui.key(row.id, |ui| {
                                ui.container(Style::row().w_fill().items_center().gap(6))
                                    .children(|ui| {
                                        if ui
                                            .text_input(&mut row.name)
                                            .small()
                                            .placeholder(s.headers.name)
                                            .w(170)
                                            .disabled(disabled)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                        if ui
                                            .text_input(&mut row.value)
                                            .small()
                                            .placeholder(s.headers.value)
                                            .w_fill()
                                            .disabled(disabled)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                        if ui
                                            .button("×")
                                            .outline()
                                            .small()
                                            .disabled(disabled)
                                            .clicked()
                                        {
                                            remove_id = Some(row.id);
                                        }
                                    });
                            });
                        }
                    });
            });

            ui.container(Style::row().w_fill().items_center().gap(8))
                .children(|ui| {
                    if ui
                        .button(s.headers.add)
                        .outline()
                        .small()
                        .disabled(disabled)
                        .clicked()
                    {
                        add_row = true;
                    }
                    if ui
                        .button(s.headers.paste)
                        .outline()
                        .small()
                        .disabled(disabled)
                        .clicked()
                    {
                        *paste_open = !*paste_open;
                    }
                    ui.text(s.headers.hint)
                        .text_size(11)
                        .muted()
                        .truncate()
                        .w_fill();
                });

            if *paste_open {
                ui.container(Style::column().w_fill().gap(6))
                    .children(|ui| {
                        ui.textarea(paste_buf)
                            .placeholder(s.headers.paste_placeholder)
                            .w_fill()
                            .h(68)
                            .disabled(disabled);
                        ui.container(Style::row().w_fill().justify_end())
                            .children(|ui| {
                                if ui
                                    .button(s.headers.import)
                                    .primary()
                                    .small()
                                    .disabled(disabled || paste_buf.trim().is_empty())
                                    .clicked()
                                {
                                    do_import = true;
                                }
                            });
                    });
            }
        });

    if let Some(id) = remove_id {
        rows.retain(|r| r.id != id);
        if rows.is_empty() {
            rows.push(new_header_row("", ""));
        }
        changed = true;
    }
    if add_row {
        rows.push(new_header_row("", ""));
        changed = true;
    }
    if do_import {
        *rows = import_pasted_headers(rows, paste_buf);
        paste_buf.clear();
        *paste_open = false;
        changed = true;
    }

    changed
}
