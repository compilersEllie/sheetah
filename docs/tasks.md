# Tasks — the unfinished-work tree

One tree for everything not yet done, compiled from the owning docs
([`current_state.md`](current_state.md),
[`feature_status.md`](feature_status.md) and the roadmaps linked per item).
Detail lives in the owner doc; this file is the index. When a task lands,
delete its lines here and update the owner in the same commit (see
[`feature_status.md`](feature_status.md) "How to update this file").

Checkbox legend: `[ ]` todo · `[~]` in flight / partial · `[x]` done recently
(kept one cycle for context, then pruned).

## 1. Frontend parity

### 1.1 Parallax (Android) gaps vs GPUI/TUI

- [x] Structural edits: delete/insert/move rows and columns via toolbar
      buttons dispatched through the command layer (deletions immediate
      and undoable, matching the shared model).
- [~] Sort/filter chrome: header sort/filter controls in the selected
      column and a filter draft row with text field (apply/cancel)
      shipped; remaining polish parity with GPUI/TUI pending.
- [ ] Dedicated table-switching chrome (today: tree sheets entries and
      tabs; no switcher row like the workspace switcher).
- [ ] Explicit save/flush affordance (mutations already flush via
      SQLite; no `s`-equivalent save action on the touch shell).
- [ ] File-manager palette flows through the shared model (today
      shell-local; model flows render in the palette panel).
- [ ] Workspace-directory browsing without a platform folder picker
      (in-app over readable roots today; the platform layer has none,
      and SAF tree URIs cannot back the path-based stores).
- [ ] Vault picker (config file / workspace attach only today; see the
      Parallax vault choice in §9 slice 1).
- [ ] Screenshot harness parity (capture script + emulator captures
      exist; GPUI/TUI harnesses are the covered baseline).
- [ ] File launching via Android intents/share sheet (document-picker
      CSV import/export shipped; the `open_external_*` scaffolds in
      `sheetah-parallax/src/lib.rs` are dead code pending intent
      routing/write-back).
- [ ] Workspace switching: dedicated switcher UI (model multi-step flows
      already render in the palette panel); likewise a dedicated backend
      switcher UI (backend manager flows render in the palette today).

### 1.2 GPUI

- [~] Session work runs on its own Tokio runtime (`handle.spawn`); converge
      onto `SessionWorker` like Parallax (serial, ordered completions).
      Also retires the second async pattern across shells.
- [~] Column-editor pencil preselect stays synchronous by design
      (see PR #166); fold into `BeginColumnEditor` if it ever takes a column.
- [ ] Follow the OS light/dark appearance (settings-driven today;
      Parallax is the only shell that follows the OS).
- [ ] Frontend capabilities: clipboard, async task spawning, quit
      (capability matrix ⏳; trait migration in §2).

### 1.3 Glyph/icon unification (all shells)

- [ ] Replace text glyphs (`✕ ☰ ✎ ▤ ▦`) with the Lucide pack where the
      shell can render SVG (Parallax already can).
- [ ] `ComputePool` backs `SqliteBackend` (shared handle, PR #189) but
      search/index rebuilds still run inline: adopt it there or remove
      the remaining benches-only surface from the facade.

### 1.4 TUI and CLI gaps

- [ ] TUI: follow the OS light/dark appearance (settings-driven today,
      resolving `auto` to dark).
- [ ] CLI: run command-palette entries interactively (today `commands`
      lists the registry; the palette flows are not runnable headlessly,
      and there is no headless quick switcher).
- [ ] CLI: node CRUD over the workspace tree (no tree subcommands yet).

## 2. Contract migration (`Frontend` trait, conformance)

Detail: [`contract_plan.md`](contract_plan.md),
[`frontend_backend_traits.md`](frontend_backend_traits.md).

- [~] Phase 3: shared key-script conformance (same `Key` scripts drive
      GPUI/TUI/Parallax; CLI is not a key-script goal). Model-level canonical
      key-script runner + fixture landed in `sheetah-conformance` (including a
      shared translated-script runner used by native adapters); TUI, GPUI and
      Parallax each consume the shared canonical spreadsheet scripts through
      native key translation + shared keybinding resolve/dispatch and assert
      command sequences plus shared command-trace goldens (`sheetah-conformance`
      golden traces for grid/cell-edit/rename/filter/sort/structural_edit/
      navigation/delete_table/prompt_cancel/palette_navigation/column_editor/
      tag_filter/editing_keys and modifier undo/redo). Notes key-script golden is also consumed by TUI/GPUI/Parallax
      adapter tests via the shared notes runner. A synthetic model-level
      command-coverage test dispatches every spreadsheet `Command` variant
      (`sheetah-conformance/tests/command_coverage.rs`); synthesized command-
      sequence goldens also cover replace and multi-step flows
      (`sheetah-conformance/tests/command_sequence.rs`); synthetic dispatch
      coverage also exercises all `NotesCommand` variants and `AppCommand`/
      settings-command construction (`notes_command_coverage.rs`,
      `app_command_coverage.rs`). Parallax has a `translate_grid_key` adapter
      used by grid key handling.
      Remaining: expand canonical key scripts/goldens to cover remaining
      keymappable non-UI-control actions (more prompt modes, broader modifier
      chords, selection-jump/palette-run paths), add synthetic per-variant
      coverage for notes/app commands, and broaden Parallax non-grid ctrl/notes
      native-path trace coverage beyond the added ctrl/notes resolution tests.
      Command-step mode key interactions are covered via synthesized
      BeginMultiStep setup + shared key-script trace (TUI/GPUI/Parallax).
- [x] Phase 4: golden output snapshots (TUI `TestBackend` goldens first,
      then CLI).
- [ ] Parallax `Frontend`-trait migration for the remaining capability
      groups (matrix ⏳): table management, column schema, views, CSV,
      command palette, native file dialog, clipboard, async task
      spawning, quit.
- [~] Notes keymap into the model (`notes_key_action` / `NotesKeyAction`
      still shell-side; GPUI/TUI/Parallax each map notes keys). GPUI now
      delegates to `sheetah_model::notes_command::notes_key_action` (local
      dispatch adapter remains for shell-specific side effects); TUI/Parallax
      still own their mappings.

## 3. Notes & PKM

Detail: [`notes_pkm_roadmap.md`](notes_pkm_roadmap.md) slice E remainder.

- [~] Rich rendering parity (slice D remainder; GPUI is the baseline):
      task checkboxes are marker-only in the TUI (colored by state, no
      toggle key) and plain text on Parallax; media embeds and
      transclusion render inline only in GPUI (TUI/Parallax show an
      embed marker); the frontmatter properties panel is GPUI-only.
- [ ] Frontmatter title/tags/aliases display and editing parity in the
      TUI and Parallax shells (GPUI ✅).
- [ ] Notes tag filtering UI in the TUI and Parallax shells (drawer
      filter field / chips + draft, like table tags; GPUI ✅).
- [ ] TUI notes link following: per-link cursor and backlink actions
      (today: follows the first link with `f`; the Backlinks pane is
      display-only).
- [ ] Notes editor parity: shared cursor/selection/paste/undo slice in
      the TUI (shell-side editor today, ⏳) and full parity on Parallax
      (widget text fields today, 🚧); keymap unification in §2.
- [ ] Shell selection of `BackendNoteStore`: GPUI (alongside the file
      vault) and Parallax (the vault choice in §9 slice 1); the model
      adapter has landed (§5).
- [ ] Graph view (post-MVP, all shells).

## 4. Workspace tree

Detail: [`workspace_tree.md`](workspace_tree.md) §9.

- [~] Slice 4: attachment content store exists; shell preview UI pending
      (`AttachmentPreview` capability unclaimed everywhere).
- [ ] Slice 5 remainder: TUI tree CRUD keys.
- [ ] Slice 6 remainder: GPUI tree entity-subscription polish.
- [ ] Slice 7: shared-model tree renderer for Parallax (today's tree is a
      shell-local synthetic model over session snapshots).
- [ ] Node CRUD surfaces beyond the TUI keys (slice 5): GPUI, CLI, and
      Parallax node create/rename/delete/move (`node-crud` matrix cells
      ⏳/🚧).
- [ ] Node links/backlinks UI in GPUI and Parallax (Link/Unlink commands
      exist in the model; the `node-links` capability is unclaimed).
- [ ] Wire `TreePersistence` + `WorkspaceSession` in the GPUI and
      Parallax shells (model shipped; GPUI ⏳, Parallax ⏳ — Parallax via
      the slice 7 renderer).

## 5. Cross-surface notes ↔ tables

Detail: [`cross_surface_notes_tables.md`](cross_surface_notes_tables.md).
UUID note identity (step 1) and the `BackendNoteStore` adapter (§6.1) have
landed; the rest has not.

- [ ] Reference types between notes and tables.
- [ ] Note column kind.
- [ ] `WorkspaceSession` surface stack (unified dispatch + navigation).
- [ ] Embed rendering (note-in-table / table-in-note) in the shells.

## 6. Storage & backup

- [ ] Registered CSV backend (`backends/csv.rs` stub; codec + session
      import/export already ship; Parallax adapter ⏳).
- [ ] Postgres / `sqlx` backend.
- [ ] Borg backup/restore.
- [ ] Encryption at rest.

## 7. Planned app surfaces (no shell yet)

- [ ] Query console.
- [ ] Charts.
- [ ] Forms.

## 8. Shell & repo polish

- [~] Render-path cost: the snapshot seam landed (below); remaining
      render cost is unvirtualized element building (slice 5).
      Full ranked queue in [`performance.md`](performance.md): slice 1
      (quick wins), slice 2a (cheap state accessors), and slice 2b
      (`Arc` copy-on-write snapshots, 367µs → 23ns per `state()`) landed
      2026-12-13 with benches/tests/goldens green; incremental SQLite flush
      (slice 3 step 1: dirty-tracked per-table rewrites, flush bench
      29.9ms → 6.7ms) landed 2026-12-14; slice 3c delta undo for cell commits +
      history byte cap (memory commit bench 331µs → 37µs) landed 2026-12-14;
      incremental notes vault (slice 4
      step 1: own-write cache updates, vault bench 4.27ms → 1.14ms) landed
      2026-12-14; the rest of slice 4 (external-edit reuse, indexes, incremental search,
      watcher paths, Arc markdown) landed 2026-12-14; slice 5 widths memoization
      and TUI viewport slicing landed 2026-12-14; GPUI/Parallax
      virtualization remains queued
      there, each gated on benches plus the touched crates' tests.
- [ ] Autosave coalescing: one worker job + task per keystroke on
      Parallax; collapse to latest-value if the backend lags.
- [ ] Branch hygiene: squash-merged remote branches are pruned on merge;
      prune leftover locals when their worktrees close. Branches tied to
      active worktrees (`feat/grid-first-layout`, `feat/github-pages`,
      `perf/arc-snapshots`, `fix/site-title` at time of writing) — delete
      only with the owner.
- [ ] AppStream metainfo for the GPUI package (needed for Flatpak/Snap
      and app stores; metainfo validation already runs when present).
- [ ] Parallax release signing for store distribution (a local
      `[android.release]` config pointing at the machine's debug
      keystore already produces working arm64 release APKs (~27MB,
      vs 203MB universal debug) for sideloading; a real upload keystore
      + committed signing setup is still needed before any store).
- [ ] Parallax desktop entry / app-icon parity (the Android launcher
      icon ships via cargo-parallax; desktop entry and `.ico`/`.icns`
      are desktop-only — matrix 🚧 until that difference is confirmed
      acceptable).
- [ ] Warm Pelt palette promotion decision (experiment in
      `assets/branding/prototype/themes/`; see [`branding.md`](branding.md)).
- [ ] Loro adoption decision (ADR + spike present; see
      [`loro_adoption_plan.md`](loro_adoption_plan.md)); the CRDT
      alternatives comparison is PR-open separately.

## 9. Primary-PKM readiness (Obsidian replacement)

Compiled from the 2026-12-14 review of using Sheetah as a primary PKM app
instead of Obsidian ([`feature_status.md`](feature_status.md) is the evidence
base). Slices are numbered in priority order; where a dependency forces a
later slice earlier, the dependency is named. Existing items in §§1/3–7 are
prerequisites, not duplicates — each slice below links the section that owns
its detail. The desktop markdown-notes workflow already works (vault files,
watcher resync, unified search, backlinks, live-preview editing); these
slices close what still blocks primary, multi-device, attachment-rich use.

1. [ ] **Persistence completion.** Before anything is backed up or synced,
       the state itself must persist completely and uniformly: directories,
       links and file ids across launches (§4 slice 8), notes behind the
       `Backend` like tables (§5 `BackendNoteStore`), and a real vault
       choice on Parallax instead of config-file/app-private defaults
       (§1.1, §3 vault row). Backup of shell-local or launch-volatile state
       does not count. Landed so far: `BackendNoteStore` (§5) and tree persistence
       (§4 slice 8); the Parallax vault choice remains.
2. [ ] **Backup/restore (Borg, encrypted repos).** Data safety before
       primary use; also the prerequisite for trusting any later sync.
       Depends on slice 1: back up the persisted, uniform state, not
       per-shell ephemera. (§6: Borg backup/restore, encryption at rest.)
3. [ ] **Attachment preview (image/PDF) + media parity groundwork.**
       PDFs/images/audio as first-class vault citizens; today the
       `attachment-preview` capability is unclaimed in every shell.
       Depends on: workspace-tree slice 4 attachment content store
       (§4 `[~]`, store exists — shell preview UI is the missing half).
4. [ ] **Rich rendering parity (slice D remainder, §3 `[~]`).** Media
       embeds, transclusion and task checkboxes render in GPUI/TUI/Parallax
       "to different degrees" and the properties panel is GPUI-only; lift
       the panel into shared model presentation so all shells render it.
       Depends on slice 3 for media rendering parity.
5. [ ] **Tree/node organization completion.** Node create/rename/delete/
       move (`node-crud` mostly ⏳/🚧), TUI tree CRUD keys, and GPUI
       tree entity-subscription polish (§4 slices 5/6 remainders; slice 8
       persistence itself is slice 1 above).
6. [ ] **Parallax as a primary device (§1.1).** File launching via
       Android intents/share sheet (the `open_external_*` scaffolds are
       dead code pending intent routing). Quick switcher and full-text
       search shipped in the drawer search panel. Depends on slices 1
       and 5: the shared-model tree renderer (§4 slice 7) replaces
       today's shell-local synthetic tree, and the file-picker
       capability already ships on desktop shells.
7. [ ] **Templates and daily notes.** Independent small slice — note
       creation and the shared next-name helper already ship; needs a
       templates setting plus a "today" note command/palette entry.
8. [ ] **Graph view (§3, post-MVP).** Depends on the `node-links`
       capability being claimed and on slice 1's persisted link entities;
       the link/backlink data already exists model-side.
9. [ ] **Query console (§7)** — Dataview-style queries over notes/tables.
       Depends on §5: reference types between notes and tables and
       `BackendNoteStore` (slice 1) must land before queries can span
       surfaces.
10. [ ] **Sync (Loro).** Depends on: the adoption gates in
       [`loro_adoption_plan.md`](loro_adoption_plan.md) passing, slice 1
       (`BackendNoteStore`), and slice 2 (no sync without a restore path).
       The CRDT comparison and spikes are the input, not the deliverable.
11. [ ] **Plugin/extensibility API.** Depends on §2 contract phases 3–4
        (shared key-script conformance, golden snapshots) so third-party
        extensions target a stable facade. Last: every slice above is
        usable without it.

## 10. Feature candidates (backlog, not scheduled)

Extra features that fit the product vision but are not yet committed to a
slice. Promote an item into §§1–9 (or a new roadmap doc) when it is picked up;
keep the owner doc authoritative. Table-engine parking-lot items already listed
in [`table_roadmap.md`](table_roadmap.md) (find/replace, range selection +
copy/paste/fill, number/cell formatting, validation lists, freeze
panes/column widths, charts/pivot summaries, grid virtualization, cross-table
references, etc.) stay there; this section adds scope/detail or net-new
candidates.

### 10.1 Tables and data

- [ ] **Find and replace in cells.** Scoped to current table/view (and an
      explicit "all tables" mode); literal + `/regex/` consistent with cell
      search; preview count before apply; undoable as a single history entry.
      (Expands table-roadmap parking lot.)
- [ ] **Range selection and clipboard.** Rectangular selection, copy/paste as
      TSV/CSV, cut, clear, and fill-down/right; paste validates per column
      schema and reports partial failures without corrupting rows.
      (Expands table-roadmap parking lot.)
- [ ] **Column widths and frozen header.** Persist per-view column widths;
      resize in GPUI/TUI; freeze the header row (and optionally leading
      columns) so context survives scrolling. (Expands table-roadmap parking lot.)
- [ ] **Cell formatting and typed display.** Per-column display formats
      (number precision, thousands separator, currency, date/time format,
      percent, checkbox) without changing stored values; builds on
      `ColumnSchema`/`ColumnKind`. (Expands table-roadmap parking lot.)
- [ ] **Data validation and pick lists.** Constrain a column to an enum/range/
      regex or a referenced column's values; surface violations inline like the
      existing draft validation. (Expands table-roadmap parking lot.)
- [ ] **Row/column grouping and outlines.** Collapse/expand groups for large
      tables; group metadata stored in the view definition.
- [ ] **Cell comments / annotations.** Per-cell note anchored to row id + field
      id (survives sort/filter/reorder); shown on hover/select; searchable.
- [ ] **Import/export formats beyond CSV.** XLSX/ODS import-export (preserving
      typed values), JSON/NDJSON export, and Markdown-table export for notes.

### 10.2 Notes and PKM

- [ ] **Wikilink autocomplete.** Suggest existing note titles/aliases (and
      create-on-confirm) while typing `[[`; model-backed so every shell shares
      candidates.
- [ ] **Note outline / heading navigation.** TOC from Markdown headings with
      jump-to-heading; backlinks/unlinked-mentions pane surfacing notes that
      mention a title without a link.
- [ ] **Bulk attachment import (external files).** Import multiple external
      files into the vault/attachment store (picker/drag-drop/CLI path), with
      filename collision handling, content-hash dedupe, and per-file error
      reporting; optionally attach to the current note/cell and insert the
      embed/link. Depends on §9 slice 3 (attachment store/preview).
- [ ] **Clipboard image paste and attachments.** Paste/attach images into a
      note, store in the vault/attachment store, and insert the embed link;
      shares storage/metadata rules with bulk attachment import.
- [ ] **Note templates and daily notes (expansion of §9.7).** Template folder +
      "new from template"; daily/weekly note command with configurable name
      format and template; calendar-jump to a day's note.
- [ ] **Handlebars-style note templates from a meta table.** Generate
      note/title/frontmatter content from a selected table row using a
      constrained template syntax (variables + `each`/`if`, non-Turing);
      preview and missing-field report; optional batch "one note per row"
      command with idempotent keys. Depends on §5 cross-surface references.
- [ ] **Bookmarks, pinned notes, and random note.** Star/pin in the tree and a
      "random note" palette command for rediscovery.
- [ ] **Export/share notes and tables as images/PDF.** Render note(s),
      selection, or a table view to PNG/SVG/PDF/HTML (respecting active
      view/theme); "slides" is treated as paginated PDF initially (PPTX
      deferred). Android share uses the same exported artifact.
- [ ] **Multi-image/chart media viewer.** Shared viewer for image
      attachments/embeds (and future chart artifacts) with zoom, pan, next/prev,
      and gallery mode over a note/table row's media. Depends on §9.3.
- [ ] **Voice recorder (local-only).** Record audio on-device into the
      attachment store and insert an embed/link into a note; optional
      local-only transcription job appends an editable transcript (no network
      required; no external transcription providers). Depends on §9.3 and async
      task capability.

### 10.3 Workspace, navigation, and UX

- [ ] **Unified global search.** One palette surface that merges note
      title/body hits and table/cell hits (reusing `note_search` and the
      cell-search index) with source badges and jump-to-result.
- [ ] **Command palette history and favorites.** Recent/frequent commands
      surfaced first; pinnable entries; per-workspace.
- [ ] **Keyboard shortcut reference.** A discoverable in-app cheat sheet
      generated from the command registry + active keymap (so it stays correct
      across vim/default modes and user rebinds).
- [ ] **Onboarding / sample workspace.** First-run creates an optional demo
      workspace (a table + a few linked notes) that exercises the core flows.
- [ ] **Recent items.** Recently opened notes/tables/views surfaced in the
      switcher and palette.
- [ ] **XDG/MIME open and import handlers.** Register desktop file
      associations/MIME handlers for supported types (csv/tsv/md/workspace
      files), open/import paths safely from CLI/desktop launch, use
      `xdg-open`/platform equivalent for external attachments, and consider a
      `sheetah://` deep-link scheme.

### 10.4 Safety, interop, and platform

- [ ] **Local version history.** Lightweight per-note/table snapshots (or
      journal) with diff and restore, independent of Borg; complements §9.2.
- [ ] **Trash / soft-delete for files.** Move deleted vault files to a
      workspace trash with restore/purge; table/note deletes inside the app
      remain undoable (existing behavior).
- [ ] **Import from Obsidian vault.** Open an existing vault folder in place
      (Markdown + frontmatter + `[[wikilinks]]` already compatible); report
      unsupported plugin syntax as warnings, not errors.
- [ ] **Android share/quick-capture.** Accept Android share intents
      (`ACTION_SEND`/`SEND_MULTIPLE`, text/URLs/images/files) into a note,
      attachment, or table row, plus a quick-capture action; outbound sharing
      uses exported artifacts. Depends on §9.6.
- [~] **Localisation and internationalisation.** Externalize UI strings behind
      an i18n key layer, add locale selection (`auto`/explicit), and support
      locale-aware date/number/currency display (pairs with cell formatting);
      include translation-contribution guidance and missing-key lint.
  - [x] Scaffolding (this slice): `settings.i18n.locale` (`auto`/explicit, global+workspace overlay), model-owned key/catalog lookup (`sheetah-model/src/i18n.rs` + `assets/i18n/en.json`), off-the-shelf system locale detection via `sys-locale` in the TUI, TUI pilot wiring for a small string set, and missing-key tests.
  - [x] Missing-key lint + contribution guidance: `scripts/check_i18n_keys.py` wired in CI and `docs/i18n.md`.
  - [ ] Migrate remaining shell/model strings to i18n keys (GPUI/Parallax/CLI/model presentation/palette/errors) and add non-English catalogs.
  - [ ] Locale-aware date/number/currency display (deferred; pairs with cell formatting).
- [ ] **LTR/RTL and bidi support.** Bidi-aware text rendering/editing in
      notes/cells, UI direction setting (`auto`/LTR/RTL), and per-surface
      handling/golden tests where toolkit support differs (GPUI/TUI/Parallax).
- [ ] **Accessibility.** Screen-reader labels/focus order audit per shell and
      keyboard-only coverage for primary flows.

### 10.5 Quality, conformance, and performance

- [ ] **Command-context validity tests.** Model/conformance tests that every
      available command produces an observable state change or a documented
      prompt/error (no panic, no silent no-op surprises), unavailable commands
      are rejected cleanly, and follow-up prompts have valid scripted responses.
      Extends §2.
- [ ] **Command-state fuzz/property tests.** Property/state-machine tests over
      random dispatch sequences (commands/keys/text) across backends and
      start states, with invariants: no panic, no corruption, no stuck input
      mode, flush/load round-trip holds, undo/redo restores snapshots.
- [ ] **Command->ready benchmarks.** Criterion benches for command dispatch to
      ready-state across representative/random start states (small/medium/large
      fixtures), with budgets/regression checks tied to `docs/performance.md`.

### 10.6 CRDT and remote-workspace extensions

- [ ] **CRDT-based history.** Evaluate CRDT/operation-log-backed history for
      time travel/audit while preserving command-level undo/redo UX; scope
      granularity and local-only fallback (ties to 10.4 local version history).
- [ ] **CRDT P2P collaborative editing.** Real-time/async peer editing built on
      the Loro adoption gates (`docs/loro_adoption_plan.md`, §9.10), with
      explicit trust/transport model.
- [ ] **CRDT P2P storage for large workspaces.** Peer sync for large workspaces
      using metadata CRDT plus content-addressed blob sync for attachments/media
      (not CRDT-for-binaries); partial sync and integrity verification. Design
      stub: [`remote_backends_and_blob_sync.md`](remote_backends_and_blob_sync.md).
- [ ] **0..N remote storage databases in a workspace.** Model remote databases
      as workspace backend kinds (0, 1, or many) with capability flags/sync
      policy (e.g. Postgres/libsql-class endpoints), offline-first local
      cache/replication as configured, and credentials stored outside the
      workspace config (keyring/env/reference). Extends
      `docs/workspace_backends_plan.md` phases C–E and §6. Design stub:
      [`remote_backends_and_blob_sync.md`](remote_backends_and_blob_sync.md).

## Recently landed (prune next cycle)

- [x] Absolute-column `CycleSortAt`/`BeginFilterAt` commands (model + GPUI
      heading clicks; heading sorts now record undo history).
- [x] Absolute table/view commands `SelectTable`/`SelectView`/`CreateView`/
      `DeleteView`/`BeginViewRename` (model + GPUI sidebar, Parallax table
      selection; view create/delete now record undo history).
- [x] TUI notes-list new-note key (`n`); `next_note_name` moved to the model
      and shared with GPUI.
- [x] CLI `notes list/show/search` subcommands over the workspace vault
      (`notes-search` matrix cell 🚧: no quick switcher headlessly).
- [x] Absolute palette/step/kind commands `RunPaletteEntryAt`/
      `RunCommandStepOptionAt`/`SelectColumnEditorKindAt` (model + GPUI
      clicks + Parallax taps; select-and-run is atomic, no dispatch race).
      GPUI interactive direct calls now reduce to the pencil preselect.
- [x] CLI `notes links`/`notes backlinks` (completes the `notes-browse`
      group for CLI; matrix ✅, `CliFrontend` claims it).
- [x] Parallax note Links/Backlinks sections with tap-to-follow/open
      (host tests + emulator capture `notes-links-dark.png`).
- [x] Parallax live-preview notes surface (inline per-line field for the
      cursor line, pretty lines elsewhere, tappable pretty links; GPUI/TUI
      landed the same model; emulator-verified, `notes-links-dark.png`).
- [x] Vim mode (`keybindings.vim_mode`): grid `hjkl`/`g`/`G` through the
      command layer (all shells), TUI notes `j`/`k`/`gg`/`G`/`gf` sequences,
      and `f` follow-first-link in the TUI notes list for non-vim mode.
- [x] Parallax async startup; zero production `block_on` (#161).
- [x] Parallax sort/filter chrome: header sort/filter actions wired
      through dispatch (selected-column controls + filter draft row).
- [x] Parallax notes search panel: unified quick switch + full-text
      search over the shared model from the drawer.
- [x] Parallax command-layer cleanup: navigation/cancel/kind cycling (#158).
- [x] `Command::SelectCell` (model + Parallax + GPUI clicks) (#166).
- [x] Android persistence via app files dir (#163).
- [x] Vault file watcher in GPUI + TUI (#148).
- [x] Rising Bars icon tints — **reverted** (#155 → #162): monochrome
      remains the shipped treatment.
