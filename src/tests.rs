use super::{
    db::{PAGE_SIZE, Page, Snapshot, browse},
    edits::Changes,
    values::{Cell, Kind},
};
use rusqlite::{Connection, types::Value};
use std::{fs, path::PathBuf};

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl Fixture {
    fn new(sql: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("query-fixture-")
            .tempdir_in(".")
            .unwrap();
        let path = std::path::absolute(dir.path().join("sample #% β.sqlite")).unwrap();
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        Self { _dir: dir, path }
    }

    fn open(&self, name: &str) -> Snapshot {
        browse(&self.path, Some(name), 0).unwrap()
    }

    fn page(&self, name: &str) -> Page {
        self.open(name).page.unwrap()
    }

    fn values(&self, name: &str, column: usize) -> Vec<Value> {
        self.page(name)
            .rows
            .iter()
            .map(|row| row.fields[column].value().unwrap().clone())
            .collect()
    }
}

#[test]
fn page_stage_revert_then_commit_exact_types_with_quoted_names() {
    let fixture = Fixture::new(
        r#"
        CREATE TABLE "my"" odd.table" ("select" INTEGER PRIMARY KEY, "c"";" TEXT, "real" REAL, "x" BLOB);
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<52)
        INSERT INTO "my"" odd.table" SELECT i, 'a', 1.5, x'0011' FROM n;
    "#,
    );
    let original = fs::read(&fixture.path).unwrap();
    let name = "my\" odd.table";
    let first = fixture.page(name);
    assert!(first.more);
    let db = browse(&fixture.path, Some(name), PAGE_SIZE).unwrap();
    let page = db.page.unwrap();
    assert_eq!(page.rows.len(), 2);
    let mut edits = Changes::default();
    let row = &page.rows[0];
    edits.stage(&page.table, row, 1, Value::Null).unwrap();
    edits
        .stage(&page.table, row, 1, Value::Text("a".into()))
        .unwrap();
    assert_eq!(edits.count(), 0);
    let text = Value::Text("'); DROP TABLE x; --\n".into());
    edits.stage(&page.table, row, 1, text.clone()).unwrap();
    edits.stage(&page.table, row, 2, Value::Real(4.75)).unwrap();
    edits
        .stage(&page.table, row, 3, Kind::Blob.parse("BE EF").unwrap())
        .unwrap();
    edits
        .stage(&first.table, &first.rows[0], 1, Value::Null)
        .unwrap();
    assert_eq!(edits.count(), 4);
    assert_eq!(fs::read(&fixture.path).unwrap(), original);
    edits.apply_confirmed(&db.source).unwrap();
    let updated = browse(&fixture.path, Some(name), PAGE_SIZE)
        .unwrap()
        .page
        .unwrap();
    assert_eq!(
        updated.rows[0].fields[1..],
        [
            Cell::Full(text),
            Cell::Full(Value::Real(4.75)),
            Cell::Full(Value::Blob(vec![190, 239])),
        ]
    );
    assert_eq!(updated.rows[1].fields, page.rows[1].fields);
    assert_eq!(fixture.values(name, 1)[0], Value::Null);
}

#[test]
fn without_rowid_uses_the_full_key_and_protects_generated_columns() {
    let fixture = Fixture::new(
        r#"
        CREATE TABLE "order" (a TEXT NOT NULL, b INTEGER, x, copy AS (x||'!'), PRIMARY KEY (b, a)) WITHOUT ROWID;
        INSERT INTO "order"(a,b,x) VALUES ('x',2,1), ('x',3,2);
    "#,
    );
    let db = fixture.open("order");
    let page = db.page.unwrap();
    let mut edits = Changes::default();
    for index in [0, 1, 3] {
        assert!(
            edits
                .stage(&page.table, &page.rows[1], index, Value::Integer(10))
                .is_err()
        );
    }
    edits
        .stage(&page.table, &page.rows[1], 2, Value::Integer(10))
        .unwrap();
    edits.apply_confirmed(&db.source).unwrap();
    assert_eq!(
        fixture.values("order", 2),
        [Value::Integer(1), Value::Integer(10)]
    );
    assert_eq!(fixture.values("order", 3)[1], Value::Text("10!".into()));
}

#[test]
fn unsafe_identities_and_side_effects_are_read_only() {
    let fixture = Fixture::new(
        "
        CREATE TABLE shadowed(rowid, _ROWID_, oid, value);
        INSERT INTO shadowed VALUES(1,2,3,'x');
        CREATE VIEW v AS SELECT * FROM shadowed;
        CREATE TABLE triggered(x);
        INSERT INTO triggered VALUES('x');
        CREATE TRIGGER change AFTER UPDATE ON triggered BEGIN DELETE FROM shadowed; END;
        CREATE TABLE partial(rowid, value);
        INSERT INTO partial VALUES(7,'x'), (7,'y');
        CREATE TABLE big(x); INSERT INTO big VALUES(zeroblob(10000)), (CAST(x'ff' AS TEXT));
    ",
    );
    let mut changes = Changes::default();
    for name in ["shadowed", "v", "triggered", "big"] {
        let page = fixture.page(name);
        for row in page.rows {
            assert!(changes.stage(&page.table, &row, 0, Value::Null).is_err());
        }
    }
    let db = fixture.open("partial");
    let page = db.page.unwrap();
    changes
        .stage(&page.table, &page.rows[1], 1, Value::Text("z".into()))
        .unwrap();
    changes.apply_confirmed(&db.source).unwrap();
    assert_eq!(
        fixture.values("partial", 1),
        [Value::Text("x".into()), Value::Text("z".into())]
    );
}

#[test]
fn concurrent_change_to_unedited_field_blocks_entire_batch() {
    let fixture = Fixture::new("CREATE TABLE t(x,y); INSERT INTO t VALUES(1,1),(2,2);");
    let db = fixture.open("t");
    let page = db.page.unwrap();
    let mut changes = Changes::default();
    for row in &page.rows {
        changes
            .stage(&page.table, row, 0, Value::Integer(0))
            .unwrap();
    }
    Connection::open(&fixture.path)
        .unwrap()
        .execute("UPDATE t SET y=3 WHERE x=2", [])
        .unwrap();
    assert!(changes.apply_confirmed(&db.source).is_err());
    let fresh = fixture.open("t");
    assert!(changes.apply_confirmed(&fresh.source).is_err());
    assert_eq!(
        fixture.values("t", 0),
        [Value::Integer(1), Value::Integer(2)]
    );
    assert_eq!(fixture.values("t", 1)[1], Value::Integer(3));
}

#[test]
fn constraint_affinity_and_cascade_failures_roll_back_every_row() {
    let fixture = Fixture::new(
        "
        CREATE TABLE t(x INTEGER UNIQUE CHECK(x>0));
        INSERT INTO t VALUES(1),(2);
        CREATE TABLE child(y INTEGER REFERENCES t(x) ON UPDATE CASCADE);
        INSERT INTO child VALUES(2);
    ",
    );
    for bad in [
        Value::Integer(-1),
        Value::Text("2".into()),
        Value::Integer(4),
    ] {
        let db = fixture.open("t");
        let page = db.page.unwrap();
        let mut edits = Changes::default();
        edits
            .stage(&page.table, &page.rows[0], 0, Value::Integer(3))
            .unwrap();
        edits.stage(&page.table, &page.rows[1], 0, bad).unwrap();
        assert!(edits.apply_confirmed(&db.source).is_err());
        assert_eq!(
            fixture.values("t", 0),
            [Value::Integer(1), Value::Integer(2)]
        );
        assert_eq!(fixture.values("child", 0), [Value::Integer(2)]);
    }
}

#[test]
fn cancelled_and_read_only_operations_never_create_or_change_database_files() {
    let fixture =
        Fixture::new("PRAGMA journal_mode=WAL; CREATE TABLE t(x); INSERT INTO t VALUES(1);");
    let original = fs::read(&fixture.path).unwrap();
    let page = fixture.page("t");
    let mut edits = Changes::default();
    edits
        .stage(&page.table, &page.rows[0], 0, Value::Integer(2))
        .unwrap();
    edits.unstage(0, 0);
    assert!(edits.rows().is_empty());
    assert_eq!(original, fs::read(&fixture.path).unwrap());
    let missing = fixture.path.with_extension("missing");
    assert!(browse(&missing, None, 0).is_err());
    assert!(!missing.exists());
    assert_eq!(
        fs::read_dir(fixture.path.parent().unwrap())
            .unwrap()
            .count(),
        1
    );
    let writer = Connection::open(&fixture.path).unwrap();
    writer.execute("UPDATE t SET x=3", []).unwrap();
    assert!(browse(&fixture.path, None, 0).is_err());
    drop(writer);
    assert_eq!(fixture.values("t", 0), [Value::Integer(3)]);
}

#[test]
fn checkpointed_wal_supports_multiple_tables_but_never_recreates_a_removed_file() {
    let fixture = Fixture::new(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE a(x); INSERT INTO a VALUES(1);
         CREATE TABLE b(y); INSERT INTO b VALUES(2);",
    );
    let first = fixture.open("a");
    let page_a = first.page.unwrap();
    let page_b = fixture.page("b");
    let mut edits = Changes::default();
    edits
        .stage(&page_a.table, &page_a.rows[0], 0, Value::Integer(11))
        .unwrap();
    edits
        .stage(&page_b.table, &page_b.rows[0], 0, Value::Integer(22))
        .unwrap();
    edits.apply_confirmed(&first.source).unwrap();
    assert_eq!(fixture.values("a", 0), [Value::Integer(11)]);
    assert_eq!(fixture.values("b", 0), [Value::Integer(22)]);
    let source = fixture.open("a").source;
    fs::remove_file(&fixture.path).unwrap();
    assert!(edits.apply_confirmed(&source).is_err());
    assert!(!fixture.path.exists());
}
