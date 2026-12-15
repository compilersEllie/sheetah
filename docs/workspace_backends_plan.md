# Workspace, filesystem and backend plan

Goal: a database-first workspace/file system for Sheetah on every platform —
files, directories and paths stored in a database, with configurable
backends (split databases, a mirror-to-filesystem-directory backend,
in-memory), multiple backends per workspace chosen by the user, and sharing
files between backends with syncing. Workspace settings, the backend list
and related config live in **one file per workspace**, with in-app ways to
switch/create workspaces and add/remove/configure backends.

This is an epic, broken into phases. Each phase is independently shippable
and keeps the workspace building (`cargo test` green). Status is marked as
phases land.

## Phase A — Single-file workspace config (foundation) ✅ complete

- `sheetah.workspace.json` per workspace directory:
  `WorkspaceConfig { settings, backends: Vec<BackendConfig> }` in
  `sheetah-model/src/settings.rs`, with `load_from` / `load_or_default` /
  `write_to`, and `BackendConfig { name, kind, version, relative_path }`.
- `Workspace::open_config(&config)` creates exactly the configured
  backends through the `BackendKind` registry and sets them up.
- Tests: config roundtrip through one file, missing file loads the local
  default, opening a workspace from config, unknown kind is an error
  (`settings_test.rs`, `workspace.rs` tests).
- Appearance rides along: `ColorMode::Auto` exists so the global/workspace
  settings can express "follow the OS" (Parallax default; desktop resolves
  Auto to Dark until OS detection is wired there).

Shells now load the workspace config at startup
(`frontend::attach_local_workspace`, relative backend paths resolved
against the workspace directory) and add/remove persist back to the file.
The Parallax appearance choice persists into the workspace config's
settings (desktop builds; Android follows with on-device storage).
When a workspace file exists, its embedded `settings` are the top
settings layer over the global + legacy overlay
(`Settings::overlay_workspace_config`, raw-file keys only, so defaults
written into a config never clobber global preferences).
Backend `kind` values are stable ids (`sqlite`, `memory`, ...);
display names are accepted on load for backwards compatibility and
canonicalized to ids on write.

## Phase B — Filesystem seam over the database

- A `WorkspaceFs`-style trait beside `Backend`/`NoteStore`:
  `list(path)`, `read(path) -> Vec<u8>`, `write(path, bytes)`, `mkdir`,
  `rename`, `remove`, with `FsEntry { path, kind, uid, updated_at }`.
  Text notes and CSV sheets are files; tables keep the existing `Backend`
  trait and appear as files where a format mapping exists (CSV per table).
- Database-first storage: an entries table (id/uid, parent, name, kind,
  content, tombstone, timestamps) inside a backend database. Paths are
  derived from the tree, never stored as the identity — renames/moves keep
  uids, matching the notes identity rules (`NoteUid` in frontmatter).
- Adapters: SQLite-backed (default), in-memory (tests/Parallax today), and
  the mirror adapter from Phase C.
- The Parallax file tree loader (`load_tree_files` in
  `sheetah-parallax`) is replaced by this trait; see
  [`parallax_shell_spec.md`](parallax_shell_spec.md).

## Phase C — Configurable backends

- `BackendConfig` gains per-kind options (mirror directory, read-only,
  sync direction) — stored in the workspace file, edited in-app.
- **Split databases:** several SQLite backends in one workspace, tables and
  files routed by owning backend (the `Workspace` table→backend routing
  already exists for tables).
- **Mirror to filesystem directory:** a backend whose database entries are
  exported to, and imported from, a plain directory tree the user can open
  in any file manager and put under version control. The database stays
  the source of truth; the directory is a projection.

## Phase D — Sharing and sync between backends

- File identity (uid) is stable across backends, so the same file can live
  in several of them. Sync copies by uid with `updated_at` ordering,
  tombstones for deletions, and conflict copies (`name.conflict-<uid>`)
  instead of silent overwrites — the same posture as duplicate-uid repair
  in `FileNoteStore`.
- Sharing = pointing a second workspace (or another machine) at the same
  mirror directory / database file; sync runs on open and on demand.

## Phase E — Shell UI on all platforms

- ✅ Backend manager inside the workspace: list configured backends, add
  (multi-step flow: kind → name → path), switch, and remove (with a
  confirmation step; deleting data is a separate choice) — all flowing
  through `Workspace::create_backend` / `remove_backend` and saved back to
  the workspace file. Wired in GPUI/TUI/Parallax palette flows and the CLI
  (`backends` subcommands, removal requires `--yes`). Import targets a
  chosen backend; export reads any backend's tables.
- 🚧 Workspace switcher + create-workspace flow in every shell (GPUI
  sidebar, TUI, Parallax), backed by `Command`s per the frontend contract
  (`docs/frontend_contract.md`, landing with #122), using the facade
<<<<<<< HEAD
  (`WorkspaceConfig`, `ColorMode` are exported). Palette command flows
  `workspace.switch` and `workspace.create` land in the model; GPUI/Parallax
  drawers expose a workspace switcher row and handle the path step (native
  picker / in-app browser) and re-root notes; TUI shows the workspace in the
  tree pane and drives the generic step; CLI exposes
  `workspace show|create|switch`. Still missing: a richer dedicated switcher
  view (recent list/management outside the palette).
- File tree sidebar fed by the Phase B loader on every shell; appearance
  settings persisted through the config from Phase A.

## Non-goals for now

- Network sync servers or accounts (sharing is filesystem/database based).
- Changing the SQLite schema of the existing table backends.
- Replacing `NoteStore`/`Backend` traits; the filesystem seam composes
  them rather than replacing them.
