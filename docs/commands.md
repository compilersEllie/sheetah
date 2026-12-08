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
    by `sheetah-tui commands`.
- `sheetah-model/src/session.rs`
  - `SpreadsheetSession::dispatch(command)`: runs a command, routing draft commands
    (`InsertText`, `Backspace`, `Commit`, `Cancel`) by `InputMode`. Palette selection is run as
    a follow-up command in the same dispatch loop.
  - `begin_command_palette`, `push_palette_char`, `pop_palette_char`,
    `move_palette_selection`, `select_palette_entry`, `cancel_command_palette`.
  - `InputMode::CommandPalette`: the palette outranks every editor but a delete confirmation.

## Frontends

- `sheetah-tui`: translates crossterm events with `translate_key`, then calls
  `command_for_key` + `dispatch`. `:` opens the palette from the grid.
- `sheetah-gpui`: translates GPUI keystrokes with `translate_key` (the tables view), then calls
  `command_for_key` + `run_command`, which dispatches on the entity context and repaints when the
  command completes. The palette is rendered as a panel with clickable rows.
- `sheetah-parallax`: not wired to the command layer yet; it calls session methods directly
  (the known gap called out in `AGENTS.md`).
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
4. Add a `PaletteEntry` in `palette_entries` when it takes no arguments.
5. Cover the mapping and dispatch in `command_test.rs`; frontends only need translation tests.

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
