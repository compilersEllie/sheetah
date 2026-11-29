# Multiple tables

The spreadsheet MVP keeps several tables in one SQLite-backed workspace. The left sidebar lists
persisted tables by display name; one table is active and its grid is shown.

## Scope

- List, switch, create, rename, and delete tables; only one grid is visible at a time.
- Cell editing, row/column growth, and `Save` act on the active table.
- Deleting the last table seeds a fresh `Sheet1`.

## Controls

| Input | Action |
| --- | --- |
| Click a table in the sidebar | Make it active; the selection is persisted. |
| New table | Create the lowest unused `SheetN` and make it active. |
| Rename | Open a rename draft shown below the sidebar buttons for the active table's name. |
| Enter / Escape (in rename draft) | Commit the name / cancel without changing it. |
| Delete | Show a confirmation bar with Confirm and Cancel. |

Deleting the active table makes the first remaining table active.

## Storage

`sheetah.sqlite` stores table metadata in `tables` (`id`, `table_json`), cell values in `cells`
(`table_id`, `row`, `col`, `value_json`), and the active selection in `meta` under the key
`active_table`. On launch, the app restores that id if the table still exists, otherwise the first
listed table, and seeds `Sheet1` if no tables are stored. Switching, creating, deleting, and
startup persist the active id.

In `sheetah-model`, the `Backend` trait exposes `list_tables`, `rename_table`, and `remove_table`;
`SqliteBackend` adds `active_table` / `set_active_table`. The list is sorted by display name and
then id.

## Identity rules

> **Warning:** `Table::id()` is content-derived (a stable hash of the name, dependencies,
> derivation, and shape) and changes after a rename or schema growth. The persisted SQLite key
> (`tables.id`, `cells.table_id`, `meta.active_table`) must be preserved and must never be
> recomputed with `Table::id()`.

- Tables are keyed by a stored `TableId`, not by display name: cells and the active selection
  reference that id.
- Rename changes only the display name. It preserves the stored `TableId`, cell data, and the
  active selection, so no stored references are rekeyed.
- New tables take the first free name in the sequence `Sheet1`, `Sheet2`, ...; deleting a table
  does not renumber the others.
- New storage ids are allocated as one greater than the highest stored id, independently of table
  name or shape. Reusing a freed display name therefore cannot collide with a previously stored id.

## Validation

- A name is trimmed before commit; empty or whitespace-only names are rejected in the UI and by
  the backend/model on both insert and rename.
- A name matching another table's display name is rejected by the backend/model
  (`DuplicateTable`) and surfaced in the UI as an `error: ...` message. Either failure leaves the
  existing name in place and keeps the rename draft open for correction.
- Verification commands are listed in [`spreadsheet_mvp.md`](spreadsheet_mvp.md#validation);
  backend tests cover listing, rename, removal, and active-table persistence.
