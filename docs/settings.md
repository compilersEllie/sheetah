# Settings

Sheetah reads configuration from two optional JSON files and merges them over built-in defaults.

## Files and precedence

1. Built-in defaults.
2. **Global**: `<config dir>/sheetah/settings.json`
   - Linux: `$XDG_CONFIG_HOME/sheetah/settings.json`, usually
     `~/.config/sheetah/settings.json`
   - macOS: `~/Library/Application Support/sheetah/settings.json`
   - Windows: `%APPDATA%\sheetah\settings.json`
3. **Workspace**: `sheetah.settings.json` in the working directory, next to the database.

Later layers win. Objects merge recursively, so a workspace file can override one field without
repeating the rest. A `null` value removes an override and lets the lower layer (or the default)
apply again. Unknown keys are rejected with the offending file's path, so typos fail loudly.

Both files are optional; an empty file is treated as no override. A file that exists but cannot be
read, parsed, or validated is reported on stderr and the run continues with defaults.

## Example

```json
{
  "database": { "path": "sheetah.sqlite" },
  "notes": { "vault_path": "notes" },
  "appearance": { "theme": "catppuccin-latte", "color_mode": "light" },
  "editor": { "column_width_per_char": 8.0, "sidebar_width": 220.0 },
  "keybindings": {
    "grid": { "save": "s", "command_palette": ":" },
    "notes": {
      "save": "ctrl+s",
      "quick_switch": "ctrl+p",
      "full_text_search": "ctrl+f",
      "new_note": "n"
    }
  }
}
```

## Sections

### `database.path`

SQLite file used by the GPUI shell, the interactive TUI, and the headless CLI (`sheetah-tui
tables`, `show`, `new`, ...). Relative to the workspace directory unless absolute. Default:
`sheetah.sqlite`.

### `notes.vault_path`

Markdown vault opened by the notes views. Relative to the workspace directory unless absolute.
Default: `notes`. The interactive TUI accepts a `--vault DIR` flag overriding this for the run;
the GPUI Settings tab (Storage → Choose vault…) picks a directory and persists it here.

### `notes.last_opened`

Uid (hyphenated UUID string) of the last selected note, recorded by the shells whenever the
selection changes and restored on launch when that note still exists in the vault. Maintained
by the shells; hand-editing is unnecessary. Default: `null` (no restore; the first note opens).

### `active_workspace` and `recent_workspaces`

The workspace directory for this run and the most-recently-opened workspaces (newest first,
capped at eight), maintained by the shells: opening a workspace records it in the global
settings file. Resolution order: the `SHEETAH_WORKSPACE_DIR` environment variable, then
`active_workspace`, then the working directory. The headless CLI also accepts a leading
`--workspace DIR` flag. Relative `database.path`/`notes.vault_path` values resolve inside the
chosen workspace directory.

### `appearance`

- `theme`: theme file stem or display name (`tokyo-night-storm`, `Dracula`, `rip-and-tear`, ...).
  `null` (the default) picks the preferred theme for `color_mode` (Tokyo Night for dark,
  Catppuccin Latte for light). A named theme wins over `color_mode`; picking a theme in a
  settings UI also syncs `color_mode` to the theme's own mode, and picking a mode clears the
  named theme.
- `color_mode`: `"dark"` (default), `"light"`, or `"auto"` (follow the OS light/dark setting
  where the shell supports it; the desktop shell resolves `auto` to dark for now).

  Shipped themes (stems in display order; `*` = light): every Tokyo Night style —
  `tokyo-night` (dark, the default), `tokyo-night-storm`, `tokyo-night-moon`,
  `tokyo-night-day`* — every Catppuccin flavor — `catppuccin-mocha`, `catppuccin-frappe`,
  `catppuccin-macchiato`, `catppuccin-latte`* — and a selection of widely used themes:
  `dracula`, `one-dark`, `gruvbox-dark`, `nord`, `solarized-dark`, `solarized-light`*,
  `rose-pine`, `rose-pine-moon`, `rose-pine-dawn`*, `night-owl`, `burgundy`,
  `monokai-pro-ristretto`, plus `rip-and-tear`, the
  purple Shades of Purple palette from
  [`erwstout/ripntear-vscode`](https://github.com/erwstout/ripntear-vscode) (aliases
  `shades-of-purple` and `ripntear` also resolve; `tokyo-night-light` aliases
  `tokyo-night-day`). More themes can be dropped into `assets/themes/` as JSON files with
  the same token keys; a directory file replaces the embedded theme of the same stem and
  directory-only themes are listed after the shipped set.

  Switch themes without editing files: the GPUI Settings tab (Appearance → Theme) and the
  Parallax settings tab list every theme with a preview swatch and apply instantly; the
  shared command palette's **Switch theme…** entry (`appearance.theme`, available in every
  shell) asks once and records the choice for the shell to apply and persist. The GPUI and
  TUI shells load the same shared palette (the model's `ThemePalette`): directory themes
  merged over the embedded set (so packaged installs still resolve every shipped theme),
  then the preferred default for the mode, with `auto` resolving to dark on both. The
  Parallax shell defaults to `auto` with the neutral framework palette, maps a named
  theme's tokens onto its color tokens when one is picked, and exposes both choices in
  its Settings tab; see [`parallax_shell_spec.md`](parallax_shell_spec.md).

### `i18n`

- `locale`: `"auto"` (default) follows the system locale detected by the frontend (the TUI uses
  `sys-locale`), falling back to English (`en`) when no locale can be detected. Set an explicit
  BCP 47-style tag such as `"en-GB"` or `"pt-BR"` to force a locale. Unknown/unsupported locales
  fall back to English at lookup time (missing keys never panic).

```json
{
  "i18n": {
    "locale": "auto"
  }
}
```

### `files`

- `file_picker`: `"system"` (default) opens the operating system's file/folder dialog for
  path answers (workspace directory, CSV import/export, backend path) where the shell
  supports one; `"in-app"` uses the shell's own filesystem browser instead (Parallax), or
  the typed prompt where no browser exists (GPUI/TUI). The Parallax shell exposes the
  choice as a System/In-app setting in its Settings page and persists it to the workspace
  config on persistent builds. The workspace-directory step always browses in-app on
  Android: the platform layer has no folder picker, and SAF tree URIs cannot back the
  path-based stores.

### `editor`

- `column_width_per_char`: horizontal pixels per character when sizing grid columns in the GPUI
  shell. Default `8.0`.
- `sidebar_width`: navigation sidebar width in pixels in the GPUI shell. Default `220.0`.

### `keybindings`

Grouped by the view that owns the binding: `grid` (spreadsheet) and `notes`.

A chord is `modifier+...+key`. Modifiers are `ctrl` (or `control`), `alt` (or `option`), and
`shift`; the key is a single character or a named key: `enter`, `escape`, `backspace`, `up`,
`down`, `left`, `right`, `home`, `end`, `tab`, `space`. Examples: `"ctrl+shift+s"`, `"escape"`,
`"]"`, `":"`.

Grid defaults:

| Command           | Default | Command            | Default |
| ----------------- | ------- | ------------------ | ------- |
| `quit`            | `q`     | `new_table`        | `n`     |
| `save`            | `s`     | `rename_table`     | `r`     |
| `edit_cell`       | `enter` | `delete_table`     | `d`     |
| `column_editor`   | `e`     | `add_row`          | `a`     |
| `cycle_sort`      | `o`     | `add_column`       | `c`     |
| `filter`          | `/`     | `next_table`       | `]`     |
| `tag_filter`      | `t`     | `previous_table`   | `[`     |
| `import_csv`      | `i`     | `command_palette`  | `:`     |
| `export_csv`      | `w`     | `undo`             | `ctrl+z` |
|                    |         | `redo`             | `ctrl+shift+z` |

Notes defaults: `save` `ctrl+s`, `quick_switch` `ctrl+p`, `full_text_search` `ctrl+f`, `new_note`
`n`.

The GPUI shell also has a frontend-owned **Keyboard shortcuts** panel (command palette:
“Keyboard shortcuts”, or Settings → “Open panel…”). It lists remappable bindings only, supports
lookup/filter, press-to-record capture, conflict display, per-binding reset, and a scope toggle
(**Global** default, or **Workspace**). Global changes persist to the global settings file;
workspace changes persist to the workspace config. (Workspace undo/sync routing and a global
settings undo stack are follow-up work.)

`keybindings.vim_mode` (bool, default `false`): vim-style navigation keys on top of the
defaults, always contextually scoped like commands — in the grid's command mode `h`/`j`/`k`/`l`
move the selection and `g`/`G` jump to the first/last row (the same letters still type text
while a draft is open, and a user-rebound grid chord wins over the vim fallback); in the TUI
notes list `j`/`k` move between notes and the pending-`g` sequences `gg` (first note) and `gf`
(follow the first link) apply. GPUI notes keys are unaffected (its grid honors the vim keys).

Rules:

- In the grid, configured bindings replace the default command keys: rebinding `column_editor`
  to `x` frees `e`.
- Arrow-key navigation, Enter/Escape while a draft is open, Backspace in drafts, and plain text
  entry are not remappable.
- Only single-character keys and the named keys above can be bound.
- Ctrl/Alt/Shift chords are honored where a frontend can report them. Super/Meta has no bindings.

## Where settings apply

- `sheetah-gpui`: database path, notes vault, appearance, file picker, editor sizing, and both
  keybinding groups.
- `sheetah-tui`: database path (interactive and CLI) and grid keybindings.
- `sheetah-parallax`: appearance mode (Auto/Light/Dark, Auto by default), the named theme
  (Settings picker or command palette; its mode syncs into `color_mode`), and the file-picker
  choice. The Android shell otherwise runs on in-memory sessions on builds without the
  SQLite feature, and persists to the app-private files directory on persistent builds.

Settings are read once at startup; restart the frontend after editing a file. Programmatic writes
use `Settings::write_to` in `sheetah-model`.

## Workspace config file

A workspace directory can also carry one `sheetah.workspace.json` holding the workspace's
resolved settings plus its configured backend list (`WorkspaceConfig` in `sheetah-model`):
backends are named instances of a registered kind (stable ids such as `sqlite` and `memory`;
legacy display names like `SQLite` are still accepted on load and canonicalized on write) with a
storage path relative to the workspace. `Workspace::open_config` opens exactly those backends.
When the file exists, its embedded `settings` are the top settings layer over the global and
workspace-overlay files (only keys present in the file override).
Switching workspaces means loading a different workspace file (`SpreadsheetSession::switch_workspace`
flushes the current backend, attaches the new workspace, and reopens on its first configured
backend); creating one means writing the default config. The phased plan — filesystem backends, mirroring a workspace to a directory, and
syncing files between backends — is in [`workspace_backends_plan.md`](workspace_backends_plan.md).
