use crate::Next;
use pulse_ui::{self as ui, Palette, egui::*};
use query::{
    db::{Record, Snapshot, Table},
    edits::Changes,
    values::{Kind, describe, input},
};
use std::sync::Arc;

pub struct Field {
    table: Arc<Table>,
    record: Arc<Record>,
    index: usize,
    kind: Kind,
    raw: String,
    error: Option<String>,
}

pub enum Dialog {
    Field(Field),
    Confirm(bool),
    Discard(Next),
}

pub enum Outcome {
    Cancel,
    Apply,
    Discard(Next),
}

impl Dialog {
    pub fn edit(
        changes: &Changes,
        table: Arc<Table>,
        record: Arc<Record>,
        index: usize,
    ) -> Option<Self> {
        let current = changes
            .get(&table, &record)
            .and_then(|row| row.after.get(&index))
            .or_else(|| record.fields[index].value())?;
        let kind = Kind::of(current);
        let raw = input(current);
        Some(Self::Field(Field {
            table,
            record,
            index,
            kind,
            raw,
            error: None,
        }))
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        t: Palette,
        db: Option<&Snapshot>,
        changes: &mut Changes,
    ) -> Option<Outcome> {
        let mut outcome = None;
        let modal = Modal::new("editor".into()).frame(ui::card(t)).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 110.).clamp(300., 590.));
            match self {
                Self::Field(field) => outcome = field.show(ui, t, changes),
                Self::Discard(next) => {
                    ui.label(ui::section("Discard staged edits?"));
                    ui.label(format!("Remove {} pending cell edits from memory? No database writes will be made.", changes.count()));
                    ui.horizontal(|ui| {
                        if ui.button("Keep editing").clicked() { outcome = Some(Outcome::Cancel); }
                        let label = match next {
                            Next::Close => "Discard and close",
                            Next::Open(_) => "Discard and open",
                            Next::Reload => "Discard and reload",
                            Next::Stay => "Discard edits",
                        };
                        if ui.button(RichText::new(label).color(t.danger)).clicked() {
                            outcome = Some(Outcome::Discard(next.clone()));
                        }
                    });
                }
                Self::Confirm(acknowledged) => {
                    ui.label(ui::section("Write to this database?"));
                    if let Some(db) = db {
                        ScrollArea::vertical().max_height(72.).show(ui, |ui| {
                            ui.add(Label::new(RichText::new(db.source.path.display().to_string()).monospace()).wrap());
                        });
                    }
                    ui.label(format!("Commit {} cell edits across {} rows in one transaction. If an original changed, the write will stop. There is no undo after a successful commit.", changes.count(), changes.rows().len()));
                    ui.checkbox(acknowledged, "I reviewed the values and have a backup if needed.");
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() { outcome = Some(Outcome::Cancel); }
                        ui.add_enabled_ui(*acknowledged && db.is_some() && changes.count() > 0, |ui| {
                            if ui::primary(ui, t, "Write edits").clicked() { outcome = Some(Outcome::Apply); }
                        });
                    });
                }
            }
        });
        outcome.or_else(|| modal.should_close().then_some(Outcome::Cancel))
    }
}

impl Field {
    fn show(&mut self, ui: &mut Ui, t: Palette, changes: &mut Changes) -> Option<Outcome> {
        let col = &self.table.columns[self.index];
        let original = self.record.fields[self.index].value()?;
        let editable =
            self.table.read_only.is_none() && self.record.read_only().is_none() && col.editable();
        let title = format!("{:?}  /  {:?}", self.table.entry.name, col.name);
        ui.add(Label::new(ui::section(&title)).truncate())
            .on_hover_text(title);
        let mut close = false;
        ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 190.).max(150.)).show(ui, |ui| {
            ui.label(ui::small(t, "ORIGINAL VALUE"));
            ui.add(Label::new(RichText::new(describe(original)).monospace()).wrap());
            if editable {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    for kind in Kind::ALL {
                        ui.add_enabled_ui(kind != Kind::Null || !col.required, |ui| {
                            ui.selectable_value(&mut self.kind, kind, kind.label());
                        });
                    }
                });
                match self.kind {
                    Kind::Null => { ui.label("Set SQL NULL, not the text “NULL”."); }
                    Kind::Text | Kind::Blob => {
                        ui.label(ui::small(t, if self.kind == Kind::Text {
                            "Exact text, including spaces and line breaks. Leave blank for empty text."
                        } else { "Hexadecimal byte pairs, e.g. 00 FF 8A. Whitespace is ignored." }));
                        ui.add(TextEdit::multiline(&mut self.raw).font(TextStyle::Monospace)
                            .desired_width(f32::INFINITY).desired_rows(4).char_limit(32768));
                    }
                    Kind::Integer | Kind::Real => {
                        ui.add(TextEdit::singleline(&mut self.raw).desired_width(f32::INFINITY).font(TextStyle::Monospace));
                    }
                }
            } else {
                ui.label(ui::small(t, "Read-only value"));
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(t.danger, error);
        }
        ui.horizontal(|ui| {
            if ui
                .button(if editable { "Cancel" } else { "Close" })
                .clicked()
            {
                close = true;
            }
            if ui
                .button("Copy original")
                .on_hover_text("Copy text or number as-is, BLOB as hex")
                .clicked()
            {
                ui.ctx().copy_text(if Kind::of(original) == Kind::Null {
                    "NULL".into()
                } else {
                    input(original)
                });
            }
            if editable && ui::primary(ui, t, "Stage value").clicked() {
                let value = self.kind.parse(&self.raw);
                match value
                    .and_then(|value| changes.stage(&self.table, &self.record, self.index, value))
                {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
            }
        });
        close.then_some(Outcome::Cancel)
    }
}
