<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Query: Preview database edits before committing them"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Query</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Query/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Query/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Query/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Query/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#inspect-stage-review">Inspect, stage, review</a> &middot; <a href="#build">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Query/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Query is a local SQLite 3 table browser and **existing-row** editor for Windows x64 and ARM64. It does not run user SQL, create databases, insert/delete rows or change schemas.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Query/releases/latest/download/Query-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Query/releases/latest/download/Query-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Query/releases/latest/download/Query-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Query/releases/latest/download/Query-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Query** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Query.exe`. Keep `rusty-query-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Query.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Query-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Query/releases/latest/download/SHA256SUMS.txt) from the same release.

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

- Reads use short-lived, read-only connections on a background thread. No recent-file list or staged values are saved. Local appearance preferences, optional update settings and a session lock live in `%LOCALAPPDATA%\Rusty\Query.WinUI`. **Copy original** writes to the clipboard only when pressed. No telemetry, network service or external database client is required.
- Use a local, unencrypted, well-formed SQLite 3 file, not an active service database or network share. Checkpointed WAL files are read as immutable snapshots to avoid creating sidecars. Query refuses a nonempty `-wal`: close the writer and checkpoint using the owning application, **never delete its log**. Blank or encrypted files and databases requiring custom extensions or collations may not open.
- Row identities use an unshadowed rowid alias or an entire non-null primary key, including composite `WITHOUT ROWID` keys. Views, virtual tables, trigger-bearing tables, unidentifiable rows, primary keys and generated columns are read-only. Internal and shadow tables are hidden. Large cells (over 8,192 bytes) and invalid UTF-8 are summarized and make the row read-only. SQLite's connection length limit is 32 MiB.
- Only confirmation opens the existing file for writing, without create flags. Query verifies the file header and metadata, reserves the writer with `BEGIN IMMEDIATE`, then rechecks schema, identities and complete original rows. Bound parameters keep data separate from quoted identifiers. Foreign keys are enforced. Constraint failures, unexpected affected rows, cascades or SQLite converting a proposed value to another storage class roll back the batch. Generated columns may recompute. Normal SQLite journals may be used during the transaction.
- On conflict, inspect your pending values, discard and reload before editing again. For a type mismatch, choose a storage class compatible with the declared affinity. Open, reload and close prompt before discarding pending edits.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

From Hub or a shortcut, `Query.exe --handoff "C:\Example\input"` routes local
paths through the same import flow at startup. Use supported input types only.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Query.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyQuery.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Query.exe` in the build output. Keep `rusty-query-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust for Windows MSVC, Visual Studio C++ build tools and the Windows SDK. `rusqlite` builds SQLite from its bundled source for the target architecture; no SQLite DLL or CLI is needed. For ARM64 cross-builds install the ARM64 MSVC tools and the Rust `aarch64-pc-windows-msvc` target.

```powershell
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
.\release.ps1
.\release.ps1 -Architecture arm64
```

Tests create and remove isolated SQLite fixtures inside the project directory. They exercise quoting, paging, typed edits, unsafe identities, cancellation, conflict detection and transactional rollback.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
