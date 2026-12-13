# Auto-schema

Spreadsheet columns have an effective value type that is inferred from their stored values, with
manual overrides that inference never replaces. The logic lives in `sheetah-model::schema` and is
enforced by `SpreadsheetSession<B: Backend>`, so both frontends behave identically without duplicating
parsing or type logic.

## Supported types

- `Text`: `smol_str::SmolStr`. Large-document support via `ropey` remains a TODO.
- `Bool`: `bool`, parsed from `true` / `false` (case-insensitive).
- `Number`: the existing numeric `Value` implementations (`i8`, `i16`, `i32`, `i64`, `i128`,
  `f32`, `f64`). Inference never narrows below the concrete integer type already stored, so
  widening happens only when a value does not fit the current kind. Integers are limited to the
  signed 64-bit range because that is SQLite's native `INTEGER` range; larger values are rejected
  as invalid cell values before they can be committed.
- `Date`: `time::Date`, parsed as `YYYY-MM-DD`.

Arrays are deliberately out of scope and remain a TODO.

## Interface

`sheetah_model::schema` exposes:

- `ColumnKind` — `Text`, `Bool`, `Number(NumberKind)`, `Date`.
- `SchemaSource` — `Inferred` or `Manual`.
- `ColumnSchema { kind, source }` — `Default` is inferred `Text`.
- `infer_column(&[&dyn Value]) -> ColumnKind` — pure inference over typed stored values.
- `parse_for(kind, &str) -> Result<Box<dyn Value>>` — canonical parse/validation for a kind.
- `parse_value(&str) -> Box<dyn Value>` — inference for untyped text (bool, date, integer, decimal,
  then text).

`ColumnSchema` is stored on each column's `FieldInfo` in `Table.shape`. The shared session exposes
`SpreadsheetState::column_schema` and `SpreadsheetSession::set_column_schema(column, schema)`. Manual
overrides are validated against every existing cell, survive edits, growth, and restarts, and are
never overwritten by inference. Inferred kinds may be refined as values are added. The stored
`TableId` is never recomputed when schema changes.

## Rules

1. An empty column is inferred `Text` until a committed value gives stronger evidence.
2. Mixed value families fall back to `Text`; integers and floats together widen to `f64`.
3. Manual overrides are strict: a value that does not parse under the chosen kind produces an
   `error: ...` status and leaves the draft open; the user must correct it and press Enter or press
   Esc to cancel and restore the saved value.
4. An inferred numeric column follows the same correction-or-cancel rule for non-numeric input, but
   may widen to a larger integer or floating-point kind when the new value requires it.
5. Blank drafts are stored as blank cells (SQL `NULL`) and do not affect inference.

Both frontends put the effective type in the column heading, alongside the column name. Headings use
a compact label (`i64` for inferred, `text (manual)` for an override) so short values remain visible.
Clicking a heading in GPUI or pressing `e` on the selected column
in the TUI opens the shared column editor: a name text field plus a type selector containing `Text`,
`Bool`, `Number (I8…F64)`, and `Date` (a popup dropdown in GPUI, Up/Down selection in the TUI).
Committing the editor renames the field and stores the choice
as a manual override through `SpreadsheetSession::commit_column_editor`; an invalid name or a value
incompatible with the chosen type keeps the editor open with an `error: ...` status. Esc cancels
without changing the column. The underlying session method `set_column_schema` remains available for
model-level callers, and all parsing, validation, and persistence stay in `sheetah-model`.

## SQLite storage

Cell data is stored in **wide, natively typed SQLite columns**, not as typetag JSON strings or
blobs. Each spreadsheet table gets a dedicated SQLite table named `sheetah_data_<id>` (the id is 32 hex
digits) whose columns are `col_<field_id>` with the affinity implied by the effective
`ColumnKind`: `INTEGER` for bool and integers, `REAL` for floats, and `TEXT` for text and dates.
Blank cells are `NULL`. Data can therefore be queried directly with ordinary SQLite tools and gets
normal SQLite indexing and query behavior.

Metadata is relational instead of a `table_json` / `value_json` blob:

- `sheetah_meta_tables`: stored id, display name, name clash counter.
- `sheetah_meta_fields`: field id, name, `ValueInfo`, schema source, column kind, and number kind.
- `sheetah_meta_dimensions` / `sheetah_meta_sorts`: column and row order and sort directions.
- `sheetah_meta_dependencies` / `sheetah_meta_derivations`: table dependencies and optic ids.
- `sheetah_meta`: `active_table` and the storage format version.

This is a **new-format-only** change: databases written by the JSON-based backend are not migrated.
`setup` detects the legacy `tables` / `cells` layout and returns
`SheetahError::LegacySqliteFormat`; recreate the database instead of silently mixing formats.

## Test seams

1. Pure inference: `schema::infer_column` over typed `Value`s, including proptest coverage.
2. Parsing: `schema::parse_for` acceptance/rejection per kind.
3. Persistence: `Backend::{insert, rename_field, set_column_schema, flush, setup}` via native column
   affinities, `typeof(...)` checks, manual-schema/date round-trips, and legacy-database rejection.
4. Enforcement: `SpreadsheetSession::{commit_edit, commit_column_editor, add_column,
   set_column_schema}` through public session commands, including invalid-name and incompatible-type
   cases that keep the editor open.

## Out of scope

Formulas, form schemas, CSV, and array support.
