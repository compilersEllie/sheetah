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

| Feature | sheetah-model | GPUI | TUI | CLI | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Frontend contract facade | ⏳ | ⏳ | ⏳ | ⏳ | Planned | `sheetah_model::frontend` does not exist yet; shells import `sheetah_model` modules directly. Planned in [`contract_plan.md`](contract_plan.md) Phase 1; see [`frontend_backend_traits.md`](frontend_backend_traits.md). |
| Cross-frontend conformance scenarios | ⏳ | ⏳ | ⏳ | ➖ | Planned | No `sheetah-conformance` crate or shared key scripts yet. Planned in [`contract_plan.md`](contract_plan.md) Phases 2–3. |
| Golden output snapshots | ➖ | ➖ | ⏳ | ⏳ | Planned | No golden tests exist yet (`sheetah-tui/tests/golden/` is not present). Planned in [`contract_plan.md`](contract_plan.md) Phase 4. |
| Screenshot harness | ➖ | ✅ | ✅ | ➖ | Shipped | GPUI is opt-in; TUI capture script. See [`screenshots.md`](screenshots.md). |

## Frontend capability matrix

The contract-backed capability groups from [`frontend_backend_traits.md`](frontend_backend_traits.md).
A `⏳` in a shell column means that shell has not migrated to the `Frontend` trait yet; its
migration PR fills the column and removes it from the conformance allowlist in
`sheetah-conformance`.

| Capability | GPUI | TUI | CLI | Parallax |
| --- | --- | --- | --- | --- |
| Grid rendering and selection `grid` | ⏳ | ⏳ | ➖ | ⏳ |
| Cell editing, validation, commit/cancel `cell-editing` | ⏳ | ⏳ | ➖ | ⏳ |
| Multi-table list/create/rename/delete `table-management` | ⏳ | ⏳ | ✅ | ⏳ |
| Column schema inference and manual override `column-schema` | ⏳ | ⏳ | ➖ | ⏳ |
| Column editor (rename + type) `column-editor` | ⏳ | ⏳ | ➖ | ⏳ |
| Display sort and filters `views` | ⏳ | ⏳ | ➖ | ⏳ |
| Table tag filter `table-tags` | ⏳ | ⏳ | ➖ | ⏳ |
| CSV import/export `csv` | ⏳ | ⏳ | ➖ | ⏳ |
| Command palette `command-palette` | ⏳ | ⏳ | 🚧 | ⏳ |
| Notes browsing, links and backlinks `notes-browse` | ⏳ | ⏳ | ➖ | ⏳ |
| Notes editing and Markdown rendering `notes-edit` | ⏳ | ⏳ | ➖ | ⏳ |
| Notes quick switch and full-text search `notes-search` | ⏳ | ⏳ | ➖ | ⏳ |
| Clipboard `clipboard` | ⏳ | ⏳ | ➖ | ⏳ |
| Native file dialog `file-dialog` | ⏳ | ⏳ | ➖ | ⏳ |
| Async task spawning `task-spawn` | ⏳ | ⏳ | ➖ | ⏳ |
| Quit `quit` | ⏳ | ⏳ | ✅ | ⏳ |

## Spreadsheet

| Feature | sheetah-model | GPUI | TUI | CLI | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Grid rendering and selection | ✅ | ✅ | ✅ | ➖ | Shipped | GPUI click + arrows; TUI arrows; CLI has no interactive grid. |
| Cell editing, validation, commit/cancel | ✅ | ✅ | ✅ | ➖ | Shipped | Invalid drafts stay open with `error: ...`. |
| Multi-table list/create/rename/delete | ✅ | ✅ | ✅ | ✅ | Shipped | CLI: `tables`, `new`, `delete`. |
| Table switching | ✅ | ✅ | ✅ | ✅ | Shipped | GPUI click; TUI `[`/`]`; CLI `show TABLE`. |
| Column schema inference and manual override | ✅ | ✅ | ✅ | ➖ | Shipped | Column editor in GPUI/TUI. See [`auto_schema.md`](auto_schema.md). |
| Column editor (rename + type) | ✅ | ✅ | ✅ | ➖ | Shipped | |
| Display sort and filters | ✅ | ✅ | ✅ | ➖ | Shipped | Persisted per view. |
| Table tag filter | ✅ | ✅ | ✅ | ➖ | Shipped | |
| CSV import/export | ✅ | ✅ | ✅ | ✅ | Shipped | GPUI/TUI path prompts; CLI takes paths. |
| Command palette | ✅ | ✅ | ✅ | 🚧 | Partial | CLI `commands` lists the registry; it cannot run palette entries interactively. |
| Add row / add column | ✅ | ✅ | ✅ | ➖ | Shipped | Keys and palette entries. |
| Save / flush persistence | ✅ | ✅ | ✅ | ✅ | Shipped | Mutations flush; `s` saves explicitly. |
| Path prompt | ✅ | ✅ | ✅ | ➖ | Shipped | CLI receives paths as arguments instead. |
| Undo / redo | ⏳ | ⏳ | ⏳ | ⏳ | Planned | Design in [`commands.md`](commands.md#undo--redo-planned). |
| Formulas (`SUM`, `IF`, references) | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Query console | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Charts | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Forms | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |

## Notes and PKM

Notes are currently a GPUI surface. The model-side sessions exist; the TUI notes tab is Slice E of
[`notes_pkm_roadmap.md`](notes_pkm_roadmap.md).

| Feature | sheetah-model | GPUI | TUI | CLI | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Note create/edit/delete | ✅ | ✅ | ⏳ | ➖ | Partial | TUI notes tab is planned. |
| Markdown rendering | ✅ | ✅ | ⏳ | ➖ | Partial | Model returns styled spans; TUI does not render notes yet. |
| Frontmatter: title, tags, aliases | ✅ | ✅ | ⏳ | ➖ | Partial | |
| Wiki links, standard links, embeds | ✅ | ✅ | ⏳ | ➖ | Partial | Embeds are parsed; media rendering is planned. |
| Backlinks | ✅ | ✅ | ⏳ | ➖ | Partial | |
| Notes tag filtering | ✅ | ✅ | ⏳ | ➖ | Partial | |
| Quick switcher | ✅ | ✅ | ⏳ | ➖ | Partial | Fuzzy title/alias matching. |
| Full-text note search | ✅ | ✅ | ⏳ | ➖ | Partial | Snippets and click-to-open in GPUI. |
| Editor cursor, selection, paste, undo/redo | ✅ | ✅ | ⏳ | ➖ | Partial | Shared editor slice is done in the model. |
| Rich rendering: media, transclusion, task checkboxes, properties panel | 🚧 | 🚧 | ⏳ | ➖ | Planned | Slice D. |
| Vault path config, last-note restore, external reload, TUI notes tab | 🚧 | 🚧 | ⏳ | ➖ | Planned | Slice E. |
| Graph view | ⏳ | ⏳ | ⏳ | ⏳ | Planned | Post-MVP. |

## Parallax Android shell (branch only)

`sheetah-parallax` is developed on `feat/sheetah-parallax` and its slice branches; it is not in
the main workspace yet. Status below is from the umbrella branch plus the most advanced
file-tree slice. See planned `frontend_contract.md` for the integration steps. When the crate lands
on `main`, promote this section to columns in the
tables above and delete it.

| Feature | Status | Notes |
| --- | --- | --- |
| Grid rendering, selection, movement | 🌿 | Tap a cell; `< ^ v >` pad moves. |
| Cell edit and commit | 🌿 | Through `SpreadsheetSession`. |
| Active-table rename | 🌿 | |
| Column editor (name and kind) | 🌿 | |
| OS appearance and theme toggle | 🌿 | |
| Markdown note preview | 🌿 | |
| Synthetic file tree | 🚧 | File-tree slice: folders toggle, files open; not yet backed by real storage. |
| Notes editing | 🚧 | Widget `TextField` on local state, not `NotesSession`. |
| Multi-table list/create/delete | ⏳ | Only rename exists today. |
| Tag filter, delete confirmation | ⏳ | |
| Quick switcher, full-text search | ⏳ | |
| Command palette | ⏳ | |
| CSV import/export | ⏳ | |
| Android SQLite storage | ⏳ | Uses `frontend::memory()` until storage is wired. |
| Facade migration | ✅ | Imports shared APIs through `sheetah_model::frontend` only. |
| Conformance adapter | ⏳ | Widget-driven; needs a `Key` translation layer first. |
| App icon placeholder | 🌿 | `app.icon` uses shared `packaging/icons/sheetah.svg`; `cargo-parallax` generates Android launcher icons; replace shared artwork or point `app.icon` at final SVG. |
| On-device screenshots | 🌿 | `sheetah-parallax/docs/screenshots/`. |

## Storage and backup

| Feature | sheetah-model | GPUI | TUI | CLI | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Local SQLite persistence | ✅ | ✅ | ✅ | ✅ | Shipped | One `sheetah.sqlite` shared by the shells. |
| In-memory backend | ✅ | ➖ | ➖ | ➖ | Shipped | Tests and conformance. |
| CSV backend | 🚧 | ➖ | ➖ | ➖ | Partial | Planned stub in `backends/`. |
| Postgres / `sqlx` | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Borg backup/restore | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |
| Encryption at rest | ⏳ | ⏳ | ⏳ | ⏳ | Planned | |

### Backend capability matrix

Mirrors `BackendFeature` from [`frontend_backend_traits.md`](frontend_backend_traits.md).

| Capability | SqliteBackend | InMemoryBackend | CsvBackend |
| --- | --- | --- | --- |
| Tags `tags` | ✅ | ✅ | ⏳ |
| Views `views` | ✅ | ✅ | ⏳ |

## Packaging & CLI

| Feature | sheetah-model | GPUI | TUI | CLI | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Shell completion | ➖ | ➖ | ✅ | ✅ | Shipped | `sheetah-tui completions bash|zsh|fish|powershell`; Bash/Zsh/Fish/PowerShell scripts; `.deb` + `.rpm`. `pwsh`, `ps` aliases accepted. |
| Man pages | ➖ | ✅ | ✅ | ✅ | Shipped | `sheetah-tui.1`, `sheetah-gpui.1`; `.deb` + `.rpm`; TUI man covers CLI; GPUI man covers desktop. |
| Desktop entry + placeholder icon | ➖ | ✅ | ➖ | ➖ | Shipped | `sheetah-gpui.desktop`, `sheetah.svg`, `sheetah.png`, `sheetah.ico`, `sheetah.icns`; `.deb` + `.rpm` ship Linux `sheetah.svg` + `sheetah.png`; `Icon=sheetah`; placeholder spreadsheet + notes icon; replace with final design. |
| AppStream metainfo | ➖ | ⏳ | ➖ | ➖ | Planned | Not added; needed for Flatpak/Snap + app stores. |

## App shells

| Surface | Status | Notes |
| --- | --- | --- |
| GPUI desktop shell | ✅ | Window, titlebar, tables view, notes view. |
| TUI shell | ✅ | Tables, grid, overlays, notes tab planned. |
| Headless CLI | ✅ | `commands`, `tables`, `show`, `new`, `delete`, `import`, `export`. |
| Parallax Android shell | 🌿 | On `feat/sheetah-parallax` and slices; see the section above. |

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
