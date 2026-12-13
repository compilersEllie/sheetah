# Frontend contract

The contract every frontend builds against lives in
[`sheetah_model::frontend`](../sheetah-model/src/frontend.rs). Frontends
(`sheetah-gpui`, `sheetah-tui` with its headless CLI, and `sheetah-parallax`)
import shared behaviour from that module only.

A frontend translates native input into a [`Key`](../sheetah-model/src/command.rs),
renders the state the facade exposes, and dispatches [`Command`](commands.md)s
through the session. It never:

- opens a backend by name (`SqliteBackend`, `InMemoryBackend`, `BackendOptions`
  and the note stores stay private to `sheetah-model`),
- decides what a key means in a mode, or
- re-derives domain rules the session already owns.

The capability-trait design that builds on this facade is proposed, not
shipped, in [`frontend_backend_traits.md`](frontend_backend_traits.md).

## Session constructors

Sessions are built inside the facade so shells never name a storage type.
Constructors return the session before its backend is opened, so a shell can
render its loading state immediately and call `open()` from an async task.

| Constructor | Session type | Storage |
| --- | --- | --- |
| `frontend::local()` | `LocalSession` | Local SQLite (`sheetah.sqlite`) |
| `frontend::open_local()` | `LocalSession` | Local SQLite, opened |
| `frontend::local_at(path)` | `LocalSession` | SQLite at `path`, unopened |
| `frontend::open_local_at(path)` | `LocalSession` | SQLite at `path`, opened (tests) |
| `frontend::local_workspace_at(dir)` | `SpreadsheetSession` | Workspace at `dir` (config + backends), opened |
| `frontend::switch_workspace_at(session, dir)` | — | Switch an open session to the workspace at `dir` |
| `frontend::backend_kind_by_id_or_name(kind)` | `&BackendKind` | Resolve a kind id (`sqlite`) or legacy display name (`SQLite`) |
| `frontend::memory()` | `MemorySession` | In-memory; seeds `Sheet1` on open |
| `frontend::local_notes(root)` | `LocalNotesSession` | Notes files under the vault `root` |
| `frontend::memory_notes()` | `MemoryNotesSession` | In-memory notes |

`LocalSession`, `MemorySession`, `LocalNotesSession` and
`MemoryNotesSession` are type aliases defined by the facade. Shells store
the alias, not the concrete backend-generic session type.

## What the facade re-exports

The facade is a deliberate re-export wall, grouped by concern:

- **Commands and input**: `Command`, `CommandOutcome`, `CommandPalette`,
  `Key`, `PaletteEntry`, `command_for_key`, `matching_palette_entries`,
  `palette_entries`.
- **Spreadsheet state**: `SpreadsheetState`, `ColumnEditor`,
  `ColumnFilter`, `ColumnFilterDraft`, `InputMode`, `PathPrompt`,
  `error_status`, `spreadsheet_column_name`, `ColumnKind`, `ColumnSchema`,
  `Index`, `Pos`, `SortOrder`, `TableId`, `Predicate`.
- **Notes**: `NotesSession`, `NotesState`, `NotesInputMode`,
  `NotesSearchMode`, `NoteId`, `NoteSummary`, `NoteLink`, `LinkKind`,
  `FileNoteStore`, `CursorMovement`, `selection_range`.
- **Presentation helpers**: `TableSummary`, `csv`, and the Markdown document
  (`InlineStyle`, `MarkdownLineKind`, `looks_like_markdown`,
  `render_markdown`, `render_markdown_cached`), plus the shared shell
  presentation helpers (tab operations, `table_title`/`note_title`,
  `note_counts`, palette ordering/pinning/recents, `filtered_options`,
  status lines, search-panel vocabulary, delete-confirmation names,
  `next_note_name`, `resolve_table_id`, and the like) that keep the shells'
  tabs, palette, and status chrome from drifting into separate implementations.

Adding an import to the facade is a contract change: justify it here, in
the same commit, and cover new constructor or state behaviour in
`sheetah-model/src/frontend_test.rs`. Removing or renaming an export is a
breaking change for every migrated shell.

`sheetah-model`'s internal modules are private: only `frontend` is public, so
reaching past the facade is a compile error, not a review convention. The
`test-support` cargo feature re-exports internals for `sheetah-conformance`;
frontends never enable it in a release build.

## Adding Parallax to the workspace

`sheetah-parallax` is the Android shell (Parallax/GPUI). It was added as a
workspace member crate backed by the shared sessions, with these contract
points:

- All shared APIs are imported through `sheetah_model::frontend` only.
- Storage is in-memory (`frontend::memory()` and `frontend::memory_notes()`)
  until Sheetah's storage runs on Android; there is no storage path on the
  device yet.
- The shell is widget-driven (taps, text fields, pads) rather than
  key-driven, so native input is translated into session calls by the shell
  and rendered from session state, following the rule above.
- Its own [`README.md`](../sheetah-parallax/README.md) covers building and
  running; screenshots live in `sheetah-parallax/docs/screenshots/`.

## Migration status

| Shell | Facade adoption |
| --- | --- |
| Parallax (Android) | ✅ Imports through `sheetah_model::frontend` only |
| GPUI desktop | ⏳ Still imports `sheetah_model` modules directly |
| TUI / CLI | ⏳ Still imports `sheetah_model` modules directly |

Migrating a shell means replacing its direct `sheetah_model::*` imports
with facade imports (and facade session constructors where it builds a
session), then updating the row above and
[`feature_status.md`](feature_status.md) in the same commit.

## Checking links

Relative links in Markdown must resolve. Run the link checker before
committing doc changes:

```sh
python3 scripts/check_links.py
```

It verifies that every relative link target exists, including `#anchor`
targets. CI runs it on every pull request (see
[`.github/workflows/rust.yml`](../.github/workflows/rust.yml)).
