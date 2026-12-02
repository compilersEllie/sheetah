# Screenshots

The desktop images are captured from the real GPUI renderer in headless mode, so they show the
same layout and styling as the desktop app without needing a display server. The terminal image is
captured from the real `sheetah-tui` binary running in a fixed-size tmux pane, then rendered to PNG
from its ANSI pane capture.

## Current UI

![Multi-table spreadsheet with the file-tree sidebar](screenshots/multi-table.png)

The sidebar is one file tree: the project backend on top, then every table and note as
selectable files with icons. The grid shows the active table, and the title bar uses the
client-side decoration layout. Colors come from the active theme
(`assets/themes/catppuccin-mocha.json` by default).

## Notes view

![GPUI notes view with the file tree and rendered Markdown](screenshots/notes-view.png)

Selecting a note in the file tree renders its body as Markdown: headings scale with their
level, GFM tables render as aligned columns honoring the `:---` / `--:` divider, fenced code
blocks go monospace on a tinted background, strikethrough is drawn, wiki links
(`[[Note|Label]]`) render as styled links, and image embeds keep their alt text as a distinct
asset reference. The frontmatter stays in the editor buffer. The tree also carries the note
`#tag` filter, the selected note's outgoing links and embeds, and its backlinks; clicking a
link or backlink selects that note. Edit switches the pane to the raw source, and Delete asks
for confirmation before removing the file. This image is seeded from a temporary notes
directory, never the runtime vault:

```bash
scripts/capture-screenshot.sh notes-view.png --state notes
```

## GPUI column headings and editor

![GPUI column headings with schema](screenshots/gpui-column-headings.png)

Each GPUI heading shows the stored column name and compact effective type on one line, matching the
TUI grid. This image uses a temporary database seeded with two manual overrides (`Amount` /
`text (manual)` and `Active` / `bool (manual)`).

![GPUI column editor with type dropdown](screenshots/gpui-column-editor.png)

Clicking a heading opens the shared editor. It shows a compact name field and a single dropdown
control: clicking the selected type opens a popup list of every supported kind, and Save/Cancel
commit or discard the change.

## GPUI view sorting

![GPUI grid sorted ascending with the ▲ heading marker](screenshots/gpui-sort-ascending.png)

Clicking the `Item` heading (or pressing `o`) cycles the view's sort: ascending, descending, then
unsorted. The heading shows `▲`/`▼`, rows reorder for display only, and the stored row order is
untouched. This temporary database seeds a manual text column so the demo shows both rules: `2`
and `10` compare numerically, and `item2` sorts before `item10` in natural order.

![GPUI grid sorted descending with the ▼ heading marker](screenshots/gpui-sort-descending.png)

The second cycle sorts descending; blanks would still sort last in either direction.

## Terminal UI

![Sheetah TUI with the table list and edited cells](screenshots/tui.png)

The terminal frontend shows the same two persisted tables, with `Sheet1` active and two edited
cells (`42` and `hello`). The status line, grid selection, and key help line are all part of the
TUI; the screenshot is generated from a fresh temporary database, not the runtime `sheetah.sqlite`.

## Invalid draft, column headings, and column editor

![TUI invalid draft with an error status](screenshots/tui-invalid-draft.png)

Invalid input is kept in the cell draft with an `error: ...` status. The user can correct it and
press Enter, or press Esc to restore the saved value. Each grid heading now shows its column name
and effective kind/source.

![TUI column editor with type list](screenshots/tui-column-editor.png)

Pressing `e` opens the shared column editor: a name text field plus a keyboard-driven type list.
Up/Down moves the selection and typed characters edit the name; Enter commits and Esc cancels.

![TUI column headings with manual schema](screenshots/tui-schema.png)

The headings show kind and source, for example `Amount` / `text (manual)` and `Active` /
`bool (manual)`. This screenshot uses a temporary database seeded by the app with two manual
overrides applied for demonstration.

## Terminal view sorting

![TUI grid sorted ascending](screenshots/tui-sort.png)

Pressing `o` cycles the selected column's view sort. The heading shows the direction, the rows
reorder for display only, and the stored row order is untouched. This temporary database seeds
the `A` column with `10`, `2`, `100`, and `33`, so the ascending shot reads `2, 10, 33, 100`
and proves numbers are compared numerically rather than as text.

![TUI grid sorted descending](screenshots/tui-sort-desc.png)

Pressing `o` again sorts descending. Blanks stay last in both directions.

## Original spreadsheet MVP

![Single-table spreadsheet MVP](screenshots/mvp.png)

This is the UI from PR #19: one editable 4x4 grid with cell editing and window controls.

## Regenerating a screenshot

The capture harness is an opt-in test named `capture_screenshot_when_requested` in
`sheetah-gpui/src/main.rs`. It does nothing unless `SHEETAH_SCREENSHOT_DIR` is set, so it is safe to
leave in the normal test suite. In other words, it writes files only when that variable is set: if
you export it globally, an ordinary `cargo test` will capture screenshots and touch the cargo-test
database at `sheetah-gpui/sheetah.sqlite`.

From the workspace root, run the helper script:

```bash
scripts/capture-screenshot.sh multi-table.png
```

That writes `docs/screenshots/multi-table.png`. With no arguments it writes
`docs/screenshots/sheetah.png`; an optional second argument changes the output directory. Pass
`--keep-db` to preserve an existing database and `--state` to render a prepared UI state:
`editor` opens the column editor, and `notes` switches to the notes view with a seeded
temporary vault:

```bash
scripts/capture-screenshot.sh custom.png /tmp/screenshots --keep-db --state editor
scripts/capture-screenshot.sh notes-view.png --state notes
```

`--keep-db` preserves the cargo-test DB at `sheetah-gpui/sheetah.sqlite`, not the runtime DB at
workspace-root `sheetah.sqlite`; see [`current_state.md`](current_state.md) for the path split.

Under the hood, the script deletes `sheetah-gpui/sheetah.sqlite` (unless `--keep-db` is passed) so
the app seeds a fresh `Sheet1` 4x4 grid, sets `SHEETAH_SCREENSHOT_DIR` and
`SHEETAH_SCREENSHOT_NAME`, and runs the opt-in test. Those two variables enable capture and choose
the output path; the test is a no-op without `SHEETAH_SCREENSHOT_DIR`.

The harness uses `HeadlessAppContext` with the platform headless renderer, loads the app fonts,
opens a 900x560 client-decorated window, waits for startup to finish, then calls
`capture_screenshot` and saves the PNG. At 2x scaling the output is 1800x1120. Because the test runs
in `sheetah-gpui/`, the database it creates is `sheetah-gpui/sheetah.sqlite`.

The GPUI column screenshot pair is regenerated with:

```bash
scripts/capture-gpui-column-shots.sh
```

That script seeds a fresh GPUI test database with two manual overrides, then captures
`gpui-column-headings.png` and `gpui-column-editor.png`. It accepts an optional output directory and
never touches the runtime database.

The GPUI sort pair is regenerated with:

```bash
scripts/capture-gpui-sort-shots.sh
```

Each capture starts from a fresh seeded database; the prepared `sort`/`sort-desc` state switches
column `A` to a manual text schema, enters `item10`, `item2`, `10`, and `2` through the real
edit commands, and cycles the sort, producing `gpui-sort-ascending.png` and
`gpui-sort-descending.png`.

### Regenerating the TUI screenshot

From the workspace root, with `tmux`, `python3`, and Pillow installed:

```bash
scripts/capture-tui-screenshot.sh tui.png
```

The script builds `sheetah-tui`, runs it in a fresh 90x28 tmux pane, sends the keys that create
the demo state shown above, captures the pane with ANSI colors, and renders it with
`scripts/render-tui-pane.py`. It uses a temporary working directory, so it never touches the
runtime `sheetah.sqlite`; an optional second argument changes the output directory.

The error and schema images are regenerated with:

```bash
scripts/capture-tui-validation-shots.sh
```

That script captures the invalid draft state and the open column editor in two temporary
databases, then seeds a third with two manual column-schema overrides for the column-heading
screenshot. It accepts an optional output directory and never touches the runtime database.

The TUI sort pair is regenerated with:

```bash
scripts/capture-tui-sort-shots.sh
```

It seeds the `A` column with `10`, `2`, `100`, and `33` in a temporary database, presses `o` for
the ascending shot, then `o` again for the descending one. The binary is taken from
`$CARGO_TARGET_DIR` when set, falling back to the workspace `target/` directory.
