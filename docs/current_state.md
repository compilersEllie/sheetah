# Current state

A snapshot of what is actually implemented. The v1 plans in
[`implementation_plan_v1.0.md`](implementation_plan_v1.0.md) and [`ui_plan_v1.0.md`](ui_plan_v1.0.md)
are historical/future targets; the shipped thin slice is described in
[`spreadsheet_mvp.md`](spreadsheet_mvp.md) and [`multi_table.md`](multi_table.md).

## Crates and seams

- `sheetah-model`: domain model and storage. Key types are the async `Backend` trait,
  `BackendKind` / `BackendOptions`, `Table` / `TableName` / `TableId`, `Shape` / `FieldId`,
  `Value` / `Values` / `Values2D`, `Editor` / `View` / `Pos` / `Rect`, `Workspace`, and
  `SheetahError`. The persistence seam is `Backend` (`insert`, `get`, `list_tables`,
  `rename_table`, `remove_table`, `add_row`, `add_column`, `flush`), with `SqliteBackend` adding
  `active_table` / `set_active_table`. Backends live in `backends/` (`in_memory`, `sqlite`, and a
  planned `csv` stub).
- `sheetah-gpui`: the GPUI desktop shell (`main.rs`, `fonts.rs`). It wires `SqliteBackend` to the
  sidebar, grid, titlebar, and the opt-in headless screenshot test.

## Database paths

- Running the app: `cargo run -p sheetah-gpui` from the workspace root uses `sheetah.sqlite` in the
  workspace root (the backend's `relative_path`).
- Cargo tests, including the screenshot harness, run with `sheetah-gpui/` as the working directory,
  so they use `sheetah-gpui/sheetah.sqlite`. See [`screenshots.md`](screenshots.md) for the capture
  script and its `--keep-db` flag.

## Validation

From the workspace root:

```bash
cargo test --locked
cargo clippy --all-features -- -D warnings
cargo fmt --all -- --check
cargo tarpaulin -p sheetah-model --locked --out Stdout --engine llvm
```

`tarpaulin` defaults to the `ptrace` engine, which needs tracing permissions and may fail in
containers or CI; use `--engine llvm` when `ptrace` is unavailable. Test counts change as tests are
added; list current tests with `cargo test --locked -- --list`. Screenshots are opt-in via
`SHEETAH_SCREENSHOT_DIR` / `SHEETAH_SCREENSHOT_NAME` and `scripts/capture-screenshot.sh NAME`.

## `TableId` caveat

`Table::id()` is a content-derived stable hash of the table's name, dependencies, derivation, and
shape, so it changes after a rename or schema growth. The persisted SQLite key (`tables.id`,
`cells.table_id`, `meta.active_table`) must be preserved; never recompute it as a storage key. The
UI allocates new storage ids from the highest existing stored id instead.
