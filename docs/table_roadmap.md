# Table roadmap

Five prioritized slices that close the biggest gaps between Sheetah tables and a real
spreadsheet, each built on a seam that already exists. Every slice follows the repo rules:
TDD, shared session logic for both frontends, `cargo test`/fmt/clippy green before commit,
crate-scoped conventional commits. This document is the spec for each branch; the shipped
docs (`spreadsheet_mvp.md`, `multi_table.md`) are updated by the slice that ships, not here.

Status snapshot (2026-12-12, verified against this checkout):

1. ✅ Shipped — [Per-view row filters](#1-per-view-row-filters) — `ViewSpec` grows a filter list.
2. ⏳ Not implemented — [Row and column delete, insert, reorder](#2-row-and-column-delete-insert-reorder) — `Dimension` order becomes live. An unmerged implementation exists on `origin/feat/row-column-ops`; its formula/named-view base commits are superseded (slice 5 shipped; slice 4 below), so only its top structural-ops commits still need rebasing onto the current command/session contract and their own PR. Check `git branch -a --no-merged main` before starting.
3. ✅ Shipped — [CSV import and export](#3-csv-import-and-export) — tables in and out as files (session import/export through the SQLite workspace; a registered `CsvBackend` remains out of scope, see the slice).
4. ⏳ Not implemented — [Named views](#4-named-views) — the Wayfinder Table → Views level. Unmerged implementation on `origin/feat/named-views`; only its top named-views commits still need rebasing (the formula commits underneath have shipped as slice 5).
5. ✅ Shipped — [Formula basics](#5-formula-basics) — `=`-cells that recalculate.

---

## 1. Per-view row filters

**Goal:** a view can hide rows that fail a predicate, stored in the view definition so it
survives reloads and restarts exactly like sorts do today.

**Seams:** `ViewSpec` (`sheetah-model/src/view.rs`) is serialized into the `sheetah_views`
`definition` column and was designed to grow members; `SpreadsheetState::row_order` already
maps display row → stored row; the tag-filter draft commands (`begin/push/pop/apply/clear`)
show the draft-command pattern to copy.

**Design sketch:**

```text
ViewSpec { sorts: [...], filters: Vec<ViewFilter> }
ViewFilter { field: FieldId, predicate: Predicate }
Predicate::Contains(text)        # case-insensitive substring on the displayed value
Predicate::Equals(text)          # trimmed, case-insensitive
Predicate::NonBlank

apply_loaded / cycle_filter
  row_order = sorted rows that pass every filter   # row_order is now the visible row list
  stored_row(display) / commit_edit unchanged: edits still target the stored row

column_heading(column)
  append a marker (e.g. ` ⛌` or ` ⊂`) when the column carries a filter, next to ▲/▼
```

Session commands, mirroring the sort/tag patterns: `begin_filter(column)`,
`push_filter_char`, `pop_filter_char`, `cancel_filter`, `apply_filter` (persists via
`set_view` + `flush`), and `clear_filter(column)`. Input mode handling follows
`InputMode::Grid`'s existing draft modes.

**Slice scope:** `Contains`/`Equals`/`NonBlank` predicates, one filter per column (many
columns at once), both frontends (`/` opens a filter draft for the selected column;
GPUI gets a filter affordance on the heading), heading marker, persistence across restart.
**Out of scope:** numeric comparison predicates, DSL parsing, per-cell conditional formats.

**Tests:** filtering reorders `row_order` and hides rows while `cells` stays untouched;
edits under a filter write to the stored row; filters persist across a full restart
(sqlite); a filter on a removed column is ignored on load; sorting and filtering compose;
clearing restores all rows; blank cells and `NonBlank` semantics; input-mode key mapping in
both frontends.

## 2. Row and column delete, insert, reorder

**Goal:** structural table edits — delete a row or column, insert at a position, reorder
columns — all persisted through the existing mirror + wholesale-flush storage.

**Seams:** `Dimension::add` already inserts at an index; `sheetah_dimensions` persists
field order; `add_row`/`add_column` on `Backend` already take a row/column index (the
session only ever appends); `sheetah_fields` + the wholesale flush rebuild metadata.

**Design sketch:**

```text
Backend gains: remove_row(table, row_index), remove_column(table, field_id)
Session gains: delete_row, delete_column, insert_row_at, insert_column_at,
               move_column(from, to)          # edits shape.columns order
row deletion shifts every stored index >= row: recompute row_order, clamp selection
column deletion removes the field, its schema, and any view sort/filter entries for it
```

Column delete is destructive enough to reuse the pending-delete confirmation pattern
(`request_delete`/`confirm_delete`) or a status-line variant of it; rows can delete
directly. `ViewSpec` sorts/filters referencing a removed field are dropped, not error.

**Slice scope:** delete row/column, insert row/column at the selection, reorder columns by
a move command (GPUI buttons/keys, TUI keys; update `help_line`). Both backends +
MockBackend via trait defaults where natural.
**Out of scope:** drag-and-drop in the GPUI grid, range operations, formula reference
rewriting (formulas do not exist yet).

**Tests:** delete reindexes stored order and the active sort still points at the same
*content*; delete column removes the heading, drops view entries for that field, and
survives restart; insert-at-index shifts stored rows and the display mapping; column
reorder persists (restart) and keeps field ids stable (identity rules); selection clamps;
both backends agree with the in-memory mirror.

## 3. CSV import and export

**Goal:** bring tables in from CSV files and write them back out, without a network fetch:
the `csv` crate is not in the offline registry cache, so this slice hand-rolls a minimal
[RFC 4180](https://datatracker.ietf.org/doc/html/rfc4180) reader/writer (quoted fields,
escaped quotes, CRLF tolerance) with its own test coverage.

**Seams:** `backends/csv.rs` is the reserved stub; the session's `create_table` seeding
path shows how a table + fields + cells become a stored table; `auto_schema.md` inference
decides column kinds from values.

**Design sketch:**

```text
session.import_csv(path) -> Result<TableId>
  parse rows -> infer ColumnKind per column (schema::infer over parsed values)
  create a named table, write cells through set_data, select it
session.export_csv(table_id, path) -> Result<()>
  snapshot(table) -> RFC 4180 text -> file
```

Import trims the file stem for the table name, de-duplicating against existing names with
the stored-id rules. A parse failure is an `error: ...` status, not a panic; partial
imports are not committed.

**Slice scope:** round-trip commands in both frontends (a keybinding or path-prompt
suffices — reuse the rename-draft pattern for typing a path), quoted/escaped parsing
tests, inference-driven typing on import, `String`-only export of displayed values.
**Out of scope:** a registered `CsvBackend` kind in the workspace tree, XLSX, streaming
for huge files, dialect options.

**Tests:** round-trip a table with commas, quotes, embedded newlines, and CRLF through
export→import with identical cells; import infers integer/bool/date/text columns; a
malformed file reports an error and changes nothing; names de-duplicate; the writer quotes
only when required.

## 4. Named views

**Goal:** multiple named views per table, each with its own sort (and filter) definition,
switchable and persistent — the navigation level from `ui_plan_v1.0.md`
(Project → Backend → Table → **Views**).

**Seams:** `ViewId`/`ViewDefinition`/`sheetah_views` already store ordered, named
definitions; the session already treats `views[0]` as the active view; `meta` already
stores per-workspace keys like `active_table`.

**Design sketch:**

```text
Session gains: create_view(name), rename_view(name), delete_view(id),
               select_view(id)            # loads that view's spec into sort/row_order
per-table active view persisted (meta key per table id, mirroring active_table)
delete_view refuses the last remaining view (or falls back to the implicit view)
```

UI: the GPUI sidebar lists the active table's views beneath it (click to switch, the same
row style as tables); the TUI shows the active view name in the title/status and cycles
views with a key. Sorting and (if merged) filtering apply to whichever view is active.

**Slice scope:** view CRUD + switching in the session, persistence of the per-table
active view, sidebar list in GPUI, view name display + switch key in the TUI.
**Out of scope:** view reordering, per-view column subsets (`View.shape` remains a TODO),
chart/filter DSL fragments.

**Tests:** create/rename/delete/switch round-trip; each view restores its own sort on
switch and restart; the active view persists per table (two tables, different views
active); deleting the active view falls back predictably; `sheetah_views` rows and meta
agree after every command; frontend wiring (key map test, sidebar render test).

## 5. Formula basics

**Goal:** cells that start with `=` calculate: arithmetic, single-table cell references,
and the aggregate functions over a range, recalculated when their inputs change. The
flagship spreadsheet capability, deliberately sliced thin.

**Seams:** the stashed per-table `sheetah_derivations`/`dependencies` tables exist for a
future optic-based engine and stay untouched; this slice keeps the formula text as the
cell's stored value (TEXT in the wide column) and computes the display, so no storage
migration is needed.

**Design sketch:**

```text
draft "=SUM(B1:B4) + 2 * B1"
  -> FormulaValue { text, cached: Option<Box<dyn Value>> }        # new Value impl
  -> parse: expr = term (('+' | '-') term)* ; term = factor (('*' | '/') factor)*
     refs: <col-label><row> (A1, BC12) against the STORED grid
     functions: SUM, AVG, MIN, MAX, COUNT over <ref>:<ref> ranges
recalc on commit_edit / add_row: topological order over the dependency graph;
  a cycle marks every cell in it `error: circular reference` and keeps the draft-open rule
display: cached value's to_text(); the formula text is shown while editing that cell
```

**Slice scope:** the five aggregate functions, four arithmetic operators with normal
precedence and parentheses, `A1`-style refs to the stored grid, recalculation on edit,
cycle detection with a shared `error: ...` status, both frontends for free (editing flows
through `commit_edit` already).
**Out of scope:** cross-table references, `sheetah_derivations`/optics integration, the
Excel function library, reference rewriting on row/column deletion (slice 2), chart DSL.

**Tests:** parse/eval unit tests (precedence, parens, division by zero, blank refs);
`SUM/AVG/MIN/MAX/COUNT` over ranges including blanks; editing an input recalculates every
dependent; cycles report the error and leave the draft correctable; formulas persist as
text and recalculate on load; a non-formula `=`-leading draft is ordinary text.

---

## Parking lot

Documented gaps with no slice yet: number/cell formatting, undo/redo, find & replace,
range selection and copy/paste/fill, charts and pivot summaries, checkbox/date entry
widgets, per-cell validation lists, array values, column widths and freeze panes, grid
virtualization, cross-table references, collaboration (loro), a registered CSV/Postgres
backend kind, and the full CLI. Add a section above when a slice is picked up.
