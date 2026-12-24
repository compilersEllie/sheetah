#!/usr/bin/env python3
"""Build the Sheetah screenshot gallery from a single manifest.

Outputs (committed, generated — do not edit by hand):
  docs/gallery.md    GitHub-rendered gallery, grouped by surface.
  docs/gallery.html  Standalone page (inline CSS/JS, relative image paths);
                     open it directly or serve the repo root statically.

The manifest below is the source of truth. Every PNG under
docs/screenshots/ and sheetah-parallax/docs/screenshots/ must appear in it
(as an entry ``file`` or an ``alias``), and every file the GPUI golden test
(`golden_screenshots_match_committed` in sheetah-gpui/src/main.rs) checks
must be flagged ``golden: true``. ``--check`` enforces both, plus that the
committed outputs match a fresh regeneration, so a new golden or capture
cannot silently miss the gallery. CI runs --check next to check_links.py.

Usage:
  python3 scripts/build-gallery.py           # regenerate both outputs
  python3 scripts/build-gallery.py --check   # verify coverage + freshness

Captions are plain text (no Markdown formatting) so the same strings render
in both outputs. Keep each caption to what the image actually shows and how
a user reaches that state; link the deep-dive text in docs/screenshots.md
via ``detail`` instead of duplicating it here.
"""

import html
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MD_OUT = ROOT / "docs" / "gallery.md"
HTML_OUT = ROOT / "docs" / "gallery.html"
GOLDEN_TEST_SRC = ROOT / "sheetah-gpui" / "src" / "main.rs"
SCREENSHOT_DIRS = [
    ROOT / "docs" / "screenshots",
    ROOT / "sheetah-parallax" / "docs" / "screenshots",
]

# surface key -> (section title, filter label, section blurb)
SURFACES = {
    "desktop": (
        "Desktop app, screen by screen",
        "Desktop (verified)",
        "The desktop app in the order a new user meets it. Every image here "
        "is re-rendered straight from the app on every change, and the "
        "build fails if one of these screens stops matching, so what you "
        "see is what ships.",
    ),
    "terminal": (
        "Terminal app",
        "Terminal",
        "The same model and commands in a tmux pane: workspace tree, grid, "
        "validation, column editor, sorting, and the shared command "
        "palette, captured by hand from a live `sheetah-tui` session.",
    ),
    "android": (
        "Android app (experimental)",
        "Android",
        "The touch app on the Pixel_7 emulator (1080x2400, dark mode), one "
        "`screenshot-state` per capture. These are captured by hand, so "
        "treat them as early previews; docs/screenshots.md has the "
        "recipe.",
    ),
    "legacy": (
        "Where it started",
        "Legacy",
        "Historical captures kept for provenance, not current UI.",
    ),
}

CAPABILITIES = [
    "Workspace, tables & views",
    "Typed columns & schema",
    "Sorting & filtering",
    "Formulas & CSV",
    "Command palette",
    "Validation & editing safety",
    "Notes & PKM",
    "Note search & switching",
    "Settings & storage",
]

# Each entry: file (repo-relative), title, surface, capability, caption,
# trigger (how a user reaches the state), detail (deep-dive link, relative
# to docs/), golden + state for GPUI goldens (the ScreenshotState name and
# the --state value the capture harness uses), alias for a second committed
# filename rendering the identical image.
ENTRIES = [
    # --- Desktop (GPUI goldens) -------------------------------------------
    {
        "file": "docs/screenshots/multi-table.png",
        "alias": "docs/screenshots/backend-tree-tags-gpui.png",
        "title": "Spreadsheet workspace",
        "surface": "desktop",
        "capability": "Workspace, tables & views",
        "golden": True,
        "state": "Default view",
        "caption": (
            "The desktop app at rest: Files drawer with the local database, "
            "Sheet1 and its default view (with new-view/rename/delete), "
            "table-tag and note-tag searches, and the grid with typed "
            "headings, inverted A1 selection, structural commands "
            "(Row / Column / Save icon buttons, insert/delete/move, Import/Export "
            "CSV), the A1 navigation pad, and the bottom bar with the new "
            "note, new table, and command-palette buttons."
        ),
        "trigger": "Launch the desktop app (cargo run -p sheetah-gpui) and open a table tab.",
        "detail": "screenshots.md#current-ui",
    },
    {
        "file": "docs/screenshots/gpui-column-headings.png",
        "title": "Typed headings: inferred and manual schema",
        "surface": "desktop",
        "capability": "Typed columns & schema",
        "golden": True,
        "state": "Default view, typed columns",
        "caption": (
            "Each heading shows the stored column name and its effective "
            "type. Amount (text, manual) and Active (bool, manual) are "
            "demo manual overrides pinned beside the inferred i32 "
            "columns C and D, so a column keeps its kind regardless of "
            "what gets typed into it."
        ),
        "trigger": "Inspect any grid's heading row; click a heading to change its schema.",
        "detail": "screenshots.md#gpui-column-headings-and-editor",
    },
    {
        "file": "docs/screenshots/gpui-column-editor.png",
        "title": "Column editor",
        "surface": "desktop",
        "capability": "Typed columns & schema",
        "golden": True,
        "state": "Column editor",
        "caption": (
            "Clicking a heading opens the shared column editor under the "
            "header row: a name field (Amount) and one type control whose "
            "expanded list offers Text, Bool, Number (I8 through F64), "
            "Date, and Note. Save commits, Cancel discards."
        ),
        "trigger": "Click a column heading (the pencil affordance on the selected column).",
        "detail": "screenshots.md#gpui-column-headings-and-editor",
    },
    {
        "file": "docs/screenshots/gpui-sort-ascending.png",
        "title": "View sort ascending",
        "surface": "desktop",
        "capability": "Sorting & filtering",
        "golden": True,
        "state": "Sorted ascending",
        "caption": (
            "Clicking the Item heading (or pressing o) cycles the view "
            "sort: ascending, descending, then off. The up-triangle marks "
            "the heading, rows reorder for display only, and comparison "
            "is numeric- and natural-aware: 2 before 10, item2 before "
            "item10. Blanks sort last in both directions."
        ),
        "trigger": "Click a column heading to sort, or press o in the grid.",
        "detail": "screenshots.md#gpui-view-sorting",
    },
    {
        "file": "docs/screenshots/gpui-sort-descending.png",
        "title": "View sort descending",
        "surface": "desktop",
        "capability": "Sorting & filtering",
        "golden": True,
        "state": "Sorted descending",
        "caption": (
            "The second sort cycle reverses the order (down-triangle in "
            "the heading) without touching the stored row order."
        ),
        "trigger": "Click the sorted heading again, or press o a second time.",
        "detail": "screenshots.md#gpui-view-sorting",
    },
    {
        "file": "docs/screenshots/filter-draft.png",
        "title": "Column filter draft",
        "surface": "desktop",
        "capability": "Sorting & filtering",
        "golden": True,
        "state": "Filter draft",
        "caption": (
            "Pressing / (or the subset button beside a heading) opens a "
            "per-column filter draft: plain text is a case-insensitive "
            "substring, =text is an exact match (here =0 on column A), "
            "and * matches non-blank cells. Enter applies, Esc cancels, "
            "an empty draft clears; the subset marker shows an active "
            "filter."
        ),
        "trigger": "Press / in the grid, or click the subset button beside a heading.",
        "detail": "screenshots.md#gpui-view-filters",
    },
    {
        "file": "docs/screenshots/gpui-replace-bar.png",
        "title": "Find and replace bar",
        "surface": "desktop",
        "capability": "Sorting & filtering",
        "golden": True,
        "state": "Replace bar",
        "caption": (
            "Ctrl+H opens the replace bar: a query, a replacement, and "
            "live match count. Enter finds the next match, Tab switches "
            "fields, and Replace applies to the current match (or "
            "Replace all across the current table / workspace scope). "
            "Replace actions are undoable."
        ),
        "trigger": "Press Ctrl+H in the grid, or run the replace command from the palette.",
        "detail": "screenshots.md#gpui-find-and-replace",
    },
    {
        "file": "docs/screenshots/formulas.png",
        "title": "Formulas",
        "surface": "desktop",
        "capability": "Formulas & CSV",
        "golden": True,
        "state": "Formulas",
        "caption": (
            "A cell draft starting with = is a formula: B1 holds "
            "=SUM(A1:A4) over 10/20/30/40 and displays 100, B2 holds "
            "=A1*2+5 and displays 25. The stored cell keeps the formula "
            "text; results recompute in dependency order on commit and "
            "load. Supported: arithmetic, cell references, and SUM, AVG, "
            "MIN, MAX, COUNT."
        ),
        "trigger": "Type =SUM(A1:A4) into any cell and press Enter.",
        "detail": "screenshots.md#formulas",
    },
    {
        "file": "docs/screenshots/csv-path-prompt.png",
        "title": "CSV import prompt",
        "surface": "desktop",
        "capability": "Formulas & CSV",
        "golden": True,
        "state": "CSV import prompt",
        "caption": (
            "Import CSV opens a path prompt above the sheet's toolbar "
            "(leads.csv here); Enter runs it, Esc cancels. With the "
            "default system file-picker setting the OS dialog opens "
            "instead and this typed prompt is the fallback; import "
            "creates a table named after the file stem, export writes "
            "RFC 4180 CSV."
        ),
        "trigger": "Press i, or use Import CSV / Export CSV in the toolbar or palette.",
        "detail": "screenshots.md#csv-import-and-export",
    },
    {
        "file": "docs/screenshots/gpui-command-palette.png",
        "title": "Command palette",
        "surface": "desktop",
        "capability": "Command palette",
        "golden": True,
        "state": "Command palette",
        "caption": (
            "Pressing : in the grid (or the Rising Bars button, from any "
            "tab) opens the shared command palette as a bottom sheet: "
            "fuzzy-filtered ranked rows (csv leaves Import CSV and "
            "Export CSV) above the query field. Up/Down chooses, Enter "
            "runs, Esc closes; the star toggles a pin, and pinned then "
            "recently-run commands lead when the query is empty. It is "
            "the same command list behind the terminal app, the CLI, "
            "and the Android app."
        ),
        "trigger": "Press : in the grid, or click the Rising Bars commands button.",
        "detail": "screenshots.md#command-palette",
    },
    {
        "file": "docs/screenshots/gpui-keyboard-shortcuts.png",
        "title": "Keyboard shortcuts",
        "surface": "desktop",
        "capability": "Command palette",
        "golden": True,
        "state": "Keyboard shortcuts",
        "caption": (
            "The command palette can show a keyboard-shortcut reference "
            "generated from the active keymap: remappable grid/notes "
            "bindings, fixed navigation/editing keys, and unbound "
            "command-registry actions (listed under mapped ones). "
            "Typing filters by action, scope, or chord; Up/Down scrolls; "
            "Esc closes."
        ),
        "trigger": "Press ? in the grid, or run Keyboard shortcuts from the command palette.",
        "detail": "screenshots.md#keyboard-shortcuts",
    },
    {
        "file": "docs/screenshots/notes-view.png",
        "title": "Notes: rendered Markdown and PKM links",
        "surface": "desktop",
        "capability": "Notes & PKM",
        "golden": True,
        "state": "Notes",
        "caption": (
            "Selecting a note renders frontmatter as editable property "
            "rows (Title, Tags, Aliases) above live-preview Markdown: "
            "scaled headings, a styled wiki link, strikethrough, "
            "clickable task checkboxes, an aligned GFM table, a rendered "
            "media embed, and a one-level note transclusion. The drawer "
            "carries the note list, its outgoing links, and its "
            "backlinks; Save, Delete, Search, Random, Bookmark, Pin, and "
            "Trash actions sit under the document."
        ),
        "trigger": "Select a note in the Files drawer (or create one with the bottom-bar button).",
        "detail": "screenshots.md#notes-view",
    },
    {
        "file": "docs/screenshots/notes-trash.png",
        "title": "Notes: trash (restore or purge)",
        "surface": "desktop",
        "capability": "Notes & PKM",
        "golden": True,
        "state": "NotesTrash",
        "caption": (
            "The Trash panel lists soft-deleted notes and tables. "
            "Entries can be restored, or permanently purged after an "
            "explicit confirmation dialog."
        ),
        "trigger": "Open a note and click Trash.",
        "detail": "screenshots.md#notes-trash",
    },
    {
        "file": "docs/screenshots/notes-editing.png",
        "title": "Notes editor: live preview with cursor",
        "surface": "desktop",
        "capability": "Notes & PKM",
        "golden": True,
        "state": "Notes editing",
        "caption": (
            "There is one notes surface: the body stays pretty-rendered "
            "except the cursor/selection lines, which show raw source. "
            "This draft line (double-check the tent seams) carries the "
            "selection while the rest renders normally, and the status "
            "line marks it edited. Arrows, Home, and End move; Shift "
            "extends; Enter inserts a newline; Ctrl+S saves, Ctrl+V "
            "pastes, Ctrl+A selects all, Ctrl+Z/Y undo and redo."
        ),
        "trigger": "Click any line of an open note, then type or extend the selection with Shift.",
        "detail": "screenshots.md#notes-editor",
    },
    {
        "file": "docs/screenshots/notes-quick-switch.png",
        "title": "Notes quick switcher",
        "surface": "desktop",
        "capability": "Note search & switching",
        "golden": True,
        "state": "Notes quick switch",
        "caption": (
            "Ctrl+P (or the Quick switch button) fuzzy-matches note "
            "titles, ids, frontmatter aliases, and tags over the note: "
            "falls finds Spring Trip through its Falls alias, with a "
            "body snippet as the second line. Up/Down moves, Enter "
            "opens, Esc closes."
        ),
        "trigger": "Press Ctrl+P in a note, or click Quick switch.",
        "detail": "screenshots.md#notes-quick-switcher-and-full-text-search",
    },
    {
        "file": "docs/screenshots/notes-search.png",
        "title": "Full-text note search",
        "surface": "desktop",
        "capability": "Note search & switching",
        "golden": True,
        "state": "Notes search",
        "caption": (
            "Ctrl+F (or the Find button) searches note bodies through "
            "the same overlay: tent lands on line 7 of Spring Trip "
            "(the Checklist), one row per matching note with line "
            "number and snippet, ranked by title. Enter or a click "
            "opens the note."
        ),
        "trigger": "Press Ctrl+F in a note, or click Find.",
        "detail": "screenshots.md#notes-quick-switcher-and-full-text-search",
    },
    {
        "file": "docs/screenshots/gpui-settings.png",
        "title": "Settings tab",
        "surface": "desktop",
        "capability": "Settings & storage",
        "golden": True,
        "state": "Settings",
        "caption": (
            "The gear in the Files drawer (or the Settings tab) opens "
            "Appearance (Auto/Light/Dark, plus a scrollable Theme "
            "picker with an Aa swatch per palette — Tokyo Night "
            "active here; the page scrolls), the shared "
            "files.file_picker System/In-app choice, and the Storage "
            "paths for the database, the notes vault, and extra databases. "
            "Changes apply immediately and persist globally; a "
            "workspace overlay still wins on the next load."
        ),
        "trigger": "Click the gear in the Files drawer footer, or the Settings tab.",
        "detail": "screenshots.md#gpui-settings-tab",
    },
    {
        "file": "docs/screenshots/gpui-keybindings.png",
        "title": "Keyboard shortcuts panel",
        "surface": "desktop",
        "capability": "Settings & storage",
        "golden": True,
        "state": "Keyboard shortcuts panel",
        "caption": (
            "The frontend-owned Keyboard Shortcuts panel (opened from "
            "Settings or the command palette) lists remappable "
            "bindings only. It supports lookup/filter, press-to-record "
            "capture, conflict display, per-binding reset, and a "
            "Global/Workspace scope toggle (default Global)."
        ),
        "trigger": "Click Open panel… in Settings, or run the Keyboard shortcuts command.",
        "detail": "screenshots.md#gpui-settings-tab",
    },
    {
        "file": "docs/screenshots/gpui-theme-rip-and-tear.png",
        "title": "Rip and Tear theme",
        "surface": "desktop",
        "capability": "Settings & storage",
        "golden": True,
        "state": "Theme: Rip and Tear",
        "caption": (
            "The demo grid rendered in Rip and Tear, the purple "
            "Shades of Purple palette (deep violet surfaces, lavender "
            "text, yellow accent on the selected cell). One of "
            "twenty-one shipped themes — every Tokyo Night style, all "
            "Catppuccin flavors, Dracula, One Dark, Gruvbox, Nord, "
            "Solarized, Rosé Pine, Night Owl, Burgundy, and Monokai "
            "Pro Ristretto — picked from Settings → Theme or the "
            "Switch theme… command."
        ),
        "trigger": "Settings → Theme → Rip and Tear, or : → Switch theme….",
        "detail": "screenshots.md#gpui-themes",
    },
    {
        "file": "docs/screenshots/gpui-theme-burgundy.png",
        "title": "Burgundy theme",
        "surface": "desktop",
        "capability": "Settings & storage",
        "golden": True,
        "state": "Theme: Burgundy",
        "caption": (
            "The demo grid rendered in Burgundy, the deep-wine "
            "entry: near-black maroon surfaces, pale rose text, and "
            "a crimson accent filling the selected cell. Monokai "
            "Pro Ristretto ships alongside it as the warm "
            "burgundy-brown named palette."
        ),
        "trigger": "Settings → Theme → Burgundy, or : → Switch theme….",
        "detail": "screenshots.md#gpui-themes",
    },
    {
        "file": "docs/screenshots/gpui-theme-picker.png",
        "title": "Theme picker dropdown",
        "surface": "desktop",
        "capability": "Settings & storage",
        "golden": True,
        "state": "Theme picker",
        "caption": (
            "The Switch theme… command opens the shared answer-"
            "selection dropdown with a live preview per row: an Aa "
            "chip in the candidate's own colors plus a dot in its "
            "accent (Tokyo Night Storm's blue, Catppuccin Mocha's "
            "yellow), Light themes included. The same previews ride "
            "the normal step rows in the terminal and Android apps; "
            "type to filter, Enter applies."
        ),
        "trigger": "Press : in the grid, run Switch theme…, or use the Commands button's palette.",
        "detail": "screenshots.md#gpui-themes",
    },
    # --- Terminal (manual tmux captures) ----------------------------------
    {
        "file": "docs/screenshots/tui.png",
        "title": "Terminal workspace and grid",
        "surface": "terminal",
        "capability": "Workspace, tables & views",
        "caption": (
            "The terminal frontend over the shared workspace tree: the "
            "local database with Sheet1 active and Budget beside it, "
            "Sheet1's grid with two edited cells (42, and hello in the "
            "manual-text column B), a saved status line, and the key "
            "help footer (arrows move, Enter edits, e edits the column, "
            "o sorts, / filters, : opens commands)."
        ),
        "trigger": "cargo run -p sheetah-tui, then move with the arrow keys and press Enter to edit.",
        "detail": "screenshots.md#terminal-ui",
    },
    {
        "file": "docs/screenshots/backend-tree-tags-tui.png",
        "title": "Files and databases in the terminal",
        "surface": "terminal",
        "capability": "Settings & storage",
        "caption": (
            "An earlier terminal capture of the Tables pane expanded "
            "over the local (SQLite) database: Budget above the active "
            "Sheet1, with the grid's invalid hello draft still open in "
            "the i32 column B. Adding, switching, and removing databases "
            "all happen from the command palette; this capture predates "
            "the current terminal palette, which the shots above and "
            "below show."
        ),
        "trigger": "Manage databases from the command palette in the terminal app.",
        "detail": "screenshots.md#terminal-ui",
    },
    {
        "file": "docs/screenshots/tui-command-palette.png",
        "title": "Command palette in the terminal",
        "surface": "terminal",
        "capability": "Command palette",
        "caption": (
            "The same shared palette over the terminal grid: typing csv "
            "fuzzy-filters the registry to Import CSV and Export CSV, "
            "with the key hint (arrows choose, Enter runs, Esc closes) "
            "in the panel."
        ),
        "trigger": "Press : in the terminal grid.",
        "detail": "screenshots.md#command-palette",
    },
    {
        "file": "docs/screenshots/tui-invalid-draft.png",
        "title": "Invalid drafts stay editable",
        "surface": "terminal",
        "capability": "Validation & editing safety",
        "caption": (
            "Typing hello into an i32 cell keeps the draft in place "
            "with an error status (Invalid number value) instead of "
            "committing garbage: correct it and press Enter, or press "
            "Esc to restore the saved value."
        ),
        "trigger": "Edit a numeric cell and type non-numeric text.",
        "detail": "screenshots.md#invalid-draft-column-headings-and-column-editor",
    },
    {
        "file": "docs/screenshots/tui-column-editor.png",
        "title": "Column editor in the terminal",
        "surface": "terminal",
        "capability": "Typed columns & schema",
        "caption": (
            "Pressing e opens the shared column editor as a keyboard "
            "panel: the name field (here renaming column A to Amount) "
            "plus the full type list from Text and Bool through the "
            "numeric widths to Date and Note. Up/Down chooses the "
            "type, Enter saves, Esc cancels."
        ),
        "trigger": "Select a column and press e.",
        "detail": "screenshots.md#invalid-draft-column-headings-and-column-editor",
    },
    {
        "file": "docs/screenshots/tui-schema.png",
        "title": "Manual schema in the terminal",
        "surface": "terminal",
        "capability": "Typed columns & schema",
        "caption": (
            "Terminal headings carry the same kind-and-source labels as the "
            "desktop: Amount reads text (manual) and Active reads "
            "bool (manual), with false values in the bool column, "
            "beside inferred i32 columns."
        ),
        "trigger": "Set a column type from the column editor, then look at its heading.",
        "detail": "screenshots.md#invalid-draft-column-headings-and-column-editor",
    },
    {
        "file": "docs/screenshots/tui-sort.png",
        "title": "View sort ascending in the terminal",
        "surface": "terminal",
        "capability": "Sorting & filtering",
        "caption": (
            "Pressing o cycles the selected column's view sort. "
            "Seeded 10, 2, 100, 33, the ascending shot reads 2, 10, "
            "33, 100 under an up-triangle heading, proving numbers "
            "compare numerically; the stored order is untouched."
        ),
        "trigger": "Select a column and press o.",
        "detail": "screenshots.md#terminal-view-sorting",
    },
    {
        "file": "docs/screenshots/tui-sort-desc.png",
        "title": "View sort descending in the terminal",
        "surface": "terminal",
        "capability": "Sorting & filtering",
        "caption": (
            "Pressing o again sorts descending (100, 33, 10, 2); "
            "blanks stay last in both directions."
        ),
        "trigger": "Press o a second time on the sorted column.",
        "detail": "screenshots.md#terminal-view-sorting",
    },
    # --- Android (Parallax emulator captures) -----------------------------
    {
        "file": "sheetah-parallax/docs/screenshots/files-tree-dark.png",
        "title": "Files tree on Android",
        "surface": "android",
        "capability": "Workspace, tables & views",
        "caption": (
            "The Files drawer on the touch app: a notes folder "
            "(guide.md, ideas.md, inbox.md) and a sheets folder "
            "(Sheet1.csv) under the Rising Bars header, with folder "
            "import/export and the Settings gear in the footer."
        ),
        "trigger": "Tap the hamburger button in the bottom bar.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/sheet-dark.png",
        "title": "Spreadsheet grid on Android",
        "surface": "android",
        "capability": "Workspace, tables & views",
        "caption": (
            "The sheet tab at rest: document tabs (inbox, Sheet1), the "
            "tap-to-select grid, + Row / + Column buttons, the A1 "
            "arrow pad for touch navigation, and the cell field that "
            "autosaves the selected cell as you type."
        ),
        "trigger": "Open the app and tap the Sheet1 tab.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/notes-dark.png",
        "title": "Note editor on Android",
        "surface": "android",
        "capability": "Notes & PKM",
        "caption": (
            "The demo inbox note in the editor: frontmatter uid "
            "lines raw at the top, then the rendered Inbox list "
            "(Buy milk, Fix the build, Reply to Ellie), with the "
            "character/line count in the bottom bar."
        ),
        "trigger": "Tap the inbox note tab.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/notes-guide-dark.png",
        "title": "Rendered guide note on Android",
        "surface": "android",
        "capability": "Notes & PKM",
        "caption": (
            "The demo Sheetah guide note rendered on device: "
            "headings, bullets for moving around (cell field autosave, "
            "arrow pad, tap a heading to edit its schema), and the "
            "Storage section's table starting below the fold."
        ),
        "trigger": "Open the guide note from the Files tree.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/notes-links-dark.png",
        "title": "Tappable links and backlinks on Android",
        "surface": "android",
        "capability": "Notes & PKM",
        "caption": (
            "The alpha note on Android: inline links (Beta, Gamma) "
            "are tappable in place, and the Links and Backlinks "
            "sections below the body follow the same graph (beta and "
            "gamma out, Gamma back)."
        ),
        "trigger": "Open a note that links to other notes; tap a link or a Links row.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/palette-dark.png",
        "title": "Command palette on Android",
        "surface": "android",
        "capability": "Command palette",
        "caption": (
            "The palette button (Rising Bars) opens the shared command "
            "list over the grid on the touch app: New table, New "
            "named table, Rename/Delete table, Import/Export CSV, "
            "Export table to file, Save, each starrable, with the "
            "query field at the bottom."
        ),
        "trigger": "Tap the Rising Bars palette button in the bottom bar.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/theme-picker-dark.png",
        "title": "Theme picker on Android",
        "surface": "android",
        "capability": "Settings & storage",
        "caption": (
            "Switch theme… in the palette opens the shared "
            "answer-selection dropdown on the touch app: every "
            "shipped palette with a live preview chip (Tokyo Night "
            "Day's pale swatch, Catppuccin Mocha's yellow accent "
            "dot), the list scrolling inside its capped panel. "
            "Tapping a row applies the palette across the app."
        ),
        "trigger": "Tap the Rising Bars palette button, run Switch theme…, tap a theme.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/column-editor-dark.png",
        "title": "Column editor on Android",
        "surface": "android",
        "capability": "Typed columns & schema",
        "caption": (
            "Tapping a column header opens Edit column B over the "
            "grid: the name field, the type stepper (Number (I32) "
            "here, stepped with the arrow buttons), and Save/Cancel, "
            "with + Row / + Column and the cell field still in reach "
            "below."
        ),
        "trigger": "Tap a column header in the grid.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/rename-dark.png",
        "title": "Renaming a table on Android",
        "surface": "android",
        "capability": "Workspace, tables & views",
        "caption": (
            "Table rename in flow: the Sheet1 name field appears "
            "above the grid controls with Save and Cancel, while the "
            "rename target is still the open Sheet1 tab."
        ),
        "trigger": "Choose Rename table in the palette or drawer.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/renamed-dark.png",
        "title": "After the rename on Android",
        "surface": "android",
        "capability": "Workspace, tables & views",
        "caption": (
            "The same sheet after committing the rename: the tab now "
            "reads Budget and the status line reads saved, with the "
            "guide note tab retained beside it."
        ),
        "trigger": "Commit a rename with Save.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    {
        "file": "sheetah-parallax/docs/screenshots/settings-dark.png",
        "title": "Settings on Android",
        "surface": "android",
        "capability": "Settings & storage",
        "caption": (
            "The Settings tab on the touch app, mirroring the "
            "desktop page: Appearance segmented control (Auto follows "
            "the OS light/dark setting), the System/In-app file "
            "picker choice, and the Storage section explaining that "
            "persistent builds store the workspace on disk."
        ),
        "trigger": "Tap the Settings gear in the Files drawer footer.",
        "detail": "screenshots.md#parallax-android-screenshots",
    },
    # --- Legacy -------------------------------------------------------------
    {
        "file": "docs/screenshots/mvp.png",
        "title": "Original spreadsheet MVP (PR #19)",
        "surface": "legacy",
        "capability": "Workspace, tables & views",
        "caption": (
            "The UI from PR #19, kept for provenance: one editable "
            "4x4 grid with Add row / Add column / Save and a ready "
            "status — before the tab strip, Files drawer, typed "
            "schema, notes, and theming that the current shells add."
        ),
        "trigger": "Historical only; superseded by every shot above.",
        "detail": "screenshots.md#original-spreadsheet-mvp",
    },
]

NOT_PICTURED = [
    (
        "Headless CLI",
        "No picture can show it, but the same model drives a CLI that "
        "needs no window: cargo run -p sheetah-tui -- tables, show "
        "Sheet1, new, import leads.csv, export Sheet1 out.csv, "
        "commands, and notes list/show/search/links/backlinks. See "
        "feature_status.md in this directory for the per-frontend tables.",
    ),
    (
        "Planned, not shipped",
        "Charts, forms, a query console, a graph view, Postgres "
        "(sqlx), Borg backup/restore, and encryption at rest are "
        "still planned (see feature_status.md); the gallery "
        "deliberately shows no mock-ups for them.",
    ),
]


def entry_id(entry):
    return Path(entry["file"]).stem


def docs_rel(repo_rel):
    """Path of a repo-relative file as seen from inside docs/."""
    path = Path(repo_rel)
    if path.parts[0] == "docs":
        return str(path.relative_to("docs"))
    return "../" + repo_rel


def golden_files_from_test():
    """PNG filenames the GPUI golden test checks, parsed from its source."""
    text = GOLDEN_TEST_SRC.read_text(encoding="utf-8")
    start = text.find("fn golden_screenshots_match_committed")
    if start < 0:
        raise ValueError("golden_screenshots_match_committed not found")
    end = text.find("\n    fn ", start + len("fn golden_screenshots_match_committed"))
    body = text[start : end if end > 0 else len(text)]
    return sorted(set(re.findall(r'"([\w.-]+\.png)"', body)))


def validate():
    problems = []
    seen = {}
    for entry in ENTRIES:
        for key in ("file", "title", "surface", "capability", "caption", "trigger", "detail"):
            if not entry.get(key):
                problems.append(f"entry {entry.get('file', '?')}: missing {key}")
        if entry.get("surface") not in SURFACES:
            problems.append(f"{entry['file']}: unknown surface {entry.get('surface')}")
        if entry.get("capability") not in CAPABILITIES:
            problems.append(f"{entry['file']}: unknown capability {entry.get('capability')}")
        for name in (entry["file"], entry.get("alias")):
            if not name:
                continue
            if name in seen:
                problems.append(f"duplicate gallery file: {name}")
            seen[name] = entry
            if not (ROOT / name).is_file():
                problems.append(f"missing file on disk: {name}")
    # Coverage: every committed screenshot must be in the gallery.
    for directory in SCREENSHOT_DIRS:
        for png in sorted(directory.glob("*.png")):
            rel = str(png.relative_to(ROOT))
            if rel not in seen:
                problems.append(f"screenshot not in gallery manifest: {rel}")
    # Every golden the CI test checks must be flagged golden here.
    golden_names = {Path(name).name for name in golden_files_from_test()}
    flagged = {
        Path(name).name for name, entry in seen.items() if entry.get("golden")
    }
    for name in sorted(golden_names):
        if name not in flagged:
            problems.append(f"golden file not flagged golden in manifest: {name}")
    for name in sorted(flagged - golden_names):
        problems.append(f"manifest flags {name} golden but the golden test does not check it")
    if len({entry_id(e) for e in ENTRIES}) != len(ENTRIES):
        problems.append("duplicate entry anchor ids (file stems must be unique)")
    return problems


def counts():
    by_surface = {}
    for entry in ENTRIES:
        by_surface[entry["surface"]] = by_surface.get(entry["surface"], 0) + 1
    goldens = sum(1 for e in ENTRIES if e.get("golden"))
    files = sum(2 if e.get("alias") else 1 for e in ENTRIES)
    return by_surface, goldens, files


def slugify(heading):
    """GitHub-style anchor slug, mirroring scripts/check_links.py."""
    text = re.sub(r"</?[a-zA-Z][^>]*>", "", heading)
    text = text.replace("`", "")
    text = re.sub(r"[*_~]", "", text)
    text = text.lower()
    text = re.sub(r"[^\w\s-]", "", text, flags=re.UNICODE)
    return text.strip().replace(" ", "-")


def markdown_anchors():
    """Entry file -> heading anchor, in document order with -1 dedupe."""
    anchors, seen = {}, {}
    for surface in SURFACES:
        for entry in ENTRIES:
            if entry["surface"] != surface:
                continue
            slug = slugify(entry["title"])
            count = seen.get(slug, 0)
            seen[slug] = count + 1
            anchors[entry["file"]] = slug if count == 0 else f"{slug}-{count}"
    return anchors


def badges_md(entry):
    parts = [f"**{SURFACES[entry['surface']][1]}**"]
    if entry.get("golden"):
        parts.append(f"CI golden · `{entry.get('state', '')}`")
    else:
        parts.append("manual capture")
    return " · ".join(parts)


def render_markdown():
    by_surface, goldens, files = counts()
    lines = [
        "<!-- Generated by scripts/build-gallery.py from its ENTRIES manifest.",
        "     Do not edit by hand: edit the manifest captions, then run",
        "     python3 scripts/build-gallery.py (CI checks freshness with --check). -->",
        "",
        "# Sheetah gallery",
        "",
        "Everything Sheetah's interfaces can do, in one scroll: the desktop",
        "goldens from the CI screenshot test first, then the same model in",
        "the terminal and on Android. Each shot names the capability it",
        "shows and how a user reaches that state; the deep-dive captions",
        "and regeneration commands live in [screenshots.md](screenshots.md).",
        "",
        "Prefer browsing? The same manifest renders a standalone",
        "[HTML gallery](gallery.html) — open it directly (relative image",
        "paths, no build step) and filter by surface.",
        "",
        f"**{len(ENTRIES)} views** · {files} committed PNGs (one golden is",
        "committed under two filenames) · "
        f"{goldens} CI-golden renders · "
        + " · ".join(f"{v} {SURFACES[k][1].lower()}" for k, v in by_surface.items()),
        "",
        "## At a glance",
        "",
        "Capability rows link to the shot that shows it on each surface.",
        "",
        "| Capability | Desktop (golden) | Terminal | Android |",
        "| --- | --- | --- | --- |",
    ]
    anchors = markdown_anchors()
    for capability in CAPABILITIES:
        cells = []
        for surface in ("desktop", "terminal", "android"):
            links = [
                f"[{e['title']}](#{anchors[e['file']]})"
                for e in ENTRIES
                if e["capability"] == capability and e["surface"] == surface
            ]
            cells.append("<br>".join(links))
        lines.append(f"| {capability} | {cells[0]} | {cells[1]} | {cells[2]} |")
    lines += ["", "## Contents", ""]
    for surface, (title, _, _) in SURFACES.items():
        n = by_surface.get(surface, 0)
        lines.append(f"- [{title}](#{slugify(title)}) ({n} view{'s' if n != 1 else ''})")
    lines.append("- [Not pictured](#not-pictured)")
    for surface, (title, _, blurb) in SURFACES.items():
        lines += ["", f"## {title}", "", blurb, ""]
        for entry in ENTRIES:
            if entry["surface"] != surface:
                continue
            rel = docs_rel(entry["file"])
            lines += [
                f"### {entry['title']}",
                "",
                f"![{entry['title']}]({rel})",
                "",
                badges_md(entry) + f" · capability: {entry['capability']}",
            ]
            if entry.get("alias"):
                lines.append(
                    f"Committed twice: also as `{Path(entry['alias']).name}` — the "
                    "golden test renders the same Default state to both "
                    "filenames and they are byte-identical, so it is shown once."
                )
            lines += [
                "",
                entry["caption"],
                "",
                f"*Get there:* {entry['trigger']} "
                f"[Full caption and regeneration]({entry['detail']})",
                "",
            ]
    lines += ["## Not pictured", ""]
    for heading, text in NOT_PICTURED:
        lines += [f"### {heading}", "", text, ""]
    lines += [
        "## Keeping this gallery honest",
        "",
        "Desktop shots are goldens: regenerate them with",
        "`SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-gpui --locked golden_screenshots_match_committed`",
        "after an intentional UI change, then refresh this gallery with",
        "`python3 scripts/build-gallery.py`. The build fails (--check, in",
        "CI beside the Markdown link check) if a screenshot file exists",
        "that the manifest does not cover, if the golden test gains a",
        "file the manifest does not flag, or if these generated files",
        "drift from the manifest. Capture and regeneration details for",
        "every surface are in [screenshots.md](screenshots.md).",
        "",
    ]
    return "\n".join(lines)


CSS = """
:root{color-scheme:dark;--bg:#1f2335;--panel:#1a1b26;--ink:#c0caf5;--muted:#737aa2;--accent:#7aa2f7;--line:#24283b}
*{box-sizing:border-box}body{margin:0;font-family:system-ui,-apple-system,"Segoe UI",sans-serif;background:var(--bg);color:var(--ink);line-height:1.55}
header{padding:2.5rem 1rem 1rem;text-align:center}header img{width:72px;height:72px}
h1{margin:.5rem 0 .25rem;font-size:2.2rem}header p{color:var(--muted);max-width:44rem;margin:.25rem auto}
.controls{position:sticky;top:0;z-index:5;background:var(--bg);border-block:1px solid var(--line);padding:.6rem 1rem;display:flex;gap:.5rem;flex-wrap:wrap;justify-content:center}
.controls button,.controls input{background:var(--panel);color:var(--ink);border:1px solid var(--line);border-radius:999px;padding:.4rem .9rem;font:inherit;cursor:pointer}
.controls button[aria-pressed="true"]{background:var(--accent);color:var(--panel);border-color:var(--accent);font-weight:700}
.controls input{cursor:text;min-width:14rem}
main{max-width:75rem;margin:0 auto;padding:1rem}
section{margin:2rem 0}section h2{border-bottom:1px solid var(--line);padding-bottom:.4rem}
section>p{color:var(--muted);max-width:48rem}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(21rem,1fr));gap:1.25rem}
body[data-surface="terminal"] .grid,body[data-surface="legacy"] .grid{grid-template-columns:1fr}
.card{background:var(--panel);border:1px solid var(--line);border-radius:.75rem;overflow:hidden}
.card figure{margin:0}.card img{width:100%;height:13rem;object-fit:cover;object-position:top;display:block;background:var(--panel)}
.card[data-surface="terminal"] img,.card[data-surface="legacy"] img{height:auto;object-fit:contain}
.card[data-surface="android"] img{height:24rem;object-fit:contain;background:var(--panel)}
.card img:hover{opacity:.92}
.card .body{padding:.9rem 1rem 1.1rem}.card h3{margin:.1rem 0 .4rem;font-size:1.05rem}
.badges{display:flex;gap:.4rem;flex-wrap:wrap;margin-bottom:.5rem}
.badge{font-size:.72rem;font-weight:700;letter-spacing:.02em;border:1px solid var(--line);border-radius:999px;padding:.12rem .55rem;color:var(--muted)}
.badge.golden{color:var(--panel);background:var(--accent);border-color:var(--accent)}
.card p{margin:.4rem 0}.card .trigger{color:var(--muted);font-size:.9rem}
.card a{color:var(--accent)}
dialog{border:1px solid var(--line);background:var(--panel);color:var(--ink);max-width:95vw;padding:1rem;border-radius:.75rem}
dialog img{max-width:92vw;max-height:82vh;display:block;margin:auto}
dialog figcaption{text-align:center;margin-top:.6rem;color:var(--muted)}
footer{color:var(--muted);text-align:center;padding:2rem 1rem;border-top:1px solid var(--line)}
@media print{.controls{display:none}.grid{grid-template-columns:1fr 1fr}.card{break-inside:avoid}}
"""

JS = """
const buttons=document.querySelectorAll('[data-filter]'),cards=[...document.querySelectorAll('.card')],q=document.getElementById('q');
function apply(){const f=document.querySelector('[data-filter][aria-pressed="true"]').dataset.filter,s=q.value.toLowerCase();
 document.body.dataset.surface=f;
 cards.forEach(c=>{const ok=(f==='all'||c.dataset.surface===f)&&c.textContent.toLowerCase().includes(s);c.hidden=!ok;});
 document.querySelectorAll('section[data-section]').forEach(sec=>{sec.hidden=[...sec.querySelectorAll('.card')].every(c=>c.hidden);});}
buttons.forEach(b=>b.onclick=()=>{buttons.forEach(x=>x.setAttribute('aria-pressed',x===b));apply();});
q.oninput=apply;
const dlg=document.getElementById('viewer');
document.querySelectorAll('.card img').forEach(img=>img.onclick=()=>{document.getElementById('full').src=img.src;document.getElementById('cap').textContent=img.alt;dlg.showModal();});
dlg.onclick=e=>{if(e.target===dlg)dlg.close();};
"""


def render_html():
    by_surface, goldens, files = counts()
    esc = html.escape
    filter_buttons = [
        f'<button data-filter="all" aria-pressed="true">All ({len(ENTRIES)})</button>'
    ]
    for surface, (_, label, _) in SURFACES.items():
        if by_surface.get(surface):
            filter_buttons.append(
                f'<button data-filter="{surface}" aria-pressed="false">{esc(label)} ({by_surface[surface]})</button>'
            )
    sections = []
    for surface, (title, _, blurb) in SURFACES.items():
        if surface not in by_surface:
            continue
        cards = []
        for entry in ENTRIES:
            if entry["surface"] != surface:
                continue
            rel = "/".join(docs_rel(entry["file"]).split("/"))
            golden_badge = (
                '<span class="badge golden">auto-verified</span>'
                if entry.get("golden")
                else '<span class="badge">manual capture</span>'
            )
            state_badge = (
                f'<span class="badge">{esc(entry["state"])}</span>' if entry.get("state") else ""
            )
            alias_note = (
                f'<p class="trigger">Also committed as {esc(Path(entry["alias"]).name)} '
                "(the same image is also committed under a second filename; shown once).</p>"
                if entry.get("alias")
                else ""
            )
            cards.append(
                f"""<article class="card" data-surface="{surface}" id="{entry_id(entry)}">
<figure><img loading="lazy" src="{esc(rel)}" alt="{esc(entry['title'] + ' — ' + entry['caption'][:160])}"></figure>
<div class="body"><div class="badges"><span class="badge">{esc(SURFACES[surface][1])}</span>{golden_badge}{state_badge}<span class="badge">{esc(entry['capability'])}</span></div>
<h3>{esc(entry['title'])}</h3><p>{esc(entry['caption'])}</p>{alias_note}
<p class="trigger">Get there: {esc(entry['trigger'])} <a href="{esc(entry['detail'])}">Full caption and regeneration</a></p>
</div></article>"""
            )
        sections.append(
            f'<section data-section="{surface}"><h2>{esc(title)}</h2><p>{esc(blurb)}</p>'
            f'<div class="grid">{"".join(cards)}</div></section>'
        )
    not_pictured = "".join(
        f"<h3>{esc(h)}</h3><p>{esc(t)}</p>" for h, t in NOT_PICTURED
    )
    return f"""<!DOCTYPE html>
<!-- Generated by scripts/build-gallery.py; do not edit by hand. -->
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Sheetah gallery — every interface in one place</title>
<meta name="description" content="Desktop, terminal, and Android screens of Sheetah: spreadsheets, typed columns, sorting, filters, formulas, CSV, the command palette, notes/PKM, search, and settings.">
<style>{CSS}</style></head><body data-surface="all">
<header><img src="../packaging/icons/sheetah.svg" alt="Sheetah app icon: five rising bars">
<h1>Sheetah gallery</h1>
<p>Everything Sheetah can do, in one scroll — the desktop app first,
then the same core in the terminal and on Android. {len(ENTRIES)} views
from {files} committed PNGs; the desktop ones are re-rendered
automatically on every change, so they never drift from what ships.
Click any image to view it full-size.</p></header>
<nav class="controls" aria-label="Filter gallery">{''.join(filter_buttons)}
<input id="q" type="search" placeholder="Search captions, keys, features…" aria-label="Search gallery"></nav>
<main>{''.join(sections)}
<section><h2>Not pictured</h2>{not_pictured}
<p>How this page stays honest: the desktop screens are re-rendered from
the app on every change, and the build fails if any of them stops
matching. The full recipe lives in the repo's
<a href="screenshots.md">screenshots.md</a>.</p></section></main>
<dialog id="viewer"><img id="full" alt=""><figcaption id="cap"></figcaption></dialog>
<footer>Sheetah is local-first: tables, notes, and settings live on your machine.
<a href="../README.md">Back to the README</a> · <a href="gallery.md">Markdown version</a></footer>
<script>{JS}</script></body></html>
"""


def main(argv):
    problems = validate()
    md = render_markdown()
    page = render_html()
    if "--check" in argv:
        if not MD_OUT.is_file() or MD_OUT.read_text(encoding="utf-8") != md:
            problems.append("docs/gallery.md is stale; run python3 scripts/build-gallery.py")
        if not HTML_OUT.is_file() or HTML_OUT.read_text(encoding="utf-8") != page:
            problems.append("docs/gallery.html is stale; run python3 scripts/build-gallery.py")
        if problems:
            for problem in problems:
                print(f"build-gallery: {problem}", file=sys.stderr)
            return 1
        by_surface, goldens, files = counts()
        print(
            f"build-gallery: ok — {len(ENTRIES)} views, {files} PNGs covered, "
            f"{goldens} goldens flagged, outputs fresh"
        )
        return 0
    if problems:
        for problem in problems:
            print(f"build-gallery: {problem}", file=sys.stderr)
        return 1
    MD_OUT.write_text(md, encoding="utf-8")
    HTML_OUT.write_text(page, encoding="utf-8")
    print(f"wrote {MD_OUT.relative_to(ROOT)} and {HTML_OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
