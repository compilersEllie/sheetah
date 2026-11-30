# Multiple tables

The spreadsheet MVP keeps several tables in one SQLite-backed workspace. Both frontends list
persisted tables by display name; one table is active and its grid is shown. Table lifecycle lives
in the shared `SpreadsheetSession<B: Backend>` in `sheetah-model/src/session.rs`, so the GPUI and TUI
frontends follow the same rules.

## Scope

- List, switch, create, rename, and delete tables; only one grid is visible at a time.
- Cell editing, row/column growth, and `Save` act on the active table.
- Deleting the last table seeds a fresh `Sheet1`.
- Both frontends use the same stored table ids and active-table selection.

## GPUI controls

| Input | Action |
| --- | --- |
| Click a table in the sidebar | Make it active; the selection is persisted. |
| New table | Create the lowest unused `SheetN` and make it active. |
| Rename | Open a rename draft shown below the sidebar buttons for the active table's name. |
| Enter / Escape (in rename draft) | Commit the name / cancel without changing it. |
| Delete | Show a confirmation bar with Confirm and Cancel. |

Deleting the active table makes the first remaining table active.

## TUI controls

| Input | Action |
| --- | --- |
| `[` / `]` | Switch to the previous / next table, wrapping around the list. |
| `n` | Create the lowest unused `SheetN` and make it active. |
| `r` | Open a rename draft; type characters, Backspace deletes one, Enter commits, Esc cancels. |
| `d` | Request deletion; `y` confirms, `n` or Esc cancels. |

See [`spreadsheet_mvp.md`](spreadsheet_mvp.md#tui-controls) for the full key map. Deleting the active
table picks the stored active id if it still exists, otherwise the first remaining table, and seeds
`Sheet1` if none remain.

## Storage

`sheetah.sqlite` stores table metadata relationally in `sheetah_tables`, `sheetah_fields`,
`sheetah_dimensions`, `sheetah_sorts`, `sheetah_dependencies`, and `sheetah_derivations`. Each
spreadsheet table has its own `table_<id>` data table with natively typed `col_<field_id>` columns;
the active selection and storage format version live in `meta`. See
[`auto_schema.md`](auto_schema.md) for the column-affiliation rules. Legacy JSON-format databases
are not migrated: `setup` returns `SheetahError::LegacySqliteFormat` and asks for a fresh database.
On launch, the app restores the active id if the table still exists, otherwise the first listed
table, and seeds `Sheet1` if no tables are stored. Switching, creating, deleting, and startup
persist the active id.

In `sheetah-model`, the `Backend` trait exposes `list_tables`, `rename_table`, `remove_table`,
`set_column_schema`, `active_table`, `set_active_table`, `snapshot`, `get_data`, and `set_data`;
these make the shared session possible for any backend. `InMemoryBackend` and `SqliteBackend`
implement them (the test `MockBackend` has stubs). The list is sorted by display name and then id.

## Identity rules

> **Warning:** `Table::id()` is content-derived (a stable hash of the name, dependencies,
> derivation, and shape) and changes after a rename or schema growth. The persisted SQLite keys
> (`sheetah_tables.id`, `sheetah_*.table_id`, the `table_<id>` data table name, and
> `meta.active_table`) must be preserved and must never be recomputed with `Table::id()`.

- Tables are keyed by a stored `TableId`, not by display name: cells and the active selection
  reference that id.
- Rename changes only the display name. It preserves the stored `TableId`, cell data, and the
  active selection, so no stored references are rekeyed.
- New tables take the first free name in the sequence `Sheet1`, `Sheet2`, ...; deleting a table
  does not renumber the others.
- New storage ids are allocated as one greater than the highest stored id, independently of table
  name or shape. Reusing a freed display name therefore cannot collide with a previously stored id.

## Validation

- A name is trimmed before commit; empty or whitespace-only names are rejected by the shared
  session (`TableName::validate`), by both frontends, and by the backend/model on insert and rename.
- A name matching another table's display name is rejected by the backend/model
  (`DuplicateTable`) and surfaced as an `error: ...` message in the status line. Either failure
  leaves the existing name in place and keeps the rename draft open for correction.
- Verification commands are listed in [`spreadsheet_mvp.md`](spreadsheet_mvp.md#validation);
  backend and session tests cover listing, rename, removal, blank-name validation, stored-id
  allocation, and active-table persistence on both in-memory and SQLite backends.
