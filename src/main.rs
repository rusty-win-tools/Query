#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dialogs;
mod views;

use anyhow::{Context as _, Result, ensure};
use dialogs::{Dialog, Outcome};
use pulse_ui::{self as ui, Shell, eframe, egui::*};
use query::{
    db::{PAGE_SIZE, Record, Snapshot, Table, browse},
    edits::Changes,
};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
};

fn main() {
    ui::run("Query", |_, shell| Query {
        shell,
        nav: 0,
        view: views::View::default(),
        db: None,
        changes: Changes::default(),
        task: None,
        dialog: None,
        error: None,
    });
}

#[derive(Clone)]
enum Next {
    Stay,
    Open(PathBuf),
    Reload,
    Close,
}

enum Action {
    Pick,
    Replace(Next),
    Load(String, usize, Option<usize>),
    Inspect(usize),
    Browse,
    Review,
    Edit(Arc<Table>, Arc<Record>, usize),
    Undo(usize, usize),
    Confirm,
}

enum Reply {
    Loaded(Snapshot, Option<usize>),
    Committed(Result<Snapshot>),
}

struct Work {
    label: &'static str,
    reply: mpsc::Receiver<Result<Reply>>,
}

struct Query {
    shell: Shell,
    nav: usize,
    view: views::View,
    db: Option<Snapshot>,
    changes: Changes,
    task: Option<Work>,
    dialog: Option<Dialog>,
    error: Option<String>,
}

impl Query {
    fn run(
        &mut self,
        ctx: &Context,
        label: &'static str,
        work: impl FnOnce() -> Result<Reply> + Send + 'static,
    ) {
        let (tx, reply) = mpsc::channel();
        let ctx = ctx.clone();
        self.error = None;
        match thread::Builder::new().spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        }) {
            Ok(_) => self.task = Some(Work { label, reply }),
            Err(e) => self.error = Some(format!("Cannot start database operation: {e}")),
        }
    }

    fn poll(&mut self) {
        let Some(task) = &self.task else {
            return;
        };
        let result = match task.reply.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!(
                "Database worker stopped. Reload to check the file before continuing."
            )),
        };
        self.task = None;
        match result {
            Ok(Reply::Loaded(db, row)) => {
                if self
                    .db
                    .as_ref()
                    .is_none_or(|old| old.source.path != db.source.path)
                {
                    self.view.tables.clear();
                }
                self.view.fields.clear();
                self.view.row = row.filter(|&i| db.page.as_ref().is_some_and(|p| i < p.rows.len()));
                self.nav = usize::from(self.view.row.is_some());
                self.db = Some(db);
            }
            Ok(Reply::Committed(result)) => {
                self.changes = Changes::default();
                self.view = views::View::default();
                self.nav = 0;
                match result {
                    Ok(db) => {
                        self.db = Some(db);
                        self.shell
                            .notice("Edits committed. Reloaded from the database.");
                    }
                    Err(e) => {
                        self.db = None;
                        self.error = Some(format!(
                            "Edits committed, but the file couldn't be reloaded: {e:#}"
                        ));
                    }
                }
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn load(
        &mut self,
        ctx: &Context,
        path: PathBuf,
        name: Option<String>,
        offset: usize,
        row: Option<usize>,
    ) {
        let expected = self
            .db
            .as_ref()
            .filter(|_| self.changes.count() > 0)
            .map(|db| db.source.clone());
        self.run(ctx, "Reading database…", move || {
            let snapshot = browse(&path, name.as_deref(), offset)?;
            ensure!(
                expected.is_none_or(|source| source == snapshot.source),
                "The database changed. Review or discard your pending edits before reloading."
            );
            Ok(Reply::Loaded(snapshot, row))
        });
    }

    fn apply(&mut self, ctx: &Context) {
        let Some(db) = &self.db else {
            return;
        };
        let source = db.source.clone();
        let name = db.selected.map(|i| db.catalog[i].name.clone());
        let offset = db.page.as_ref().map_or(0, |p| p.offset);
        let edits = self.changes.clone();
        self.run(ctx, "Checking and writing transaction…", move || {
            edits
                .apply_confirmed(&source)
                .context("Write failed. Your staged edits are still available for review")?;
            Ok(Reply::Committed(browse(
                &source.path,
                name.as_deref(),
                offset,
            )))
        });
    }

    fn replace(&mut self, ctx: &Context, next: Next) {
        if self.changes.count() > 0 {
            self.dialog = Some(Dialog::Discard(next));
            return;
        }
        match next {
            Next::Stay => self.nav = 0,
            Next::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
            Next::Open(path) => self.load(ctx, path, None, 0, None),
            Next::Reload => {
                if let Some(db) = &self.db {
                    let name = db.selected.map(|i| db.catalog[i].name.clone());
                    self.load(
                        ctx,
                        db.source.path.clone(),
                        name,
                        db.page.as_ref().map_or(0, |p| p.offset),
                        None,
                    );
                }
            }
        }
    }

    fn dispatch(&mut self, ctx: &Context, action: Action) {
        match action {
            Action::Pick => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Open an existing SQLite database")
                    .add_filter("SQLite databases", &["db", "sqlite", "sqlite3", "db3"])
                    .add_filter("All files", &["*"])
                    .pick_file()
                {
                    self.replace(ctx, Next::Open(path));
                }
            }
            Action::Replace(next) => self.replace(ctx, next),
            Action::Load(name, offset, row) => {
                if let Some(db) = &self.db {
                    self.load(ctx, db.source.path.clone(), Some(name), offset, row);
                }
            }
            Action::Inspect(i) => {
                self.view.row = Some(i);
                self.view.fields.clear();
                self.nav = 1;
            }
            Action::Browse => self.nav = 0,
            Action::Review => self.nav = 2,
            Action::Edit(table, record, column) => {
                self.dialog = Dialog::edit(&self.changes, table, record, column);
            }
            Action::Undo(row, column) => self.changes.unstage(row, column),
            Action::Confirm => self.dialog = Some(Dialog::Confirm(false)),
        }
    }

    fn shortcuts(&mut self, ctx: &Context) -> Option<Action> {
        let mut drops = ui::dropped(ctx);
        if drops.len() > 1 {
            self.error = Some("Drop a single database file.".into());
            return None;
        }
        if let Some(path) = drops.pop() {
            return Some(Action::Replace(Next::Open(path)));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
            return Some(Action::Pick);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S)) {
            return Some(Action::Review);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            return Some(Action::Replace(Next::Reload));
        }
        if self.nav == 0
            && let Some(page) = self.db.as_ref()?.page.as_ref()
        {
            let name = &page.table.entry.name;
            if page.more && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::PageDown)) {
                return Some(Action::Load(name.clone(), page.offset + PAGE_SIZE, None));
            }
            if page.offset > 0 && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::PageUp)) {
                return Some(Action::Load(
                    name.clone(),
                    page.offset.saturating_sub(PAGE_SIZE),
                    None,
                ));
            }
        }
        None
    }
}

impl eframe::App for Query {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll();
        if ctx.input(|i| i.viewport().close_requested())
            && (self.task.is_some() || self.dialog.is_some() || self.changes.count() > 0)
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.task.is_none() && self.dialog.is_none() {
                self.dialog = Some(Dialog::Discard(Next::Close));
            }
        }
        let active = self.task.is_none() && self.dialog.is_none();
        let mut action = if active { self.shortcuts(ctx) } else { None };
        let review = format!("Review ({})", self.changes.count());
        self.shell.nav(
            ctx,
            &mut self.nav,
            &[
                ("\u{e8a5}", "Browse"),
                ("\u{e70f}", "Record"),
                ("\u{e9d5}", &review),
            ],
            "Ctrl+O   Open\nCtrl+F   Filter\nCtrl+S   Review\nF5   Reload",
        );
        let t = self.shell.t;
        ui::body(t).show(ctx, |ui| {
            ui.add_enabled_ui(active, |ui| {
                ui::header(ui, ["Browse", "Record", "Review edits"][self.nav], |ui| {
                    if self.nav != 2 && self.changes.count() > 0
                        && ui::primary(ui, t, &review).clicked() {
                        action = Some(Action::Review);
                    }
                    if self.db.is_some() && ui.button("Reload").on_hover_text("Reload from disk (F5)").clicked() {
                        action = Some(Action::Replace(Next::Reload));
                    }
                    if ui.button("Open…").on_hover_text("Open a database (Ctrl+O)").clicked() {
                        action = Some(Action::Pick);
                    }
                });
            });
            if let Some(work) = &self.task {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(work.label);
                });
            }
            if let Some(message) = self.error.clone() {
                ui.horizontal_top(|ui| {
                    if ui.small_button("Dismiss").clicked() { self.error = None; }
                    ScrollArea::vertical().id_salt("error").max_height(78.).show(ui, |ui| {
                        ui.add(Label::new(RichText::new(message).color(t.danger)).wrap());
                    });
                });
            }
            ui.add_enabled_ui(active, |ui| {
                if let Some(db) = &self.db {
                    let path = db.source.path.display().to_string();
                    ui.add(Label::new(ui::small(t, &path)).truncate()).on_hover_text(path);
                    match self.nav {
                        0 => self.view.browse(ui, t, db, &self.changes, &mut action),
                        1 => self.view.record(ui, t, db, &self.changes, &mut action),
                        _ => views::review(ui, t, &self.changes, &mut action),
                    }
                } else {
                    ui.add_space(24.);
                    ui::empty(ui, t, "\u{e8f1}", "Open a local SQLite file",
                        "Drop an existing database here or choose a file. Explore tables, stage typed cell edits and review them together. Nothing is written until you confirm.");
                    ui.vertical_centered(|ui| {
                        if ui::primary(ui, t, "Choose database…").clicked() {
                            action = Some(Action::Pick);
                        }
                    });
                }
            });
        });
        if active && let Some(action) = action {
            self.dispatch(ctx, action);
        }
        if let Some(dialog) = &mut self.dialog
            && let Some(result) = dialog.show(ctx, t, self.db.as_ref(), &mut self.changes)
        {
            self.dialog = None;
            match result {
                Outcome::Cancel => {}
                Outcome::Apply => self.apply(ctx),
                Outcome::Discard(next) => {
                    self.changes = Changes::default();
                    self.error = None;
                    self.replace(ctx, next);
                }
            }
        }
        self.shell.finish(ctx);
    }
}
