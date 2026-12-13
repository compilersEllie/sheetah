# sheetah-parallax

Sheetah's Parallax (GPUI) shell for Android, backed by the shared
[`sheetah-model`](../sheetah-model) session.

## Screens

| Notes | Guide note |
|---|---|
| ![The notes tab in dark mode](docs/screenshots/notes-dark.png) | ![The guide note rendered as Markdown](docs/screenshots/notes-guide-dark.png) |

| Note links and backlinks |
|---|
| ![A note with tappable inline links and Links/Backlinks sections](docs/screenshots/notes-links-dark.png) |

| Sheet | Renaming | After the commit |
|---|---|---|
| ![The spreadsheet grid in dark mode](docs/screenshots/sheet-dark.png) | ![The rename field open](docs/screenshots/rename-dark.png) | ![The table renamed to Budget](docs/screenshots/renamed-dark.png) |


Deleting the active table runs delete directly (no separate confirmation
panel); it is available from the table toolbar or the command palette.

The autohide side menu switches between files and tables:

| Side menu |
|---|
| ![The side menu with the loaded vault tree](docs/screenshots/files-tree-dark.png) |

The command palette, reached from the bottom Commands button:

| Command palette |
|---|
| ![The command palette listing session commands](docs/screenshots/palette-dark.png) |

Column schema editing, from a tap on a column header:

| Column editor |
|---|
| ![The column editor open on column B](docs/screenshots/column-editor-dark.png) |

Settings, from the side menu's Settings button:

| Settings |
|---|
| ![The Settings page with the appearance mode](docs/screenshots/settings-dark.png) |

## What it does

- **Tabs are documents, not modes**: each tab is one open note, table,
  previewed file, or Settings. The ☰ side menu picks documents (a vault
  tree loaded from the notes session, plus every table as a sheet);
  picking one opens or activates its tab. Its gear button opens Settings.
- **Notes**: a `NotesSession`-backed editor filling the pane — lines render
  as Markdown; tapping a line opens the whole note in a multi-line
  raw-Markdown field (autosaves as you type). New creates and opens a tab.
- **Commands**: the bottom Commands button opens the command palette —
  including Rename table, which switches to the sheet tab and opens the
  rename form.
- **Files**: the preview pane for the active file tab.
- **Sheet**: the `SpreadsheetSession` grid. Tap a cell to select it, the
  `< ^ v >` pad moves the selection, the field above the grid autosaves the
  selected cell as you type, and the toolbar adds rows/columns and switches
  tables through session commands. Tap a column header to rename the column
  and cycle its kind. A chip strip above the grid switches named views
  (`+ View` creates the next one; the active chip's ✎/✕ rename/delete it).
- **Rename**: via Commands → Rename table (or the sheet's Rename button),
  which opens the seeded rename form.
- **Appearance**: Auto by default (follows the OS light/dark setting);
  choose Auto/Light/Dark on the Settings page (side menu → gear).

## Building

Prerequisites: Rust 1.100 (pinned by the workspace
[`rust-toolchain.toml`](../rust-toolchain.toml)), JDK 17, the Android SDK and
NDK, `cargo-ndk`, and `cargo-parallax`
(`cargo install cargo-parallax --version "^0.6"`).

```sh
cargo parallax build android     # debug APK
cargo parallax run android       # run it on a device or emulator
```

Install the built APK with adb:

```sh
adb install -r <path printed by the build>
```

## Tests

```sh
cargo test -p sheetah-parallax
```

The tests cover the session edit bridge (draft replacement, cell commit),
table rename, the column editor, the loaded file tree, appearance modes and
dispatched table commands. See [`docs/parallax_shell_spec.md`](../docs/parallax_shell_spec.md)
for the shell contract each test proves.

## Status

Parity with `sheetah-gpui` is in progress. Done: grid rendering, selection,
movement, cell editing, table rename, column editor, table delete,
OS appearance with Auto/Light/Dark settings, the Notes
session and the loader-backed file-tree sidebar. Shared APIs are imported
through `sheetah_model::frontend`. Desktop builds (with the default SQLite
feature) persist to the chosen workspace directory — SQLite database plus
file-backed notes vault, workspace-attached for backend switching. Android
builds persist the same way into the app-private files directory (resolved
via JNI at launch); if that ever fails, sessions fall back to a temp-dir
workspace. Memory-only builds (`--no-default-features --features
backend-memory`) stay in-memory everywhere. See
[`docs/workspace_backends_plan.md`](../docs/workspace_backends_plan.md) and
[`docs/parallax_alignment.md`](../docs/parallax_alignment.md).
Next: tag filter, quick switch and full-text search.


## Android metadata + packaging

Launcher + store metadata (name, id, icons incl. round + monochrome,
version + versionCode, SDK/ABI, permissions, appCategory, orientation,
store listing, known gaps incl. file launching) and the patch-injecting
build wrapper: [`docs/android_metadata.md`](../docs/android_metadata.md).
Build: `scripts/build-android-parallax.sh`.
