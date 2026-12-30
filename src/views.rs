use crate::{Action, Next};
use pulse_ui::{self as ui, Palette, TextFilter, egui::*};
use query::{
    db::{PAGE_SIZE, Page, Snapshot},
    edits::Changes,
    values::{Kind, describe, preview},
};

#[derive(Default)]
pub struct View {
    pub tables: String,
    pub fields: String,
    pub row: Option<usize>,
}

fn title(ui: &mut Ui, text: String) {
    ui.add(Label::new(ui::section(&text)).truncate())
        .on_hover_text(text);
}

fn page_buttons(ui: &mut Ui, t: Palette, page: &Page, action: &mut Option<Action>) {
    let start = page.offset;
    let name = &page.table.entry.name;
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(start > 0, Button::new("First")).clicked() {
            *action = Some(Action::Load(name.clone(), 0, None));
        }
        if ui
            .add_enabled(start > 0, Button::new("Prev"))
            .on_hover_text("Ctrl+Page Up")
            .clicked()
        {
            *action = Some(Action::Load(
                name.clone(),
                start.saturating_sub(PAGE_SIZE),
                None,
            ));
        }
        if ui
            .add_enabled(page.more, Button::new("Next"))
            .on_hover_text("Ctrl+Page Down")
            .clicked()
        {
            *action = Some(Action::Load(name.clone(), start + PAGE_SIZE, None));
        }
        if !page.rows.is_empty() {
            ui.label(ui::small(
                t,
                format!("Rows {} – {}", start + 1, start + page.rows.len()),
            ));
        }
    });
}

fn grid(
    ui: &mut Ui,
    t: Palette,
    page: &Page,
    changes: &Changes,
    selected: Option<usize>,
    action: &mut Option<Action>,
) {
    let columns = &page.table.columns;
    let width = (76. + columns.len() as f32 * 156.).max(ui.available_width() - 12.);
    let marker = 76. / width;
    let fraction = (1. - marker) / columns.len() as f32;
    let headers = columns
        .iter()
        .map(|c| format!("{:?}", c.name))
        .collect::<Vec<_>>();
    let cells = |number: &str, data: &[String], ui: &mut Ui, header, active| {
        let mut parts = vec![(number, marker, Align::Min)];
        parts.extend(data.iter().map(|s| (s.as_str(), fraction, Align::Min)));
        ui::row(ui, t, &parts, header, active)
    };
    ScrollArea::horizontal()
        .id_salt(("grid", &page.table.entry.name))
        .show(ui, |ui| {
            ui.set_width(width);
            cells("#", &headers, ui, true, false);
            ScrollArea::vertical()
                .id_salt(("records", page.offset))
                .auto_shrink([false, false])
                .show_rows(ui, ui::ROW, page.rows.len(), |ui, range| {
                    ui.set_width(width);
                    for index in range {
                        let row = &page.rows[index];
                        let edits = changes.get(&page.table, row);
                        let number = format!(
                            "{}{}",
                            page.offset + index + 1,
                            if edits.is_some() { " *" } else { "" }
                        );
                        let data = row
                            .fields
                            .iter()
                            .enumerate()
                            .map(|(i, cell)| {
                                edits
                                    .and_then(|c| c.after.get(&i))
                                    .map_or_else(|| cell.preview(), |v| format!("* {}", preview(v)))
                            })
                            .collect::<Vec<_>>();
                        if cells(&number, &data, ui, false, selected == Some(index))
                            .on_hover_text("Inspect this row and stage edits")
                            .clicked()
                        {
                            *action = Some(Action::Inspect(index));
                        }
                    }
                });
        });
}

impl View {
    pub fn browse(
        &mut self,
        ui: &mut Ui,
        t: Palette,
        db: &Snapshot,
        changes: &Changes,
        action: &mut Option<Action>,
    ) {
        if db.catalog.is_empty() {
            ui::empty(
                ui,
                t,
                "\u{e8a5}",
                "No user tables or views",
                "Query edits existing rows. Internal SQLite tables and virtual-table storage are hidden.",
            );
            return;
        }
        ui.allocate_ui_with_layout(
            ui.available_size(),
            Layout::left_to_right(Align::Min),
            |ui| {
                let left = (ui.available_width() * 0.26).clamp(164., 258.);
                let height = ui.available_height();
                let layout = Layout::top_down(Align::Min);
                ui.allocate_ui_with_layout(vec2(left, height), layout, |ui| {
                    ui.set_width(left);
                    ui::search(ui, &mut self.tables, "Find a table", left - 22.);
                    let mut filter = TextFilter::new(self.tables.trim());
                    let matches: Vec<_> = db
                        .catalog
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| filter.matches(&e.name))
                        .collect();
                    ui.label(ui::small(
                        t,
                        format!("TABLES & VIEWS  ·  {}", matches.len()),
                    ));
                    if matches.is_empty() && ui.button("Clear filter").clicked() {
                        self.tables.clear();
                    }
                    ScrollArea::vertical().id_salt("tables").show_rows(
                        ui,
                        62.,
                        matches.len(),
                        |ui, range| {
                            for index in range {
                                let (i, entry) = matches[index];
                                let name = format!("{:?}", entry.name);
                                let kind = if entry.without_rowid {
                                    "table · without rowid"
                                } else {
                                    &entry.kind
                                };
                                if ui::item(ui, t, &name, kind, db.selected == Some(i))
                                    .on_hover_text(name)
                                    .clicked()
                                {
                                    *action = Some(Action::Load(entry.name.clone(), 0, None));
                                }
                            }
                        },
                    );
                });
                ui.separator();
                let right = ui.available_width().max(200.);
                ui.allocate_ui_with_layout(vec2(right, height), layout, |ui| {
                    ui.set_width(right);
                    if let Some(issue) = &db.issue {
                        ui.colored_label(t.danger, issue);
                    }
                    let Some(page) = &db.page else {
                        return;
                    };
                    title(
                        ui,
                        format!(
                            "{:?}  ·  {} columns",
                            page.table.entry.name,
                            page.table.columns.len()
                        ),
                    );
                    page_buttons(ui, t, page, action);
                    if let Some(why) = page.table.read_only {
                        ui.colored_label(t.warning, format!("Read-only · {why}"));
                    } else {
                        ui.label(ui::small(
                            t,
                            "Select a row to inspect it. * marks staged edits.",
                        ));
                    }
                    if page.rows.is_empty() {
                        ui::empty(
                            ui,
                            t,
                            "\u{e8a5}",
                            "No rows here",
                            "Select another table or return to the first page.",
                        );
                    } else {
                        grid(ui, t, page, changes, self.row, action);
                    }
                });
            },
        );
    }

    pub fn record(
        &mut self,
        ui: &mut Ui,
        t: Palette,
        db: &Snapshot,
        changes: &Changes,
        action: &mut Option<Action>,
    ) {
        let Some((page, index)) = db
            .page
            .as_ref()
            .zip(self.row)
            .filter(|(p, i)| *i < p.rows.len())
        else {
            ui::empty(
                ui,
                t,
                "\u{e70f}",
                "Select a row",
                "Browse a table and choose the record you want to inspect.",
            );
            if ui.button("Browse tables").clicked() {
                *action = Some(Action::Browse);
            }
            return;
        };
        let table = &page.table;
        let row = &page.rows[index];
        let staged = changes.get(table, row);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Back to table").clicked() {
                *action = Some(Action::Browse);
            }
            if ui
                .add_enabled(index > 0 || page.offset > 0, Button::new("Previous"))
                .clicked()
            {
                *action = Some(if index > 0 {
                    Action::Inspect(index - 1)
                } else {
                    Action::Load(
                        table.entry.name.clone(),
                        page.offset.saturating_sub(PAGE_SIZE),
                        Some(PAGE_SIZE - 1),
                    )
                });
            }
            if ui
                .add_enabled(
                    index + 1 < page.rows.len() || page.more,
                    Button::new("Next"),
                )
                .clicked()
            {
                *action = Some(if index + 1 < page.rows.len() {
                    Action::Inspect(index + 1)
                } else {
                    Action::Load(table.entry.name.clone(), page.offset + PAGE_SIZE, Some(0))
                });
            }
            ui::badge(ui, t, &format!("Row {}", page.offset + index + 1));
        });
        title(
            ui,
            format!("{:?}   {}", table.entry.name, table.key_label(row)),
        );
        let reason = table.read_only.or_else(|| row.read_only());
        if let Some(reason) = reason {
            ui.colored_label(t.warning, format!("Read-only · {reason}"));
        }
        ui::filter_bar(
            ui,
            t,
            &mut self.fields,
            "Find a column",
            &format!("{} fields", table.columns.len()),
        );
        let mut filter = TextFilter::new(self.fields.trim());
        ScrollArea::vertical()
            .id_salt(("fields", &table.entry.name))
            .show(ui, |ui| {
                let mut shown = 0;
                for (i, col) in table
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| filter.matches(&c.name))
                {
                    shown += 1;
                    let original = &row.fields[i];
                    let after = staged.and_then(|c| c.after.get(&i));
                    let editable = reason.is_none() && col.editable();
                    ui.push_id(i, |ui| {
                        ui::panel(ui, t, |ui| {
                            ui.horizontal(|ui| {
                                if original.value().is_some()
                                    && ui
                                        .button(if editable { "Edit…" } else { "Inspect" })
                                        .clicked()
                                {
                                    *action = Some(Action::Edit(table.clone(), row.clone(), i));
                                }
                                let role = if col.generated {
                                    " · generated"
                                } else if col.pk > 0 {
                                    " · key"
                                } else if col.required {
                                    " · required"
                                } else {
                                    ""
                                };
                                let text = format!("{:?}    {}{}", col.name, col.declared, role);
                                ui.add(Label::new(RichText::new(&text).strong()).truncate())
                                    .on_hover_text(text);
                            });
                            let text = if let Some(value) = original.value() {
                                format!("{}    {}", Kind::of(value).label(), original.preview())
                            } else {
                                original.preview()
                            };
                            ui.add(Label::new(RichText::new(text).monospace()).truncate());
                            if let Some(value) = after {
                                let text = format!(
                                    "Staged   {}   {}",
                                    Kind::of(value).label(),
                                    preview(value)
                                );
                                ui.add(
                                    Label::new(RichText::new(text).color(t.accent).monospace())
                                        .truncate(),
                                );
                            }
                        })
                    });
                }
                if shown == 0 {
                    ui.label("No matching columns.");
                }
            });
    }
}

pub fn review(ui: &mut Ui, t: Palette, changes: &Changes, action: &mut Option<Action>) {
    if changes.rows().is_empty() {
        ui::empty(
            ui,
            t,
            "\u{e9d5}",
            "No staged edits",
            "Inspect a row and edit a field. Your changes stay in memory until you confirm.",
        );
        if ui.button("Browse tables").clicked() {
            *action = Some(Action::Browse);
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui::primary(ui, t, "Confirm edits…").clicked() {
            *action = Some(Action::Confirm);
        }
        if ui.button("Discard all…").clicked() {
            *action = Some(Action::Replace(Next::Stay));
        }
        ui.label(ui::small(
            t,
            format!(
                "{} cells in {} rows · not yet written",
                changes.count(),
                changes.rows().len()
            ),
        ));
    });
    ScrollArea::vertical().id_salt("review").show(ui, |ui| {
        for (row_index, row) in changes.rows().iter().enumerate() {
            ui::panel(ui, t, |ui| {
                ui.add(Label::new(ui::section(format!("{:?}", row.table.entry.name))).wrap());
                ui.add(Label::new(ui::small(t, row.table.key_label(&row.before))).wrap());
                for (&column, new) in &row.after {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.small_button("Revise").clicked() {
                            *action =
                                Some(Action::Edit(row.table.clone(), row.before.clone(), column));
                        }
                        if ui.small_button("Undo").clicked() {
                            *action = Some(Action::Undo(row_index, column));
                        }
                        ui.add(
                            Label::new(
                                RichText::new(format!("{:?}", row.table.columns[column].name))
                                    .strong(),
                            )
                            .wrap(),
                        );
                    });
                    if let Some(old) = row.before.fields[column].value() {
                        ui.add(
                            Label::new(
                                RichText::new(format!("Before   {}", describe(old)))
                                    .monospace()
                                    .color(t.warning),
                            )
                            .wrap(),
                        );
                    }
                    ui.add(
                        Label::new(
                            RichText::new(format!("After    {}", describe(new)))
                                .monospace()
                                .color(t.accent),
                        )
                        .wrap(),
                    );
                }
            });
        }
    });
}
