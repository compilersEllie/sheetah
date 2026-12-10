# Parallax shell spec

Contract for the Android shell in `sheetah-parallax`, expressed as testable
statements. Each item names the seam that proves it and its status. The
tests live in `sheetah-parallax/src/lib.rs` (`mod tests`) unless noted.

## Column schema editing (rename + kind)

- Tapping a column header opens the column editor for that column, seeded
  with the column's current name.
  Seam: `open_column_editor(session, column) -> Option<String>`.
  Test: `opening_the_column_editor_seeds_the_current_column_name`.
- Committing the editor field renames the column through the session and
  closes the editor; cycling kind moves through `ColumnKind::OPTIONS`
  with wrap-around.
  Seams: `commit_column_editor_text`, `cycle_column_kind`.
  Tests: `committing_the_column_editor_field_renames_the_column`,
  `cycling_the_column_kind_from_the_shell_wraps_the_options`.

Regression history: the editor UI was lost in a sheet-screen regroup while
the session-level tests kept passing, because they drove the session
directly. The seams above are the shell's own helpers, so a dropped header
handler or field fails these tests instead of passing silently. The seeded
guide note's "tap a column header to edit its schema" is true again.

## File tree (autohide side menu, loader-backed)

- The file tree is an **autohide side menu**: hidden by default, opened with
  the app bar's ☰ button as a left drawer over the content. It is the
  switcher for both files and tables.
- The tree is built by a loader, not hardcoded content:
  `tree_from_files(&[TreeFile])` groups workspace-relative paths into the
  directory tree; `load_tree_files(notes, session)` feeds it from the live
  sessions — every note under `notes/<name>.md` with its stored source
  (via `NotesSession::note_source`), and every table as
  `sheets/<table name>.csv` (loading walks the table switcher and restores
  the active table).
  Tests: `tree_from_files_groups_notes_under_the_notes_folder`,
  `the_file_tree_loads_note_sources_from_the_notes_session`,
  `load_tree_files_lists_every_table_and_restores_the_active_one`.
- Picking an entry switches to it and closes the menu: a note selects in
  `NotesSession` and opens the Notes tab; a sheet selects its table and
  opens the Sheet tab; other files open the Files preview. Folders toggle
  in place.
  Seams: `activation_for_label` / `TreeActivation`.
  Tests: `drawer_activation_maps_notes_and_sheets_to_switch_actions`,
  `file_tree_activation_toggles_folders_and_opens_files`,
  `flatten_tree_hides_collapsed_children`, `path_label_names_each_level`.

Known limits (by design until the workspace/filesystem phases in
[`workspace_backends_plan.md`](workspace_backends_plan.md)): the loader
reads the in-memory sessions seeded at startup, so notes created in the
Notes tab after startup do not appear until restart, and sheet CSV is a
naive comma join for preview only.

## Appearance (Auto/Light/Dark)

- The default appearance mode is **Auto**: the shell follows the OS
  light/dark setting. Forcing Light or Dark unsubscribes from OS changes;
  choosing Auto resubscribes.
  Seams: `DEFAULT_APPEARANCE_MODE`, `ColorMode::resolved` in
  `sheetah-model`, `Demo::apply_appearance_mode`.
  Tests: `appearance_defaults_to_auto_and_follows_the_os` (shell),
  `auto_color_mode_parses_and_resolves_against_the_system` (model).
- The mode is chosen on the **Settings page** (Auto/Light/Dark segmented
  control), reached from the gear icon button in the side menu — not from
  always-visible app-bar chrome. There is no app-bar appearance button.
  Seam: `appearance_index` / `appearance_mode_at`.
  Tests: `appearance_mode_cycles_auto_light_dark`,
  `settings_page_is_a_tab_outside_the_tab_bar`.
- The setting's home is the app config/global settings
  (`AppearanceSettings.color_mode`, now including `"auto"`; see
  [`settings.md`](settings.md)). Persisting the Parallax choice to the
  config file needs Android storage paths and lands with workspace Phase A
  wiring (see the plan); until then the shell starts in Auto each launch.

## Spreadsheet table operations

- Grid rendering, tap/pad selection and cell edit commit go through the
  session (existing tests: `committing_a_cell_writes_it_through_the_session`,
  `replacing_the_draft_keeps_only_the_new_text`).
- Add row, add column and previous/next table are **dispatched as
  `Command`s** through `SpreadsheetSession::dispatch`, not called as
  session mutators from the shell.
  Seams: `dispatch_add_row`, `dispatch_add_column`,
  `dispatch_select_adjacent_table`.
  Tests: `shell_add_row_dispatch_grows_the_grid`,
  `shell_add_column_dispatch_grows_the_columns`,
  `shell_table_switch_dispatch_cycles_tables`.
- Table rename and delete confirmation exist (tests:
  `renaming_a_table_writes_it_through_the_session`,
  `deleting_a_table_through_the_session_leaves_a_table`).

Still missing (tracked in [`feature_status.md`](feature_status.md)):
table list/create UI, sort/filter/tag-filter UI, command palette,
CSV import/export, and on-device persistence. Migrating the remaining
mutator calls (cell select/edit, rename, delete) to `Command` dispatch is
follow-up work; new shell actions must use dispatch.

## Notes

- Notes run on `NotesSession`: create/edit/save commit through the session
  (test: `editing_a_note_commits_through_the_session`), entering the tab
  refreshes from the store. Markdown preview renders through the model's
  document types. Quick switch, full-text search, backlinks UI and note
  deletion are not in the shell yet.
