# Notes PKM roadmap

The Notes MVP (`feat/notes-mvp`, PR #30) shipped: Markdown notes as plain `notes/*.md` files,
frontmatter (`title`/`tags`/`aliases`), wiki + standard links, embeds as parsed links, backlinks,
`#tag` filtering, one GPUI file tree (tables + notes as files), rendered Markdown, JSON themes,
and the embedded icon pack. This roadmap carries it to an MVP Obsidian-style PKM tool.

## Working agreement

Each slice below is one branch (named after the slice) with its own PR, stacked on the previous
slice — the same chain `#26` ← `#27` ← `#28` ← `#30` already uses. Slice order is deliberate:
correctness before features, editor before search. Finish a slice only when its acceptance
criteria all pass, the full gate is green, and — per the AGENTS.md screenshot rule — any
user-visible change ships regenerated `docs/screenshots/` images with updated captions.

## Slice A — Link integrity (`feat/notes-link-integrity`)

Links must never silently break or dead-end. All model-level, TDD through the session seam.

- [x] Aliases resolve: `[[Trip]]` navigates to a note whose frontmatter declares
      `aliases: [Trip]`, and backlinks match through aliases as well as ids.
- [x] Renaming rewrites inbound links: renaming a note updates `[[Old]]`, `[[Old|Label]]`,
      `![[Old]]`, and `[label](Old.md)` in every other note; code fences stay untouched;
      backlinks survive the rename.
- [x] Unresolved links create notes: following `[[Doesn't Exist Yet]]` creates that note with a
      title (frontmatter) and selects it, instead of surfacing an error.

## Slice B — Real editor (`feat/notes-editor`)

The current editor is a char-by-char draft buffer. Make it an editor, with state owned by the
session so the TUI can share it later.

- [x] Cursor (line/column) with arrow navigation, Home/End, and click-to-position — clicks are
      line-granular; character-level hit testing is future polish.
- [x] Selection (shift+arrows, select-all) and delete-selection.
- [x] Paste into the draft.
- [x] Undo/redo stack per note edit session.
- [x] Ctrl+S saves; the status line reflects dirty/saved state.

## Slice C — Find and navigate (`feat/notes-search`)

The plan's Phase 2 line item ("Implement search") and Obsidian's most-used surfaces.

- [x] Quick switcher (Ctrl+P): fuzzy match on note titles and aliases, Enter jumps.
- [x] Full-text search across note bodies, with snippets and click-to-open (Ctrl+F).

## Slice D — Rich rendering finish (`feat/notes-rich-rendering`)

- [x] Media embeds render the actual bitmap (async load + GPUI `img()`).
- [x] `![[Other Note]]` transcludes the target note's body inline.
- [x] Task-list checkboxes are clickable in the rendered view and write back to the source.
- [x] Frontmatter shows as an editable properties panel instead of raw YAML.

## Slice E — Vault and polish (`feat/notes-vault-polish`)

- [x] Vault path configurable (CLI arg and/or config file) instead of hardcoded `notes/`.
      (Config file `notes.vault_path` in all shells; `--vault` flag in the TUI; GPUI
      Settings → Storage → Choose vault… picker with live re-root.)
- [x] The last-opened note is restored on launch. (Shells record the selected note's uid in
      `notes.last_opened` on change and restore it by uid when it still exists.)
- [x] External edits to vault files reload into the open session. (Pull-based: frontends call
      `NotesSession::refresh()` when entering the notes surface — by uid, preserving edits in
      progress; no file watcher. See `cross_surface_notes_tables.md` §5.1 "Refresh".)
- [x] TUI gains a notes tab from the shared session.

## Non-goals (post-MVP)

Live-preview WYSIWYG editing, graph view, plugin API, and sync. These are where Obsidian
clones overreach; revisit only after A–E.
