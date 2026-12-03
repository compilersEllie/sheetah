# Spreadsheet MVP slice

A local-first, multi-table spreadsheet slice with GPUI desktop and ratatui terminal frontends,
backed by SQLite. Both frontends delegate all domain behaviour to the shared
`SpreadsheetSession<B: Backend>` in `sheetah-model/src/session.rs`; they only map input and render.

## Running the MVP

From the workspace root:

```bash
cargo run -p sheetah-gpui
cargo run -p sheetah-tui
```

The GPUI command opens a centred window with a table sidebar and a grid for the active table. The
TUI command opens an alternate screen with a table list, grid, status line, and key help line. The
TUI uses `ratatui` 0.29 and `crossterm` 0.28 and the same SQLite backend/path as GPUI, so both can
be run against the same `sheetah.sqlite` in the current working directory.

On first launch either frontend creates that database, seeds a 4x4 table named `Sheet1` (4 rows by
4 columns) with `0i32` in every cell, and saves it. On later launches it restores the last active
table from that file, so edits and the table selection survive a restart. See
[`multi_table.md`](multi_table.md) for table management details and
[`current_state.md`](current_state.md) for runtime vs cargo-test database paths.

The window requests client-side decorations and the title `Sheetah`. A custom titlebar is drawn
when the platform uses client-side decorations, and on macOS and Windows where the native
titlebar is hidden. It follows the OS button layout from `cx.button_layout()` and observes layout
changes, falling back to close/minimize/maximize on the left on macOS and minimize/maximize/close
on the right elsewhere. It only shows controls supported by `window_controls()` and the window's
resizable/minimizable settings. The titlebar can be dragged to move the window; double-clicking it
maximizes or restores the window, and the minimize, maximize, and close buttons perform those
actions. The maximize button shows a restore glyph when the window is maximized or tiled.

## GPUI controls

| Input | Action |
| --- | --- |
| Click a table in the sidebar | Switch the grid to it and persist the selection. |
| New table | Create the next free `SheetN` and switch to it. |
| Rename | Open an inline draft of the active table's name. |
| Enter / Escape (in rename draft) | Commit the name / cancel without changing it. |
| Delete | Show a confirmation bar; Confirm removes the table, Cancel dismisses it. |
| Click a view beneath the active table | Switch to that view: its sort is restored, the row order is recomputed, and it becomes the table's active view. |
| New view | Create the next free `ViewN` on the active table and switch to it. |
| Rename view | Open an inline draft of the active view's name; the rename-draft keys commit or cancel it. |
| Delete view | Delete the active view. The last remaining view is refused with an error status; deleting the active view falls back to the first listed remaining view. |
| Click a cell | Select it; discards any in-progress edit. |
| Click a column heading | Cycle this view's sort for that column: ascending, descending, unsorted. |
| Enter | Start editing the selected cell (draft starts as its current value); press again to commit. |
| Click `⊂` beside a heading | Open a filter draft for that column. |
| `/` | Open a filter draft for the selected column. |
| Type / Backspace (in filter draft) | Append to / delete from the draft text. |
| Enter / Escape (in filter draft) | Apply the filter / cancel without changing it; an empty draft clears the column's filter. |
| Enter | Start editing the selected cell (draft starts as its current value, or the stored text of a formula cell); press again to commit. |
| Type | Append a character to the draft while editing. |
| Backspace | Delete the last draft character while editing. |
| Escape | Discard the draft and leave edit mode. |
| Arrow keys | Move the selection one cell within the grid; discards any in-progress edit. |
| `e` | Open the column editor for the selected column. |
| `o` | Cycle this view's sort for the selected column: ascending, descending, unsorted. |
| Enter / Escape (in column editor) | Commit the name and manual type / cancel without changing them. |
| Up / Down (in column editor) | Move the type dropdown selection; typed characters edit the name. |
| Import CSV (button or `i`) | Open a path prompt; Enter imports that CSV file as a new table and switches to it. |
| Export CSV (button or `w`) | Open a path prompt; Enter writes the active table to that file as CSV. |
| Enter / Escape (in path prompt) | Run the import or export / cancel without changing anything. |
| Add row | Append an empty row at the bottom. |
| Add column | Append an empty column at the right. |
| Insert row / Insert column | Insert an empty row / column at the selection, shifting the rest down / right. |
| Delete row | Delete the selected row immediately. |
| Delete column | Ask for confirmation (a red bar with Confirm and Cancel); confirming deletes the column, its field and schema, its cells, and any stored view sort entries for it. |
| Col ◀ / Col ▶ | Move the selected column one slot left / right; cell data and stored field ids travel with it. |
| `x` / `X` | Delete the selected row / request deletion of the selected column. |
| `A` / `C` | Insert an empty row / column at the selection. |
| `<` / `>` | Move the selected column one slot left / right. |
| Save | Flush the backend to disk. |

## TUI controls

| Input | Action |
| --- | --- |
| Arrow keys | Move the selection one cell within the grid. |
| Enter | Start editing the selected cell (draft starts as its current value, or the stored text of a formula cell); press again to commit. |
| Esc | Cancel the cell edit or the current mode. |
| Backspace | Delete the last draft character while editing or renaming. |
| Typed characters | Append to the cell draft while editing or to the name draft while renaming. |
| `n` | Create the next free `SheetN` and switch to it. |
| `r` | Open a rename draft for the active table. |
| `e` | Open the column editor for the selected column (name field and keyboard type list). |
| `o` | Cycle this view's sort for the selected column: ascending, descending, unsorted. |
| `/` | Open a filter draft for the selected column; Enter applies, Esc cancels, and an empty draft clears the column's filter. |
| ↑ / ↓ (in column editor) | Change the selected type in the list; typed characters edit the name. |
| `d` | Request deletion of the active table; `y` confirms, `n` or Esc cancels. |
| `i` | Open an import path prompt; Enter imports the CSV file at the typed path as a new table and switches to it. |
| `w` | Open an export path prompt; Enter writes the active table to the typed path as CSV. |
| Enter / Esc / Backspace (in path prompt) | Run the prompt / cancel it / delete the last typed character. |
| `a` | Append an empty row at the bottom. |
| `c` | Append an empty column at the right. |
| `x` | Delete the selected row immediately, shifting the rows below it up. |
| `X` | Request deletion of the selected column; `y` confirms, `n` or Esc cancels. Confirming deletes the column, its field and schema, its cells, and any stored view sort entries for it. |
| `A` | Insert an empty row at the selection, shifting the selected row and everything below it down. |
| `C` | Insert an empty column at the selection, shifting the selected column and everything right of it. |
| `<` / `>` | Move the selected column one slot left / right; cell data and stored field ids travel with it. |
| `s` | Flush the backend to disk. |
| `[` / `]` | Switch to the previous / next table, wrapping around the list. |
| `v` | Switch to the next view of the active table, wrapping around the list. |
| `q` | Quit. |

See [`screenshots.md`](screenshots.md) for a captured TUI session showing two tables and edited
cells.

Both frontends call the same session commands, so editing, table management, validation, and status
messages behave identically. Each column has an effective type inferred from its stored values:
empty columns start as text, integers/floats widen only when needed, mixed families fall back to
text, and manual overrides are never overwritten. Invalid input is not discarded: the status line
shows `error: ...`, the cell keeps displaying the draft, and the user can either correct the draft
and press Enter again or press Esc to cancel and restore the saved value (clearing the error). The
status line shows `loading`, `ready`, `saved`, or an `error: ...` message. Each heading shows the
column's name and effective kind/source, and the shared column editor can rename the field and set a
manual type from a dropdown. Column widths grow to fit headings and values, capped so one long cell
cannot hide the rest of the grid. A committed edit, column editor commit, add/insert row,
add/insert column, delete row, delete column, column move, create, rename, and delete also flush
immediately. See [`auto_schema.md`](auto_schema.md) for the
supported types and storage format.

Sorting is a per-view display order: the heading shows `▲` or `▼`, rows reorder in the grid, and
the stored row order is never rewritten, so a sorted edit still updates the original row. Two
numeric values compare numerically; other values compare in natural order (runs of digits are
compared as numbers, so `item2` sorts before `item10`); blanks stay at the end. The active view
remembers its sort: cycling it stores the view definition immediately, loading or switching tables
restores that table's stored view sort, and the order survives a restart.
Sorting and filtering are per-view display state: the heading shows `▲` or `▼` for the active
sort and `⊂` when the column's filter hides rows. Rows are ordered by the sort and then reduced
to the ones that pass every filter, and the stored row order is never rewritten, so a sorted or
filtered edit still updates the original row. Two numeric values compare numerically; other
values compare in natural order (runs of digits are compared as numbers, so `item2` sorts before
`item10`); blanks stay at the end. A filter draft is plain text for a case-insensitive substring
match, `=text` for a trimmed case-insensitive exact match, or `*` for non-blank cells; each
column carries at most one filter, and applying an empty draft clears it. The active view
remembers its sort and filters: changing either stores the view definition immediately, loading
or switching tables restores that table's stored view, and both survive a restart; a stored sort
or filter whose field is gone is ignored on load.

## CSV import and export

Both frontends move tables through CSV files with one shared path prompt (there is no file
picker): `i` / the Import CSV button starts an import, `w` / Export CSV starts an export, typed
characters edit the path, Enter runs it, and Esc cancels. The path is used as typed, relative to
the working directory.

Import parses the file with the hand-rolled RFC 4180 codec in `sheetah-model/src/csv.rs`
(quoted fields, doubled quotes, embedded commas/newlines, CRLF and LF records, rectangular
records), infers each column's kind from the parsed values — integer, bool, date, and decimal
columns keep their types and mixed families fall back to text, per
[`auto_schema.md`](auto_schema.md) — creates a table named after the trimmed file stem
(de-duplicated against existing names as `data 2`, `data 3`, …), writes the typed cells, flushes,
and selects the table. Every record is a data row: the first row is not treated as a header, and
column names fall back to the spreadsheet labels until renamed. A malformed or unreadable file
reports `error: CSV error: …` and changes nothing.

Export writes the active table's displayed values as RFC 4180 text: CRLF records with a trailing
terminator, and quotes only where a field contains a comma, quote, or line break. Export→import
round-trips commas, quotes, embedded newlines, and CRLF with identical cells, and an imported
table survives a restart.

Formulas: a cell draft starting with `=` is parsed as a formula — arithmetic with `+ - * /` and
normal precedence, parentheses, `A1`-style references resolved against the stored grid (never the
display sort), and the aggregates `SUM`, `AVG`, `MIN`, `MAX`, `COUNT` over `A1:B2` ranges. Blank
referenced cells read as `0`, are ignored by `AVG`/`MIN`/`MAX`, and are not counted by `COUNT`. A
formula cell stores its text and displays the cached result; reopening the edit shows the raw
formula text. Committing a formula evaluates it and validates the cached result under the column
kind exactly like a normal value — manual overrides stay strict, inferred numeric columns may
widen — so a result that does not fit keeps the draft open with an `error: ...` status, as does a
formula that cannot be parsed or evaluated; correct the draft or press Esc to cancel. Every
successful commit (and every load) recalculates all formula cells in dependency order, so editing
an input updates every dependent at once; a commit that leaves a dependent broken reports that
dependent's error instead of `saved`. A reference cycle marks every cell in it
`error: circular reference` and the status line reports it; fixing any cell in the loop restores
the rest. Formula cells persist as their text (no schema change) and recalculate after a restart,
and they never contribute to column-kind inference, so a formula cannot flip a numeric column to
text. Stored `=`-leading text that does not parse — written by an older build — reloads as
ordinary text, never as a broken formula.

A table can hold several named views, the navigation level below tables
(Project → Backend → Table → Views). Each view keeps its own sort, the active view is persisted
per table, and switching views restores that view's sort and row order while keeping the
selection on the same underlying row. The status line shows the active view's name (`Sheetah —
Budget — Q3 Summary — ready`), and view management follows the table patterns: `create_view`,
a rename draft, `delete_view` (refusing the last remaining view), and `select_view`.

Structural edits are persisted through the same mirror-plus-flush storage as cell edits: each
command mutates the backend's in-memory mirror and flushes, so a restart restores the edited grid
exactly. Deleting a row shifts the stored rows below it up and recomputes the display order, so an
active sort keeps tracking the same content; the selection clamps to the smaller grid. Deleting a
column is destructive — the field, its schema, and every cell in it are gone after the one-way
confirmation — and stored view sort entries referencing the field are dropped rather than erroring.
Inserting at the selection shifts stored rows or columns and the display mapping; unnamed columns
keep positional spreadsheet labels exactly as a reload assigns them. Moving a column reorders the
stored column order and moves its cells with it; field ids are never rekeyed, so sorts and names
follow the moved column to its new position.

## Scope

- One workspace, one SQLite backend (`local`), multiple persisted tables (`Sheet1` seeded when
  none exist), shared by both frontends.
- Table list to list, switch, create, rename, and delete tables; one active grid at a time. GPUI
  uses a left sidebar with clicks and buttons; the TUI uses a left list and keys.
- Grid rendering with click selection in GPUI and arrow-key selection in both frontends.
- Typed cell values (`Text`, `Bool`, `Number`, `Date`) with model-managed inference and manual
  overrides; row and column growth by append or insert-at-the-selection, row deletion, column
  deletion behind a confirmation, and column reordering.
- Durable save/load through the SQLite `Backend`: cells live in wide native typed columns and
  metadata is relational, so the database is directly queryable; edits and growth are written on change,
  `Save` (GPUI button / TUI `s`) flushes on demand, and the active table and its grid are restored
  on launch by the shared session.
- Focused tests in `sheetah-model` cover the session layer, value parsing, table helpers, zero-filled
  insertion, and SQLite round-trips (including shared-session persistence); `sheetah-gpui` covers
  grid sizing, dropdown labels, and titlebar layout/button helpers, and `sheetah-tui` covers 6 pure
  UI helper cases. Headless screenshot capture is an opt-in test; see
  [`screenshots.md`](screenshots.md).

## Non-goals

- The Excel function library and cross-table references; charts, chart DSL, backlinks, graph
  view.
- Forms, LoqSeq character sheets, Borg backup, packaging.
- Full CLI (argument parsing and backup commands), additional backends or workspaces,
  schema/query console. The spreadsheet TUI itself is shipped.
- Postgres persistence (backend stubs only) and a registered CSV backend kind; the import and
  export above work through the SQLite workspace instead.
- Recomputing `TableId` after schema growth or rename; the stored identifier is preserved.
- Rich text, cell formatting, undo/redo, deleting or resizing rows/columns.
quits on `q`. Current counts are 230 model, 17 GPUI, and 18 TUI tests; they change as tests are
quits on `q`. Current counts are 350 model, 25 GPUI, and 21 TUI tests; they change as tests are

## Validation

From the workspace root:

```bash
cargo test --locked
cargo test -p sheetah-tui --locked
cargo clippy --all-features -- -D warnings
cargo fmt --all -- --check
```

Acceptance: launching either frontend shows an editable grid and a table list/sidebar, edits and
the active table survive a restart, and backend/session round-trip tests cover insert, cell edits,
row/column growth, flush, reload, and multi-table listing, rename, removal, and active-table
persistence. The `sheetah-gpui` suite also covers key mapping, presentation helpers, titlebar
decisions, window options, element builders, and fonts; the `sheetah-tui` suite covers key handling
and rendering with `TestBackend` (status, headings, widths, editor lines, help, delete prompt, and
the CSV path prompt). Screenshot capture is opt-in via `SHEETAH_SCREENSHOT_DIR` and documented in
[`screenshots.md`](screenshots.md). The pty smoke test renders the table list, grid, and status and
quits on `q`. Current counts are 230 model, 17 GPUI, and 18 TUI tests; they change as tests are
quits on `q`. Current counts are 375 model, 29 GPUI, and 23 TUI tests; they change as tests are
added, so verify with `cargo test --locked -- --list` if needed.
