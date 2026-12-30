use crate::{
    db::{Record, Source, Table, configure, quote},
    values::{Cell, MAX_VALUE},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params_from_iter, types::Value};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

#[derive(Debug, Clone)]
pub struct RowChange {
    pub table: Arc<Table>,
    pub before: Arc<Record>,
    pub after: BTreeMap<usize, Value>,
}

impl RowChange {
    fn matches(&self, table: &Table, row: &Record) -> bool {
        self.table.entry.name == table.entry.name && self.before.key == row.key
    }

    fn write(&self, db: &Connection) -> Result<()> {
        let setters = self
            .after
            .keys()
            .map(|&i| format!("{} = ?", quote(&self.table.columns[i].name)))
            .collect::<Vec<_>>();
        let sql = format!(
            "UPDATE OR ABORT main.{} SET {} WHERE {}",
            quote(&self.table.entry.name),
            setters.join(", "),
            self.table.predicate()
        );
        let values = self.after.values().chain(&self.before.key);
        let start = db.total_changes();
        let count = db.execute(&sql, params_from_iter(values))?;
        ensure!(
            count == 1 && db.total_changes() == start + 1,
            "Expected one update. A cascade or ambiguous identity would change other rows."
        );
        Ok(())
    }

    fn verify_result(&self, db: &Connection) -> Result<()> {
        let stored = self.table.find(db, &self.before.key)?;
        for (i, column) in self.table.columns.iter().enumerate() {
            if column.generated {
                continue;
            }
            let expected = self.after.get(&i).or_else(|| self.before.fields[i].value());
            ensure!(
                expected == stored.fields[i].value(),
                "SQLite would change the type or value of {}.{}; choose a type compatible with the column.",
                quote(&self.table.entry.name),
                quote(&column.name)
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Changes {
    rows: Vec<RowChange>,
}

impl Changes {
    pub fn rows(&self) -> &[RowChange] {
        &self.rows
    }

    pub fn count(&self) -> usize {
        self.rows.iter().map(|c| c.after.len()).sum()
    }

    pub fn get(&self, table: &Table, row: &Record) -> Option<&RowChange> {
        self.rows.iter().find(|change| change.matches(table, row))
    }

    pub fn unstage(&mut self, row: usize, column: usize) {
        if let Some(change) = self.rows.get_mut(row) {
            change.after.remove(&column);
            if change.after.is_empty() {
                self.rows.remove(row);
            }
        }
    }

    pub fn stage(
        &mut self,
        table: &Arc<Table>,
        row: &Arc<Record>,
        i: usize,
        value: Value,
    ) -> Result<()> {
        ensure!(
            table.read_only.is_none() && row.read_only().is_none(),
            "This row is read-only."
        );
        let column = table.columns.get(i).context("No such column.")?;
        ensure!(
            column.editable(),
            "Key and generated columns are read-only."
        );
        match &value {
            Value::Null => ensure!(!column.required, "This column requires a value."),
            Value::Real(n) => ensure!(n.is_finite(), "Enter a finite number."),
            Value::Text(s) => ensure!(s.len() <= MAX_VALUE, "Text is too large."),
            Value::Blob(b) => ensure!(b.len() <= MAX_VALUE, "BLOB is too large."),
            Value::Integer(_) => {}
        }
        let before = row
            .fields
            .get(i)
            .and_then(Cell::value)
            .context("Cannot edit this value.")?;
        if let Some(pos) = self.rows.iter().position(|c| c.matches(table, row)) {
            ensure!(
                self.rows[pos].before == *row && self.rows[pos].table == *table,
                "Conflict: this row changed after staging."
            );
            if before == &value {
                self.unstage(pos, i);
            } else {
                self.rows[pos].after.insert(i, value);
            }
        } else if before != &value {
            self.rows.push(RowChange {
                table: table.clone(),
                before: row.clone(),
                after: BTreeMap::from([(i, value)]),
            });
        }
        Ok(())
    }

    pub fn apply_confirmed(&self, source: &Source) -> Result<()> {
        ensure!(!self.rows.is_empty(), "No edits are staged.");
        source.verify()?;
        let mut db = Connection::open_with_flags(
            &source.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure(&db)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        source.verify()?;

        // Validate every original under the write reservation, before the first change.
        let mut checked = HashSet::new();
        for edit in &self.rows {
            if checked.insert(&edit.table.entry.name) {
                edit.table.verify(&tx)?;
            }
            let current = edit.table.find(&tx, &edit.before.key)?;
            ensure!(
                current == *edit.before,
                "Conflict: a row in {} changed since it was read.",
                quote(&edit.table.entry.name)
            );
        }
        for edit in &self.rows {
            edit.write(&tx)
                .with_context(|| format!("Update failed in {}", quote(&edit.table.entry.name)))?;
        }
        for edit in &self.rows {
            edit.verify_result(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }
}
