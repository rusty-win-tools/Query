# Query

![Rusty Query](docs/images/banner.svg)

[Download the latest Windows release](https://github.com/rusty-win-tools/Query/releases/latest)

Query is a local SQLite 3 table browser and **existing-row** editor for Windows x64 and ARM64. It does not run user SQL, create databases, insert/delete rows or change schemas.

## Inspect, stage, review

1. Open or drop a single local database file. Use **All files** for an unusual extension. Filter tables and views, move through 50-row pages, and select a row. Table and column names are displayed in quotes, with control characters escaped.
2. In **Record**, filter columns and choose **Edit**. Select a SQLite storage class: NULL, signed 64-bit INTEGER, finite REAL, TEXT or BLOB (hex pairs). Blank TEXT, an empty BLOB, the word “NULL” and SQL NULL are different. **Cancel** abandons the draft; **Stage value** changes only the in-memory preview. An asterisk marks staged values.
3. You can stage several cells across pages and tables. **Review** shows each table, row key, column and typed before/after value. **Revise**, **Undo** one field, or **Discard all**. Returning a field to its original value also removes the edit.
4. Keep a backup. Choose **Confirm edits**, verify the file and count, acknowledge the review and choose **Write edits**. Cancelling confirmation preserves the staged edits. There is no undo after commit.

| Shortcut | Action |
| --- | --- |
| Ctrl+O / F5 | Open / reload |
| Ctrl+F | Filter tables or fields |
| Ctrl+Page Up / Ctrl+Page Down | Previous / next page in Browse |
| Ctrl+S | Review only, never write |
| Esc | Cancel a dialog |
| Ctrl+B | Toggle compact sidebar |

## File safety and limits

- Reads use short-lived, read-only connections on a background thread. No recent-file list or staged values are saved. Only local appearance preferences and a session lock live in `%LOCALAPPDATA%\Query`. **Copy original** writes to the clipboard only when pressed. No telemetry, network service or external database client is required.
- Use a local, unencrypted, well-formed SQLite 3 file, not an active service database or network share. Checkpointed WAL files are read as immutable snapshots to avoid creating sidecars. Query refuses a nonempty `-wal`: close the writer and checkpoint using the owning application, **never delete its log**. Blank or encrypted files and databases requiring custom extensions or collations may not open.
- Row identities use an unshadowed rowid alias or an entire non-null primary key, including composite `WITHOUT ROWID` keys. Views, virtual tables, trigger-bearing tables, unidentifiable rows, primary keys and generated columns are read-only. Internal and shadow tables are hidden. Large cells (over 8,192 bytes) and invalid UTF-8 are summarized and make the row read-only. SQLite's connection length limit is 32 MiB.
- Only confirmation opens the existing file for writing, without create flags. Query verifies the file header and metadata, reserves the writer with `BEGIN IMMEDIATE`, then rechecks schema, identities and complete original rows. Bound parameters keep data separate from quoted identifiers. Foreign keys are enforced. Constraint failures, unexpected affected rows, cascades or SQLite converting a proposed value to another storage class roll back the batch. Generated columns may recompute. Normal SQLite journals may be used during the transaction.
- On conflict, inspect your pending values, discard and reload before editing again. For a type mismatch, choose a storage class compatible with the declared affinity. Open, reload and close prompt before discarding pending edits.

## Build

Use stable Rust for Windows MSVC, Visual Studio C++ build tools and the Windows SDK. `rusqlite` builds SQLite from its bundled source for the target architecture; no SQLite DLL or CLI is needed. For ARM64 cross-builds install the ARM64 MSVC tools and the Rust `aarch64-pc-windows-msvc` target.

```powershell
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
.\release.ps1
.\release.ps1 -Architecture arm64
```

Tests create and remove isolated SQLite fixtures inside the project directory. They exercise quoting, paging, typed edits, unsafe identities, cancellation, conflict detection and transactional rollback.
