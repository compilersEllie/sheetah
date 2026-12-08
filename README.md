# Sheetah

## A modern spreadsheet alternative

[![rust CI](https://github.com/compilersEllie/sheetah/actions/workflows/rust.yml/badge.svg)](https://github.com/compilersEllie/sheetah/actions/workflows/rust.yml)
[![release](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases)](https://github.com/compilersEllie/sheetah/releases)
[![crates.io](https://img.shields.io/crates/v/sheetah-model?label=crates.io)](https://crates.io/crates/sheetah-model)
[![Discord](https://img.shields.io/badge/Discord-Join%20the%20server-5865F2?logo=discord&logoColor=white)](https://discord.gg/sRyBUerCc6)

[![Linux x86_64 (.deb, .rpm, tar.gz)](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases&label=Linux%20x86_64&logo=linux&logoColor=white)](https://github.com/compilersEllie/sheetah/releases)
[![Homebrew](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases&label=Homebrew&logo=homebrew&logoColor=white)](https://github.com/compilersEllie/homebrew-tap)
[![Windows (MSI, PowerShell)](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases&label=Windows&logo=windows&logoColor=white)](https://github.com/compilersEllie/sheetah/releases)

Questions, ideas, or release announcements? Join the
[Sheetah Discord server](https://discord.gg/sRyBUerCc6).

### Core goals
- Local-first tool that combines:
  - Markdown notes / PKM
  - Spreadsheet / database / data management
  - Forms + charts + interactive UI
  - Backup / restore via Borg and other backends (planned; not implemented)
- Intended to replace or compete with:
  - Obsidian Notes
  - LoqSeq / RPG character sheets
  - Google Sheets / Excel
  - Basic PowerPoint / presentation features
- Rust-based, multi-crate workspace. The desktop shell uses `gpui-fast`, the terminal shell uses
  `ratatui`, and the Android shell uses `parallax`; all share one model/session layer and SQLite
  storage via `rusqlite` (the Android shell still runs on in-memory backends). `sqlx`, Postgres,
  and Borg are planned and not yet implemented.

### Functional requirements (draft)

#### Notes / Markdown editor
- Create/edit/delete Markdown files.
- YAML frontmatter, tags, backlinks, graph view.
- Search and local-first indexing.
- Markdown table syntax support.
- Export to HTML/PDF maybe later.

#### Spreadsheet / database / data tools
- Grid-based editing.
- Formulas: `SUM`, `AVERAGE`, `IF`, cell references, maybe more.
- Charts: bar/line/pie from spreadsheet data.
- Import/export CSV.
- Persist to SQLite (current, via `rusqlite`); Postgres is planned and not yet implemented.
- Auto-schema with manual overrides and column-name/type controls in both frontends is implemented;
  a query console is still planned.

#### Backup / storage (planned; not implemented)
- Support SQLite (current); Postgres, CSV, and Borg backup are planned and not yet implemented.
- Create/verify/prune/restore Borg snapshots (planned).
- Automatic or manual backup schedule (planned).
- Multiple backup destinations maybe later.

#### Forms + charts
- Form schemas (JSON Schema-like) rendered as interactive UI.
- Form submissions stored.
- Charts generated from data.

### Non-functional requirements (draft)
- Local-first / offline-first.
- Performance for large notes and large sheets.
- Security / encryption at rest.
- Cross-platform desktop, terminal and Android UI (all three shells shipped; full CLI planned).
- Rust compile-time safety, good error messages.

### Running the MVP

The SQLite-backed spreadsheet MVP has three frontends: `sheetah-gpui`, `sheetah-tui`, and the
Android `sheetah-parallax` shell (which currently uses in-memory sessions). Run the desktop and
terminal shells from the workspace root:

```bash
cargo run -p sheetah-gpui
cargo run -p sheetah-tui
```

The Android shell builds and runs with `cargo parallax run android` from `sheetah-parallax/` (see
its [`README.md`](sheetah-parallax/README.md)).

The desktop and terminal shells open an editable grid with a list of persisted tables, backed by
the same `sheetah.sqlite` in the current working directory. The GPUI shell uses a window with client-side decorations and a
custom `Sheetah` titlebar; the TUI (`ratatui` + `crossterm`) uses an alternate screen with a table
list, grid, status line, and help line. Both delegate table lifecycle, editing, growth, saving, and
startup state to `sheetah-model/src/session.rs`, so they can be used against the same database
safely; the frontends only map input and render. The terminal binary also runs headless:
`sheetah-tui tables`, `show [TABLE]`, `new`, `delete TABLE`, `import CSV`, `export TABLE CSV`, and
`commands` operate on the same database and shared command registry without opening the TUI.
Settings live in `~/.config/sheetah/settings.json` (global) and `sheetah.settings.json`
(workspace, overriding global): database/notes paths, theme and light/dark mode, grid sizing, and
keybindings. See [`docs/settings.md`](docs/settings.md).
Cells are stored in wide, natively typed SQLite
columns so the database is directly queryable; column types are inferred in the model with manual
overrides that inference cannot replace. See [`docs/auto_schema.md`](docs/auto_schema.md). Legacy
JSON-format databases are not migrated and are rejected with a clear error.

See [`docs/spreadsheet_mvp.md`](docs/spreadsheet_mvp.md) for controls, scope, and validation, and
[`docs/multi_table.md`](docs/multi_table.md) for table management, storage, and identity rules.
See [`docs/screenshots.md`](docs/screenshots.md) for screenshots and how to regenerate them, and
[`docs/current_state.md`](docs/current_state.md) for the implemented crates, database paths, and
validation commands.

## Releasing

One manual button: **Actions → “Release (manual)” → Run workflow**
(`.github/workflows/release-manual.yml`). Pick a `bump` (`auto`, `patch`, `minor`, `major`)
and a `channel` (`stable`, `pre-alpha`, `alpha`, `rc`), or set `dry_run` to only
check commits and print the version.

Kickoff opens an auto-merged `release/vX.Y.Z` PR with updated `CHANGELOG.md` +
versions. When it merges, `publish.yml` tags, publishes crates.io,
builds `.deb`/`.rpm`, creates the GitHub Release, and dispatches cargo-dist for
platform binaries. See [`docs/release.md`](docs/release.md) for the full flow,
secrets, and auto-merge requirements.

# Linux Dependencies

Install the packages used by CI (including the gpui/WebKit stack):

```bash
sudo apt install \
  libfontconfig-dev \
  librust-xkbcommon-dev \
  libxkbcommon-x11-dev \
  libglib2.0-dev \
  libgtk-3-dev \
  libjavascriptcoregtk-4.1-dev \
  libsoup-3.0-dev \
  libwebkit2gtk-4.1-dev
```
