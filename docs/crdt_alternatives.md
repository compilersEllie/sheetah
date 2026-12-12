# CRDT library alternatives to Loro

Follow-up to [`loro_collaboration_research.md`](loro_collaboration_research.md):
we evaluated Loro first, but its 1.20.0 tree drags advisory-flagged
`heapless` 0.7/0.8 into any lockfile that contains it (patched only in
heapless >= 0.9.4; tracked upstream in
[loro-dev/loro#818](https://github.com/loro-dev/loro/issues/818)), which
fails this repo's `cargo audit --deny warnings` CI gate. This note asks
whether another Rust CRDT library avoids that problem without giving up
the semantics the spike proved we need. No production code is proposed
here; the spike in [`spikes/loro-spike/`](../spikes/loro-spike/src/main.rs)
remains the Loro evidence base.

- Date: 2026-12-12.
- Versions checked (scratch lockfiles generated today, advisory DB of
  1,641 advisories): `loro 1.20.0`, `automerge 0.12.0`,
  `autosurgeon 0.14.0`, `yrs 0.28.2`, `diamond-types 1.0.0`.
- Every library claim cites its primary source (docs.rs / upstream repo).
  Dependency and audit claims were measured locally.

## TL;DR

- **Automerge (+ autosurgeon) is the credible fallback.** Its tree is
  audit-clean today (no heapless at all), the document model (maps, lists,
  text, counters) fits a spreadsheet, and history is first-class (hash-DAG
  of changes, heads as frontiers, `diff(before_heads, after_heads)`).
  Costs: the Rust core API is explicitly "low level and not well
  documented" (upstream README), with autosurgeon as the intended Rust
  layer — and autosurgeon is whole-value reconcile/hydrate with *no
  incremental updates*; and there is no built-in undo manager in the Rust
  core, so undo is app-built from diffs.
- **Yrs is also credible, with different trade-offs.** Its tree has exactly
  one audit warning (`smallstr` unmaintained, RUSTSEC-2026-0215 — a
  warning, not an unsoundness advisory, but still fatal under
  `--deny warnings`). It has a real `UndoManager` (time-window batching,
  origins, scoped shared types) and a mature sync/awareness protocol from
  Yjs, but the undo manager is not `Send`/`Sync`, and list moves are
  delete+insert at the protocol level (no movable-list primitive).
- **Diamond Types is text-only** ("currently only supports plain text
  documents", docs.rs) — set aside for the spreadsheet model.
- **Recommendation unchanged, with a named fallback:** keep Loro primary
  (best-fit primitives: movable lists, mergeable children, grouped
  peer-local undo, frontiers) and treat Automerge as the standing fallback
  if the heapless gate (loro#818) stalls. If we spike a second library,
  Automerge+autosurgeon is the one to run the same scenario suite against.

## Comparison

Measured locally today (scratch crates, `cargo audit` against a
1,641-advisory DB):

| | Loro 1.20.0 | Automerge 0.12.0 | + autosurgeon 0.14.0 | Yrs 0.28.2 | Diamond Types 1.0.0 |
| --- | --- | --- | --- | --- | --- |
| Lockfile crates | ~120 (spike tree) | 44 | 51 | 46 | — (not measured) |
| `cargo audit` | **19 warnings** (heapless 0.7.17/0.8.0 unsound ×9 advisories ×2 versions, atomic-polyfill unmaintained) | **clean** | **clean** | 1 warning (`smallstr` unmaintained) | not measured |
| Heapless in tree | 0.7.17 via postcard, 0.8.0 via loro-delta | none | none | none | not measured |
| Document model | Map (LWW), List, MovableList, Text, Tree, Counter | Map, List, Text, Counter (object graph by `ObjId`) | Rust structs ↔ doc via derive (`Reconcile`/`Hydrate`) | YMap, YArray, YText, YXml, references | Text/list only |

### Automerge (+ autosurgeon)

Primary sources: upstream README
(<https://raw.githubusercontent.com/automerge/automerge/main/README.md>),
docs.rs `automerge` and `autosurgeon` indexes
(<https://docs.rs/automerge/latest/automerge/>,
<https://docs.rs/autosurgeon/latest/autosurgeon/>).

- **Model & sync.** A document is a graph of maps/lists/text/counters
  addressed by `ObjId`s; changes form a hash-linked DAG, `heads` are the
  frontier equivalent, and `diff(before_heads, after_heads)` produces
  patches between versions. Sync has a dedicated stateful protocol
  (`SyncDoc::generate_sync_message` with a caller-held sync state, in
  `automerge::sync`), plus whole/incremental save-load
  (`save`/`load`, `save_incremental`/`load_incremental`) — bytes in/out,
  like Loro.
- **Conflicts are preserved, not silently resolved.** Automerge keeps
  concurrent values for a map key as multiple observed values (the
  autosurgeon docs show a conflicted list element with two `id`/`name`
  values). For spreadsheet cells that means a conflict *policy*/UI
  decision (show both? pick by lamport? last-writer flag) instead of
  Loro's silent LWW winner. Richer, but more product surface.
- **Moves.** Lists support insert/delete; there is no movable-list
  primitive. Autosurgeon's `#[key]` attribute gives list elements stable
  identity by an `id` field, which makes insert/remove/move reconcile
  correctly — but identity is app-assigned, and reconcile is whole-value:
  autosurgeon "does not handle incremental updates" and requires
  re-hydrating structures after remote changes (docs.rs). That fits a
  rebuild-on-diff projector (our spike showed rebuild is too slow for
  interactive edits at 1,000 rows), not an incremental one — unless we
  bypass autosurgeon and drive the core diff/patch API ourselves.
- **Undo.** No undo manager in the Rust core (no `undo` API in
  automerge 0.12.0; the transaction-level `rollback` only aborts
  uncommitted work). Undo would be app-built: record heads before/after
  each command and apply the inverse diff as a new change (the approach
  of the JS `automerge-repo` UndoManager). Feasible — our Loro spike
  projector already applies diffs incrementally — but it is *our* code to
  write and test, including the remote-intervening semantics Loro's
  manager handles out of the box.
- **Rust ergonomics.** Upstream is candid: the Rust API is "low level and
  not well documented", oriented around the JS/WASM wrapper; Rust apps
  are pointed at autosurgeon. Autosurgeon's derive model is genuinely
  attractive for Sheetah-shaped structs (tables/rows/fields as Rust
  types with `#[key]` lists), if whole-value hydrate fits the session
  reload model.
- **Audit:** clean today (44 crates core / 51 with autosurgeon, no
  heapless). This is Automerge's decisive advantage right now: it could
  enter the shipped lockfile today without an audit exception.

### Yrs (Yjs in Rust)

Primary sources: docs.rs `yrs` 0.28.2 (`UndoManager`, `Doc`, `sync`,
`awareness`) — <https://docs.rs/yrs/latest/yrs/undo/struct.UndoManager.html>.

- **Model & sync.** Shared types `YMap`/`YArray`/`YText` (plus XML types
  and references) created by name on the doc (`get_or_insert_map` etc.),
  edited inside transactions (`transact_mut`, optionally with an origin).
  Sync is the Yjs protocol: state vectors, `SyncStep1`/`SyncStep2`
  messages, update v1/v2 encoding — bytes in/out, transport-owned, with
  matching awareness/presence (`yrs::awareness`) in the same crate. Of
  the three, Yrs has the most mature *presence* story on paper, though
  (like Loro's `EphemeralStore`) we have not compiled it yet.
- **Undo.** Built in: `UndoManager` over scoped shared types, batching by
  capture-timeout window with explicit `reset()` batch boundaries and
  origin include/exclude filters — conceptually our "one undo step per
  dispatched command" maps to `reset()` after each dispatch. Two costs:
  the manager is `!Send`/`!Sync` (auto-trait section of its docs page),
  which fights Sheetah's cloneable, spawn-friendly session handles; and
  undo functions come in async (`undo().await`) and blocking variants
  with documented deadlock hazards around concurrent transactions.
- **Moves/deletes.** Arrays are insert/delete lists; a move is
  delete+insert (new identity), so concurrent move-vs-edit semantics are
  the weak spot — the same class of problem Loro's `MovableList` exists
  to solve. Row/column *order* would need the same care as Automerge.
- **Audit:** one warning — `smallstr 0.3.1` unmaintained
  (RUSTSEC-2026-0215). Lesser than heapless unsoundness, but still fatal
  under `--deny warnings` until yrs drops/replaces `smallstr` or we
  accept a documented exception.

### Diamond Types (set aside)

docs.rs is explicit: "It currently only supports plain text documents"
(<https://docs.rs/diamond-types/latest/diamond_types/>), with a list
oplog/branch model and no map/document types. Excellent for a text
editor; for a spreadsheet every cell would be encoded as text/list ops —
strictly more modelling work than any alternative above. Not spiked.

## Spreadsheet mapping sketch (for the fallback path)

- **Automerge:** root map → table maps (by minted id) → `cells` map
  row-id → field-id → scalar (conflict policy at read time), order as
  autosurgeon `#[key]` lists or core lists of ids, formula text as
  strings, manual-schema/view/tag maps as in the Loro sketch. Undo =
  diff-inverse changes recorded per dispatch (heads before/after).
- **Yrs:** `YMap` per table, `YArray` of row/field ids for order,
  per-row `YMap` for cells, `UndoManager` scoped to the table's shared
  types with `reset()` per dispatch. Moves need delete+insert identity
  care; `!Send` undo manager needs a home (e.g. owned by the session
  actor, never cloned across threads).

## What would change the ranking

- Loro: heapless bump landing upstream (loro#818) removes its only
  shipping blocker and it returns to clear-first on primitives.
- Automerge: an incremental-update story in autosurgeon, or a maintained
  Rust undo manager, would close most of its gaps; conflict-preservation
  may also turn out to be a *feature* for cells (visible conflicts beat
  silent LWW for user data) — worth a product opinion.
- Yrs: dropping `smallstr`, a `Send` undo manager, and movable-list
  semantics would each move it up; the Yjs ecosystem (awareness,
  providers) remains its structural advantage if we ever need browser
  interop.

## Sources

- Loro evaluation: [`loro_collaboration_research.md`](loro_collaboration_research.md),
  [`loro_adoption_plan.md`](loro_adoption_plan.md) (ADR gates).
- Automerge: <https://github.com/automerge/automerge> (README: status,
  Rust API guidance, autosurgeon pointer),
  <https://docs.rs/automerge/latest/automerge/>,
  <https://docs.rs/autosurgeon/latest/autosurgeon/> (Reconcile/Hydrate,
  `#[key]`, no-incremental-updates caveat).
- Yrs: <https://docs.rs/yrs/latest/yrs/undo/struct.UndoManager.html>
  (batching, origins, scopes, `!Send` auto-traits, deadlock notes),
  <https://docs.rs/yrs/latest/yrs/> (crate index, sync/awareness modules).
- Diamond Types: <https://docs.rs/diamond-types/latest/diamond_types/>
  (text-only scope).
- Local measurements (2026-12-12): scratch lockfiles for `automerge 0.12.0`
  (44 crates, audit clean), `autosurgeon 0.14.0` (51 crates, audit clean),
  `yrs 0.28.2` (46 crates, 1 warning: RUSTSEC-2026-0215 `smallstr`),
  `loro 1.20.0` (heapless 0.7.17 + 0.8.0 + atomic-polyfill, 19 warnings).
