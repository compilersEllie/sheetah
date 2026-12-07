# sheetah-parallax

Sheetah's Parallax (GPUI) shell for Android, backed by the shared
[`sheetah-model`](../sheetah-model) session.

## Screens

| Notes | Markdown preview |
|---|---|
| ![The notes tab in dark mode](docs/screenshots/notes-dark.png) | ![A note rendered as Markdown](docs/screenshots/notes-preview-dark.png) |

A longer note in the preview, which scrolls by dragging:

| Guide note |
|---|
| ![The guide note rendered as Markdown](docs/screenshots/notes-guide-dark.png) |

| Sheet | Renaming | After the commit |
|---|---|---|
| ![The spreadsheet grid in dark mode](docs/screenshots/sheet-dark.png) | ![The rename field open](docs/screenshots/rename-dark.png) | ![The table renamed to Budget](docs/screenshots/renamed-dark.png) |


Deleting the active table asks for confirmation first:

| Delete confirmation |
|---|
| ![The delete confirmation row](docs/screenshots/delete-confirm-dark.png) |

Deleting the active table asks for confirmation first:

| Delete confirmation |
|---|
| ![The delete confirmation row](docs/screenshots/delete-confirm-dark.png) |

The synthetic vault tree, with a Markdown file selected:

| File tree |
|---|
| ![The vault tree with inbox.md previewed](docs/screenshots/files-tree-dark.png) |

## What it does

- **Notes**: a `NotesSession`-backed note switcher and editor (Save commits
  through the note store), with a Markdown preview.
- **Files**: a synthetic vault tree with collapsible folders; selecting a file
  previews it, rendering Markdown files as Markdown.
- **Sheet**: the `SpreadsheetSession` grid. Tap a cell to select it, the
  `< ^ v >` pad moves the selection, and the field above the grid edits and
  commits the selected cell through the backend.
- **Rename**: the active table's name can be edited and committed.
- Follows the OS light/dark setting; the app bar's Light/Dark button overrides
  it.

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

The tests cover the session edit bridge (draft replacement, cell commit) and
table rename.

## Status

Parity with `sheetah-gpui` is in progress. Done: grid rendering, selection,
movement, cell editing, table rename and OS appearance. Shared APIs are
imported through `sheetah_model::frontend`; storage is in-memory
(`frontend::memory()` / `frontend::memory_notes()`) until Sheetah's storage
runs on Android. Next: tag filter, column editor, delete confirmation, the
Notes session, quick switch and full-text search.
