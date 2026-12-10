# Current state

A snapshot of what is actually implemented. The v1 plans in
[`implementation_plan_v1.0.md`](implementation_plan_v1.0.md) and [`ui_plan_v1.0.md`](ui_plan_v1.0.md)
are historical/future targets; the shipped thin slice is described in
[`spreadsheet_mvp.md`](spreadsheet_mvp.md) and [`multi_table.md`](multi_table.md).

## Crates and seams

- `sheetah-model`: domain model, storage, and the shared spreadsheet session. Key types are the
  async `Backend` trait, `BackendKind` / `BackendOptions` / `BackendSummary`, `Table` / `TableName` /
  `TableId`, `Shape` / `FieldId`, `Value` / `Values` / `Values2D`, `Editor` / `View` / `Pos` / `Rect`,
  `Workspace`, and `SheetahError`. The `schema` module defines `ColumnKind`, `NumberKind`,
  `SchemaSource`, `ColumnSchema`, `infer_column`, `parse_for`, and `parse_value`. `tags` provides
  normalized `#tag` parsing and `TaggedItem`/`TagSummary` ownership; `markdown` renders `Text` cells
  into frontend-neutral styled spans via `pulldown-cmark` without changing persistence, and
  exposes structured table rows alongside their monospace text form.
  `note` parses Markdown notes, frontmatter (title/tags/aliases/uid), links, and embeds. Note
  identity is a persisted `NoteUid` UUID in frontmatter (`uid: ...`): `NoteId` is `{ uid, name }`
  with uid-only equality, `name` being a cached slug label that refreshes lazily on reload.
  `note_store` provides the `NoteStore` seam (`InMemoryNoteStore`, `FileNoteStore`), keyed by
  `NoteUid` with a name/alias index resolving to `NoteId`s; the file store adopts missing uids on
  first scan, gives later copies of a duplicated uid a fresh one (the earliest-created file keeps
  it), and reports repairs via `identity_report()`. See
  [`cross_surface_notes_tables.md`](cross_surface_notes_tables.md) §5. `notes_session` owns note
  selection, editing, links/backlinks, tag filtering, the find overlays, media-embed path
  resolution against the vault root, one-level note transclusion, task-checkbox toggling, and
  frontmatter property editing; every frontend calls `refresh()` when entering the notes surface
  so external edits/renames resync by uid (no file watcher). `note_search` ranks fuzzy quick-switch matches and full-text body
  hits.
  `SpreadsheetState` also exposes `InputMode`, backend/tree metadata, tag filter/results,
  `displayed_cell`, `column_schema`, `desired_column_width`, and `column_schemas`, so both frontends
  use the same mode priority, draft/saved-cell rule, column metadata, and sizing rule.
  `command` defines the platform-neutral command layer: `Key`, `Command`, the default keymap
  (`command_for_key`), `CommandOutcome`, and the command registry/palette (`PaletteEntry`,
  `CommandPalette`, fuzzy `matching_palette_entries`) that every frontend dispatches through
  `SpreadsheetSession::dispatch`.
  `settings` defines the layered configuration: typed `Settings` (database and notes paths,
  appearance, editor sizing, per-view keybindings), partial JSON overlays merged from the global
  config file and the workspace `sheetah.settings.json`, and the keymap adapter that applies user
  chords on top of the shared command layer. See [`settings.md`](settings.md).
  `BackendOptions::local_sqlite()` supplies the default database options (the settings layer can
  override the path), and table navigation wraps in the session. The persistence seam is `Backend` (`insert`, `get`,
  `list_tables`, `rename_table`, `remove_table`, tag methods, `set_column_schema`, `active_table`,
  `set_active_table`, `snapshot`, `get_data`, `set_data`, `add_row`, `add_column`, `setup`, `flush`);
  active-table, tag, and snapshot support are implemented by `InMemoryBackend` and `SqliteBackend`,
  with stubs in the test-only `MockBackend`. `session.rs` provides `SpreadsheetSession<B: Backend>`
  and `SpreadsheetState`, which own table lifecycle (select/create/rename/delete), tag
  filter/set commands, cell editing, row/column growth, display-only view sorting (ascending,
  descending, then unsorted; numeric and natural-order comparison) stored as per-table view
  definitions in `sheetah_views`, save, startup seeding/active-table restore, status messages,
  and async stale-update guards. Guards are per command kind (table/data/rename), so
  an edit and a rename can both complete while stale results are still discarded atomically. Backends
  live in `backends/` (`in_memory`, `sqlite`, and a planned `csv` stub). SQLite now stores cells in
  wide native typed columns and metadata in relational tables; legacy JSON-format databases are
  rejected instead of migrated. See [`auto_schema.md`](auto_schema.md).
- `sheetah-gpui`: the GPUI desktop shell (`main.rs`, `fonts.rs`). It maps input to
  `SpreadsheetSession` and `NotesSession`, renders the sidebar, table grid, notes pane, quick
  switcher/find overlays, and titlebar, and hosts the opt-in headless screenshot test.
- `sheetah-tui`: the terminal shell (`main.rs`, `ui.rs`, `cli.rs`) built with `ratatui` 0.29 and
  `crossterm` 0.28. It uses the same `SqliteBackend` and `SpreadsheetSession`, plus `NotesSession`
  over `FileNoteStore` for the notes tab; `main.rs` translates key presses into the shared command
  layer and switches tabs, `ui.rs` contains pure rendering helpers for the spreadsheet, the
  rendered notes view, the notes editor, and the Markdown cell renderer, and `cli.rs` is the
  headless frontend (`commands`, `tables`, `show`, `new`, `delete`, `import`, `export`).
- `sheetah-parallax`: the Parallax (GPUI) Android shell (`src/lib.rs`), built with
  `cargo parallax`. It renders `SpreadsheetSession<InMemoryBackend>` and
  `NotesSession<InMemoryNoteStore>`, with a synthetic vault tree and on-device screenshots under
  `docs/screenshots/`. It does not dispatch the shared command layer yet, and it uses no SQLite or
  file storage on Android yet; `src/main.rs` is the desktop entry for quick checks.

## Database paths

- Running either frontend: `cargo run -p sheetah-gpui` or `cargo run -p sheetah-tui` from the
  workspace root uses `sheetah.sqlite` in the workspace root (the backend's `relative_path`). The
  TUI adds no separate database, so the two frontends can be used against the same file.
- Cargo tests, including the screenshot harness, run with the crate directory as the working
  directory, so GPUI tests use `sheetah-gpui/sheetah.sqlite`. TUI tests only exercise pure UI
  helpers and do not create a database. See [`screenshots.md`](screenshots.md) for the capture
  script and its `--keep-db` flag.
- `sheetah-parallax` currently opens in-memory backends (`InMemoryBackend`, `InMemoryNoteStore`),
  so it creates no database file; Android storage paths are still to wire.

## Validation

From the workspace root:

```bash
cargo test --locked
cargo test -p sheetah-tui --locked
cargo test -p sheetah-parallax --locked
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
cargo tarpaulin -p sheetah-model --locked --out Stdout --engine llvm
```

The suite currently has 500 `sheetah-model` tests (including schema inference/parsing, the session
layer, native-column SQLite persistence, legacy-format rejection, typed SQLite conversion, tags,
markdown rendering, view sorting and view-definition storage, note parsing/store/session,
media-embed path resolution, note transclusion, task-checkbox toggling, frontmatter property
editing, fuzzy quick-switch ranking, full-text body search, layered settings with global/workspace
overlays and key chords, and defensive no-op/error paths), 35
`sheetah-gpui` tests, and 51 `sheetah-tui` tests. The `sheetah-parallax` suite adds 11 tests
(session edit bridge, table rename/delete, column schema, note counts, note commit and the vault
tree). The frontend
tests cover key mapping (spreadsheet and notes, including Ctrl+P/Ctrl+F), presentation helpers,
titlebar/window options, fonts, and TUI rendering with `TestBackend`; GPUI window/render wiring
remains covered by the opt-in screenshot harness. The coverage figures below predate the notes and
search work; regenerate rather than quoting them as current.
Coverage of `sheetah-model` is 2096/2237 lines (93.70%) with the ptrace engine and 1914/2120
lines (90.28%) with the documented LLVM engine. Frontend ptrace coverage is
`sheetah-gpui/src/main.rs` 109/507 (21.50%) plus `fonts.rs` 1/1, and `sheetah-tui/src/main.rs`
50/74 (67.57%) plus `ui.rs` 122/122; LLVM reports 118/540 plus 2/2 and 54/82 plus 132/132.
`cargo fmt --all -- --check`, `cargo test --locked`, `cargo clippy --all-features -- -D
warnings`, and `cargo clippy --workspace --all-targets --all-features -- -D warnings` all pass. The TUI was also smoke-tested in a pty:
it renders the table list, grid, and status line and quits on `q`. `tarpaulin` defaults to the
`ptrace` engine, which needs tracing permissions and may fail in containers or CI; use `--engine
llvm` when `ptrace` is unavailable. Test counts change as tests are added; list current tests with
`cargo test --locked -- --list`. GPUI screenshots are opt-in via `SHEETAH_SCREENSHOT_DIR` /
`SHEETAH_SCREENSHOT_NAME` and `scripts/capture-screenshot.sh NAME`; the TUI screenshot is
regenerated with `scripts/capture-tui-screenshot.sh`. See [`screenshots.md`](screenshots.md).

## `TableId` caveat

`Table::id()` is a content-derived stable hash of the table's name, dependencies, derivation, and
shape, so it changes after a rename or schema growth. The persisted SQLite keys (`sheetah_tables.id`,
the relational `table_id` columns, the `table_<id>` data table name, and `meta.active_table`) must
be preserved; never recompute them as storage keys. Column schema metadata is deliberately excluded
from the stable hash. The
shared session allocates new storage ids from the highest existing stored id instead, so both
frontends follow the same rule.
