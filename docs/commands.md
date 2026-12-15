# Commands

One platform-neutral command layer shared by every frontend, backed by `sheetah-model`.

```
native event ──► Key ──► command_for_key ──► Command ──► SpreadsheetSession::dispatch
   (crossterm,                  (default keymap)              (mode arbitration,
    GPUI, argv)                                               persistence, status)
```

Frontends own only translation and rendering. They never decide what a key means in a mode:
that decision is `sheetah_model::command::command_for_key`, and the resulting `Command` is
executed by `SpreadsheetSession::dispatch`. The TUI, the GPUI shell, and the CLI therefore run
the same commands with the same semantics.

## Pieces

- `sheetah-model/src/command.rs`
  - `Key`: a platform-neutral key press (`Text(String)`, `Enter`, `Escape`, `Backspace`, arrows,
    `Home`, `End`, `Tab`).
  - `Command`: the semantic vocabulary (move selection, begin/edit drafts, table lifecycle, CSV,
    save, quit, palette navigation, ...).
  - `command_for_key(state, key)`: the default keymap, including mode arbitration. The same
    function serves every frontend.
  - `CommandOutcome`: `Continue` or `Quit`; GUI frontends may ignore `Quit`.
  - `PaletteEntry`, `palette_entries(state)`, `matching_palette_entries(query, state)`,
    `CommandPalette`: the command registry and its fuzzy search, reused by the palette UI and
    by `sheetah-tui commands`. Every entry carries a `CommandContext` (the state precondition
    that makes it usable: always, an active table, a selected column, more than one table, any
    table, undo/redo history available); `palette_entries` only returns entries whose context
    allows the current state, so the palette never offers a command that cannot run now.
- `sheetah-model/src/session.rs`
  - `SpreadsheetSession::dispatch(command)`: runs a command, routing draft commands
    (`InsertText`, `Backspace`, `Commit`, `Cancel`) by `InputMode`. Palette selection is run as
    a follow-up command in the same dispatch loop.
  - `begin_command_palette`, `push_palette_char`, `pop_palette_char`,
    `move_palette_selection`, `select_palette_entry`, `cancel_command_palette`.
  - `InputMode::CommandPalette`: the palette outranks every editor.
  - Multi-step flows: `CommandStep`/`StepOption` in `command.rs`, the flow registry
    (`multi_step_flow`, `next_command_step`), and the session's `begin_multi_step`,
    `push_command_step_char`, `pop_command_step_char`, `set_command_step_draft`,
    `move_command_step_selection`, `select_command_step_option`, `commit_command_step`,
    `cancel_command_step`. A palette entry whose command is `BeginMultiStep(id)` (labels end
    in `…`) asks one question (`CommandStep`) at a time; each `Commit` records the answer
    and advances, and the final answer runs the flow's action (`table.new-named` creates a
    named table, `table.switch` selects a chosen table, `table.export` exports a chosen
    table to a chosen path, `table.search` searches the active table's cells and selects the
    first hit, `backend.switch`/`backend.add`/`backend.remove` manage the attached
    workspace's backends — remove asks a confirmation step (keep vs delete data) — and
    `table.import` imports into a chosen backend). `appearance.theme` (palette entry
    `theme.switch`, label "Switch theme…") lists the embedded themes in the normal
    answer-selection dropdown, each row carrying a preview chip (an `Aa` swatch in the
    candidate's colors plus its accent) in every shell; its final action
    records the chosen stem in `SpreadsheetState.theme_request` for the frontend to pick up
    with `SpreadsheetSession::take_theme_request` after dispatch, swap its palette, and
    persist it — the palette is shell-global rendering state, so, like the Settings
    pickers, the session only records the choice). `InputMode::CommandStep` outranks every editor but the palette.

## Frontends

- `sheetah-tui`: translates crossterm events with `translate_key`, then calls
  `command_for_key` + `dispatch`. `:` opens the palette from the grid. With
  `keybindings.vim_mode` on, the grid also accepts `hjkl`/`g`/`G` (through
  `Keybindings::command_for`, grid command mode only), and the notes list accepts
  `j`/`k`/`gg`/`G`/`gf`; in the notes list `f` follows the first note link in both
  modes (Enter still edits; Ctrl+Enter is not reliably reported by terminals).
- `sheetah-gpui`: translates GPUI keystrokes with `translate_key` (the tables view), then calls
  `command_for_key` + `run_command`, which dispatches on the entity context and repaints when the
  command completes. The palette is rendered as a panel with clickable rows.
- `sheetah-parallax`: renders the model palette (so contexts apply there too) and the model
  multi-step panel for `BeginMultiStep` flows, but its file-manager flows (folder move,
  rename, create folder) still use the shell-local `PaletteFlow`.
- `sheetah-tui` CLI (no subcommand runs the TUI):
  - `sheetah-tui commands` lists the shared registry.
  - `sheetah-tui tables` lists stored tables.
  - `sheetah-tui show [TABLE]` prints a table as CSV.
  - `sheetah-tui new` creates a table.
  - `sheetah-tui delete TABLE` deletes one.
  - `sheetah-tui import CSV` / `sheetah-tui export TABLE CSV` round-trip CSV.
  - `sheetah-tui undo` / `redo` dispatch `Undo`/`Redo`; spreadsheet history is per-session, so
    a fresh CLI process has nothing to undo or redo and prints that status.
  - `sheetah-tui notes [list]` / `notes show NAME` / `notes search QUERY` /
    `notes links NAME` / `notes backlinks NAME` read the workspace vault (settings
    `notes.vault_path`) through the shared `NotesSession` without opening the
    spreadsheet database.

## Migration status

The whole grid keyboard path goes through commands. These paths still call the session directly
and should be converted as their frontends grow:

- GPUI click handlers without a command equivalent: the
  column-editor pencil's synchronous preselect (`select_cell`, kept sync so
  `BeginColumnEditor` opens on that column). Grid cell clicks dispatch `SelectCell`, column-heading
  clicks dispatch `CycleSortAt`/`BeginFilterAt` for the clicked column (the keyboard
  `CycleSort`/`BeginFilter` act on the selected column), sidebar table clicks dispatch
  `SelectTable`, and view-row/button clicks dispatch `SelectView`/`CreateView`/
  `DeleteView`/`BeginViewRename`, so heading sorts and view create/delete are recorded in
  the undo history below. Palette-row, command-step-option, and column-kind-dropdown
  clicks dispatch `RunPaletteEntryAt`/`RunCommandStepOptionAt`/`SelectColumnEditorKindAt`
  (selection and run/commit are atomic in one dispatch, so a queued `Commit` cannot race
  a highlight). The remaining GPUI buttons
  (create/delete table, add/insert/delete row, add/insert/delete/move column, save, rename and
  CSV draft openers, column-editor commit/cancel, tag filter, palette button) dispatch shared
  commands through `run_command`, so their mutations are recorded in the undo history below;
  changes made through the direct paths above are not.
- `sheetah-parallax`: navigation (`MoveSelection`), absolute selection from cell taps,
  conversion jumps and CSV import (`SelectCell`), table selection (`SelectTable`),
  column-type cycling (`CycleColumnKind`),
  rename/column-editor cancel (`Cancel`) and the drawer's rename opener (`BeginRename`) dispatch
  shared commands on the session worker. CSV import/export open the Android document picker
  (SAF) when their path prompt appears; the workspace-directory step browses the readable
  filesystem in-app instead of relying on a typed path. Palette/step taps dispatch
  `RunPaletteEntryAt`/`RunCommandStepOptionAt`. Still direct:
  per-keystroke palette/step draft sync and the char-level draft adapters (the session
  has no set-draft command), opening the column editor on a tapped but unselected column, and
  notes-session mutations (notes commands are not unified yet).
- The notes view's `NotesKeyAction` map. Notes commands are not unified yet.
- The TUI CLI reads (`tables`, `show`) and table selection by name/id call session methods
  directly; `new`, `delete`, `import`, `export`, `undo`, and `redo` dispatch shared commands,
  and `commands` comes from the shared registry.

## Adding a command

1. Add the variant to `Command` in `command.rs`.
2. Map the key(s) to it in `command_for_key` (or add it only to the registry if it is
   palette/CLI-only).
3. Handle it in `SpreadsheetSession::dispatch_one`.
4. Add a `PaletteEntry` in `palette_entries` when it takes no arguments, with the
   `CommandContext` that makes it usable.
5. Cover the mapping and dispatch in `command_test.rs`; frontends only need translation tests.

For a command that needs follow-up answers, register a multi-step flow instead of a new
prompt mode: add the flow id to `multi_step_flow`/`next_command_step` (choice steps carry
`StepOption`s built from state; free-text steps set `free_text`), run its final action in
`commit_command_step`, and add a palette entry with `Command::BeginMultiStep(id)` and a
`…`-suffixed label.

## Undo / redo

Spreadsheet undo/redo ships alongside the notes editor's own bounded draft history
(`notes_session.rs`); the two histories are independent. Spreadsheet entries need backend
compensation, not just UI state:

- `SpreadsheetSession::dispatch` records one history entry per dispatched mutating command:
  the command, the parameters needed to replay it (selection, drafts, paths), the active
  table, and a restore point captured before it runs. Recorded commands are the direct
  structural/lifecycle commands (add/insert/delete row, add column/insert column,
  delete column, move column, cycle sort — selected column via `CycleSort`, absolute column
  via `CycleSortAt` — create table, create/delete view, delete table) and `Commit` in the
  modes that persist (cell edit, table/view rename, column editor, filter application, CSV
  import through a path prompt, and the `table.new-named` multi-step flow). Navigation,
  draft openers, save, export, tag filtering, search, palette/step movement, and
  backend/workspace flows record nothing.
- A restore point is the full table state: `Table` metadata (`Backend::get`), typed cell
  values (`Backend::get_data` over the full rect), stored views (`list_views` plus the active
  view), tags, and the active table id. Table-creating commands (create/import) instead
  record the created table's absence plus the previously active table id: undo removes the
  created table, redo creates it again.
- Entries are keyed by the epoch guards: `dispatch` snapshots the table/data/rename epochs
  before running, and records only when the relevant counter advances by exactly the bump
  the command's method performs (zero for sort/filter, which persist a view without bumping)
  and the table content actually changed. A completion superseded by a newer command, and a
  failed or validation-rejected command (an invalid edit, a blank rename), therefore record
  nothing.
- Undo (`Command::Undo`) restores the saved table: `remove_table` + `insert`, the typed
  values written back with `set_data` over the full rect, views/active view/tags/active table
  id restored, a flush, and a session reload; the status becomes `undone`. With an empty
  history it is a no-op status (`nothing to undo`).
- Redo (`Command::Redo`) captures a fresh restore point, re-runs the mutation with its
  captured parameters, and pushes that fresh point as the new undo entry; the status becomes
  `redone`. With nothing to redo it is a no-op status (`nothing to redo`). Recording a new
  mutation clears the redo stack.
- History is bounded (`HISTORY_LIMIT` = 100 entries per stack, mirroring the notes editor;
  the oldest entries are dropped) and **per-session only**: it is never persisted, and a
  restarted session (or a fresh CLI process) starts with empty history.
- History does not cross a backend or workspace switch: entries remember the backend name
  and workspace directory they were recorded in, and undo/redo after switching refuse with
  an `error: cannot undo/redo after switching backend` status and clear the history, rather
  than writing one backend's restore point into another.
- Surface: `Undo`/`Redo` registry entries (`edit.undo`/`edit.redo`, offered only when the
  matching history is available), the default grid chords `ctrl+z` / `ctrl+shift+z` in
  `settings.rs` (`keybindings.grid.undo`/`redo`, remappable like every grid chord; both
  frontends reach them through `Keybindings::command_for` and dispatch), and the CLI
  `undo`/`redo` subcommands. The notes editor keeps its own `ctrl+z`/`ctrl+y` handling in the
  notes view, untouched by the grid chords.
