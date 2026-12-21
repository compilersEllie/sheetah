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

## Regression requirements (CI gate)

`scripts/check_bench_regression.py` runs in the `rust` workflow against
dev-profile bencher output (executor + tree + hot_paths), deliberately
machine-independent so shared runners do not flake:

- **Presence:** every expected bench must run (a deleted/renamed bench fails).
- **Per-bench ceilings:** dev-profile medians measured 2026-12-14 with
  several-x headroom. They catch blowups back to pre-slice costs, not noise:
  `dependency_order` 60ms (dev median 20.1ms), `desired_column_widths` 2ms
  (0.36ms), `find_literal` 15ms (3.8ms), `find` regex 40ms (9.3ms),
  `render_markdown_cached hit` 200µs (17µs), `fuzzy_score` 5µs (0.5µs),
  `session.state()` owned clone 500µs (dev medians 135–176µs on shared
  CI runners, 2026-12-15), vault listings 10ms
  (1.6ms warm / 1.8ms after one put_note), command->ready dispatch
  (MoveSelection 50ms small/medium/1k, StartEdit 50ms, edit cycle/AddRow/palette
  100ms, Undo-Redo/mixed/seeded-random sequence 2000ms dev-profile ceilings;
  representative small/medium/large + deterministic mixed/seeded-random fixtures
  in `hot_paths`, all required by `check_bench_regression.py`). Everything else
  keeps the generic 100ms ceiling.
- **Ratio guards** (the architectural wins, on any machine):
  incremental tree rename < full flatten; `session.state()` owned clone
  ≤ 0.6× an 8-table owned clone (one-table clone — cloning every table
  collapses this to ~1); 4-table one-cell flush ≤ 2× the 1-table flush (slice 3 —
  measured 20.8ms vs 20.3ms in dev, since only the touched table rewrites);
  vault listing after one own write ≤ 2× the warm-cache listing (slice 4 —
  1.78ms vs 1.56ms in dev; a full rescan made it ~4× in release).
- **Optional absolute baseline:** `--baseline <file.json>` with
  `--tolerance` (default: fail past 4×) for a known machine; not used in CI.

Each future slice adds its bench to `hot_paths` and a requirement above
(ceiling and/or ratio) in the same commit, plus before/after numbers in the
commit message.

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

- [x] Drop the redundant session flush after a successful `set_cell` (landed
  with the dirty tracking below: the single-cell UPDATE fast path leaves a
  clean table clean, so the session flush after a commit is a no-op).
- [x] Dirty tracking per table/metadata so flush rewrites only changed tables;
  prepare each INSERT once. Landed 2026-12-14: `SqliteBackend` marks tables
  dirty on every mirror mutator (and tags/views in a global meta flag) and
  `flush` rewrites only dirty tables — dropping removed tables' data/metadata
  — with the INSERT prepared once per table. The pre-flush clone now carries
  only the dirty subset (`InMemoryBackend::subset`); wrapping the mirror in
  `Arc` is deferred because `Backend::get`/`get_mut` return borrowed refs, so
  an interior-mutable mirror needs a trait API redesign. Bench (short-sample
  criterion, same machine): `sqlite flush after set_data one cell (4 tables
  x 1k rows)` 29.9ms → 6.7ms (−77%; the remaining cost is rewriting the one
  touched table). Failed flushes restore the dirty marks (snapshot, not take).
- [x] Delta-based undo (inverse cell/spec changes) instead of whole-table
  captures, and a byte cap on history (today: 100 captures × whole table).
  Landed 2026-12-13 for cell commits (the per-keystroke path):
  `HistoryKind::CellEdit` captures one cell + table metadata instead of
  the whole grid twice per commit; undo restores the cell, any schemas
  the edit widened, and recalcs dependents (redo recaptures a delta the
  same way). Structural commands keep whole-table captures. History now
  also has a 64MiB combined byte cap (per-entry size estimates,
  oldest-first eviction) on top of the 100-entry count cap. Bench
  (memory session, 1k rows): cell commit 331µs → 37µs on the rebased base. Note the capture
  must clone via `as_ref()` (trait-object dispatch) — cloning the
  `Box<dyn Value>` itself double-boxes and silently breaks later
  `downcast` inference; a latent instance of that pattern in the
  wholesale restore path was fixed alongside.

Gate: full `sheetah-model` suite incl. SQLite persistence/undo tests, a
flush bench over a seeded multi-table database, and an unchanged on-disk
format (existing `sheetah.sqlite` files must still open).

## Slice 4 — Incremental notes vault (medium risk/effort)

The file store cache is all-or-nothing (`note_store.rs:406`): any one changed
file — including every own save, which invalidates at `note_store.rs:543` —
re-reads and re-parses every note (YAML 3× per file), and hits still
deep-clone every note. `load_note_view` multiplies this per embed
(backlinks + each `resolve_link` re-enters the vault), and watcher refresh
(`notes_session.rs:631`) invalidates the search index even on no-ops.

- [ ] Per-file `Arc<ParsedNote>` reuse keyed by stamp diff; name/alias and
  backlink indexes built once per snapshot; own writes update one entry.
  Own-write part landed 2026-12-14: the file-store cache holds
  `Arc<ParsedNote>` snapshots and `put_note`/`remove_note` update the one
  entry (stamp, path, eviction on rename/name-takeover) instead of
  invalidating the whole cache, so the next listing does not re-read the
  vault. Bench (200 seeded notes, short-sample): `vault list_notes after
  one put_note` 4.27ms → 1.14ms release (−73%), ratio to warm-cache listing
  4.0× → 1.1× (dev: 1.78ms vs 1.56ms warm). Regression requirement in
  `check_bench_regression.py`: 10ms dev ceiling + ≤2× warm-cache ratio.
  Per-file reuse on external edits, and snapshot name/backlink indexes,
  remain below.
  Remainder landed 2026-12-14: rebuilds reuse parsed notes for
  stamp-unchanged files (identity repair runs over the combined set
  unchanged) and build by-uid/by-name/links-by-target indexes plus
  cached summaries once per snapshot; stamp scans stat concurrently.
  Bench (200-note vault, short-sample): listing after one external edit
  ~47.6ms → 922µs; warm listing 586µs and after-put 760µs stay within
  the regression gates above (≤2× warm ratio, 10ms dev ceiling).
- [x] Incremental search index (per-uid add/remove) instead of total rebuild
  after any save/refresh; build from one snapshot, not N `get_note` calls.
  Landed 2026-12-14: `TextSearchIndex` tracks per-document trigram sets
  (replace-one-doc bench 2.7µs after, was 7.2µs with scan-all removal);
  `NoteStore::bodies_for` fetches bodies in one snapshot pass;
  `save_source` point-updates the saved note's cached body (unified
  search test asserts zero store loads after a save). Create/delete/
  rename/refresh still invalidate (positions shift).
- [x] Watcher passes changed paths; refresh diffs and updates only those,
  suppressing echoes of own writes.
  Landed 2026-12-14: `NotesSession::refresh_changed` filters to
  root-level note files, escalates to full refresh only when summaries
  or the selected source actually changed, otherwise point-updates
  search bodies (re-running an open search) leaving status untouched.
  GPUI/TUI watchers carry coalesced path lists; the TUI banks paths in
  Tables view and applies them on entering Notes.
- [x] Markdown cache returns `Arc<MarkdownDocument>` with LRU eviction
  instead of deep-clone-on-hit with clear-all at 256 (`markdown.rs:255`).
  Landed 2026-12-14 as `Arc` hits with FIFO eviction (hit bench
  ~490ns on a ~2.8KB document, was ~5.6µs deep clone under lock).

Gate: notes session/store/search test suites, a vault bench (seeded temp
vault: save one note, backlinks for a hub note with embeds, search after
one edit), identity-repair behaviour unchanged.
Landed gate: model 729 incl. identity-repair, search-cache, and new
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

- [x] Memoize column widths by `cells_version` (model, all shells benefit).
  Landed 2026-12-14: `SpreadsheetState` carries an interior-mutable cache
  keyed by cells version, table, dimensions, sort/filters, headings, and
  a row-order hash. Steady-state bench (1k×8): ~63µs → 1.2µs per frame.
- [x] TUI viewport slicing (stateless). Landed 2026-12-14: grid and notes
  sidebar build only the visible window (`visible_range`, mirroring
  ratatui's offset-0 scroll behavior exactly, so small-table rendering is
  unchanged); links/backlinks lists take only the visible count. Unit
  test pins the windowing; existing draw tests pass unchanged.
- [ ] GPUI grid (`uniform_list` + scroll state) and Parallax grid
  windowing. GPUI row heights are content-derived and the grid pane's
  pixel height is only known at layout time, so correct slicing needs
  scroll-state work (`uniform_list`), not an estimate — deferred as the
  large/high-risk remainder. Parallax's `ScrollView` hides its offset
  from app code the same way.

Gate: golden screenshots regenerated only where intended, keyboard
navigation into unrendered rows exercised by shell tests, frame-cost bench
or screenshot harness timing at 10k rows recorded in the commit.
Widths/TUI items above: goldens unchanged, shell suites green.

## Tracking

`docs/tasks.md` §8 links here. Update this file's checkboxes and the tasks
entry in the same commit that lands each slice.
