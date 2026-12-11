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
    table); `palette_entries` only returns entries whose context allows the current state, so
    the palette never offers a command that cannot run now.
- `sheetah-model/src/session.rs`
  - `SpreadsheetSession::dispatch(command)`: runs a command, routing draft commands
    (`InsertText`, `Backspace`, `Commit`, `Cancel`) by `InputMode`. Palette selection is run as
    a follow-up command in the same dispatch loop.
  - `begin_command_palette`, `push_palette_char`, `pop_palette_char`,
    `move_palette_selection`, `select_palette_entry`, `cancel_command_palette`.
  - `InputMode::CommandPalette`: the palette outranks every editor but a delete confirmation.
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
    `table.import` imports into a chosen backend). `InputMode::CommandStep` outranks every editor but the palette
    and a delete confirmation.

## Frontends

- `sheetah-tui`: translates crossterm events with `translate_key`, then calls
  `command_for_key` + `dispatch`. `:` opens the palette from the grid.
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

## Migration status

The whole grid keyboard path goes through commands. These paths still call the session directly
and should be converted as their frontends grow:

- GPUI click handlers and buttons: cell/table selection, add row/column, save, rename, delete,
  CSV prompts, the column editor, and the tag filter.
- The notes view's `NotesKeyAction` map. Notes commands are not unified yet.
- The TUI CLI (`tables`, `show`, `new`, `delete`, `import`, `export`) calls session methods
  directly; `commands` already comes from the shared registry.
- Undo/redo does not exist yet.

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

## Undo / redo (planned)

The notes editor already keeps a bounded undo/redo stack of draft snapshots in
`notes_session.rs`. Spreadsheet undo needs backend compensation, not just UI state, so it is the
next slice:

- Record one history entry per dispatched mutating command: the command, the active table, and
  a restore point captured before it runs.
- A restore point is the full table state: `Table` metadata (`Backend::get`), typed cell values
  (`Backend::get_data` over the full rect), stored views (`list_views`), tags, and the active
  table id.
- Undo re-inserts the saved table (`remove_table` + `insert`), writes the saved values back with
  `set_data`, restores views/tags/active id, and reloads the session state.
- Redo re-runs the command and captures a new restore point.
- The epoch guards already make stale async completions safe; history entries must be keyed by
  the same table epoch so a stale command can never record.
- Palette/CLI surface: `Undo` and `Redo` commands in the registry, `ctrl+z` / `ctrl+shift+z`
  in the default keymap.
