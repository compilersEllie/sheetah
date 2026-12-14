# Current state

A snapshot of what is actually implemented. The v1 plans in
[`implementation_plan_v1.0.md`](implementation_plan_v1.0.md) and [`ui_plan_v1.0.md`](ui_plan_v1.0.md)
are historical/future targets; the shipped thin slice is described in
[`spreadsheet_mvp.md`](spreadsheet_mvp.md) and [`multi_table.md`](multi_table.md).

## Crates and seams

- `sheetah-model`: domain model, storage, and the shared spreadsheet session. Key types are the
  async `Backend` trait, `BackendKind` / `BackendOptions` / `BackendSummary`, `Table` / `TableName` /
  `TableId`, `Shape` / `FieldId`, `Value` / `Values` / `Values2D`, `View` / `Pos` / `Rect`,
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
  frontmatter property editing, and immediate note deletion that undo/redo restores by uid
  (no confirmation step anywhere: table, column, and note deletes are all undoable); every
  frontend calls `refresh()` when entering the notes surface
  so external edits/renames resync by uid, and GPUI/TUI also watch the vault (debounced
  `refresh()` off the UI thread, PR #148). `note_search` ranks fuzzy quick-switch matches and full-text body
  hits.
  `SpreadsheetState` also exposes `InputMode`, backend/tree metadata, tag filter/results,
  `displayed_cell`, `column_schema`, `desired_column_width`, and `column_schemas`, so both frontends
  use the same mode priority, draft/saved-cell rule, column metadata, and sizing rule.
  `command` defines the platform-neutral command layer: `Key`, `Command`, the default keymap
  (`command_for_key`), `CommandOutcome`, and the command registry/palette (`PaletteEntry`,
  `CommandPalette`, fuzzy `matching_palette_entries`) that every frontend dispatches through
  `SpreadsheetSession::dispatch`.
  `settings` defines the layered configuration: typed `Settings` (database and notes paths,
  workspace choice and recents, appearance, editor sizing, per-view keybindings), partial JSON overlays merged from the global
  config file and the workspace `sheetah.settings.json`, and the keymap adapter that applies user
  chords on top of the shared command layer. See [`settings.md`](settings.md).
  `tree` defines the shared workspace tree (`WorkspaceTree`, `TreeCommand`/`TreeDelta`,
  `TreeView`) and its capability groups; `content` syncs workspace backends/tables and the note
  vault into the tree, and `workspace_session` coordinates tree commands with spreadsheet
  dispatch (notes commands are dispatched by `NotesSession` directly until its keymap moves into
  the model). See [`workspace_tree.md`](workspace_tree.md). Workspace switching/creation is exposed
  as `workspace.switch`/`workspace.create` command flows (and the CLI `workspace show|create|switch`
  subcommand), switching the active workspace and re-rooting notes.
  `BackendOptions::local_sqlite()` supplies the default database options (the settings layer can
  override the path), and table navigation wraps in the session. The persistence seam is `Backend` (`insert`, `get`,
  `list_tables`, `rename_table`, `remove_table`, tag methods, `set_column_schema`, `active_table`,
  `set_active_table`, `snapshot`, `get_data`, `set_data`, `add_row`, `add_column`, `setup`, `flush`);
  active-table, tag, and snapshot support are implemented by `InMemoryBackend` and `SqliteBackend`,
  with stubs in the test-only `MockBackend`. `session.rs` provides `SpreadsheetSession`
  (dyn-backend) and `SpreadsheetState`, which own table lifecycle (select/create/rename/delete), tag
  filter/set commands, cell editing, row/column growth, display-only view sorting (ascending,
  descending, then unsorted; numeric and natural-order comparison) stored as per-table view
  definitions in `sheetah_meta_views`, save, startup seeding/active-table restore, status messages,
  async stale-update guards, and bounded per-session undo/redo history (recorded by `dispatch`
  around mutating commands; refused across a backend/workspace switch; never persisted).
  Guards are per command kind (table/data/rename), so
  an edit and a rename can both complete while stale results are still discarded atomically. Backends
  live in `backends/` (`in_memory`, `sqlite`, and a planned `csv` stub). SQLite now stores cells in
  wide native typed columns and metadata in relational tables; legacy JSON-format databases are
  rejected instead of migrated. See [`auto_schema.md`](auto_schema.md).
- `sheetah-gpui`: the GPUI desktop shell (`main.rs`, `fonts.rs`, `icons.rs`, `theme.rs`). It maps
  input to `SpreadsheetSession` and `NotesSession`, and follows the Parallax shell layout: a
  document tab strip (tables/notes/Settings), a toggleable Files drawer (including the shared
  workspace tree), the table grid with its toolbar panel above it (columns fill the width and
  align by kind), the notes pane, bottom-sheet
  command palette/steps and quick-switch/find sheets, a Settings tab (appearance, file picker,
  storage), one shared bottom bar, and the titlebar. Its `theme.rs` maps the shared model
  palette (`ThemePalette`, themes in `assets/themes/`) onto GPUI colors. It hosts the opt-in
  headless screenshot test.
- `sheetah-tui`: the terminal shell (`main.rs`, `ui.rs`, `theme.rs`, `cli.rs`, `frontend.rs`) built with
  `ratatui` 0.30 and `crossterm` 0.29. It uses the same `SqliteBackend` and `SpreadsheetSession`,
  plus `NotesSession` over `FileNoteStore` for the notes tab; `main.rs` translates key presses
  into the shared command layer, switches tabs, and routes keys between the workspace-tree pane
  and the grid, `ui.rs` contains pure rendering helpers for the spreadsheet, the workspace tree,
  the rendered notes view, the notes editor, and the Markdown cell renderer, `theme.rs` derives
  the terminal truecolor palette from the same shared model theme GPUI uses (selected by
  `AppearanceSettings`, embedded Catppuccin fallbacks), and `cli.rs` is the
  headless frontend (`commands`, `tables`, `show`, `new`, `delete`, `import`, `export`,
  `notes list/show/search/links/backlinks`, `completions`, `help`). `frontend.rs` holds the CLI's
  `Frontend`-trait capability declaration.
- `sheetah-parallax`: the Parallax (GPUI) Android shell (`src/lib.rs`), built with
  `cargo parallax`. It renders `SpreadsheetSession` and `NotesSession`, dispatching
  `Command`s on a session worker (see [`commands.md`](commands.md)), with a shell-local vault
  tree and on-device screenshots under `docs/screenshots/`. Persistent builds use SQLite +
  file notes (desktop workspace dir; Android app-private files dir via JNI), in-memory
  otherwise; `src/main.rs` is the desktop entry for quick checks.

## Database paths

- Running either frontend: `cargo run -p sheetah-gpui` or `cargo run -p sheetah-tui` from the
  workspace root uses `sheetah.sqlite` in the workspace root (the backend's `relative_path`). The
  TUI adds no separate database, so the two frontends can be used against the same file.
- Cargo tests, including the screenshot harness, run with the crate directory as the working
  directory, so GPUI tests use `sheetah-gpui/sheetah.sqlite`. TUI tests exercise pure UI
  helpers, key translation, and the notes/tree panes against test backends and do not create a
  database. See [`screenshots.md`](screenshots.md) for the capture script and its `--keep-db` flag.
- `sheetah-parallax` persists on persistent builds: desktop to the chosen workspace directory,
  Android to the app-private files directory (database plus notes vault beside it). Builds
  without the SQLite feature stay in-memory.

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

The suite currently has 718 `sheetah-model` tests (including schema inference/parsing, the session
layer, spreadsheet undo/redo on both backends, native-column SQLite persistence, legacy-format
rejection, typed SQLite conversion, tags, markdown rendering, view sorting/filtering,
named-view management, structural row/column
edits and view-definition storage, formula parsing/
evaluation/recalculation, workspace-tree model/
content sync/session, note parsing/store/session with `NoteUid` identity, media-embed path
resolution, note transclusion, task-checkbox toggling, frontmatter property editing, fuzzy
quick-switch ranking, trigram full-text/regex search, layered settings with global/workspace
overlays and key chords, shared theme-palette parsing/selection, contract-doc cross-checks,
and defensive no-op/error paths), 37
`sheetah-gpui` tests (one of them the env-gated golden-screenshot test CI sets explicitly), 76
`sheetah-tui` tests, and 58 `sheetah-parallax` tests (session edit
bridge, table rename/delete, column schema, navigation and absolute selection through the
command layer, async startup seeding, note counts, note commit and the vault tree; host runs need
`libxkbcommon-x11-dev`, which CI installs). Counts verified 2026-12-13 with
`cargo test --locked -- --list` per crate. The frontend
tests cover key mapping (spreadsheet and notes, including Ctrl+P/Ctrl+F), presentation helpers,
titlebar/window options, fonts, icons, themes, and TUI rendering with `TestBackend`; GPUI
window/render wiring remains covered by the opt-in screenshot harness.
Coverage was regenerated 2026-12-13: tarpaulin prints 8588/9708 lines (88.46%) for
`sheetah-model` with the documented LLVM engine (including frontend/conformance lines the
command pulls in), with the new shared theme module at 82/84; of the critical-core modules in
`AGENTS.md`, value/optic/shape/table/editor are at 100% in this run and workspace.rs is at
109/121. The frontend ptrace figures quoted here before (2026-12-12) predate the theme-palette
extraction (GPUI `theme.rs` now delegates to the model palette; the TUI gained `theme.rs`), so
regenerate them rather than quoting the old figures after structural changes.
`cargo fmt --all -- --check`, `cargo test --locked`, `cargo clippy --all-features -- -D
warnings`, and `cargo clippy --workspace --all-targets --all-features -- -D warnings` all pass. The TUI was also smoke-tested in a pty:
it renders the workspace tree, table list, grid, and status line and quits on `q`. `tarpaulin` defaults to the
`ptrace` engine, which needs tracing permissions and may fail in containers or CI; use `--engine
llvm` when `ptrace` is unavailable. Test counts change as tests are added; list current tests with
`cargo test --locked -- --list`. GPUI screenshots are opt-in via `SHEETAH_SCREENSHOT_DIR` /
`SHEETAH_SCREENSHOT_NAME` and `scripts/capture-screenshot.sh NAME`; the TUI screenshot is
regenerated with `scripts/capture-tui-screenshot.sh`. See [`screenshots.md`](screenshots.md).

Code scanning is **advanced setup**, defined in-repo in
[`codeql.yml`](../.github/workflows/codeql.yml): a language matrix over actions, python,
ruby, and rust, all `build-mode: none` (the only mode CodeQL supports for Rust), on push/PR
to `main` plus a weekly Monday schedule. It replaced the managed Default setup (now disabled
repo-side, `state: not-configured`): the two cannot be mixed — GitHub rejects advanced-setup
SARIF uploads while default setup is enabled — and default setup's hidden dynamic-workflow
Rust scan took ~10 minutes, so PRs showed "cannot determine the alerts introduced …
/language:rust" warnings while it was pending. A transitional version of that warning may
still appear on PRs opened across the switch, because the rust-only intermediate
configuration from the first advanced-setup commit remains in `main`'s recent analysis set
until it ages out; the scans themselves upload and pass either way. GitHub Actions versions
(`codeql-action@v4`, `actions/checkout@v6`, …) are kept current by
[`dependabot.yml`](../.github/dependabot.yml) (weekly, grouped minor/patch, majors as
individual PRs); Rust dependencies are not Dependabot-managed — `Cargo.lock` plus the
`cargo audit` step in `rust.yml` cover them. Verified 2026-12-14.

## `TableId` caveat

`Table::id()` is a content-derived stable hash of the table's name, dependencies, derivation, and
shape, so it changes after a rename or schema growth. The persisted SQLite keys (`sheetah_meta_tables.id`,
the relational `table_id` columns, the `sheetah_data_<id>` data table name, and `sheetah_meta.active_table`) must
be preserved; never recompute them as storage keys. Column schema metadata is deliberately excluded
from the stable hash. The
shared session allocates new storage ids from the highest existing stored id instead, so both
frontends follow the same rule.

## Unfinished work (index)

Snapshot verified against this checkout on 2026-12-12. The full task tree lives in
[`tasks.md`](tasks.md); each item below links to its owning listing — update the owner, not
just this index, when work lands. Always check
`git branch -a --no-merged main` before starting a slice — several roadmapped features exist on
unmerged branches.

- **Tables:** all five slices of [`table_roadmap.md`](table_roadmap.md) have shipped
  (filters, structural edits, CSV, named views, formulas). Remaining table-adjacent work is
  in the parking lot there (formatting, find & replace, range operations, charts).
- **Notes:** slice E is complete —
  [`notes_pkm_roadmap.md`](notes_pkm_roadmap.md) (rich rendering, external-edit refresh
  plus a debounced vault file watcher in GPUI/TUI that refreshes off the UI thread, the
  TUI notes tab, configurable vault path via config file / TUI `--vault` / GPUI Settings
  picker, and last-opened-note restore recorded by uid in all shells). Graph view is post-MVP.
- **Workspace tree:** slice 1, sync, and TUI/GPUI rendering shipped (PR #136); attachment
  store/preview, CRUD keys, Parallax renderer, and directory/link persistence remain —
  [`workspace_tree.md`](workspace_tree.md) §9.
- **Shell convergence:** GPUI (desktop) and Parallax (Android) both maintained for now;
  Parallax is the convergence target once desktop parity lands (storage, notes editor,
  icons, keyboard, packaging, screenshot script) — decision and gate in
  [`parallax_alignment.md`](parallax_alignment.md). Parallax parity gaps (named views,
  structural edits, tag filter, quick switch, search) are tracked in
  [`feature_status.md`](feature_status.md)'s Parallax column.
- **Frontend/backend trait migration:** GPUI, TUI, and Parallax still have to implement the
  `Frontend` trait (the CLI declaration exists); shared conformance key scripts and golden tests
  are pending phases — [`frontend_backend_traits.md`](frontend_backend_traits.md),
  [`contract_plan.md`](contract_plan.md), and the matrix in
  [`feature_status.md`](feature_status.md#frontend-capability-matrix).
- **Cross-surface notes ↔ tables:** note UUID identity (step 1) has landed; reference types,
  the Note column kind, `WorkspaceSession` surface stack, embeds, and `BackendNoteStore` have
  not — [`cross_surface_notes_tables.md`](cross_surface_notes_tables.md).
- **Storage/backup:** a registered CSV backend (the `backends/csv.rs` stub; the CSV codec and
  session import/export shipped), Postgres/`sqlx`, Borg backup/restore, encryption at rest, and
  Android on-device storage for Parallax are planned — [`feature_status.md`](feature_status.md).
  Workspace-directory selection (settings/env/`--workspace`, recents, runtime
  `switch_workspace`) has landed for GPUI/TUI/CLI, including the palette switching flow
  with notes re-rooting; Parallax desktop and Android builds now persist to a workspace
  (desktop: chosen directory; Android: app-private files dir via JNI), while the
  Parallax switching UI remains — see the shell-convergence plan
  (`parallax_alignment.md`, landing separately).
- **App surfaces:** query console, charts, forms, and graph view are planned. Branding: the
  Rising Bars icon is wired into packaging/GPUI/Parallax; Warm Pelt palette promotion remains
  an open experiment — [`branding.md`](branding.md).
- **Long-term engine:** the N-dimensional projection research under `../.wayfinder/` is design
  material only; no archetype/columnar implementation exists in `sheetah-model`.
