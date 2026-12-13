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

## Navigation (document tabs, not modes)

- Tabs are **documents, not modes**: each tab is one open note, table,
  previewed file, or the Settings pane. There is no Notes/Sheet/Files mode
  switcher. The active pane's kind decides what renders (note editor,
  sheet grid, file preview, settings).
- Opening a document that is already open activates its tab instead of
  duplicating it; closing the active tab activates its neighbour.
  Seams: `Pane`, `pane_title`, `pane_icon` (the shared tab-list operations
  `open_or_activate_tab` / `close_tab` and the table-title fallback
  `table_title` are model presentation helpers, used identically by GPUI;
  icon practices: every tab carries a kind icon plus its document title,
  never icon-only — vendored Lucide lined-document for notes and square
  grid for tables, gear for Settings, `▥` glyph for previewed files, so
  note and table tabs read differently at a glance).
  Tests: `opening_a_tab_twice_activates_its_existing_tab`,
  `closing_a_tab_keeps_active_pointing_at_a_sensible_tab` (model),
  `pane_titles_and_icons_name_the_document_not_a_mode` (shell).
- Routing is exhaustive over `Pane` (the gpui-starter `Page` pattern):
  adding a pane kind is a compile error until its render branch, title and
  icon exist. Activating a tab applies its selection side effects (note
  refresh/select, table select) in `activate_tab`.
- The tab strip **scrolls horizontally** (`overflow_x_scroll`): swipe it
  sideways to reach tabs beyond the window width.

## Autosave and the command palette

- Document editing **autosaves**: cell edits and note edits commit on field
  change (IME commit, swipe typing, speech). There are no Save/Cancel
  buttons on the cell field or the note editor.
  Seams: `autosave_cell`, `autosave_note`.
  Tests: `autosaving_a_cell_commits_without_a_save_step`,
  `autosaving_a_note_commits_without_a_save_step`.
- The **command palette** is available on Android from the bottom
  Commands button. Typing filters entries through the session; tapping an
  entry (or IME-submit on the highlighted entry) selects and runs it. The
  panel has an ✕ close button (dispatches `Command::Cancel`). The panel
  layout order top→bottom is **candidates (options) → input field →
  status bar → keyboard**; within the panel, **candidates first, the
  input field below them**. With an
  empty query, **pinned commands lead** (☆/★ per-row toggle, pin order),
  then the **recently-run LRU** (most-recent first, capped at five, moves
  to front on reuse), then the session ranking. The lists are shell state
  for now; persistence arrives with the config plumbing.
  Seams: `record_recent`, `toggle_pin`, `ordered_entry_indexes` (model
  presentation helpers, shared with the GPUI palette, which applies the same
  empty-query ordering and ☆/★ toggles).
  Tests: `palette_ordering_puts_pinned_then_recent_first`,
  `recent_commands_are_lru_capped_and_pinning_toggles` (model).
  Seams: `open_palette`, `sync_palette_query`, `run_palette_entry`.
  Tests: `running_a_palette_entry_executes_its_command`,
  `palette_rename_entry_opens_the_rename_form_state`.
- **Renaming a table** is an interactive form, not inline chrome: run
  "Rename table" in the palette, or the sheet row's ✎ in the drawer;
  renames open the seeded rename form with Save/Cancel. A long-press on the tab name would be the other natural
  entry point, but this GPUI fork exposes no general long-press element
  handler (only tooltip long-press), so the palette is the path until the
  widget gains one. Schema forms (column editor) likewise submit
  explicitly; autosave applies to document content, not forms.
- Palette forms follow the gpui-starter forms pattern: validate on submit
  through the session, keep the draft and show the session's error status
  inline on failure instead of losing input.

## Text entry (IME, minimal chrome)

- Every text field is the platform `TextField`, so Android IME features —
  swipe typing, speech-to-text, multi-language keyboards, composition —
  come from the platform IME. Drafts move through the model's Unicode
  scalar char APIs; nothing assumes ASCII or byte lengths.
  Test: `unicode_text_from_an_ime_commits_through_the_draft_api`.
- Fields **explicitly enable IME assistance**: the widget default
  (`TextInputConfiguration::default`) disables autocorrect and suggestions,
  which also kills Gboard glide typing. `ime_configuration` turns
  autocorrect and suggestions on for every field (sentences capitalization
  for notes, Done action for single-line fields).
  Test: `every_field_enables_ime_assistance`.
- Controls sit at the **bottom** for thumb reach: the sheet grid fills the
  screen with rename/toolbar/selection/cell-field/status pinned below it,
  and the notes footer pins to the bottom under the editor.
- Chrome stays minimal: icon+label buttons for primary actions, icon-only
  buttons only for ☰/⚙/✕/pad glyphs, and commit failures surface in the
  session status line instead of dialogues. Full localization (message
  catalog, system-locale detection) is future work modelled on the
  gpui-starter i18n design; user-visible strings currently live in the
  shell and should move behind one strings seam with that work.

## File tree (autohide side menu, loader-backed)

- The file tree is an **autohide side menu**: hidden by default, opened with
  the bottom ☰ button as a left drawer beside the content. It is the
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

- The tree **refreshes from the sessions** whenever the menu opens and
  after note/table creation, rename, delete or any palette run, so new
  files appear without a restart.
  Test: `tree_reload_picks_up_notes_created_after_startup`.
- **Directories and moves** exist at the presentation layer: "+ Folder"
  creates an (empty) directory via a sanitised path form (`sanitized_dir_path`
  rejects absolute/traversal paths), and Move mode repaths the selected entry
  — file **or directory**, with its contents — under the next tapped folder
  (`move_path_under_dir`, rejecting moves into itself), remembered across
  refreshes. Real filesystem semantics arrive with Phase B.
  Tests: `new_folder_paths_are_sanitised`,
  `moving_a_file_repaths_it_under_the_target_folder`,
  `moving_a_directory_repaths_its_contents`,
  `tree_includes_empty_directories_from_the_loader`.
- **Rename + delete are shared in the drawer**: every tree row has ✎
  (rename) and ✕ (delete); per-kind routing in `rename_target_for_label`.
  Notes rename through `NotesSession::rename_note` / delete through
  `NotesSession::request_delete` + `confirm_delete`; sheets rename
  through `rename_sheet_to` / delete through `Command::RequestDelete` +
  `ConfirmDelete`; directories/files rewrite loaded paths
  (`rename_path_prefix`, remembered across refreshes); created + loaded
  entries under a directory are removed on directory delete. Open tabs
  for deleted notes/sheets close. The custom sheet-tab rename/delete
  buttons are removed.
  Seams: `rename_target_for_label`, `rename_note_to`, `rename_sheet_to`,
  `sanitized_file_name`, `Demo::delete_target`.
  Tests: `rename_targets_classify_notes_sheets_dirs_and_files`,
  `renaming_a_note_through_the_shell_keeps_its_identity`,
  `renaming_a_sheet_through_the_shell_keeps_its_identity`,
  `renaming_a_directory_rewrites_every_path_under_it`.

Known limits (by design until the workspace/filesystem phases in
[`workspace_backends_plan.md`](workspace_backends_plan.md)): the loader
reads the in-memory sessions, folder creation/moves are presentation-level
state on top of the loaded entries, and sheet CSV is a naive comma join
for preview only.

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
  always-visible chrome. There is no extra appearance button.
  Seam: `ColorMode::ALL` / `ColorMode::label` (model settings; the GPUI
  Settings tab iterates the same roster).
  Tests: `color_modes_list_every_mode_with_its_label` (model),
  `settings_page_is_a_tab_outside_the_tab_bar` (shell).
- The setting's home is the app config/global settings
  (`AppearanceSettings.color_mode`, now including `"auto"`; see
  [`settings.md`](settings.md)). Persisting the Parallax choice to the
  config file needs Android storage paths and lands with workspace Phase A
  wiring (see the plan); until then the shell starts in Auto each launch.

## Spreadsheet table operations

- Grid rendering, tap/pad selection and cell edit commit go through the
  session (existing tests: `committing_a_cell_writes_it_through_the_session`,
  `replacing_the_draft_keeps_only_the_new_text`).
- Add row, add column are **dispatched as `Command`s** through
  `SpreadsheetSession::dispatch`, not called as session mutators from the
  shell.
  Seams: `dispatch_add_row`, `dispatch_add_column`.
  Tests: `shell_add_row_dispatch_grows_the_grid`,
  `shell_add_column_dispatch_grows_the_columns`.
- Named views switch from a chip strip above the grid: tapping a chip
  selects that view, the active chip's ✎ renames it (seeded rename form,
  Save/Cancel in the bottom stack) and ✕ deletes it (the session refuses
  the last view), and `+ View` creates the next `ViewN` and switches.
  Seams: `create_next_view`, `select_view_by_id`, `delete_view_by_id`,
  `commit_view_rename_text`.
  Tests: `shell_create_next_view_switches_to_it`,
  `shell_delete_view_refuses_the_last_view_and_falls_back`,
  `shell_commit_view_rename_text_renames_the_active_view`.
- **Previous/next table buttons are dropped** - document tabs already
  switch between sheets; the session still honours
  `Command::SelectAdjacentTable` (test:
  `shell_table_switch_dispatch_cycles_tables`).
- Table rename + delete live in the shared drawer, not sheet-tab
  buttons; delete is one-click (`Demo::delete_target` dispatches
  `Command::RequestDelete` + `Command::ConfirmDelete` for sheets; no
  separate confirmation panel). Session-level tests:
  `renaming_a_table_writes_it_through_the_session`,
  `deleting_a_table_through_the_session_leaves_a_table`. Table rename
  also from palette `table.rename`.

Still missing (tracked in [`feature_status.md`](feature_status.md)):
table list/create UI, sort/filter/tag-filter UI, command palette,
CSV import/export, and on-device persistence. Migrating the remaining
mutator calls (cell select/edit, rename, delete) to `Command` dispatch is
follow-up work; new shell actions must use dispatch.

## Notes

- Notes run on `NotesSession`: create/edit/save commit through the session
  (test: `editing_a_note_commits_through_the_session`), entering the tab
  refreshes from the store.
- There are **no separate edit/preview modes**. While idle, the note
  fills the pane rendered line by line. Tapping a line switches the pane
  to one multi-line raw-Markdown field for the **whole note** (seeded
  with the full source, so the field is for the whole file). The field is
  restyled with a borderless, unfilled `Field` part; no
  negative-margin offset hack is needed.
  **Enter inserts a newline; Backspace at column 0 joins with the
  previous line** — both are native to the multi-line field, and a
  selection can span lines. Edits autosave through the session on every
  change.
  Lines are rendered independently, so multi-line constructs (fenced
  blocks) render per line; the field itself shows plain text per line.
  Seams: `begin_line_edit`, the `line_field` subscription autosave,
  `line_row_height`.
- Quick switch, full-text search, backlinks UI and note deletion are not
  in the shell yet. Note renaming lives in the drawer (see File tree).
