use crate::values::{Cell, describe};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, Row, limits::Limit, params, params_from_iter, types::Value};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

pub const PAGE_SIZE: usize = 50;

#[derive(Debug, Clone, PartialEq)]
struct Stamp {
    created: Option<SystemTime>,
    modified: SystemTime,
    length: u64,
    header: [u8; 100],
}

impl Stamp {
    fn read(path: &Path) -> Result<Self> {
        let mut file = File::open(path).context("Cannot open this file for reading")?;
        let meta = file.metadata()?;
        ensure!(meta.is_file(), "Choose a regular local database file.");
        let mut header = [0; 100];
        file.read_exact(&mut header)
            .context("Incomplete SQLite header")?;
        ensure!(
            header.starts_with(b"SQLite format 3\0"),
            "Not an unencrypted SQLite 3 database."
        );
        let stamp = Self {
            created: meta.created().ok(),
            modified: meta.modified()?,
            length: meta.len(),
            header,
        };
        if stamp.wal_mode() {
            let mut wal = path.as_os_str().to_owned();
            wal.push("-wal");
            match fs::metadata(wal) {
                Ok(m) => ensure!(
                    m.len() == 0,
                    "There is a live write-ahead log. Close the writer and checkpoint the database in its owner app, then reopen. Do not delete the log."
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(stamp)
    }

    fn wal_mode(&self) -> bool {
        self.header[18] == 2 || self.header[19] == 2
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub path: PathBuf,
    stamp: Stamp,
}

impl Source {
    pub(crate) fn verify(&self) -> Result<()> {
        ensure!(
            Stamp::read(&self.path)? == self.stamp,
            "Conflict: the database changed. Discard the staged edits and reload."
        );
        Ok(())
    }

    fn reader(&self) -> Result<Connection> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = if self.stamp.wal_mode() {
            // A regular read-only WAL connection can still create -wal and -shm files.
            // Use an immutable main file only for a checkpointed database; recheck it after reading.
            let mut uri = url::Url::from_file_path(&self.path)
                .map_err(|_| anyhow::anyhow!("Invalid SQLite file path."))?;
            uri.set_query(Some("immutable=1"));
            Connection::open_with_flags(uri.as_str(), flags | OpenFlags::SQLITE_OPEN_URI)?
        } else {
            Connection::open_with_flags(&self.path, flags)?
        };
        configure(&db)?;
        db.execute_batch("PRAGMA query_only=ON")?;
        Ok(db)
    }
}

pub(crate) fn configure(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY;
         PRAGMA cell_size_check=ON;",
    )?;
    let _ = db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 32 * 1024 * 1024);
    let _ = db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0);
    Ok(())
}

pub(crate) fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub kind: String,
    pub without_rowid: bool,
}

fn catalog(db: &Connection) -> Result<Vec<Entry>> {
    let mut stmt = db.prepare("PRAGMA main.table_list")?;
    let mut entries = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(1)?;
        let kind: String = r.get(2)?;
        if !name.to_ascii_lowercase().starts_with("sqlite_") && kind != "shadow" {
            entries.push(Entry {
                name,
                kind,
                without_rowid: r.get(4)?,
            });
        }
    }
    entries.sort_by_cached_key(|e| (e.kind != "table", e.name.to_lowercase()));
    Ok(entries)
}

#[derive(Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub declared: String,
    pub required: bool,
    pub pk: u32,
    pub generated: bool,
}

impl Column {
    pub fn editable(&self) -> bool {
        !self.generated && self.pk == 0
    }
}

#[derive(Debug, PartialEq)]
enum Identity {
    Rowid(&'static str),
    Primary(Vec<usize>),
    Unavailable,
}

#[derive(Debug, PartialEq)]
pub struct Table {
    pub entry: Entry,
    pub columns: Vec<Column>,
    pub read_only: Option<&'static str>,
    identity: Identity,
}

impl Table {
    pub(crate) fn load(db: &Connection, entry: &Entry) -> Result<Self> {
        let mut stmt = db.prepare(&format!("PRAGMA main.table_xinfo({})", quote(&entry.name)))?;
        let mut rows = stmt.query([])?;
        let mut columns = Vec::new();
        while let Some(row) = rows.next()? {
            let hidden: u32 = row.get(6)?;
            if hidden != 1 {
                columns.push(Column {
                    name: row.get(1)?,
                    declared: row.get(2)?,
                    required: row.get(3)?,
                    pk: row.get(5)?,
                    generated: hidden != 0,
                });
            }
        }
        ensure!(!columns.is_empty(), "No visible columns are available.");
        let alias = ["rowid", "_rowid_", "oid"].into_iter().find(|alias| {
            !entry.without_rowid && !columns.iter().any(|c| c.name.eq_ignore_ascii_case(alias))
        });
        let mut pk: Vec<usize> = (0..columns.len()).filter(|&i| columns[i].pk > 0).collect();
        pk.sort_by_key(|&i| columns[i].pk);
        let identity = if entry.kind != "table" {
            Identity::Unavailable
        } else if let Some(alias) = alias {
            Identity::Rowid(alias)
        } else if !pk.is_empty() && pk.iter().all(|&i| columns[i].required) {
            Identity::Primary(pk)
        } else {
            Identity::Unavailable
        };
        let has_trigger: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM main.sqlite_schema
             WHERE type='trigger' AND tbl_name=?1 COLLATE NOCASE)",
            [&entry.name],
            |r| r.get(0),
        )?;
        let read_only = if entry.kind != "table" {
            Some("Views and virtual tables are read-only.")
        } else if identity == Identity::Unavailable {
            Some("No accessible rowid or non-null primary key. Rows cannot be identified safely.")
        } else if has_trigger {
            Some("This table has triggers. Query won't run unreviewed side effects.")
        } else if !columns.iter().any(Column::editable) {
            Some("Only key or generated columns are present.")
        } else {
            None
        };
        Ok(Self {
            entry: entry.clone(),
            columns,
            read_only,
            identity,
        })
    }

    pub(crate) fn verify(&self, db: &Connection) -> Result<()> {
        let entries = catalog(db)?;
        ensure!(
            entries.contains(&self.entry) && Self::load(db, &self.entry)? == *self,
            "Conflict: the table definition has changed."
        );
        Ok(())
    }

    fn key_names(&self) -> Vec<&str> {
        match &self.identity {
            Identity::Rowid(alias) => vec![alias],
            Identity::Primary(indices) => indices
                .iter()
                .map(|&i| self.columns[i].name.as_str())
                .collect(),
            Identity::Unavailable => Vec::new(),
        }
    }

    pub fn key_label(&self, record: &Record) -> String {
        self.key_names()
            .into_iter()
            .zip(&record.key)
            .map(|(name, v)| format!("{} = {}", quote(name), describe(v)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn select_sql(&self) -> String {
        let mut names = Vec::new();
        if let Identity::Rowid(alias) = self.identity {
            names.push(quote(alias));
        }
        names.extend(self.columns.iter().map(|c| quote(&c.name)));
        format!(
            "SELECT {} FROM main.{}",
            names.join(", "),
            quote(&self.entry.name)
        )
    }

    pub(crate) fn predicate(&self) -> String {
        self.key_names()
            .into_iter()
            .map(|name| format!("{} IS ?", quote(name)))
            .collect::<Vec<_>>()
            .join(" AND ")
    }

    fn read_record(&self, row: &Row<'_>) -> Result<Record> {
        let start = usize::from(matches!(self.identity, Identity::Rowid(_)));
        let mut fields = Vec::with_capacity(self.columns.len());
        for i in 0..self.columns.len() {
            fields.push(Cell::read(row.get_ref(start + i)?));
        }
        let key = match &self.identity {
            Identity::Rowid(_) => vec![Value::Integer(row.get(0)?)],
            Identity::Primary(indices) => indices
                .iter()
                .map(|&i| fields[i].value().filter(|v| **v != Value::Null).cloned())
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default(),
            Identity::Unavailable => Vec::new(),
        };
        Ok(Record { key, fields })
    }

    pub(crate) fn find(&self, db: &Connection, key: &[Value]) -> Result<Record> {
        ensure!(!key.is_empty(), "No stable identity for the selected row.");
        let sql = format!("{} WHERE {} LIMIT 2", self.select_sql(), self.predicate());
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(key))?;
        let row = rows
            .next()?
            .context("Conflict: the row no longer exists.")?;
        let record = self.read_record(row)?;
        ensure!(rows.next()?.is_none(), "Conflict: the key is not unique.");
        Ok(record)
    }
}

#[derive(Debug, PartialEq)]
pub struct Record {
    pub key: Vec<Value>,
    pub fields: Vec<Cell>,
}

impl Record {
    pub fn read_only(&self) -> Option<&'static str> {
        if self.fields.iter().any(|v| v.value().is_none()) {
            Some("Large or invalid UTF-8 values are shown as summaries. This row is read-only.")
        } else if self.key.is_empty() {
            Some("No stable row identity.")
        } else {
            None
        }
    }
}

#[derive(Debug)]
pub struct Page {
    pub table: Arc<Table>,
    pub rows: Vec<Arc<Record>>,
    pub offset: usize,
    pub more: bool,
}

fn page(db: &Connection, entry: &Entry, offset: usize) -> Result<Page> {
    let table = Arc::new(Table::load(db, entry)?);
    let mut sql = table.select_sql();
    let keys = table.key_names();
    if !keys.is_empty() {
        sql.push_str(" ORDER BY ");
        sql.push_str(&keys.into_iter().map(quote).collect::<Vec<_>>().join(", "));
    }
    sql.push_str(" LIMIT ?1 OFFSET ?2");
    let mut stmt = db.prepare(&sql)?;
    let mut query = stmt.query(params![
        i64::try_from(PAGE_SIZE + 1)?,
        i64::try_from(offset)?
    ])?;
    let mut rows = Vec::new();
    while let Some(r) = query.next()? {
        if rows.len() == PAGE_SIZE {
            return Ok(Page {
                table,
                rows,
                offset,
                more: true,
            });
        }
        rows.push(Arc::new(table.read_record(r)?));
    }
    Ok(Page {
        table,
        rows,
        offset,
        more: false,
    })
}

#[derive(Debug)]
pub struct Snapshot {
    pub source: Source,
    pub catalog: Vec<Entry>,
    pub selected: Option<usize>,
    pub page: Option<Page>,
    pub issue: Option<String>,
}

pub fn browse(path: &Path, name: Option<&str>, offset: usize) -> Result<Snapshot> {
    ensure!(path.is_absolute(), "Choose an absolute file path.");
    #[cfg(windows)]
    ensure!(
        matches!(path.components().next(), Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))),
        "Choose a local file, not a network path."
    );
    let source = Source {
        path: path.to_owned(),
        stamp: Stamp::read(path)?,
    };
    let mut db = source.reader()?;
    let tx = db.transaction()?;
    let catalog = catalog(&tx)?;
    let selected = match name {
        Some(n) => catalog.iter().position(|entry| entry.name == n),
        None => (!catalog.is_empty()).then_some(0),
    };
    let mut issue = None;
    let page = if let Some(i) = selected {
        match page(&tx, &catalog[i], offset) {
            Ok(p) => Some(p),
            Err(e) => {
                issue = Some(format!("Cannot read this table: {e:#}"));
                None
            }
        }
    } else {
        if name.is_some() {
            issue = Some("That table is no longer present. Select another table.".into());
        }
        None
    };
    tx.commit()?;
    source.verify()?;
    Ok(Snapshot {
        source,
        catalog,
        selected,
        page,
        issue,
    })
}
