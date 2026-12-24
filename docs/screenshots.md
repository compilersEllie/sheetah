# Screenshots

The desktop images are captured from the real GPUI renderer in headless mode, so they show the
same layout and styling as the desktop app without needing a display server. The terminal image is
captured from the real `sheetah-tui` binary running in a fixed-size tmux pane, then rendered to PNG
from its ANSI pane capture.

## Gallery

For the showcase view, see [`gallery.md`](gallery.md): every image below
plus the terminal backend-tree shot and the Parallax Android captures in
one scroll, grouped by surface with a capability matrix up top and a
"how to get there" line per shot. It is generated from the manifest in
`scripts/build-gallery.py` (which also renders the filterable
[`gallery.html`](gallery.html)); run `python3 scripts/build-gallery.py`
to refresh it after regenerating any screenshot, and
`python3 scripts/build-gallery.py --check` to verify coverage. CI runs
that check beside the Markdown link check. On the GitHub Pages site
(`scripts/build-site.py`, `.github/workflows/pages.yml`) this same
gallery is the single integrated page at
<https://mimir.systems/gallery/> — there is no separate
gallery page or app. This document itself (the capture recipes below)
stays in the repo rather than on the site; gallery detail links point
here on GitHub. The sections below remain the deep-dive captions and
per-script regeneration commands.

## Current UI

![Multi-table spreadsheet with the file-tree sidebar](screenshots/multi-table.png)

The GPUI layout follows the Parallax shell: a document tab strip under the title bar (the
active tab is an inverted pill with a close button), a toggleable Files drawer on the left
(app icon header, then every table and note as flat selectable rows — the active table's
views (`default` here) nested beneath it, the active table carrying ✎/✕ rename/delete
affordances — and a footer with CSV import/export and the Settings gear), and one shared
bottom bar (☰ drawer toggle and status on the left; new note, new table, and the Rising
Bars commands button on the right). The grid shows bordered cells that fill the available
width, aligned by column kind (numbers and dates right, booleans centred, text left), a
row-number gutter, an inverted selection, and a quiet `+ Add row` affordance under the last
row; structural commands sit in a toolbar panel directly above the grid (+ Row/+ Column/Save
on the first row with the selection address and its navigation pad at the right, then the
quieter insert/delete/column-move/CSV row). Transient lines (filter draft, rename, CSV path
prompt, delete confirmations) render above the toolbar, and the toolbar gives way while the
column editor is open. The title bar uses the client-side decoration
layout. Colors come from the active theme (`assets/themes/catppuccin-mocha.json` by
default).

## Notes view

![GPUI notes view with the file tree and rendered Markdown](screenshots/notes-view.png)

Selecting a note in the file tree renders its body as Markdown: headings scale with their
level without their `#` source markers, unordered lists render with bullets, GFM tables render
as real aligned cells honoring the `:---` / `--:` divider, fenced code
blocks go monospace on a tinted background, strikethrough is drawn, wiki links
(`[[Note|Label]]`) render as styled links, and media embeds (`![[map.png]]`,
`![alt](path)`) render the actual bitmap when the vault holds the file, keeping their alt
text as a distinct asset reference otherwise. Note embeds (`![[Other Note]]`) render the
target note's body inline, one level deep, and task-list checkboxes are clickable and write the
toggled marker back to the note file. Frontmatter renders as flat property rows above the body
(Title, Tags, Aliases); clicking a row edits it inline, Enter saves, and Esc cancels. The
frontmatter stays in the editor buffer when editing raw source. The drawer also carries the
note `#tag` filter, the selected note's outgoing links and embeds, its backlinks, unlinked
mentions (plain-text title/alias mentions that do not already link to the note), and a clickable
heading outline; clicking a link, backlink, mention, or outline heading navigates to that target. The note actions (Save, Delete, Search, Random, Bookmark,
Pin, Trash) sit in a bottom row under the document, and the bottom bar shows the character/line
count. Save/Delete/Search/Trash act on the selected note, Random opens a random visible note
(avoiding open notes), and Bookmark/Pin toggle user-specific workspace note state. This image is
seeded from a temporary notes directory, never the runtime vault:

```bash
scripts/capture-screenshot.sh notes-view.png --state notes
```

## Notes trash

![GPUI notes trash panel with deleted notes and table trash actions](screenshots/notes-trash.png)

The notes view's **Trash** button opens a trash panel listing soft-deleted notes and tables.
Entries can be restored, or permanently purged after an explicit confirmation dialog.

```bash
SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-gpui golden_screenshots_match_committed -- --nocapture
```

## Notes editor

![GPUI notes editor with a block cursor and selection](screenshots/notes-editing.png)

There is one notes surface (live preview): the body stays pretty-rendered except the
cursor/selection lines, which show raw source. Clicking any line puts the cursor there (that
line flips to source); clicking a pretty link follows it. Arrows, Home, and End move the
cursor; Shift extends the selection. The block cursor and selection background render inline,
Enter inserts a newline, and Ctrl+S saves, Ctrl+V pastes, Ctrl+A selects all, Ctrl+Z/Y undo
and redo. The status line marks unsaved drafts (`edited`). Seeded from the same
temporary vault as the notes view; the seeded notes carry a fixed `uid:` frontmatter line so
the capture is deterministic (the golden tests rely on it):

```bash
scripts/capture-screenshot.sh notes-editing.png --state notes-editing
```

## Notes quick switcher and full-text search

![GPUI quick switcher matching a note alias](screenshots/notes-quick-switch.png)

Ctrl+P (or the `Quick switch` button) opens the quick switcher. It fuzzy-matches note titles,
ids, and frontmatter aliases — here `falls` finds *Spring Trip* through its `Falls` alias —
with the note's aliases or tags as the second line. Up/Down moves the highlight, Enter opens the
note, and Esc closes the overlay.

![GPUI full-text search with body snippets](screenshots/notes-search.png)

Ctrl+F (or the `Find` button) searches note bodies and shows one row per matching note with the
matching line number and a snippet. Results are ranked by title; Enter or a click opens the note.

```bash
scripts/capture-screenshot.sh notes-quick-switch.png --state notes-quick-switch
scripts/capture-screenshot.sh notes-search.png --state notes-search
```

## GPUI column headings and editor

![GPUI column headings with schema](screenshots/gpui-column-headings.png)

Each GPUI heading shows the stored column name and compact effective type on one line, matching the
TUI grid. This image uses a temporary database seeded with two manual overrides (`Amount` /
`text (manual)` and `Active` / `bool (manual)`).

![GPUI column editor with type dropdown](screenshots/gpui-column-editor.png)

Clicking a heading opens the shared editor directly under the header row. It shows a compact
name field and a single type control: clicking the selected type expands the in-flow list of
every supported kind, and Save/Cancel commit or discard the change.

## GPUI settings tab

![GPUI settings tab with appearance, file picker, and storage](screenshots/gpui-settings.png)

Keyboard shortcuts panel (remappable bindings, scope toggle, capture, conflicts, reset):

![GPUI keyboard shortcuts panel](screenshots/gpui-keybindings.png)

The gear button in the Files drawer footer (or the ⚙ tab) opens the Settings page, mirroring
the Parallax settings tab: app header, Appearance (Auto/Light/Dark segmented control plus a
scrollable Theme picker — one row per shipped palette with an `Aa` preview swatch in the
candidate's own colors, Dark/Light tag, and a ✓ on the active theme), the shared
`files.file_picker` System/In-app choice, and the Storage paths (database, notes vault,
backends). The page scrolls when the window is short. Changes apply immediately and
persist to the global settings file; a workspace overlay still wins on the next load (see
[`settings.md`](settings.md)):

```bash
scripts/capture-screenshot.sh gpui-settings.png --state settings
```

## GPUI themes

![GPUI grid in the purple Rip and Tear theme](screenshots/gpui-theme-rip-and-tear.png)

Twenty-one palettes ship embedded (every Tokyo Night style, all Catppuccin flavors, Dracula,
One Dark, Gruvbox, Nord, Solarized, Rosé Pine, Night Owl, Burgundy and Monokai Pro
Ristretto — the reds — and Rip and Tear, the purple Shades of Purple palette). This
capture is the seeded grid with Rip and Tear active: deep violet surfaces, lavender text,
and the yellow accent on the selected cell. Pick a theme in Settings → Theme or via the
palette's Switch theme… command; the settings-file stems are listed in
[`settings.md`](settings.md):

```bash
scripts/capture-screenshot.sh gpui-theme-rip-and-tear.png --state theme-rip-and-tear
```

![GPUI grid in the Burgundy theme](screenshots/gpui-theme-burgundy.png)

Burgundy is the deep-wine entry (near-black maroon surfaces, crimson accent on the selected
cell); Monokai Pro Ristretto is its warm burgundy-brown named counterpart. Both ride the
same picker/dropdown previews as every other theme:

```bash
scripts/capture-screenshot.sh gpui-theme-burgundy.png --state theme-burgundy
```

![GPUI Switch theme dropdown with per-theme previews](screenshots/gpui-theme-picker.png)

The Switch theme… command's dropdown is the normal answer-selection UI every multi-step
flow uses, with a live preview on each theme row: an `Aa` chip in the candidate's own
background/foreground plus a dot in its accent color (visible even on the highlighted row,
and light themes like Tokyo Night Day carry their pale chip). The TUI renders the same
chips as truecolor spans and Parallax draws the same chip + dot rows (scrollable, since
twenty-one rows do not fit the phone panel); all three apply on Enter/tap and persist the
choice:

```bash
scripts/capture-screenshot.sh gpui-theme-picker.png --state theme-picker
```

## GPUI view sorting

![GPUI grid sorted ascending with the ▲ heading marker](screenshots/gpui-sort-ascending.png)

Clicking the `Item` heading (or pressing `o`) cycles the view's sort: ascending, descending, then
unsorted. The heading shows `▲`/`▼`, rows reorder for display only, and the stored row order is
untouched. This temporary database seeds a manual text column so the demo shows both rules: `2`
and `10` compare numerically, and `item2` sorts before `item10` in natural order.

![GPUI grid sorted descending with the ▼ heading marker](screenshots/gpui-sort-descending.png)

The second cycle sorts descending; blanks would still sort last in either direction.

## GPUI view filters

![GPUI column filter draft](screenshots/filter-draft.png)

Press `/` or `▽` beside a heading to open a column filter. The draft accepts case-insensitive
substring text, `=text` for exact match, or `*` for non-blank cells; Enter applies, Esc cancels,
and an empty draft clears that column's filter. The `▽` heading marker shows an active filter.

```bash
scripts/capture-screenshot.sh filter-draft.png --state filter-draft
```

## GPUI find and replace

![GPUI replace bar](screenshots/gpui-replace-bar.png)

Press `Ctrl+H` in the grid (or run Replace from the command palette) to open the replace bar.
Enter a query and replacement; `Enter`/Find next selects a match, `Tab` switches fields, and
Replace applies to the current match (Replace all applies across the current table or workspace
scope). The bar shows live match count/status and replace actions are undoable.

## Formulas

![GPUI grid with formula results](screenshots/formulas.png)

A cell draft starting with `=` is a formula: here `B1` holds `=SUM(A1:A4)` and displays `100`,
and `B2` holds `=A1*2+5` and displays `25`. Editing a formula cell reopens its raw text, commits
recalculate every dependent in dependency order, and the stored cell keeps the formula text (the
displayed result is recomputed on load).

```bash
scripts/capture-screenshot.sh formulas.png --state formula
```

## Command palette

![GPUI command palette filtered to the CSV commands](screenshots/gpui-command-palette.png)

`:` in the grid (or the Rising Bars button in the bottom bar, from any tab) opens the shared
command palette as a bottom sheet over the content: ranked rows first, the query field at the
bottom. Typing fuzzy-filters the registry by command label (here `csv` leaves Import CSV and
Export CSV), Up/Down moves the highlight, Enter runs the selected command, and Esc closes it.
The palette is the same `Command` registry the TUI and the CLI use; every row is also clickable.
With an empty query, pinned (☆/★ per-row toggle) then recently-run commands lead, using the
same shared ordering as Parallax.

![TUI command palette over the spreadsheet](screenshots/tui-command-palette.png)

The terminal renders the same palette over the grid, with the query line, the ranked entries,
and the key hint. Captured from the real TUI in tmux:

```bash
scripts/capture-screenshot.sh gpui-command-palette.png --state command-palette
scripts/capture-tui-screenshot.sh tui-command-palette.png --state commands
```

## Keyboard shortcuts

![GPUI keyboard shortcuts reference in the command palette](screenshots/gpui-keyboard-shortcuts.png)

`?` in the grid (or the **Keyboard shortcuts** command palette entry) opens the same command
palette in a shortcuts view: keybindings generated from the active keymap (grid/notes/fixed keys,
so it reflects rebinds and vim mode) followed by command-registry actions that have no direct
binding (shown as `(palette)`). Typing filters by action, scope, or chord; Up/Down scrolls;
Esc closes.

```bash
scripts/capture-screenshot.sh gpui-keyboard-shortcuts.png --state keyboard-shortcuts
```

## Terminal UI

![Sheetah TUI with the workspace tree and edited cells](screenshots/tui.png)

The terminal frontend shows the shared workspace tree (`local` backend with `Sheet1` and
`Budget`), with `Sheet1` active and two edited cells (`42` and `hello`). The status line, grid
selection, and key help line are all part of the TUI; the screenshot is generated from a fresh
temporary database, not the runtime `sheetah.sqlite`.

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

## CSV import and export

![GPUI CSV import path prompt](screenshots/csv-path-prompt.png)

`i` / Import CSV opens an import path prompt; `w` / Export CSV opens an export prompt. The screenshot
shows an import for `leads.csv` above the sheet's toolbar. Type the path, press Enter to run it, or
Esc to cancel. With the default `files.file_picker = "system"` setting the OS file dialog opens
instead and this typed prompt is the fallback; with `"in-app"` the typed prompt is the surface
(GPUI has no filesystem browser of its own — see `docs/settings.md`). CSV import creates a new
table named after the file stem; export writes the active table as RFC 4180 CSV.

```bash
scripts/capture-screenshot.sh csv-path-prompt.png --state csv-path-prompt
```

## Original spreadsheet MVP

![Single-table spreadsheet MVP](screenshots/mvp.png)

This is the UI from PR #19: one editable 4x4 grid with cell editing and window controls.

## Parallax Android screenshots

`sheetah-parallax/docs/screenshots/` holds on-device captures of the Android shell
(`dev.sheetah.parallax`): the notes editor and Markdown preview (including
`notes-links-dark.png`: tappable inline links plus Links/Backlinks sections, captured on the
Pixel_7 emulator against vault notes seeded for the capture), the spreadsheet grid, the vault
tree, table rename and the column editor. The app follows the OS light/dark setting, so the
committed captures are in dark mode at 1080x2400 (Pixel 6 / Pixel_7 emulator), regenerated
2026-12-12. The old delete-confirmation capture was removed: deletion is one-click with no
confirmation panel.

Regenerate every shot with the capture script (builds the APK, installs it on an
emulator — `$ANDROID_SERIAL`, default `emulator-5554`, starting Pixel_7 headless via the
`android` CLI when none answers — then captures each state):

```bash
scripts/capture-parallax-screenshot.sh                      # all shots
scripts/capture-parallax-screenshot.sh <out-dir> sheet palette   # subset
```

Each state wipes app data first (fresh seed: inbox/ideas/guide + Sheet1), writes a
one-shot `screenshot-state` file into the app's workspace dir, launches, and screencaps;
the app applies the state at startup (see `apply_screenshot_state` in
`sheetah-parallax/src/lib.rs`) and consumes the file, so normal launches are unaffected.
States: `notes`, `notes-guide`, `sheet`, `files`, `palette`, `settings`, `column-editor`,
`rename`, `renamed`, `theme-picker` (the Switch theme… dropdown with its per-theme
preview chips).

## Marketing use-case captures

The Pages site's [use-case pages](../site/use-cases/index.md) show two
seeded screenshots each: the table half in the GPUI grid and the notebook
half in the notes view. They are not gallery entries and not CI goldens —
the point is realistic sample data, so the fixture lives with the page.

The fixtures and captures are regenerated together:

```bash
scripts/capture-use-case-shots.sh            # all eight workflows
scripts/capture-use-case-shots.sh --only research
```

For each slug under `site/use-cases/<slug>/`, the script imports the
starter CSV into a throwaway workspace, copies the matching `notes/*.md`
vault in, and renders two GPUI states into `site/images/use-cases/`.
`SHEETAH_SCREENSHOT_NOTES_ROOT` points the harness at that vault,
`SHEETAH_SCREENSHOT_NOTE` selects the note to open, and
`SHEETAH_SCREENSHOT_WIDTH` / `SHEETAH_SCREENSHOT_HEIGHT` set the client
size (1360x800 here, so the pair crops well in cards). The note title must
match the fixture's frontmatter `title:`. Unlike the docs harness, the
capture script keeps its fixture roots; each capture uses an isolated
`XDG_CONFIG_HOME`, so a real `active_workspace` cannot leak in.

The pages embed these PNGs at ~520px CSS width, so the script downscales
the 2720x1600 render to 1096x644 (2x the largest slot) before committing
them — a ~58% byte cut for identical visible sharpness.

The PNGs live under `site/images/` rather than `docs/screenshots/`, so the
gallery manifest does not need entries for them. Each run also writes a
1200x630 JPEG `og:` card per use case (the table shot, top-cropped from
the full-res render, before the downscale) to
`site/images/og/<slug>.jpg`; `build-site.py` picks that up as the page's
social preview. Refresh the page captions by eye when the data changes,
then rebuild the site with `python3 scripts/build-site.py`.

## Golden tests (CI)

The committed GPUI PNGs in this directory are goldens. The test
`golden_screenshots_match_committed` in `sheetah-gpui/src/main.rs` re-renders every
documented state headlessly (the same `render_screenshot_state` helper the capture script
uses) and compares each render against its committed PNG. The comparison tolerates
cross-machine font/antialiasing variance (a few percent of pixels differing slightly,
spread over every text run — font versions differ between machines) but fails on
concentrated drift: over 6% of pixels differing by more than 8 per channel overall, or
a tile of an 8×6 grid where many pixels changed a lot (over 15% differing with mean
channel diff over 32), which is the signature of a moved control or relayout. The test
is env-gated (`SHEETAH_GOLDEN_SCREENSHOTS=1`,
like the capture harness, because rendering needs a headless GPU adapter); CI sets it in the
`Golden screenshots` step in `.github/workflows/rust.yml` (with Mesa's lavapipe software
Vulkan driver installed for GPU-less runners), so a UI change whose screenshots were not
regenerated fails the build.

To check locally:

```bash
SHEETAH_GOLDEN_SCREENSHOTS=1 cargo test -p sheetah-gpui --locked golden_screenshots_match_committed -- --nocapture
rm -f sheetah-gpui/sheetah/sheetah.sqlite
```

To regenerate the goldens after an intentional UI change, run the same command with
`SHEETAH_UPDATE_GOLDENS=1` and commit the rewritten PNGs in the same change:

```bash
SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-gpui --locked golden_screenshots_match_committed -- --nocapture
rm -f sheetah-gpui/sheetah/sheetah.sqlite
```

The golden set covers every state above plus the column pair (seeded exactly like
`capture-gpui-column-shots.sh`). Parallax captures are not golden-tested: they are manual
emulator screenshots (see below), so the Android side is kept honest by review and by the
shell spec's seam tests in `docs/parallax_shell_spec.md`.

After regenerating goldens, refresh the showcase with
`python3 scripts/build-gallery.py` and commit `docs/gallery.md` /
`docs/gallery.html` too. The generator's `--check` mode (run in CI next to
the link check) fails if a committed PNG is missing from the gallery
manifest, if the golden test checks a file the manifest does not flag as a
golden, or if the generated gallery files are stale.

## Regenerating a screenshot

The capture harness is an opt-in test named `capture_screenshot_when_requested` in
`sheetah-gpui/src/main.rs`. It does nothing unless `SHEETAH_SCREENSHOT_DIR` is set, so it is safe to
leave in the normal test suite. In other words, it writes files only when that variable is set: if
you export it globally, an ordinary `cargo test` will capture screenshots and touch the cargo-test
database at `sheetah-gpui/sheetah/sheetah.sqlite`.

From the workspace root, run the helper script:

```bash
scripts/capture-screenshot.sh multi-table.png
```

That writes `docs/screenshots/multi-table.png`. With no arguments it writes
`docs/screenshots/sheetah.png`; an optional second argument changes the output directory. Pass
`--keep-db` to preserve an existing database and `--state` to render a prepared UI state:
`editor` opens the column editor, `notes` switches to the notes view with a seeded temporary
vault, `notes-editing` opens the notes editor with a cursor and selection, and
`notes-quick-switch` / `notes-search` open the find overlays, `settings` opens the Settings
tab, `theme-rip-and-tear` renders the grid in the Rip and Tear palette, `theme-burgundy`
renders it in Burgundy, `theme-picker`
opens the Switch theme… dropdown with its preview chips, and `formula` seeds input cells plus `=SUM(A1:A4)` / `=A1*2+5` formula cells:

```bash
scripts/capture-screenshot.sh custom.png /tmp/screenshots --keep-db --state editor
scripts/capture-screenshot.sh notes-view.png --state notes
scripts/capture-screenshot.sh notes-editing.png --state notes-editing
scripts/capture-screenshot.sh notes-quick-switch.png --state notes-quick-switch
scripts/capture-screenshot.sh notes-search.png --state notes-search
```

`--keep-db` preserves the cargo-test DB at `sheetah-gpui/sheetah/sheetah.sqlite`, not the runtime DB at
workspace-root `sheetah.sqlite`; see [`current_state.md`](current_state.md) for the path split.

Under the hood, the script deletes `sheetah-gpui/sheetah/sheetah.sqlite` (unless `--keep-db` is passed) so
the app seeds a fresh `Sheet1` 4x4 grid, sets `SHEETAH_SCREENSHOT_DIR` and
`SHEETAH_SCREENSHOT_NAME`, and runs the opt-in test. Those two variables enable capture and choose
the output path; the test is a no-op without `SHEETAH_SCREENSHOT_DIR`.

The harness uses `HeadlessAppContext` with the platform headless renderer, loads the app fonts,
opens a 900x560 client-decorated window, waits for startup to finish, then calls
`capture_screenshot` and saves the PNG. At 2x scaling the output is 1800x1120. Because the test runs
in `sheetah-gpui/`, the database it creates is `sheetah-gpui/sheetah/sheetah.sqlite`.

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
`scripts/render-tui-pane.py` (which understands truecolor `38;2`/`48;2` sequences, so the
TUI's shared-palette colours render as-is). It uses a temporary working directory, so it never
touches the runtime `sheetah.sqlite`; an optional second argument changes the output directory.
The script isolates global settings (`XDG_CONFIG_HOME`) and pins the workspace
(`SHEETAH_WORKSPACE_DIR`) to its temp dir: without that, an `active_workspace` recorded in
the developer's global settings silently points the app at their real workspace and tables
leak into the demo state. Keys are paced one batch at a time (the rename commit is async),
and column B is set to text via the column editor before typing `hello`, since the default
i32 type now rejects non-numeric drafts.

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
