# Sheetah

## A modern spreadsheet alternative

[![rust](https://github.com/compilersEllie/sheetah/actions/workflows/rust.yml/badge.svg)](https://github.com/compilersEllie/sheetah/actions/workflows/rust.yml)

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
- Rust-based, multi-crate workspace. The current shell uses `gpui-fast` + `rusqlite`; `sqlx`,
  `ratatui`, Postgres, and Borg are planned and not yet implemented.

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
- Maybe schema management / query console.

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
- Cross-platform desktop + CLI/TUI.
- Rust compile-time safety, good error messages.

### Running the MVP

The SQLite-backed spreadsheet MVP lives in the `sheetah-gpui` crate. Run it from the workspace root:

```bash
cargo run -p sheetah-gpui
```

It opens an editable grid with a sidebar of persisted tables, backed by `sheetah.sqlite` in the
working directory, in a window with client-side decorations and a custom `Sheetah` titlebar. See
[`docs/spreadsheet_mvp.md`](docs/spreadsheet_mvp.md) for controls, scope, and validation, and
[`docs/multi_table.md`](docs/multi_table.md) for table management, storage, and identity rules.
See [`docs/screenshots.md`](docs/screenshots.md) for screenshots and how to regenerate them, and
[`docs/current_state.md`](docs/current_state.md) for the implemented crates, database paths, and
validation commands.

# Linux Dependencies

Install the packages used by CI (including the gpui/WebKit stack):

```bash
sudo apt install \
  libfontconfig-dev \
  librust-xkbcommon-dev \
  libglib2.0-dev \
  libgtk-3-dev \
  libjavascriptcoregtk-4.1-dev \
  libsoup-3.0-dev \
  libwebkit2gtk-4.1-dev
```
