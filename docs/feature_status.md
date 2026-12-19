# Feature status

One row per feature, one column per frontend. This is the record agents update when a feature is
implemented, changed, or removed. Availability is about what a user can do, not whether some code
exists. A frontend that only exists on a feature branch is recorded in its own section until it
lands in the main workspace.

## Markers

| Marker | Meaning |
| --- | --- |
| ✅ | Shipped and covered by tests. |
| 🚧 | Partial: works with a documented limit. Say what is missing in Notes. |
| ⏳ | Planned or in progress. |
| ➖ | Not applicable to that surface (for example an interactive grid in a headless CLI). |
| 🌿 | Implemented on a feature branch only; not yet in the main workspace. |

## Frontend infrastructure

| Feature | sheetah-model | GPUI | TUI | CLI | Parallax | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Frontend contract facade | ✅ | ✅ | ✅ | ✅ | ✅ | Shipped | `sheetah_model::frontend` is the only public surface (internal modules are private; compile-enforced since the privatization refactor). See [`frontend_contract.md`](frontend_contract.md). |
| Cross-frontend conformance scenarios | ⏳ | ⏳ | ⏳ | ➖ | ⏳ | Planned | `sheetah-conformance` harness exists (backend probes + CLI/TUI declaration checks); shared key scripts and other shell adapters pending. See [`contract_plan.md`](contract_plan.md) Phases 2–3. |
| Golden output snapshots | ➖ | ➖ | 🚧 | 🚧 | ➖ | Partial | TUI `TestBackend` render goldens (`sheetah-tui/src/ui.rs` tests + `sheetah-tui/tests/golden/tui_*.txt`) and CLI stdout goldens (`sheetah-tui/tests/cli_golden.rs` + `sheetah-tui/tests/golden/cli_*.txt`) provide the Phase 4 baseline; broader view coverage and GPUI/Parallax snapshot parity remain. See [`contract_plan.md`](contract_plan.md) Phase 4. |
| Screenshot harness | ➖ | ✅ | ✅ | ➖ | 🚧 | Partial | GPUI is opt-in; TUI and Parallax have capture scripts (`scripts/capture-tui-screenshot.sh`, `scripts/capture-parallax-screenshot.sh` on an emulator), captures committed under `docs/screenshots/` and `sheetah-parallax/docs/screenshots/`. See [`screenshots.md`](screenshots.md). |
| Follows OS light/dark appearance | ➖ | ⏳ | ⏳ | ➖ | ✅ | Partial | Parallax follows the OS appearance until its Light/Dark toggle overrides it; GPUI appearance is settings-driven. |
| Theme packs and picker | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | One shared `ThemePalette` in the model (embedded set overridable by `assets/themes/` files) drives every shell. GPUI: Settings tab Appearance picker with live swatches and the shared **Switch theme…** palette entry; TUI: loads the shared palette from settings and applies mid-session when the palette entry records a choice; Parallax: Settings tab lists every theme with a swatch and maps the tokens, defaulting to `auto` (OS appearance). See [`settings.md`](settings.md) `appearance`. |

## Frontend capability matrix

The contract-backed capability groups from [`frontend_backend_traits.md`](frontend_backend_traits.md).
A `⏳` in a shell column means that shell has not migrated to the `Frontend` trait yet; its
migration PR fills the column.

| Capability | GPUI | TUI | CLI | Parallax |
| --- | --- | --- | --- | --- |
| Grid rendering and selection `grid` | ✅ | ✅ | ➖ | ✅ |
| Cell editing, validation, commit/cancel `cell-editing` | ✅ | ✅ | ➖ | ✅ |
| Multi-table list/create/rename/delete `table-management` | ✅ | ✅ | ✅ | ⏳ |
| Column schema inference and manual override `column-schema` | ✅ | ✅ | ➖ | ⏳ |
| Column editor (rename + type) `column-editor` | ✅ | ✅ | ➖ | ✅ |
| Display sort and filters `views` | ✅ | ✅ | ➖ | ⏳ |
| Table tag filter `table-tags` | ✅ | ✅ | ➖ | ✅ |
| CSV import/export `csv` | ✅ | ✅ | ➖ | ⏳ |
| Command palette `command-palette` | ✅ | ✅ | 🚧 | ⏳ |
| Notes browsing, links and backlinks `notes-browse` | ✅ | ✅ | ✅ | ✅ |
| Notes editing and Markdown rendering `notes-edit` | ✅ | ✅ | ➖ | ✅ |
| Notes quick switch and full-text search `notes-search` | ✅ | ✅ | 🚧 | ✅ |
| Clipboard `clipboard` | ⏳ | ➖ | ➖ | ⏳ |
| Native file dialog `file-dialog` | ✅ | ➖ | ➖ | ⏳ |
| Async task spawning `task-spawn` | ⏳ | ➖ | ➖ | ⏳ |
| Quit `quit` | ⏳ | ✅ | ✅ | ⏳ |
| Workspace file tree `workspace-tree` | 🚧 | ✅ | ➖ | 🚧 |
| Node create/rename/delete/move `node-crud` | ⏳ | 🚧 | ⏳ | ⏳ |
| Node links and backlinks `node-links` | ⏳ | ➖ | ➖ | ⏳ |
| Attachment preview (image/PDF) `attachment-preview` | ⏳ | ➖ | ➖ | ⏳ |

## Spreadsheet

| Feature | sheetah-model | GPUI | TUI | CLI | Parallax | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Grid rendering and selection | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | GPUI click + arrows; TUI arrows; Parallax tap + on-screen pad; CLI has no interactive grid. |
| Cell editing, validation, commit/cancel | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Invalid drafts stay open with `error: ...`. |
| Multi-table list/create/rename/delete | ✅ | ✅ | ✅ | ✅ | 🚧 | Partial | CLI: `tables`, `new`, `delete`. Parallax: create via `+` button and palette; rename/delete in the drawer; switching via the tree's sheets folder. |
| Table switching | ✅ | ✅ | ✅ | ✅ | 🚧 | Partial | GPUI click; TUI `[`/`]`; CLI `show TABLE`. Parallax switches via tree sheets entries and tabs; no dedicated switcher chrome. |
| Column schema inference and manual override | ✅ | ✅ | ✅ | ➖ | 🚧 | Partial | Column editor in GPUI/TUI/Parallax (manual override); inference is session-side. See [`auto_schema.md`](auto_schema.md). |
| Column editor (rename + type) | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Tap a column header in Parallax. The edit pencil (`✎` Parallax, pencil glyph GPUI) shows only on the selected column. |
| Display sort and filters | ✅ | ✅ | ✅ | ➖ | 🚧 | Partial | Persisted per view. Parallax: selected-column sort/filter controls and a filter draft row (text field + apply/cancel). |
| Named views | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Multiple named views per table (create/rename/delete/switch, `v` cycles in TUI); active view persisted per table. Parallax: chip strip above the grid. See [`table_roadmap.md`](table_roadmap.md) slice 4. |
| Table tag filter | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Drawer filter field (begin/apply/cancel/clear) dispatches shared commands; tag results open the matching table. |
| CSV import/export | ✅ | ✅ | ✅ | ✅ | 🚧 | Partial | GPUI native file dialogs (import/export, workspace directory); TUI path prompts; CLI takes paths. Parallax uses the Android document picker for CSV import/export with status feedback; workspace directories are browsed in-app over readable roots (the platform layer has no folder picker yet). |
| Command palette | ✅ | ✅ | ✅ | 🚧 | 🚧 | Partial | Context-gated entries and multi-step flows (`table.new-named`, `table.switch`, `table.export`) in the model; GPUI/TUI render palette + step panels, Parallax renders both for model flows (its file-manager flows stay shell-local). CLI `commands` lists the registry; it cannot run palette entries interactively. |
| Cell search (index-backed) | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Palette **Search cells…** multi-step flow; literal via trigram index, `/regex/` supported; selects first hit, count in status. See [`search.md`](search.md). |
| Add row / add column | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Keys and palette entries; Parallax `+ Row`/`+ Column` buttons. |
| Structural edits (delete/insert/move rows and columns) | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | GPUI toolbar buttons; TUI `x`/`X`/`A`/`C`/`<`/`>`; Parallax toolbar buttons dispatch delete/insert row, insert/delete/move column through the command layer. Deletions are immediate (no confirmation) and undoable with Ctrl+Z — tables, columns, and notes alike; field ids never rekey. See [`table_roadmap.md`](table_roadmap.md) slice 2. |
| Save / flush persistence | ✅ | ✅ | ✅ | ✅ | ⏳ | Partial | Mutations flush; `s` saves explicitly. Parallax persists via SQLite (desktop workspace dir; Android app-private files dir). |
| Path prompt | ✅ | ✅ | ✅ | ➖ | ➖ | Shipped | CLI receives paths as arguments instead. No file paths on the Android shell. |
| Undo / redo | ✅ | ✅ | ✅ | ✅ | ✅ | Shipped | Per-session bounded history (100 entries) recorded by dispatch around mutating commands; `ctrl+z`/`ctrl+shift+z` defaults plus palette `Undo`/`Redo`; refused after a backend/workspace switch. Parallax: through the shared palette/dispatch (no keyboard chord on the touch shell). See [`commands.md`](commands.md#undo--redo). |
| Formulas (arithmetic, references, `SUM`/`AVG`/`MIN`/`MAX`/`COUNT`) | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | `=`-cells store their text and display the cached result; recalculation on commit/load/`add_row`, cycles show `error: circular reference`. No `IF`, cross-table references, or Excel function library. See [`table_roadmap.md`](table_roadmap.md) slice 5. |
| Query console | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Charts | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Forms | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |

## Notes and PKM

Notes run on GPUI, TUI and Parallax, all over the shared `NotesSession` (file-backed on
persistent builds).

| Feature | sheetah-model | GPUI | TUI | CLI | Parallax | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Note create/edit/delete | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | TUI notes tab: list/edit/delete/new (`n`, next-free `Note` name from the shared model helper)/tag filter/quick switch/search. Parallax: create/edit/delete through `NotesSession` (drawer delete is one-click). |
| Markdown rendering | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Model returns styled spans; GPUI/TUI/Parallax render the preview from those spans. |
| Frontmatter: title, tags, aliases | ✅ | ✅ | ⏳ | ➖ | ⏳ | Partial | |
| Wiki links, standard links, embeds | ✅ | ✅ | 🚧 | ✅ | ✅ | Partial | Embeds are parsed everywhere; GPUI resolves them to a media image or a one-level transclusion (rows below). TUI lists links, underlines inline links, and follows the first note link with `f` (`gf` in vim mode) but has no per-link cursor; CLI `notes links` lists them and `show` resolves name/alias. Parallax notes show a tappable Links section (note links follow, creating missing targets; media/external do not navigate) and pretty links are tappable in place (`notes-links-dark.png`). |
| Backlinks | ✅ | ✅ | 🚧 | ✅ | ✅ | Partial | TUI shows a Backlinks pane (display only); CLI `notes backlinks` lists linking notes; Parallax notes show a tappable Backlinks section (`notes-links-dark.png`). |
| Notes tag filtering | ✅ | ✅ | ⏳ | ➖ | ⏳ | Partial | |
| Quick switcher | ✅ | ✅ | ✅ | ➖ | ✅ | Shipped | Fuzzy title/alias/tag matching in the one unified search overlay (shared with full-text below; both chords open it). Parallax: drawer search panel runs the shared unified search and opens the selected note. |
| Full-text note search | ✅ | ✅ | ✅ | ✅ | ✅ | Shipped | Snippets and click-to-open in GPUI/TUI via the unified search overlay; CLI `notes search` prints slug/line/snippet. Parallax uses the same shared search (title/alias/tag + body hits) from the drawer panel. Backed by a session-cached trigram `TextSearchIndex` (built once, invalidated on mutation); `/regex/` queries narrow by required literal (see [`search.md`](search.md)). |
| Editor cursor, selection, paste, undo/redo | ✅ | ✅ | ⏳ | ➖ | 🚧 | Partial | Shared editor slice is done in the model. Parallax uses the widget text field cursor/selection. |
| Task-list checkboxes | ✅ | ✅ | 🚧 | ➖ | 🚧 | Partial | Model parses the markers and `NotesSession::toggle_task` writes toggles back (`toggling_a_task_writes_back_to_the_note_source`); GPUI checkboxes are clickable in the rendered view. TUI colors the marker by state but has no toggle key (notes commands are the known command-layer exception); Parallax renders plain text. Slice D. |
| Properties panel (frontmatter editing) | ✅ | ✅ | ⏳ | ➖ | ⏳ | Partial | Model `begin/commit_property_edit` (`edits_a_frontmatter_property_from_the_panel`); the panel UI is GPUI-only (`notes_key_action_maps_property_editing`). Slice D. |
| Media embeds | ✅ | ✅ | 🚧 | ➖ | 🚧 | Partial | GPUI renders an existing vault media file inline (`note_media_embeds_render_as_images_when_the_target_exists`); TUI and Parallax show an embed marker. Slice D. |
| Transclusion (note-in-note embeds) | ✅ | ✅ | 🚧 | ➖ | 🚧 | Partial | Model resolves `NoteTransclusion` (`transclusion_for_name`); GPUI renders the target note's body inline one level deep and skips nested transclusions (`note_embeds_prefer_media_files_and_skip_nested_transclusions`); TUI and Parallax show an embed marker. Slice D. |
| Notes behind a Backend (`BackendNoteStore`, reserved `_sheetah_notes` table) | ✅ | ⏳ | ➖ | ➖ | ⏳ | Partial | Model adapter over the plain `Backend` trait, round-tripping through in-memory and SQLite incl. a fresh-store relaunch (`note_store_test` `backend_note_store`); no shell selects it yet (Parallax vault choice is the wiring). Hidden from the session's table list by `user_tables`; reserved names rejected at create/rename. Spec: [`cross_surface_notes_tables.md`](cross_surface_notes_tables.md) §6.1. |
| Vault path config, last-note restore, external reload, TUI notes tab | ✅ | ✅ | ✅ | ➖ | 🚧 | Partial | Slice E shipped: external reload (incl. the GPUI/TUI vault watcher), the TUI notes tab, vault-path config (config file everywhere; `--vault` in the TUI; GPUI Settings picker) and last-note restore (all shells). Parallax has no vault picker yet (config file / workspace attach only) and persists notes on persistent builds; its last-opened note records into the workspace config (the global settings file does not exist in the Android sandbox). |
| Graph view | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | Planned | Post-MVP. |
| Tree structure persistence (directories, files, links) | ✅ | ⏳ | ➖ | ➖ | ⏳ | Partial | Model `TreePersistence` over reserved `_sheetah_tree`/`_sheetah_links` tables (the notes store's pattern), write-through from `WorkspaceSession::dispatch`, ids stable across relaunches (`tree_test` `persistence`, incl. SQLite); no shell wires `WorkspaceSession` yet. |
| Vault file tree | ➖ | ✅ | ✅ | ➖ | 🚧 | Partial | GPUI Files drawer notes list; TUI workspace tree pane. Parallax: shell-local tree over the persisted sessions (shared-model renderer pending, tree slice 7). |

## Storage and backup

| Feature | sheetah-model | GPUI | TUI | CLI | Parallax | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Local SQLite persistence | ✅ | ✅ | ✅ | ✅ | ✅ | Shipped | `sheetah.sqlite` by default in the workspace; shells attach the workspace config at startup. Parallax persists to the workspace dir (desktop) or app-private files dir (Android). |
| Multiple workspace backends | ✅ | ✅ | ✅ | ✅ | 🚧 | Partial | Backend manager palette flows (add/switch/remove with confirmation) in GPUI/TUI/Parallax, persisted to `sheetah.workspace.json`; CLI `backends` list/add/remove (`--yes` required). Import targets a chosen backend; export reads any backend's tables. Parallax: model multi-step flows render in the palette panel; no dedicated switcher UI. |
| Workspace switch/create | ✅ | 🚧 | 🚧 | ✅ | 🚧 | Partial | Model `workspace.switch`/`workspace.create` palette flows; GPUI/Parallax drawers expose a workspace switcher row and handle the path step, re-rooting notes; TUI shows workspace name and drives the generic step; CLI `workspace show|create|switch`. No richer dedicated switcher view yet. |
| In-memory backend | ✅ | ➖ | ➖ | ➖ | ✅ | Shipped | Tests and conformance. Parallax fallback for builds without the SQLite feature. |
| CSV backend | 🚧 | ➖ | ➖ | ➖ | ⏳ | Partial | Planned stub in `backends/`. |
| Postgres / `sqlx` | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Borg backup/restore | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Encryption at rest | ⏳ | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |

### Backend capability matrix

Mirrors `BackendFeature` from [`frontend_backend_traits.md`](frontend_backend_traits.md).

| Capability | SqliteBackend | InMemoryBackend | CsvBackend |
| --- | --- | --- | --- |
| Tags `tags` | ✅ | ✅ | ⏳ |
| Views `views` | ✅ | ✅ | ⏳ |

## Packaging & CLI

| Feature | sheetah-model | GPUI | TUI | CLI | Parallax | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Shell completion | ➖ | ➖ | ✅ | ✅ | ➖ | Shipped | `sheetah-tui completions bash\|zsh\|fish\|powershell`; Bash/Zsh/Fish/PowerShell scripts; `.deb` + `.rpm`. `pwsh`, `ps` aliases accepted. |
| Man pages | ➖ | ✅ | ✅ | ✅ | ➖ | Shipped | `sheetah-tui.1`, `sheetah-gpui.1`; `.deb` + `.rpm`; TUI man covers CLI; GPUI man covers desktop. |
| Desktop entry + app icon | ➖ | ✅ | ➖ | ➖ | 🚧 | Partial | `sheetah-gpui.desktop`, `sheetah.svg`, `sheetah.png`, `sheetah.ico`, `sheetah.icns`; `.deb` + `.rpm` ship Linux `sheetah.svg` + `sheetah.png`; `Icon=sheetah`; Rising Bars final icon (`docs/branding.md`), also shown in the GPUI titlebar and as the GPUI Commands button icon and the Parallax palette (⌘) button icon. Parallax: Android launcher icon generated by `cargo-parallax` from the shared SVG (`app.icon` in `parallax.toml`, full-bleed tile so the adaptive background is the ink colour; verified via `cargo parallax build android`); Android 12+ system splash shows the launcher icon (no splash/theme config in cargo-parallax 0.6.2); in-app Rising Bars icon in side menu, Settings header, and files empty state; no desktop entry. |
| AppStream metainfo | ➖ | ⏳ | ➖ | ➖ | ➖ | Planned | Not added; needed for Flatpak/Snap + app stores. |

## App shells

| Surface | Status | Notes |
| --- | --- | --- |
| GPUI desktop shell | ✅ | Window, titlebar, tables view, notes view. |
| TUI shell | ✅ | Tables, grid, overlays, notes tab. |
| Headless CLI | ✅ | `commands`, `tables`, `show`, `new`, `delete`, `import`, `export`, `notes list/show/search/links/backlinks`. |
| Parallax Android shell | ✅ | Android shell on `parallax`, in the main workspace. See [`sheetah-parallax/README.md`](../sheetah-parallax/README.md). |

## How to update this file

1. Change the row for the feature in the same commit as the code and tests.
2. Set each frontend column honestly: `✅` only when the user can do it and a test covers it;
   `🚧` with the limit in Notes; `⏳` when not available; `➖` when the surface cannot have it;
   `🌿` when the work exists only on a feature branch.
3. Add a row for a new feature instead of hiding it inside another row.
4. Update the overall Status to the weakest necessary summary: `Shipped` only when every
   applicable frontend is ✅.
5. Keep Notes short and link evidence (module, test, doc) when it helps the next agent.
6. When a branch-only frontend lands, promote its rows into the main tables as a column and
   delete the branch section.

If a row disagrees with the code, the code wins: fix the row in the same change.
