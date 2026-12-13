# Performance queue

Ranked work queue from the 2026-12-13 audits (model/SQLite, GPUI+Parallax
render, TUI render, notes/search/markdown). Each slice lands only with its
regression gate green: the existing test suite for the touched crates, a
criterion bench added or re-run for the path it changes, and before/after
numbers recorded in the slice commit message. Line references are to `main`
at 3cdc83b.

## How to run the benches

```bash
cargo bench -p sheetah-model --locked --features test-support --bench hot_paths
cargo bench -p sheetah-model --locked -- --sample-size 10 --measurement-time 2 --warm-up-time 1
```

Baselines measured 2026-12-13 (short-sample criterion runs, this machine;
re-measure with defaults before quoting in a commit):

| Bench | Baseline |
| --- | --- |
| `TreeView` full flatten (1k nodes) | 13.1µs |
| `TreeView` incremental rename | 6.1µs |
| `ComputePool` round trip | 4.7µs |
| `SessionWorker` round trip | 4.1µs |

Already landed before this queue: rusqlite work runs on the shared compute
pool, the spreadsheet cell-search index is keyed by `(cells_version, table_id)`,
`TreeView` flattening is incremental, and markdown/search results are cached
(the caches' hit costs are slices 1 and 4 below).

Slice 1 landed 2026-12-13 on `perf/queue`. Before/after (short-sample
criterion, same machine): `dependency_order` 1k chain 13.23ms → 867µs;
`find_literal` over 500 docs 1.35ms → 169µs; `find` regex 533µs → 345µs;
`fuzzy_score` 274ns → 112ns. Column widths are unchanged for short cells
(the hybrid counter keeps `chars().count()`'s fast path there and only
caps the scan for long texts; equivalence is unit-tested). The regex
bench still compiles once per query inside `TextSearchIndex::find`; the
per-hit compiles removed in 1a were in `note_search::match_range`.
Gate: workspace tests pass (model 722 incl. one new test, gpui 37,
parallax 58, tui 76), clippy `-D warnings` clean, GPUI goldens pass
unchanged under `SHEETAH_GOLDEN_SCREENSHOTS=1`.

## Slice 1 — Quick wins (low risk, no API change)

- [x] 1a (model): hoist `references(&cell.formula)` out of the inner loop in
  `dependency_order` (`formula.rs:215` allocates a `Vec` per pair);
  move-not-clone the undo
  `before` capture (`session.rs:3887`, `:3656`); early-exit char counting at
  the 32-char clamp in `desired_column_widths` (`session.rs:353`);
  dedupe trigrams per document at index time and compute query trigrams once
  in `candidates` (`search_index.rs:83`, `:178`); compile a search regex once
  and thread it through `match_range` instead of per hit
  (`note_search.rs:156`); merge fuzzy/body hits via a uid map instead of
  linear scans (`note_search.rs:240`).
  Gate: `cargo test -p sheetah-model`, new `hot_paths` benches
  (dependency order, trigram/regex search, markdown cache hit, column
  widths) recorded before/after.
- [x] 1b (shells): GPUI editor line-start/selection computed once per frame
  (`sheetah-gpui/src/main.rs:3139`); Parallax `rescan_conversions` early
  return when no conversions are in flight (`sheetah-parallax/src/lib.rs:3619`);
  TUI `looks_like_markdown` gate before per-cell markdown rendering
  (`sheetah-tui/src/ui.rs:288`); drop Parallax's guaranteed extra render on
  last-opened persistence (`lib.rs:5063`).
  Gate: per-shell tests (`sheetah-gpui`, `sheetah-parallax`, `sheetah-tui`)
  plus golden screenshots unchanged (these fixes must not alter output).

## Slice 2 — Cheap state snapshots (medium-high risk, API change)

`SpreadsheetSession::state()` (`session.rs:1162`) and `NotesSession::state()`
(`notes_session.rs:504`) deep-clone the whole state under lock; shells call
them 3–8× per keypress/frame (worst in Parallax, which also clones on every
worker submission for pending snapshots). Two steps:

- [x] 2a: small read accessors (`tables()`, `input_mode()`, selected note uid,
  workspace dir, keymap context) so key handling and sync checks never clone.
  Landed 2026-12-13: `with_state` scoped borrows plus named accessors on
  both sessions (`tables`, `table_id`, `input_mode`, `workspace_dir`,
  `palette_or_step_open`, `path_prompt`, `column_editor`, `next_view_name`,
  `dimensions`, `cells`, `active_table_name`; notes: `selected_uid`,
  `selected_note`, `body_line_offset`, `visible_note_count`,
  `visible_note_id_at`, `note_summaries`, `next_note_name`,
  `first_note_link_target`, `draft_line`), with agreement tests against the
  `state()` snapshot in both session test modules. All non-render production
  clone sites migrated: TUI loop/key handling (sync, last-opened check,
  workspace sync, follow-link, vim jumps, keymap resolution), GPUI
  `handle_key`/`run_command`/dialog openers/workspace sync, and Parallax
  worker-submit snapshots, IME autosave paths, palette/event handlers, and
  tree loading. Remaining `.state()` clones are the render paths (2b) and
  tests. Gate: workspace tests pass (model 724, gpui 37, parallax 58,
  tui 76), clippy clean, GPUI goldens unchanged.
- [x] 2b: `Arc<State>` copy-on-write snapshots or a `state_version` counter
  with shell-side snapshot caching, re-cloning only on version change.
  This is what makes the render-path clones (one per GPUI render, ~6 per
  Parallax render, TUI draw clones) cheap; `state clone` bench in
  `hot_paths` (367µs at 1k×8) is its regression measure.
  Landed 2026-12-13 as copy-on-write: both sessions store
  `Mutex<Arc<State>>`; `state()` returns the `Arc` (refcount bump,
  measured 22.7ns at 1k rows vs 367µs for the old deep clone), and all
  internal mutation goes through a `CowGuard` whose `DerefMut` calls
  `Arc::make_mut` — in-place when no shell snapshot is outstanding,
  one copy when a render snapshot is alive. Shells needed only
  move-out-of-`Arc` fixes (`.clone()` on owned fields, accessor swaps);
  render helpers keep taking `&SpreadsheetState` via deref coercion.
  Snapshot-stability tests in both session test modules pin the
  semantics. Gate: workspace tests pass (model 724, gpui 37, parallax
  58, tui 76, conformance 5), clippy clean, GPUI goldens unchanged.

## Slice 3 — Incremental SQLite persistence (high risk/effort)

`flush()` (`backends/sqlite.rs:1230`) deep-clones the whole in-memory mirror
on the async thread, then DROP/CREATEs every data table and re-INSERTs every
cell (re-parsing each via `sql_value`) — and the session calls it after
nearly every mutation (~25 sites in `session.rs`), sometimes redundantly
after `set_cell`'s single-row UPDATE fast path (`session.rs:2310`).

- [x] Drop the redundant session flush after a successful `set_cell`.
  Done effectively rather than by deleting the call: with dirty tracking
  (below) the post-commit flush is a flag check when nothing is owed —
  `set_cell`'s fast-path UPDATE already persisted the cell, and recalc
  writebacks bind the same formula TEXT, so a typical commit flips no
  dirty flags and the flush is a ~300ns no-op.
- [x] Dirty tracking per table/metadata so flush rewrites only changed tables;
  prepare each INSERT once; wrap the mirror in `Arc` to kill the pre-flush clone.
  Landed 2026-12-13: `SqliteBackend` tracks dirty tables, a meta flag, and
  removed data-table names; `flush` snapshots only dirty tables' data
  (clean tables are never cloned) and `flush_connection` rewrites only
  those, drops only removed tables, touches metadata only when flagged,
  and prepares each INSERT once. `set_data` compares before/after SQL
  representations so cache-only writebacks dirty nothing; `set_cell` marks
  dirty around its UPDATE and unmarks only if it introduced the flag.
  Also: `recalculate` probes borrowed refs for formula cells and skips
  the whole-grid clone entirely when a table has none.
  Bench (4 tables, ~500 rows): Save/flush 2.25ms → 322ns clean;
  cell commit 2.36ms → 63µs.
- [ ] Delta-based undo (inverse cell/spec changes) instead of whole-table
  captures, and a byte cap on history (today: 100 captures × whole table).

Gate: full `sheetah-model` suite incl. SQLite persistence/undo tests, a
flush bench over a seeded multi-table database, and an unchanged on-disk
format (existing `sheetah.sqlite` files must still open).
Landed gate for the two items above: model 721 incl. the
reload-after-every-command SQLite tests, workspace suites green, clippy
clean, GPUI goldens unchanged (one flaky settle failure, pass on rerun);
on-disk format untouched — incremental flush writes the same tables and
columns as the full rewrite.

## Slice 4 — Incremental notes vault (medium risk/effort)

The file store cache is all-or-nothing (`note_store.rs:406`): any one changed
file — including every own save, which invalidates at `note_store.rs:543` —
re-reads and re-parses every note (YAML 3× per file), and hits still
deep-clone every note. `load_note_view` multiplies this per embed
(backlinks + each `resolve_link` re-enters the vault), and watcher refresh
(`notes_session.rs:631`) invalidates the search index even on no-ops.

- [x] Per-file `Arc<ParsedNote>` reuse keyed by stamp diff; name/alias and
  backlink indexes built once per snapshot; own writes update one entry.
  Landed 2026-12-13: `VaultSnapshot` (by-uid/by-name/links-by-target
  indexes plus cached summaries) over per-path `Arc<ParsedNote>`s; rebuilds
  re-read only changed/new files (identity repair runs over the combined
  set unchanged, one frontmatter parse saved per changed file), and
  `put_note`/`remove_note` update the cache in place. In-memory store
  caches parsed notes on write likewise. Bench (100-note vault): save
  flow (put + list + backlinks) 2.34ms → 776µs.
- [x] Incremental search index (per-uid add/remove) instead of total rebuild
  after any save/refresh; build from one snapshot, not N `get_note` calls.
  Landed 2026-12-13: `TextSearchIndex` tracks per-document trigram sets so
  replace/remove touch only that document's posting lists (500-doc
  replace bench 7.19µs → 2.56µs); `NoteStore::bodies_for` fetches bodies
  in one snapshot pass (file store) instead of N `get_note` scans;
  `save_source` point-updates the saved note's cached body (the unified
  search test now asserts zero store loads after a save). Create/delete/
  rename/refresh still invalidate — positions shift there.
- [x] Watcher passes changed paths; refresh diffs and updates only those,
  suppressing echoes of own writes.
  Landed 2026-12-13: `NotesSession::refresh_changed` filters to
  root-level note files, escalates to full refresh only when summaries
  or the selected source actually changed, otherwise point-updates
  search bodies (and re-runs an open search) leaving status untouched.
  GPUI/TUI watchers carry coalesced path lists; the TUI banks paths
  while in Tables view and applies them on entering Notes.
- [x] Markdown cache returns `Arc<MarkdownDocument>` with LRU eviction
  instead of deep-clone-on-hit with clear-all at 256 (`markdown.rs:255`).
  Landed 2026-12-13 as `Arc` hits with FIFO eviction (hit bench
  ~5.6µs → 524ns on a ~2.8KB document); shells iterate the shared
  document by reference.

Gate: notes session/store/search test suites, a vault bench (seeded temp
vault: save one note, backlinks for a hub note with embeds, search after
one edit), identity-repair behaviour unchanged.
Landed gate: model 722 incl. identity-repair, search-cache, and new
`refresh_changed` suites; workspace suites green, clippy clean, GPUI
goldens unchanged.

## Slice 5 — Viewport slicing / virtualization (large, high risk)

No shell virtualizes: GPUI builds an element per cell for all rows in a
non-scrollable container (`sheetah-gpui/src/main.rs:2300`), Parallax builds
all rows×cols into a `ScrollView` (`lib.rs:4832`), the TUI builds all rows
before ratatui clips (`sheetah-tui/src/ui.rs:190`). Slice to the visible
window (GPUI `uniform_list` for the fixed-height grid; windowed rows/lines
elsewhere), memoize column widths by `cells_version`, and take only the
markdown-cache hit path for visible cells.

Gate: golden screenshots regenerated only where intended, keyboard
navigation into unrendered rows exercised by shell tests, frame-cost bench
or screenshot harness timing at 10k rows recorded in the commit.

## Tracking

`docs/tasks.md` §8 links here. Update this file's checkboxes and the tasks
entry in the same commit that lands each slice.
