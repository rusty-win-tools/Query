use anyhow::{Context, Result, bail, ensure};
use rusty_query_engine::{
    db::{PAGE_SIZE, Record, Snapshot, Table, browse},
    edits::Changes,
    values::{Kind, describe, input, preview},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
};

const REVIEW_SIZE: usize = 24;

#[derive(Deserialize)]
struct Confirmation {
    path: PathBuf,
    count: usize,
    acknowledged: bool,
}

#[derive(Default)]
pub struct Engine {
    db: Option<Snapshot>,
    changes: Changes,
    revision: u64,
    reviewed: BTreeSet<usize>,
}

fn index(request: &Value, key: &str) -> Result<usize> {
    serde_json::from_value(request[key].clone()).with_context(|| format!("Choose a valid {key}"))
}

fn text<'a>(request: &'a Value, key: &str) -> Result<&'a str> {
    request[key]
        .as_str()
        .with_context(|| format!("Missing {key}"))
}

fn quoted(name: &str) -> String {
    format!("{name:?}")
}

fn existing_file(path: &Path) -> Result<()> {
    let metadata = path
        .symlink_metadata()
        .context("Cannot read the selected database")?;
    ensure!(
        metadata.is_file() && (100..=0xffff_fffe_u64 * 65536).contains(&metadata.len()),
        "Choose an existing SQLite 3 file, not a link, folder, empty or oversized file"
    );
    Ok(())
}

impl Engine {
    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = text(request, "op")?;
        if op == "state" {
            return Ok(self.state());
        }
        ensure!(
            request["revision"].as_u64() == Some(self.revision),
            "This view is stale. Reopen the current view and review the values"
        );
        match op {
            "open" | "reload" | "close" | "discard" => {
                ensure!(
                    self.changes.count() == 0 || request["discard"] == true,
                    "Confirm discarding the staged edits first"
                );
                match op {
                    "open" => {
                        let paths = crate::input_paths(&request["paths"])?;
                        let [path] = paths.as_slice() else {
                            bail!("Choose exactly one SQLite database");
                        };
                        existing_file(path)?;
                        self.db = Some(browse(path, None, 0)?);
                    }
                    "reload" => {
                        let db = self.database()?;
                        existing_file(&db.source.path)?;
                        let name = db.selected.map(|i| db.catalog[i].name.as_str());
                        self.db = Some(browse(
                            &db.source.path,
                            name,
                            db.page.as_ref().map_or(0, |p| p.offset),
                        )?);
                    }
                    "close" => self.db = None,
                    _ => {}
                }
                self.changes = Changes::default();
            }
            "browse" => {
                let db = self.database()?;
                let target = db
                    .catalog
                    .get(index(request, "table")?)
                    .context("Choose a table")?;
                let offset = index(request, "offset")?;
                ensure!(offset.is_multiple_of(PAGE_SIZE), "Choose a page boundary");
                existing_file(&db.source.path)?;
                let candidate = browse(&db.source.path, Some(&target.name), offset)?;
                ensure!(
                    self.changes.count() == 0 || candidate.source == db.source,
                    "The database changed. Review or discard the pending edits before reloading"
                );
                self.db = Some(candidate);
            }
            "record" => return self.record(index(request, "row")?),
            "field" => return self.field(request),
            "stage" => {
                let (table, row, column) = self.target(request)?;
                let label = text(request, "kind")?;
                let kind = Kind::ALL
                    .into_iter()
                    .find(|k| k.label() == label)
                    .context("Choose a storage class")?;
                let value = kind.parse(text(request, "raw")?)?;
                self.changes.stage(&table, &row, column, value)?;
            }
            "undo" => {
                let change = index(request, "change")?;
                let column = index(request, "column")?;
                ensure!(
                    self.changes
                        .rows()
                        .get(change)
                        .is_some_and(|r| r.after.contains_key(&column)),
                    "Select a staged value"
                );
                self.changes.unstage(change, column);
            }
            "review" => {
                let offset = if request["offset"].is_null() {
                    0
                } else {
                    index(request, "offset")?
                };
                return self.review(offset);
            }
            "commit" => return self.commit(request),
            _ => bail!("Unknown Query action"),
        }
        self.revision += 1;
        self.reviewed.clear();
        Ok(self.state())
    }

    fn database(&self) -> Result<&Snapshot> {
        self.db.as_ref().context("Open a local database first")
    }

    fn state(&self) -> Value {
        let mut result =
            json!({"revision":self.revision,"count":self.changes.count(),"page_size":PAGE_SIZE});
        let Some(db) = &self.db else {
            return result;
        };
        result["path"] = json!(db.source.path);
        result["catalog"] = json!(
            db.catalog
                .iter()
                .map(|e| json!({"name":quoted(&e.name),"kind":e.kind,
                    "without_rowid":e.without_rowid}))
                .collect::<Vec<_>>()
        );
        result["selected"] = json!(db.selected);
        result["issue"] = json!(db.issue);
        if let Some(page) = &db.page {
            let table = &page.table;
            let columns: Vec<_> = table.columns.iter().map(|c| quoted(&c.name)).collect();
            let rows: Vec<_> = page
                .rows
                .iter()
                .map(|row| {
                    let staged = self.changes.get(table, row);
                    let cells: Vec<_> = row
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(i, cell)| {
                            staged
                                .and_then(|change| change.after.get(&i))
                                .map_or_else(|| cell.preview(), |v| format!("* {}", preview(v)))
                        })
                        .collect();
                    json!({"cells":cells,"staged":staged.is_some(),
                        "reason":table.read_only.or_else(||row.read_only())})
                })
                .collect();
            result["page"] = json!({"offset":page.offset,"more":page.more,"columns":columns,
                "rows":rows,"reason":table.read_only,"name":quoted(&table.entry.name)});
        }
        result
    }

    fn record(&self, id: usize) -> Result<Value> {
        let page = self.database()?.page.as_ref().context("No active table")?;
        let row = page.rows.get(id).context("Select a row")?;
        let table = &page.table;
        let staged = self.changes.get(table, row);
        let fields: Vec<_> = table
            .columns
            .iter()
            .enumerate()
            .map(|(i, column)| {
                let original = &row.fields[i];
                let pending = staged.and_then(|s| s.after.get(&i));
                let typed = |value: &rusqlite::types::Value| match Kind::of(value) {
                    Kind::Null | Kind::Blob => preview(value),
                    kind => format!("{}   {}", kind.label(), preview(value)),
                };
                json!({
                    "index":i,"name":quoted(&column.name),"declared":quoted(&column.declared),
                    "key":column.pk>0,"generated":column.generated,"required":column.required,
                    "before":original.value().map_or_else(||original.preview(),typed),
                    "after":pending.map(typed),"staged":pending.is_some()
                })
            })
            .collect();
        Ok(
            json!({"name":quoted(&table.entry.name),"key":table.key_label(row),"number":page.offset+id+1,
            "fields":fields,"reason":table.read_only.or_else(||row.read_only())}),
        )
    }

    fn target(&self, request: &Value) -> Result<(Arc<Table>, Arc<Record>, usize)> {
        let column = index(request, "column")?;
        if !request["change"].is_null() {
            let change = self
                .changes
                .rows()
                .get(index(request, "change")?)
                .context("Select a staged row")?;
            ensure!(change.after.contains_key(&column), "Choose a staged column");
            return Ok((change.table.clone(), change.before.clone(), column));
        }
        let page = self.database()?.page.as_ref().context("Select a table")?;
        let row = page
            .rows
            .get(index(request, "row")?)
            .context("Select a row")?;
        ensure!(column < row.fields.len(), "Column unavailable");
        Ok((page.table.clone(), row.clone(), column))
    }

    fn field(&self, request: &Value) -> Result<Value> {
        let (table, row, column) = self.target(request)?;
        let meta = &table.columns[column];
        let cell = &row.fields[column];
        let before = cell.value();
        let change = self.changes.get(&table, &row);
        let proposed = change.and_then(|c| c.after.get(&column));
        let current = proposed.or(before);
        let staged = change.filter(|_| proposed.is_some()).and_then(|c| {
            self.changes
                .rows()
                .iter()
                .position(|item| std::ptr::eq(c, item))
        });
        let reason = table
            .read_only
            .or_else(|| row.read_only())
            .or_else(|| (!meta.editable()).then_some("Key and generated columns are read-only"));
        Ok(
            json!({"title":format!("{}  /  {}",quoted(&table.entry.name),quoted(&meta.name)),
            "original":before.map_or_else(||cell.preview(),describe),
            "copy":before.map(|v|if Kind::of(v)==Kind::Null {"NULL".into()} else {input(v)}),
            "kind":current.map(|v|Kind::of(v).label()),"raw":current.map(input),"reason":reason,"staged":staged,
            "kinds":Kind::ALL.iter().filter(|k|**k!=Kind::Null||!meta.required).map(|k|k.label()).collect::<Vec<_>>()}),
        )
    }

    fn review(&mut self, offset: usize) -> Result<Value> {
        let count = self.changes.count();
        ensure!(
            offset.is_multiple_of(REVIEW_SIZE) && offset < count,
            "Choose a page of staged edits"
        );
        let path = self.database()?.source.path.clone();
        let mut edits = Vec::with_capacity(REVIEW_SIZE);
        for (change, row, (&column, after)) in self
            .changes
            .rows()
            .iter()
            .enumerate()
            .flat_map(|(i, row)| row.after.iter().map(move |field| (i, row, field)))
            .skip(offset)
            .take(REVIEW_SIZE)
        {
            let before = row.before.fields[column]
                .value()
                .context("Missing original value")?;
            edits.push(json!({"change":change,"column":column,"table":quoted(&row.table.entry.name),
                "field":quoted(&row.table.columns[column].name),"key":row.table.key_label(&row.before),
                "before":describe(before),"after":describe(after)}));
        }
        self.reviewed.insert(offset);
        let unseen = (0..count)
            .step_by(REVIEW_SIZE)
            .find(|start| !self.reviewed.contains(start));
        Ok(json!({"revision":self.revision,"path":path,"edits":edits,
            "count":count,"rows":self.changes.rows().len(),"offset":offset,
            "page_size":REVIEW_SIZE,"unseen":unseen}))
    }

    fn commit(&mut self, request: &Value) -> Result<Value> {
        let confirmation: Confirmation =
            serde_json::from_value(request.clone()).context("Review the edits before writing")?;
        let count = self.changes.count();
        ensure!(
            self.reviewed.len() == count.div_ceil(REVIEW_SIZE) && confirmation.acknowledged,
            "Review every page and acknowledge these exact edits before writing"
        );
        let db = self.database()?;
        ensure!(
            count > 0 && confirmation.count == count && confirmation.path == db.source.path,
            "Review the selected file and the edit count again"
        );
        let name = db.selected.map(|i| db.catalog[i].name.clone());
        let offset = db.page.as_ref().map_or(0, |page| page.offset);
        let path = db.source.path.clone();
        existing_file(&path)?;
        self.changes
            .apply_confirmed(&db.source)
            .context("Write failed. The staged edits are still available for review")?;
        // A refresh error after COMMIT must never make the batch appear retryable.
        self.revision += 1;
        self.reviewed.clear();
        self.changes = Changes::default();
        self.db = None;
        let refreshed = existing_file(&path).and_then(|()| browse(&path, name.as_deref(), offset));
        let mut message = format!("Committed {count} cell edits.");
        match refreshed {
            Ok(next) => self.db = Some(next),
            Err(error) => message.push_str(&format!(
                " Reopen the file to inspect it. Reload failed: {error:#}"
            )),
        }
        let mut response = self.state();
        response["committed"] = json!(message);
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    fn setup(name: &str) -> Result<(Fixture, Engine)> {
        let file =
            std::env::current_dir()?.join(format!(".query-{name}-{}.sqlite", std::process::id()));
        fs::File::create_new(&file)?;
        let db = Fixture(file);
        Connection::open(&db.0)?.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY, label TEXT UNIQUE); INSERT INTO items VALUES(1,'one'),(2,'two');")?;
        let mut e = Engine::default();
        e.handle(&json!({"op":"open","revision":0,"paths":[db.0]}))?;
        Ok((db, e))
    }
    fn stage(e: &mut Engine, row: usize, label: &str) -> Result<Value> {
        e.handle(&json!({"op":"stage","revision":e.revision,"row":row,"column":1,"kind":"TEXT","raw":label}))
    }
    #[test]
    fn invalid_handoff_cannot_discard_a_staged_multiline_value() -> Result<()> {
        let (db, mut e) = setup("handoff")?;
        let invalid = Fixture(db.0.with_extension("broken"));
        fs::File::create_new(&invalid.0)?.set_len(128)?;
        let text = "first\nsecond\r\nthird";
        stage(&mut e, 0, text)?;
        let revision = e.revision;
        for paths in [
            json!([]),
            json!([db.0, db.0]),
            json!(["..\\x.db"]),
            json!([db.0.parent()]),
            json!([invalid.0]),
            json!([db.0.join("..").join(db.0.file_name().unwrap())]),
        ] {
            assert!(
                e.handle(&json!({"op":"open","revision":revision,"discard":true,"paths":paths}))
                    .is_err()
            );
        }
        let item = e.handle(&json!({"op":"field","revision":revision,"row":0,"column":1}))?;
        assert_eq!(item["raw"], text);
        assert_eq!(item["copy"], "one");
        let undo =
            e.handle(&json!({"op":"undo","revision":revision,"change":item["staged"],"column":1}))?;
        assert_eq!(undo["count"], 0);
        Ok(())
    }

    #[test]
    fn record_distinguishes_storage_types_and_preserves_control_characters() -> Result<()> {
        let (db, mut e) = setup("typed")?;
        Connection::open(&db.0)?.execute_batch(
            r#"CREATE TABLE "account" (id TEXT PRIMARY KEY, detail, bytes, copy AS (detail)) WITHOUT ROWID;
               INSERT INTO account (id,detail,bytes) VALUES ('a',NULL,x'FF01')"#,
        )?;
        let state = e.handle(&json!({"op":"reload","revision":e.revision}))?;
        assert_eq!(state["catalog"][0]["without_rowid"], true);
        e.handle(&json!({"op":"browse","revision":e.revision,"table":0,"offset":0}))?;
        let exact = "NULL\0\n\r\n";
        stage(&mut e, 0, exact)?;
        let record = e.handle(&json!({"op":"record","revision":e.revision,"row":0}))?;
        let fields = &record["fields"];
        assert_eq!(fields[0]["key"], true);
        assert_eq!(fields[1]["before"], "NULL");
        assert_eq!(fields[1]["after"], r#"TEXT   "NULL\0\n\r\n""#);
        assert_eq!(fields[2]["before"], "BLOB · 2 bytes");
        assert_eq!(fields[3]["generated"], true);
        let field = e.handle(&json!({"op":"field","revision":e.revision,"row":0,"column":1}))?;
        assert_eq!(field["raw"], exact);
        assert_eq!(field["copy"], "NULL");
        for column in [0, 3] {
            assert!(
                e.handle(&json!({"op":"stage","revision":e.revision,"row":0,"column":column,"kind":"TEXT","raw":"new"}))
                    .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn large_transaction_requires_all_review_pages_for_same_revision() -> Result<()> {
        let (db, mut e) = setup("review")?;
        Connection::open(&db.0)?.execute_batch(
            "WITH RECURSIVE seq(i) AS (SELECT 3 UNION ALL SELECT i+1 FROM seq WHERE i<257)
             INSERT INTO items SELECT i,'label-'||i FROM seq;",
        )?;
        e.handle(&json!({"op":"reload","revision":e.revision}))?;
        let before = fs::read(&db.0)?;
        for i in 0..257 {
            if i > 0 && i % PAGE_SIZE == 0 {
                e.handle(&json!({"op":"browse","revision":e.revision,"table":0,"offset":i}))?;
            }
            stage(&mut e, i % PAGE_SIZE, &format!("change-{i}"))?;
        }
        let write = |revision| json!({"op":"commit","revision":revision,"path":db.0,"count":257,"acknowledged":true});
        let first = e.handle(&json!({"op":"review","revision":e.revision}))?;
        assert_eq!(first["unseen"], REVIEW_SIZE);
        assert_eq!(first["edits"].as_array().unwrap().len(), REVIEW_SIZE);
        assert!(e.handle(&write(e.revision)).is_err());
        assert!(
            e.handle(&json!({"op":"review","revision":e.revision,"offset":1}))
                .is_err()
        );
        stage(&mut e, 0, "change-revised")?;
        for offset in (REVIEW_SIZE..257).step_by(REVIEW_SIZE) {
            let page = e.handle(&json!({"op":"review","revision":e.revision,"offset":offset}))?;
            assert_eq!(page["edits"][0]["change"], offset);
            assert_eq!(page["unseen"], 0);
        }
        assert!(e.handle(&write(e.revision)).is_err());
        assert_eq!(fs::read(&db.0)?, before);
        let last = e.handle(&json!({"op":"review","revision":e.revision}))?;
        assert!(last["unseen"].is_null());
        assert_eq!(e.handle(&write(e.revision))?["count"], 0);
        let updated: i64 = Connection::open(&db.0)?.query_row(
            "SELECT count(*) FROM items WHERE label LIKE 'change-%'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(updated, 257);
        Ok(())
    }
    #[test]
    fn only_reviewed_acknowledged_batch_can_write_and_cannot_replay() -> Result<()> {
        let (db, mut e) = setup("commit")?;
        let before = fs::read(&db.0)?;
        stage(&mut e, 0, "")?;
        let mut write =
            json!({"op":"commit","revision":e.revision,"path":db.0,"count":1,"acknowledged":true});
        assert!(e.handle(&write).is_err());
        e.handle(&json!({"op":"review","revision":e.revision}))?;
        write["acknowledged"] = json!(false);
        assert!(e.handle(&write).is_err());
        assert_eq!(fs::read(&db.0)?, before);
        write["acknowledged"] = json!(true);
        let result = e.handle(&write)?;
        assert_eq!(result["count"], 0);
        assert_eq!(result["page"]["rows"][0]["cells"][1], "\"\"");
        assert!(e.handle(&write).is_err());
        Ok(())
    }
    #[test]
    fn a_revised_or_failed_batch_stays_staged_and_does_not_change_any_row() -> Result<()> {
        let (db, mut e) = setup("rollback")?;
        stage(&mut e, 0, "new")?;
        let first = e.handle(&json!({"op":"review","revision":e.revision}))?;
        stage(&mut e, 1, "new")?;
        assert!(e.handle(&json!({"op":"commit","revision":first["revision"],"acknowledged":true,"path":db.0,"count":1})).is_err());
        e.handle(&json!({"op":"review","revision":e.revision}))?;
        assert!(e.handle(&json!({"op":"commit","revision":e.revision,"acknowledged":true,"path":db.0,"count":2})).is_err());
        assert_eq!(e.changes.count(), 2);
        let values = Connection::open(&db.0)?.query_row(
            "SELECT group_concat(label, ',') FROM items ORDER BY id",
            [],
            |r| r.get::<_, String>(0),
        )?;
        assert_eq!(values, "one,two");
        assert!(
            e.handle(&json!({"op":"reload","revision":e.revision}))
                .is_err()
        );
        Ok(())
    }
}
