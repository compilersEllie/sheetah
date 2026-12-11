# Parallax follow-up investigations

Concrete findings from review iterations; each section lists what's
verified vs. what needs model work.

## Column type conversion with in-flight invalid cells

**Requested behavior.** A type/kind change on a column shouldn't simply be
rejected when existing cells can't convert. Instead:

- Enter a *partial in-flight* conversion; keep normal editing open.
- Invalid (non-blank, can't-parse-as-target-kind) cells are highlighted
  (red border/fill); blank cells are allowed.
- A shared error list lists every invalid cell for **all** in-flight
  conversions (not just one); tapping an item jumps to that cell
  (`select_cell` + sync field).
- Errors re-scan as cells are corrected; when a cell is fixed it drops
  off; when an in-flight conversion has no invalid cells left it can be
  applied (or retried); when a cell becomes invalid it appears.
- Multiple in-flight conversions can coexist; one combined list.
- **Everything is dispatched as `Command`s** (sheetah-model `Command`;
  shell dispatch only), per repo command-driven rule.

**Verified.** `invalid_cells_for_kind(cells, column, kind)` (shell pure
scan; blank cells allowed; per-row invalid list) + test. Session blocks
kind change while any non-blank cell `parse_for(kind, ...)` fails and
leaves `column_editor` + `status` in place; name + kind otherwise commit
(`rename_field` + `set_column_schema`); `ColumnKind::OPTIONS`;
palette `column.edit`. Shell `commit_column_editor_text` reports rejected
conversions + session status.

**Needs model work.**
- session `conversions: Vec<ColumnConversion>`; id; table + column;
  pending name; target kind; invalid list; source.
- `Command`s: `BeginColumnConversion`, `ConversionCancel`, `ConversionRetry`,
  `ConversionClear`, `ConversionGoTo`, `ConversionNext`, `ConversionPrev`,
  `ConversionList` (naming TBD); `ConversionStatus`.
- conversion creation on rejected kind change (distinguish name-validation
  rejections from cell-conversion rejections); rescan on `CellChange`;
  auto-retry/apply when invalid empties; restore session `column_editor`
  (name + kind) for retry; table-switch safety; multiple conversions.
- shell rendering: per-cell invalid styling; shared error-list panel;
  navigation commands; which cells are "currently converting".
- clarify: conversion application *while* invalid cells remain
  (valid cells convert now vs. wait until all valid); whether invalid
  cells can be blanked / coerced; which kinds convert which ways.
- tests for scan + rescan + multi + navigation + command dispatch.

## Custom per-line rendered editor (rendering inside field)

**Currently.** `TextField` renders multi-line plain text; per-line
rendered view renders full GFM when idle; tables + images render in
rendered view; rendered tables scroll; source field has no per-line kind
styling. No `TextField` per-line rendering hook; `part*` only restyles
named field parts.

**Full custom per-line editor needs.**
- custom editable element (text shaping per line; per-line rendering per
  `render_markdown_cached` kind); caret + selection rendering; selections
  spanning lines; mouse/touch hit-testing to byte offsets per line;
  IME preedit + commit; undo; keybindings (merge/split, up/down);
  soft wrap; scroll reveal; accessibility; hit testing; tests.
- preserve rendered output per line for non-edited states; render
  tables/images for rendered lines.
- integration with session autosave + `NotesSession`.

**Cheaper alternatives.** rendered + source split; per-line editing
restored (only tapped line raw; rendered-for-others); rendered-to-source
swap (current).

## Monochrome icon pack

**Recommendation.** [Lucide](https://lucide.dev/icons/) (MIT, includes
`settings`, `folder-plus`, `folder-symlink`, `folder-input`,
`folder-arrow-*`, `folder-dot`, etc.), [Tabler Icons](https://tabler.io/icons)
(MIT, `settings`, `folder-plus`, `folder-symlink`, `folder-share`),
[Feather](https://feathericons.com/) (MIT), [Phosphor](https://phosphoricons.com/)
(MIT; `gear`, `folder-plus`, `folder-arrow-*`), [Bootstrap
Icons](https://icons.getbootstrap.com/) (MIT; `gear`, `folder-plus`,
`folder-symlink`, `folder-fill`, `arrows-move`), [Heroicons](https://heroicons.com/)
(MIT; `cog-6-tooth`, `folder-plus`, `folder-arrow-down`, `arrow-right-circle`),
[Material Symbols](https://fonts.google.com/icons) (Apache-2.0; `settings`,
`create_new_folder`, `folder_shared`, `folder_arrow_down`...).
Free-for-commercial-use in practice.

**Blocker.** `glyph` uses monochrome Unicode glyphs: the shell comment
notes *"Parallax exposes no general icon element yet, and `parallax::run`
has no GPUI `AssetSource` hook for Sheetah's SVG icon pack... Swap this
helper when an asset hook lands."* `gpui::Application::with_assets` exists
but `parallax::run` doesn't expose it; `App::asset_source()` is read-only.
On Android `android_main!`, app construction happens inside parallax.
Options: vendor an `AssetSource` + build `Application` ourselves; embed
SVG data; monochrome Unicode for now. Placeholders currently `⚙`+`\u{FE0E}`,
`⊕`, `→`, `✎`, `✕`. 

Free Unicode monochrome candidates (no pack): cog `⚙\u{FE0E}` `⛭` `⚒`;
folder-plus `+▸` `▣` `⊞` `⊕`; move `→` `➜` `⇥` `↳`.
