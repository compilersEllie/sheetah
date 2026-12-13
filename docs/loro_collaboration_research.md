# Loro collaboration research

Research for a possible P2P collaborative-editing foundation for Sheetah, written
against primary sources only, plus a throwaway spike prototype
(`spikes/loro-spike/`, a standalone crate outside the workspace so its
dependency tree stays out of the shipped lockfile — see § Spike results)
whose observed results are recorded in § Spike results below.

- Date: 2026-12-12.
- Context: branch `feat/loro-spike`, based on `origin/main` after the
  spreadsheet undo/redo work (#152, see [`commands.md`](commands.md) § Undo / redo).
  Collaboration is listed as a parking-lot gap in
  [`table_roadmap.md`](table_roadmap.md) ("collaboration (loro)").
- Loro version described: **1.20.0**. `docs.rs/loro/latest` resolved to 1.20.0 on
  2026-12-12 (<https://docs.rs/loro/1.20.0/loro/>), so citations below use the
  versioned 1.20.0 URLs. The `loro.dev` tutorial/concepts pages are mostly written
  against the JavaScript API; where they conflict with the Rust API docs, the Rust
  docs are treated as governing for Sheetah and the conflict is called out.
- Every Loro claim cites its owning primary-source URL inline. Sheetah claims cite
  the local file that owns the behaviour.

## TL;DR verdict

Loro is a plausible foundation for Sheetah collaboration, but it is not a drop-in
replacement for the `Backend` trait or for the current undo history. The throwaway
spike has now run (§ Spike results) and supports proceeding to a design for a
Loro-backed placement (§5.6) with mergeable children, stable minted IDs, and
order-list existence — do not adopt yet; the unanswered spike questions below
(placement, persistence checkpointing, projection, platforms) gate adoption.

- **Fit, with disciplined modelling.** Loro's containers map onto spreadsheet
  entities — maps for records, movable lists for row/column order, text for long
  cell text — only if stable, peer-safe entity IDs and mergeable map children are
  used. The documented pitfall is real and central: a regular child container
  created at a map key by two peers concurrently is *not* merged; one branch is
  hidden by the map conflict rule, and undoing its deletion reconstructs a *new*
  container that remote edits to the original never join
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html>,
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>).
- **Undo is local-peer-only and in-memory.** `UndoManager` undoes only the bound
  peer's own operations, survives remote edits by leaving parts a collaborator now
  owns, and skips steps that would change nothing
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>). That matches the
  shape of Sheetah's current per-session undo (`sheetah-model/src/session.rs`),
  but the mechanism must replace the `RestorePoint` wholesale-restore on any
  Loro-backed table: restoring a full-table snapshot would clobber concurrent
  remote edits.
- **Undo history does not survive a new `UndoManager`.** In the 1.20.0 source,
  `UndoManager::new` seeds the manager at the peer's current oplog counter end
  with empty stacks; ops already in the document are not replayed into steps
  (<https://docs.rs/loro-internal/1.20.0/src/loro_internal/undo.rs.html>,
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>). So
  snapshot-load + new manager (the normal restart path) starts with empty undo,
  exactly like Sheetah today — acceptable only if that remains the product
  expectation. This is an implementation-source finding, not a documented public
  contract; the spike pin-tested it against 1.20.0 and confirmed it for
  snapshot, shallow-snapshot, and updates imports (question 1, § Spike results).
- **Peer identity is the app's problem.** A new `LoroDoc` gets a new random peer
  ID per instance; reusing one across concurrent writers can corrupt the document
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>,
  <https://loro.dev/docs/concepts/peerid_management>). Sheetah's sequential
  `TableId`/`FieldId`/`ViewId` allocation (`next_table_id` = max + 1, same pattern
  for fields and views in `sheetah-model/src/session.rs`) collides deterministically
  between two offline peers and must not be reused as CRDT identity.
- **Sync is bytes in / bytes out.** Loro "is a pure library and does not handle
  network protocols"; storage, loading, and transport of exported bytes are the
  app's responsibility (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>).
  Incremental sync is `export(ExportMode::updates(&their_vv))` + `import`
  (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>), with root-diff
  subscriptions for projection into session state
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>).
- **Presence exists in the Rust crate, despite one stale summary line.** The crate
  index says ephemeral state is "Not currently provided in the Rust crate"
  (<https://docs.rs/loro/1.20.0/loro/>), but the same version's `awareness`
  module documents `EphemeralStore` as the recommended presence API and marks the
  legacy `Awareness` type deprecated since 1.4.6
  (<https://docs.rs/loro/1.20.0/loro/awareness/index.html>,
  <https://docs.rs/loro/1.20.0/loro/awareness/struct.Awareness.html>). The spike
  should compile against the public re-export to confirm which statement the
  pinned version supports (question 15).
- **Shallow snapshots trade history for size, irreversibly for the truncated
  part.** A shallow snapshot keeps only history since the given frontiers;
  `revert_to` before the shallow start fails, and peers can only sync from
  versions after the shallow point
  (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>,
  <https://loro.dev/docs/concepts/shallow_snapshots>).

## Primary-source findings

### 1. `LoroDoc` core

#### 1.1 Peer IDs: generation, stability, cloning hazards

- `PeerID` is a `u64`, "unique id for each peer. It's a random u64 by default"
  (<https://docs.rs/loro/1.20.0/loro/type.PeerID.html>, via
  <https://docs.rs/loro/1.20.0/loro/>). The concepts page states a new peer ID is
  generated for each `LoroDoc` instance "even when loading same document"
  (<https://loro.dev/docs/concepts/peerid_management>).
- `set_peer_id` pitfalls, from the Rust docs: never reuse the same PeerID across
  concurrent writers (multiple tabs/devices) because duplicate PeerIDs "can
  produce conflicting OpIDs and corrupt the document"; do not assign a fixed
  PeerID to a user or device without strict single-ownership locking; prefer the
  default random PeerID per process/session
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.set_peer_id>).
- If a PeerID is intentionally reused, the local document data must be persisted
  alongside it and loaded *before* fetching or applying remote updates, or the
  next local op can reuse an existing `(peerId, counter)` operation ID
  (<https://loro.dev/docs/concepts/peerid_management>). On the receiving side,
  importing bytes whose ops differ from existing ops with the same IDs returns
  `LoroError::UsedOpID` and changes nothing; repeating identical ops is a no-op
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.import>).
- An op's identity is `(peer, counter)` — `ID { peer: u64, counter: i32 }`
  (<https://docs.rs/loro/1.20.0/loro/struct.ID.html>). Counters are per-peer,
  monotonic, starting at 0 (<https://loro.dev/docs/concepts/peerid_management>).
- `LoroDoc::clone()` is a **reference clone**: the clone shares the same
  underlying document. A deep copy is `fork()`, which duplicates the document
  with a *different* PeerID in O(n) time and space
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>).
  Sheetah implication: handing a cloned `LoroDoc` to a second simulated peer in
  tests, or to a second window, does not create an independent peer — use
  `fork()` (new peer) or export/import into a fresh doc.
- `UndoManager` is bound to the peer ID at construction and tracks that one peer;
  the tutorial states changing the document's peer ID clears the undo and redo
  stacks (<https://loro.dev/docs/advanced/undo>), and the Rust docs say to keep
  the peer_id stable while an `UndoManager` is in use
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>).

#### 1.2 Transactions and commit grouping

- There is a transaction behind every operation; it auto-commits when the user
  invokes `export` or `import`, and events are sent after commit
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.commit_with>).
  Explicit triggers are `commit()`, `export(mode)`, `import(data)`, and
  `checkout(version)` (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.commit>).
- Loro transactions are explicitly **not** ACID database transactions: "There is
  no rollback or isolation; they are a grouping mechanism for events/history"
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.commit>). The
  event tutorial says the same: they bundle related operations and emit events
  as one batch, and "There is no rollback mechanism if an operation fails"
  (<https://loro.dev/docs/tutorial/event>).
- Commit metadata: `commit_with(CommitOptions)` can set message, timestamp, and
  origin. Commit messages are persisted and replicate to peers; origins are
  local-only metadata usable for event filtering
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.commit_with>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.set_next_commit_origin>).
  An explicit empty commit swallows previously set next-commit options (they do
  not carry over); for implicit export/checkout commits they are preserved
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.commit>).
- Distinct from undo grouping: `set_change_merge_interval` merges continuous
  *local changes* into one `Change` (commit record) when within the interval in
  **seconds**, default 1000 seconds
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.set_change_merge_interval>).
  A `Change` is a grouped run of ops sharing ID (first op's ID), timestamp, and
  commit message (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.get_change>).
- Containers obtained from the doc are handles into shared state; dropping the
  `LoroDoc` invalidates associated containers, and creating/accessing a *root*
  container does not record history while creating nested containers does
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.get_map>).

#### 1.3 Checkout, revert, fork, detached state

- `checkout(&frontiers)` moves the DocState to a specific version and puts the
  document in *detached* mode: DocState is no longer synced with the latest
  OpLog version, the document is not editable, and imports are recorded in the
  OpLog without being applied to DocState until `try_attach()` /
  `try_checkout_to_latest()`
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.checkout>).
  The tutorial frames `checkout` as read-only time travel and says to reattach
  to continue editing (<https://loro.dev/docs/tutorial/time_travel>).
- Detached editing is opt-in (`set_detached_editing(true)`) and "uses a different
  PeerID for each checkout"; if a manually set PeerID already has ops after the
  checked-out version, writes return `LoroError::ConcurrentOpsWithSamePeerID`
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.set_detached_editing>).
- `revert_to(&frontiers)` is the global rollback: it generates a series of
  *local operations* that revert current state to the target version by applying
  the diff. The target must be included in the document's history; if the
  document is shallow and the target is before the shallow start, revert fails
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.revert_to>).
  Contrast with `UndoManager`, which is local-only; the Rust docs direct global
  rollback to time travel (`checkout`/`revert_to`)
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>).
- `fork()` duplicates with a different PeerID (in detached mode it forks at the
  current state frontiers); `fork_at(&frontiers)` creates a doc containing only
  history before the given frontiers. Branches merge back via `import`
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.fork>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.fork_at>,
  <https://docs.rs/loro/1.20.0/loro/>).
- Time-travel-by-timestamp needs timestamp recording, which is off by default,
  is not serialized into updates/snapshots, and must be reapplied to each new
  `LoroDoc` (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.set_record_timestamp>,
  <https://loro.dev/docs/tutorial/time_travel>).

#### 1.4 Versions: `oplog_vv`, `state_frontiers`, Frontiers, VersionVector

- `VersionVector` is "a map from PeerID to Counter. Its a right-open interval":
  `{A: 1, B: 2}` means A has 1 op and B has 2 ops, counter 1 of A is out of range
  (<https://docs.rs/loro/1.20.0/loro/struct.VersionVector.html>). It encodes/
  decodes to bytes and supports `merge`, `diff`, `sub_iter`, `includes_vv`
  (<https://docs.rs/loro/1.20.0/loro/struct.VersionVector.html>).
- `Frontiers` "keeps one id per peer. Ops of a peer are totally ordered, so when
  ids of the same peer are added, the greatest counter stands for all of them"
  (<https://docs.rs/loro/1.20.0/loro/enum.Frontiers.html>). Frontiers are the
  compact checkpoint representation used by `checkout`, `shallow_snapshot`, and
  `state_frontiers` (<https://docs.rs/loro/1.20.0/loro/enum.Frontiers.html>,
  <https://loro.dev/docs/tutorial/version>).
- `oplog_vv()` is the OpLog's version vector (everything ever imported/generated,
  including detached-mode imports); `state_vv()` / `state_frontiers()` describe
  the DocState actually visible. In detached mode or during checkout they differ
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.oplog_vv>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.state_frontiers>,
  <https://loro.dev/docs/tutorial/version>). `frontiers_to_vv` /
  `vv_to_frontiers` convert between the two forms
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.frontiers_to_vv>).

#### 1.5 Import/export modes: what each preserves and loses

`ExportMode` is `#[non_exhaustive]`. The docs frame every export as some
combination of document *history* and current *state*
(<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>):

| Mode | Carries | Loses / limits |
| --- | --- | --- |
| `ExportMode::Snapshot` | Full history and current full state. "Includes complete history and current full state." | Excludes remote ops waiting for missing causal dependencies (pending imports) (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>, <https://loro.dev/docs/tutorial/encoding>) |
| `ExportMode::updates(&vv)` | History since the given version vector only | Requires the receiver to already have the `from` history (or to treat arriving ops as pending); contains no state shortcut (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>) |
| `ExportMode::all_updates()` | All history of the document | Same as updates from the empty vector; no embedded state (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>) |
| `ExportMode::updates_in_range(spans)` | History within specified `IdSpan` ranges | Range must be chosen by the caller (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>) |
| `ExportMode::shallow_snapshot(&frontiers)` | Complete current state plus history *since* the target frontiers only | History before the frontiers is truncated: no checkout/revert to before the shallow root, and updates concurrent with the snapshot's start version cannot be imported into it (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>, <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>, <https://loro.dev/docs/tutorial/encoding>) |
| `ExportMode::state_only(None \| Some(&frontiers))` | State of the target version (latest if `None`) with a minimal set of history ("a few ops"); described as a shallow snapshot with depth 1 (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>) | Effectively no usable pre-state history; found in the 1.20.0 API beyond the three modes the tutorial names |
| `ExportMode::snapshot_at(&frontiers)` | Full history *till* the target frontiers and the state at them (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>) | Later history is excluded by construction |

Further export facts that matter for Sheetah:

- **No export mode carries undo stacks.** Exports are history/state encodings
  (<https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>); undo stacks live in
  the `UndoManager` value and are seeded from live events (see §2). Time travel
  after a shallow snapshot is therefore bounded by the shallow root for
  `checkout` purposes, and `revert_to` before that root fails outright
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.revert_to>).
  Whether a *live* `UndoManager`'s existing stacks survive importing a shallow
  snapshot into its document was not verifiable from the public docs — spike
  question 2.
- Snapshots/updates carry header checksums; corruption is detected at import
  before it can affect the document (<https://loro.dev/docs/tutorial/get_started>,
  <https://loro.dev/docs/tutorial/persistence>).
- All binary export formats can be imported via `import(bytes)`; snapshot-sized
  imports also go through `LoroDoc::from_snapshot` for `ExportMode::Snapshot`
  bytes (<https://loro.dev/docs/tutorial/encoding>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.from_snapshot>).
- **Pending imports need a sidecar.** Ops imported while causal predecessors are
  missing stay pending, are excluded from ordinary snapshot/update exports, and
  must be preserved separately with `export_pending_updates()` as one consistent
  checkpoint with the snapshot (same storage transaction/generation; replace the
  old checkpoint only after both exports succeed; record the sidecar's absence
  explicitly when it becomes `None`)
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.export_pending_updates>,
  <https://loro.dev/docs/tutorial/persistence>). `import` returns an
  `ImportStatus` whose `pending` ranges tell the caller to fetch missing
  dependencies (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.import>,
  <https://loro.dev/docs/tutorial/sync>).
- `import` auto-commits the current local transaction first
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.import>), which
  is also a commit trigger for events and undo recording (§1.2, §2).

### 2. `UndoManager` semantics

#### 2.1 Local-peer-only undo, and what remote edits do to it

- "UndoManager can be used to undo and redo the changes made to the document
  with a certain peer" and is bound to one peer; it "does not revert remote
  operations" (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>). The
  tutorial's rationale: global undo would silently delete a collaborator's
  unseen edits (<https://loro.dev/docs/advanced/undo>).
- Precise per-part rule from `undo()`: it reverts this peer's own changes that
  are still in effect. Where a collaborator's change now decides a map key, a
  movable-list element's value or position, a text style, or a tree node's
  position (or deleted that element/node), undo leaves that part as it is. Where
  this peer's change had won over a collaborator's concurrent one, undoing shows
  the collaborator's value; a tree node is the exception and goes back to where
  it was before this peer's move
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.undo>).
  `redo()` applies the same rule in the other direction
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.redo>).
- **No-effect step skipping:** each `undo()`/`redo()` call skips steps that would
  change nothing — collaborators deleted all the text it inserted, another
  peer's write won every key it set, the moved node/element was deleted or moved
  again — performs the first step that has an effect, and drops skipped steps
  with no `on_pop` call for them
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.undo>).
  Some steps are never skipped because Loro cannot tell in advance (text style
  marks, mixed insert+delete text steps, steps deleting a child container,
  steps inside hidden-but-resurrectable containers, very large steps, any step
  while detached); such a step can be consumed while generating no ops, in which
  case `undo()` returns `Ok(false)` without undoing earlier items — use
  `can_undo()` to check whether history remains
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.undo>,
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.can_undo>).
  `undo_count()` includes would-change-nothing steps, so the count is not a
  promise of visible effect
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.undo_count>).
- Sheetah mapping note: current Sheetah undo either restores a table or reports
  `nothing to undo` ([`commands.md`](commands.md) § Undo / redo). A Loro-backed
  `Command::Undo` must translate these three distinct outcomes (performed,
  consumed-without-effect/stack emptied, empty) into its status line instead of
  assuming the Rust `bool` alone says "the screen changed".
  An application error during undo rolls the inverse back, preserves the item
  for retry, and emits no events
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.undo>).

#### 2.2 Grouping: `group_start`/`group_end`, merge interval, excluded origins

- `group_start()` merges all subsequent changes into one new undo item; on a
  conflicting remote import the group is split/closed, while a remote import
  with no conflict in changed container IDs continues the group.
  `group_end()` closes it; a later `undo()` undoes the whole group
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.group_start>,
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.group_end>).
  The tutorial adds that always finishing with `groupEnd()` is required and that
  if the group already auto-closed the call is a no-op
  (<https://loro.dev/docs/advanced/undo>).
- `set_merge_interval(ms)` merges local actions taken within the interval into
  one undo step. **The Rust docs state the default is 0 (no merge)**
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.set_merge_interval>).
  The loro.dev undo tutorial (JavaScript API) shows `mergeInterval: 1000` as
  default (<https://loro.dev/docs/advanced/undo>) — treated here as a JS-wrapper
  difference, not the Rust default. Sheetah is Rust; spike question 3 pins this.
- `add_exclude_origin_prefix(prefix)`: local events whose origin matches are not
  recorded in the undo stack
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.add_exclude_origin_prefix>).
  This is the hook for recording only *some* session writes (e.g. excluding
  repair/projection writes) — but note commit origins are not persisted (§1.2).
- `on_push`/`on_pop` callbacks attach app metadata and stable cursors to each
  undo item; `top_undo_value`/`top_redo_value` and `top_undo_meta` expose the
  top item's stored value
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.set_on_push>,
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.top_undo_value>).
  In Sheetah terms this is where per-command `HistoryEntry` data (command,
  selection, active table) would have to live if `UndoManager` replaces
  `RestorePoint` entries.

#### 2.3 Stack limits

- `set_max_undo_steps(size)`: maximum number of undo steps, **default 100**
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.set_max_undo_steps>).
  This matches Sheetah's current `HISTORY_LIMIT = 100` per stack
  (`sheetah-model/src/session.rs`).
- `set_max_undo_bytes` / `max_undo_bytes` / `used_bytes`: bound and report the
  retained bytes across both stacks; `used_bytes` is an *estimate* of RAM usage
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.set_max_undo_bytes>,
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.used_bytes>).
  The public page states no default byte limit; the 1.20.0 internal source
  initializes the inner manager's byte bound to `usize::MAX` unless the doc's
  memory budget supplies one (<https://docs.rs/loro-internal/1.20.0/src/loro_internal/undo.rs.html>).
  Do not rely on a byte default without pinning it in the spike.
- Steps evicted by either limit leave the stack without `on_pop`
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.set_on_pop>).
- `pause()`/`resume()`: while paused, local edits are not recorded and checkout
  events do not clear the stacks, but import events are still composed into the
  stacks; intended around temporary read-only checkouts (close any open group
  before pausing). Unpaused checkout clears the stacks — the pause contract
  implies it, and the 1.20.0 internal source clears both stacks on checkout
  unless paused (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.pause>,
  <https://docs.rs/loro-internal/1.20.0/src/loro_internal/undo.rs.html>).

#### 2.4 The documented pitfall: deleting a map child

This is the single most important modelling finding for a spreadsheet, where
rows, columns, and cells are naturally map children.

- **Regular child** (`LoroMap::insert_container`): undoing the key's deletion
  reconstructs the deleted content in a **new container with a new ID**. Handles
  obtained before deletion still refer to the original child, and concurrent
  remote edits to that original child are *not* redirected to the reconstructed
  child, whether imported before or after the undo — e.g. deleted `{"base": 1}`,
  remote adds `"remote": 2` to the original ID, restored visible child holds only
  `{"base": 1}`. The manager's ID remapping serves undo/redo only, not incoming
  CRDT ops (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>).
- **Mergeable child** (`ensure_mergeable_map` and siblings): undoing the key's
  deletion restores the marker for the **same parent/key/type identity**, so
  retained state including concurrent edits becomes visible again in either
  import order — *provided the parent map keeps its ID*; reconstructing a regular
  ancestor also changes its mergeable descendants' IDs
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>).
- The docs' modelling advice: use mergeable children when the same map slot is
  the same logical entity; for distinct entity lifetimes use distinct entity
  keys; and if deletion must be undoable without changing identity, keep the
  container attached and undo a visibility/`deleted` field instead of removing
  the container's map key
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>,
  <https://loro.dev/docs/concepts/choose_crdt_type>).

#### 2.5 Does undo history survive a *new* `UndoManager` after importing a snapshot/doc?

**Verified from the 1.20.0 source: no — stacks start empty and pre-existing ops
are not seeded as steps.** The public constructor delegates to the internal
manager (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.new>);
in the 1.20.0 internal source, `UndoManager::new(doc)` constructs its inner
state with `UndoManagerInner::new(get_counter_end(doc, doc.peer_id()))` — the
current oplog counter end for this peer — and that inner constructor initializes
`undo_stack` and `redo_stack` to empty defaults, then subscribes to future root
events only
(<https://docs.rs/loro-internal/1.20.0/src/loro_internal/undo.rs.html>).
Consequences, all following from that construction:

- Importing a snapshot (or updates) into a doc and then creating a new
  `UndoManager` — even after `set_peer_id` back to the original author's ID —
  gives empty stacks: only edits committed *after* the manager exists are
  recorded. The internal test helper `doc_from_snapshot` in the same source file
  does exactly this pattern (import, set new peer, create manager) and then only
  undoes post-load edits
  (<https://docs.rs/loro-internal/1.20.0/src/loro_internal/undo.rs.html>).
- Dropping and recreating the manager on a live doc likewise loses history;
  there is no public API in the pages reviewed to serialize, restore, or seed
  stacks, and `record_new_checkpoint()` only checkpoints the current counter
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.record_new_checkpoint>,
  <https://docs.rs/loro-internal/1.20.0/src/loro_internal/undo.rs.html>).
- By contrast, a manager that *stays alive* across imports keeps working: import
  events are composed/transformed into its stacks (remote-wins rule, §2.1), and
  a group is ended only by a conflicting import (§2.2)
  (<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>,
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.group_start>).
- Caveat: this rests on implementation source, not a documented stability
  contract. The spike pin-tested the behaviour against 1.20.0 and confirmed
  it for snapshot, shallow-snapshot, and updates imports (question 1,
  § Spike results). The product consequence: Loro-backed undo, like
  Sheetah's #152 undo, is per-session and dies on restart — unless Sheetah
  deliberately keeps one long-lived manager per open document and treats
  "new manager" moments (load, peer change, checkout) as history resets in
  the UI.

### 3. Container semantics relevant to a spreadsheet

#### 3.1 `LoroMap`: LWW keys, regular vs mergeable children

- "`LoroMap` container. It's LWW(Last-Write-Win) Map"
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html>). Concurrent writes to
  a key are resolved by comparing Lamport logical timestamps; the tutorial
  example converges on the larger peer's value
  (<https://loro.dev/docs/tutorial/map>). A no-change `insert` of the already-
  current value records no op (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html#method.insert>).
- Map keys are strings ("map can only has string key")
  (<https://loro.dev/docs/tutorial/get_started>). Numeric Sheetah IDs must be
  string-encoded (precedent: `TaggedItem::owner_id` renders `TableId` as
  `{:032x}` in `sheetah-model/src/tags.rs`).
- Regular vs mergeable children:
  - `insert_container` creates a child with a regular op-created container ID —
    "Use this for replacement semantics or when each creation should produce a
    distinct child." Concurrently inserting different containers at the same key
    on different peers "can result in one overwriting the other rather than
    merging" (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html#method.insert_container>).
  - `ensure_mergeable_*` (map, list, movable list, text, tree, counter) creates
    a *deterministic* child for `(parent map, key, container type)`: two peers
    calling the same method with the same triple get the same child container
    ID and their edits merge in that child. Internally it writes a binary marker
    into the parent slot; if the key already holds a non-mergeable value it
    errors (`ArgErr` in Rust) and leaves the value unchanged. Calling with a
    different type at an existing mergeable key is a deliberate kind change: the
    slot activates the new type while the old child's state stays preserved
    under its deterministic ID
    (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html>).
  - Deleting a mergeable key "clears the ref and hides the mergeable child, but
    the child's state remains addressable by its deterministic id"; calling the
    same `ensure_mergeable_*` again resurfaces the preserved state
    (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html>).
  - The deprecated `get_or_create_container` creates regular (non-mergeable)
    children and carries the same concurrent-fork warning
    (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html#method.get_or_create_container>).
- The concepts guidance generalizes this: plain values for LWW replacement,
  regular children for distinct-per-creation objects, mergeable children when
  peers may lazily initialize the same logical child under one key — the child
  identity should come from logical position `(parent Map, key, type)`, not from
  whichever op created it first (<https://loro.dev/docs/concepts/choose_crdt_type>).

#### 3.2 `LoroList` vs `LoroMovableList`: set/move concurrency

- A plain `LoroList` supports insert/delete only. Simulating *set* or *move* as
  delete+insert fails concurrently: the same element set/moved by two peers
  merges into the original deleted plus two new elements
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroMovableList.html>,
  <https://loro.dev/docs/tutorial/list>). The tutorial's concrete list example:
  both peers replace index 2 concurrently, merge yields `[0, 1, 8, 9]` — both
  replacement elements survive
  (<https://loro.dev/docs/tutorial/list>).
- `LoroMovableList` adds `set(pos, value)` and `mov(from, to)` as first-class
  ops so set/move of one element converge to one element
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroMovableList.html#method.set>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroMovableList.html#method.mov>).
  The tutorial's concurrent-move example converges on the larger peer's
  destination, and concurrent `set` on one element converges to one winner
  instead of duplicating (<https://loro.dev/docs/tutorial/list>). Both list kinds
  use Fugue for maximal non-interleaving; `MovableList` moves use the
  *Moving Elements in List CRDTs* algorithm
  (<https://loro.dev/docs/tutorial/list>).
- Cost claim (tutorial, JS-oriented — re-measure in Rust, question 16): with only
  insertions/deletions, `MovableList` is ~80% slower in encode/decode and uses
  ~50% more memory than `List` (<https://loro.dev/docs/tutorial/list>).
- Element identity: `get_elem_id_at(index)` returns the `IdLp` (lamport@peer) of
  the op that inserted the element; `mov` and `set` do not change it, so an
  element keeps one ID across moves and converging concurrent moves. The docs
  also state that a doc loaded from a state-only or shallow snapshot returns the
  stored element IDs even when the insert op is no longer in the oplog
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroMovableList.html#method.get_elem_id_at>).
  This is the closest Loro-native analogue of Sheetah row/field identity — but
  note the ID is an op ID, not a Sheetah-issued ID, and see §3.5 for how undo
  treats deleted elements.

#### 3.3 `LoroTree`: movable trees, fractional order, delete

- `LoroTree` implements the movable-tree algorithm from Kleppmann et al.
  (*A Highly-Available Move Operation for Replicated Trees*) with an optional
  fractional index for sibling order; `enable_fractional_index(jitter)` must be
  called to get `create_at`/`mov_to`/`mov_after`/`mov_before` positioning, and
  jitter exists to avoid concurrent-create conflicts at the same position
  (<https://loro.dev/docs/tutorial/tree>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroTree.html#method.enable_fractional_index>).
- Each node gets a Loro-generated `TreeID` (`peer` + `counter`, i.e. an op ID)
  which doubles as the ID portion of its metadata-map container ID
  (<https://docs.rs/loro/1.20.0/loro/struct.TreeID.html>). `tree.create(parent)`
  returns the `TreeID`; `tree.get_meta(node)` returns the node's metadata
  `LoroMap` (<https://docs.rs/loro/1.20.0/loro/struct.LoroTree.html#method.create>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroTree.html#method.get_meta>).
- **Delete semantics:** deleting a node means its children "do not appear in the
  state rather than actually being deleted"; `contains()` returns true including
  deleted nodes, `nodes()` returns all nodes including deleted ones, and there
  is a dedicated deleted-root (`TreeID::delete_root()`)
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroTree.html#method.delete>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroTree.html#method.contains>,
  <https://docs.rs/loro/1.20.0/loro/struct.TreeID.html>).
- Tree diffs are semantic actions, not index edits: create/move/delete per
  target node with parent and index/fractional-index
  (<https://loro.dev/docs/tutorial/tree>). Exact concurrent-move convergence
  outcomes (e.g. cyclic moves) are *not* specified in the pages fetched beyond
  naming the algorithm — unverified, question 17.
- Sheetah relevance: the workspace tree (`sheetah-model/src/tree.rs`) and
  table→views navigation are the natural tree candidates, not cell grids
  (see §5). Row/column order does not need a tree.

#### 3.4 `LoroText` and `LoroCounter`

- `LoroText` default Rust positions are Unicode scalar indices
  (`insert(pos, s)` / `delete(pos, len)`), with `insert_utf8`/`delete_utf8` and
  UTF-16 variants for other integrations; lengths are available as
  `len_unicode`/`len_utf8`/`len_utf16`
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroText.html>).
- Choice guidance from the concepts page: a map-held string overwrites wholly
  under concurrency (one edit survives), while a Text CRDT retains both peers'
  insertions and combines deletions — prefer whole-value for things like a link,
  Text CRDT for most text-box editing (<https://loro.dev/docs/concepts/choose_crdt_type>).
  For Sheetah cells this distinction is a product decision per cell kind (§5).
- `LoroCounter` (default-enabled `counter` feature in 1.20.0,
  <https://docs.rs/crate/loro/1.20.0/features>) sums all applied increments:
  "will add up all the applied values, and supports integers and floating point
  numbers" (<https://loro.dev/docs/tutorial/counter>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroCounter.html>). It is *not* a
  spreadsheet numeric cell (a cell is an assignment, not a delta sum) — listed
  here only because the brief asks; no mapping is proposed.

#### 3.5 What "delete" means, and how undo resurrects

| Container | Delete operation | What remains afterwards (documented) |
| --- | --- | --- |
| Map key | `LoroMap::delete(key)` | Key gone from visible map. Regular child: original container still exists under its op ID but is unreachable via the key and stops receiving redirected edits (§2.4). Mergeable child: state preserved and addressable by deterministic ID; re-`ensure_mergeable_*` or undo resurfaces it (<https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html>, <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>) |
| List / MovableList element | `delete(pos, len)` | Element removed from visible order. State metadata does not store IDs of deleted elements (cursor docs say this optimisation complicates cursor tracking and forces history replay) (<https://docs.rs/loro/1.20.0/loro/struct.LoroText.html#method.get_cursor>, <https://docs.rs/loro/1.20.0/loro/struct.LoroMovableList.html#method.get_cursor>); the ops remain in the oplog history |
| Tree node | `LoroTree::delete(target)` | Node (and its subtree's visibility) hidden, node retained in `nodes()`/`contains()` (§3.3) |
| Text range | `LoroText::delete(pos, len)` | Characters deleted from visible text; history retains the ops (undo of a peer's own delete restores them, subject to §2.1 remote-wins rules) (<https://docs.rs/loro/1.20.0/loro/struct.LoroText.html#method.delete>, <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html#method.undo>) |

Undo resurrection, as documented: mergeable map children resurface with identity
and concurrent edits intact; regular map children are rebuilt as new containers
without remote edits that targeted the original; movable-list/text/tree parts a
collaborator deleted or now owns are left alone, and tree nodes are the exception
that return to their pre-move position
(<https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>).
Sheetah consequence: "delete row/column" must *not* be modelled as deleting the
row/column's map entry if undo-with-remote-edits matters — either the entity
lives in an order list whose entry deletion is the delete (entity map retained),
or deletion is a `deleted` flag inside a mergeable entity map (the docs'
explicit recommendation, §2.4).

### 4. Sync model and projection into Sheetah state

#### 4.1 Incremental updates by version vector

- Real-time sync is: exchange version vectors, export `updates` from the
  peer's vector, import; then stream local updates
  (<https://loro.dev/docs/tutorial/sync>). The Rust equivalents are
  `export(ExportMode::updates(&peer_vv))` where `peer_vv` is typically the other
  side's `oplog_vv()`, and `import(&bytes)`
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>,
  <https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>).
- Convergence guarantee as documented: peers that receive the same set of
  updates converge "regardless of order or duplicates" (strong eventual
  consistency), so delivery order/duplication are transport concerns, not
  correctness concerns (<https://loro.dev/docs/tutorial/persistence>,
  <https://loro.dev/docs/tutorial/sync>). Missing predecessors do not error —
  they park ops as pending (§1.5).
- Persistence pattern the tutorial recommends: periodic full snapshots plus
  frequent delta updates to fast storage; on load, import snapshot then updates;
  only compact to shallow once recovery is durable
  (<https://loro.dev/docs/tutorial/persistence>). This maps naturally onto
  "SQLite stores snapshot blob(s) + update log + pending sidecar + vv".

#### 4.2 `subscribe_local_update` (outbound bytes)

- `subscribe_local_update(callback)` delivers encoded update bytes "whenever
  local changes are committed"; documented for syncing to other instances or
  persisting updates. Returning `false` from the callback auto-unsubscribes
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.subscribe_local_update>).
  Commit triggers (§1.2) therefore also bound when outbound bytes flush: an
  edit sitting in the pending transaction is not yet broadcastable as committed
  bytes until something commits it.
- Not explicitly documented in the pages fetched: whether undo/redo-generated
  ops (which are local ops) fire this callback identically, and whether imported
  ops ever do. Both are spike questions (14), not assumptions.

#### 4.3 `subscribe_root` and diff shapes (inbound projection)

- `subscribe_root(callback)` invokes the callback when any part of DocState
  changes; `subscribe(container_id, callback)` scopes to one container. Events
  fire after commit — on `commit()`, `export`, `import`, or `checkout`
  (<https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.subscribe_root>,
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html#method.subscribe>).
- Event envelope (`DiffEvent`): `triggered_by: EventTriggerKind`, `origin: &str`,
  `current_target: Option<ContainerID>`, `events: Vec<ContainerDiff>`
  (<https://docs.rs/loro/1.20.0/loro/event/struct.DiffEvent.html>). The tutorial
  (JS) spells the trigger values as local/import/checkout and notes
  `current_target` is undefined for root subscribers
  (<https://loro.dev/docs/tutorial/get_started>) — projection code should branch
  on trigger, e.g. to keep a checkout-based history preview from rewriting
  session state, and on `origin` to recognise its own writes (§5).
- Per-container diff (`ContainerDiff`): `target: &ContainerID`,
  `path: &[(ContainerID, Index)]`, `is_unknown: bool`, `diff: Diff`
  (<https://docs.rs/loro/1.20.0/loro/event/struct.ContainerDiff.html>). The
  `path` is the absolute route (map keys / list indices / tree IDs) to the
  changed container — this is what a projector walks to find the Sheetah table/
  row/field a diff belongs to.
- `Diff` variants: `List(Vec<ListDiffItem>)`, `Text(Vec<TextDelta>)`,
  `Map(MapDelta)`, `Tree(Cow<TreeDiff>)`, `Counter(f64)`, `Unknown`
  (<https://docs.rs/loro/1.20.0/loro/event/enum.Diff.html>).
  - `ListDiffItem::{Retain{retain}, Delete{delete}, Insert{insert, is_move}}`
    — a retain/delete/insert script over indices, with `is_move` marking
    elements created by a movable-list move
    (<https://docs.rs/loro/1.20.0/loro/event/enum.ListDiffItem.html>).
  - `MapDelta { updated: FxHashMap<Cow<str>, Option<ValueOrContainer>> }` —
    "All the updated keys and their new values"
    (<https://docs.rs/loro/1.20.0/loro/event/struct.MapDelta.html>). *Not
    verified from the pages fetched:* whether a deleted key is represented as
    `None` in this map (the `Option` strongly suggests it, but the field doc
    does not say so). Spike question 13 must confirm before a projector relies
    on it.
  - `TextDelta::{Retain{retain, attributes}, Insert{insert, attributes},
    Delete{delete}}` (Quill-style; Rust default positions are Unicode scalars)
    (<https://docs.rs/loro/1.20.0/loro/enum.TextDelta.html>,
    <https://loro.dev/docs/tutorial/get_started>).
  - `TreeDiff(Vec<TreeDiffItem>)` where `TreeDiffItem { target: TreeID,
    action: TreeExternalDiff }`
    (<https://docs.rs/loro/1.20.0/loro/event/struct.TreeDiff.html>,
    <https://docs.rs/loro/1.20.0/loro/struct.TreeDiffItem.html>); the tutorial
    spells the actions as create/move/delete with parent/index/fractionalIndex
    (<https://loro.dev/docs/tutorial/tree>).
- Projection implication for Sheetah: a root-diff handler can be either
  *incremental* (apply `ListDiffItem` scripts / map updates onto the in-memory
  grid) or *rebuild* (on any diff touching the active table, reload it the way
  `load_table` does today in `sheetah-model/src/session.rs`). Rebuild is the
  spike-sized option; incremental projection is where index-versus-identity
  bugs will live (§5, question 13).

#### 4.4 Awareness / presence in the Rust crate

- Recommended API (1.20.0): `loro::awareness::EphemeralStore`, "a timestamped,
  last-write-wins key-value store for transient presence data (cursors,
  selections, etc.)" with per-key timeouts in milliseconds; expired entries are
  skipped by `encode`/`encode_all` and purged by `remove_outdated`, which fires
  timeout events
  (<https://docs.rs/loro/1.20.0/loro/awareness/struct.EphemeralStore.html>,
  <https://docs.rs/loro/1.20.0/loro/awareness/index.html>).
- Rust sync loop: `subscribe_local_updates` hands encoded bytes to send;
  `apply(bytes)` merges a peer's bytes and notifies subscribers (import trigger,
  added/updated/removed key lists)
  (<https://docs.rs/loro/1.20.0/loro/awareness/struct.EphemeralStore.html#method.apply>,
  <https://docs.rs/loro/1.20.0/loro/awareness/struct.EphemeralStore.html#method.subscribe_local_updates>).
- Rust caveat: expiry removal does **not** run automatically in Rust — "you are
  responsible for periodically calling `remove_outdated`" (the WASM wrapper
  runs a timer); key conflicts resolve by entry timestamp (LWW)
  (<https://docs.rs/loro/1.20.0/loro/awareness/struct.EphemeralStore.html>).
- Legacy `Awareness` (per-peer state map with timeouts) is deprecated since
  1.4.6 in favour of `EphemeralStore`
  (<https://docs.rs/loro/1.20.0/loro/awareness/struct.Awareness.html>).
- Despite all of the above, the crate root's "Ephemeral State & Presence"
  section says presence is "Not currently provided in the Rust crate"
  (<https://docs.rs/loro/1.20.0/loro/>). Both statements are in the same version;
  the module/API pages are the more specific and more recent-looking source, but
  the spike must confirm the public `loro::awareness` re-export compiles and
  behaves as documented before any presence design relies on it (question 15).
- Transport is still app-owned: ephemeral bytes need the same WebSocket/WebRTC/
  LAN channel as document updates (<https://loro.dev/docs/tutorial/ephemeral>).

### 5. Sheetah mapping sketch

This section is a *sketch to test in the spike*, not a design decision. Sheetah's
current seams it must fit:

- `Backend` (async trait, `sheetah-model/src/backend.rs`): `get`/`insert`/
  `list_tables`/`rename_table`/`remove_table`, `get_data(view)`/`set_data(pos,
  Values2D)`/`set_cell`, `add_row`/`add_column` (index-based), `remove_row(index)`,
  `remove_column(field_id)`, `move_column(from, to)`, views (`list_views`/
  `set_view`/`remove_view`/`active_view`/`set_active_view`), tags (`list_tags`/
  `tags_for`/`set_tags`/`items_with_tag`), `set_column_schema`, `rename_field`,
  `active_table`/`set_active_table`, `snapshot`, `setup`/`flush`/`destroy`;
  capability groups declared via `BackendFeature::{Tags, Views}`.
  Registered kinds are created through `BackendKind` + inventory (`Workspace`
  composes named backends; `sheetah-model/src/workspace.rs`).
- `SpreadsheetSession::dispatch` is the only mutation path frontends may use
  ([`commands.md`](commands.md)); it records #152 history around mutating
  commands, guarded by table/data/rename epochs and refused across
  backend/workspace switches. `SpreadsheetState` is the render snapshot:
  `cells: Vec<Vec<String>>`, `formulas: HashMap<CellRef, String>` (text incl.
  `=`), `column_field_ids/names/schemas`, `views` + `active_view`, display-only
  `sort`/`filters`/`row_order`, selection/drafts/palette state, `cells_version`
  (keys the search index), `can_undo`/`can_redo` mirrors.
- `Table { name: Option<TableName>, dependencies, derivation, shape }`
  (`sheetah-model/src/table.rs`); `Shape { fields: Vec<FieldInfo>, columns:
  Dimension, rows: Dimension }` where `Dimension { order: Vec<FieldId>, sort }`
  (`sheetah-model/src/shape.rs`). Rows currently have **no identity of their
  own**: stored row = index into the cell grid; rows and columns draw `FieldId`s
  from one shared space when seeded (`sheetah-model/src/session.rs`,
  `next_field_id` = max over columns ∪ rows ∪ fields, + 1).
- `Value` trait (`sheetah-model/src/value.rs`): `i8/i16/i32/i64/i128`, `f32/f64`,
  `bool`, `SmolStr`, `String`, `Date`, `Blank`, and
  `FormulaValue { text, cached: Option<Box<dyn Value>> }` — where storage keeps
  only `text` and the cache is rebuilt on load (SQLite writes the `=`-text; this
  is the existing precedent for "sync text, recompute locally").
- Schema: `ColumnSchema { kind: ColumnKind, source: Inferred | Manual }`;
  `refined()` never overwrites a manual choice; `infer_column` skips blanks and
  formula cells (`sheetah-model/src/schema.rs`).
- Views: `ViewDefinition { id: ViewId, table_id, name, ordinal, spec }`,
  `ViewSpec { sorts: Vec<(FieldId, SortOrder)>, filters: Vec<ViewFilter> }`;
  `ViewId` is a stored key assigned once, never recomputed from content
  (`sheetah-model/src/view.rs`).
- Tags: `TaggedItem::Table(TableId)` only today; tags normalized lowercase;
  assignments are backend metadata (`sheetah-model/src/tags.rs`,
  `sheetah-model/src/backend.rs`).

#### 5.1 Document granularity options

| Option | Shape | Pros | Cons / risks |
| --- | --- | --- | --- |
| A. One doc per workspace | Root map `tables` → one mergeable map per table (all tables in one oplog) | One sync stream and one `UndoManager` per workspace session; cross-table references/formulas remain possible later; table create/delete/rename are ordinary map ops | Oplog and snapshot size cover every table; a shallow truncation affects the whole workspace at once; every peer syncs every table; undo grouping must not merge unrelated tables' edits into one step |
| B. One doc per table | Workspace holds a small index (table name → doc reference/location) outside Loro or in a tiny root doc; each table is its own `LoroDoc` | Selective sharing/sync per table; smaller docs; shallow truncation is per-table | Table lifecycle (create/rename/delete, switch-companion metadata) needs a coordination layer; cross-table formulas (already out of scope today, [`table_roadmap.md`](table_roadmap.md) slice 5) get harder; per-doc peer-ID/counter bookkeeping multiplies |
| C. One doc per backend | Aligns with today's `Workspace` backends (`local` SQLite etc.) | Matches existing `Backend` boundaries and the "undo refuses across backend switch" rule | Backend granularity is a storage choice, not a sharing choice; a workspace with one backend degenerates to option A |

Sketch recommendation for the spike only: build the cell/row/column mechanics
inside **one table-shaped subtree** and test granularity A vs B with the same
code, since the subtree does not change. Do not decide A/B/C from this document.

#### 5.2 Stable, peer-safe IDs (the collision analysis)

Current allocation is sequential and replica-local, which collides offline:

- `TableId` (u128 wrapper): session allocates
  `next_table_id = max(existing raw ids) + 1` (`sheetah-model/src/session.rs`).
  Two peers creating a table while offline both mint the same next ID for
  different tables. (`Table::id()` also exists as a content hash in
  `table.rs`, but session storage paths use the sequential allocator; a content
  hash is not a safe CRDT identity either — identical tables would collide and
  any content edit would change it.)
- `FieldId` (u32): `load_table` derives `next_field_id = max(...) + 1` over the
  shared columns/rows/fields space, and `Workspace::next_field_id` is a plain
  incrementing counter from 0 (`sheetah-model/src/session.rs`,
  `sheetah-model/src/workspace.rs`). Two peers adding a column offline mint the
  same `FieldId` for different fields — and `Views`/`ViewSpec` reference fields
  by this ID, so the collision corrupts views, not just grids.
- `ViewId` (u32): `next_view_id = max + 1` (`sheetah-model/src/session.rs`) —
  same collision shape.
- **Rows have no ID at all** (index into `cells`), so there is nothing to
  collide — and nothing to anchor a remote edit, a formula reference, or an
  undo cursor to.

Peer-safe options to spike, in increasing invasiveness:

1. **Minted string IDs.** Table/field/view/row IDs become random 128-bit (hex,
   `{:032x}`-style, as tags already do for `TableId`) or
   `(peer_id, counter)`-derived strings, minted locally with no coordination —
   safe because Loro map keys are strings anyway (§3.1) and op IDs already
   guarantee uniqueness per peer. Sequential IDs survive only inside the SQLite
   projection as a per-replica display/storage translation, never as identity.
   In-repo precedent for assigned-once UUID identity with duplicate repair:
   notes `NoteUid` (`docs/current_state.md`).
2. **Loro-native identity.** Rows/columns are movable-list elements and their
   identity is `get_elem_id_at`'s `IdLp`, stable across `mov`/`set` and even
   resolvable after shallow/state-only loads
   (<https://docs.rs/loro/1.20.0/loro/struct.LoroMovableList.html#method.get_elem_id_at>);
   tables are mergeable-map children whose deterministic container IDs are the
   identity; workspace-tree nodes are `TreeID`s. Risk: op-derived IDs couple
   Sheetah identity to Loro internals and to element-vs-slot ID distinctions
   the docs warn about (`get_elem_id_at` vs cursor slot IDs).
3. **Decomposed identity + order (recommended sketch).** Entities live in maps
   under minted string IDs; *order* lives separately in movable lists of ID
   strings (§5.3). Entity data and ordering then have independent conflict
   semantics (LWW fields vs movable-list moves), which matches how Sheetah
   already separates `Shape.fields` from `Dimension.order`.

#### 5.3 Container sketch (per-table subtree)

```text
workspace doc (root)                                    # option A; per-table doc in B
└─ get_map("tables")
   └─ "<table-stable-id>" : ensure_mergeable_map        # NOT insert_container (§2.4)
      ├─ "name": String            # LWW; TableName{name, clash} encoded/rivalry TBD
      ├─ "columns_order": ensure_mergeable_movable_list  # elements: "<field-stable-id>"
      ├─ "rows_order":    ensure_mergeable_movable_list  # elements: "<row-stable-id>"
      ├─ "fields": ensure_mergeable_map
      │   └─ "<field-stable-id>": ensure_mergeable_map   # FieldInfo projection
      │       ├─ "name": String (LWW)
      │       ├─ "schema_manual": String   # present only when Manual (§5.4)
      │       └─ "deleted": Bool           # soft-delete field (§2.4 advice)
      ├─ "rows": ensure_mergeable_map
      │   └─ "<row-stable-id>": ensure_mergeable_map     # row record
      │       ├─ "deleted": Bool
      │       └─ "<field-stable-id>": ensure_mergeable_map   # cell, see below
      │           ├─ "kind": "blank|text|i64|i128-as-text|f64|bool|date|formula"
      │           ├─ "value": LoroValue (String | I64 | Double | Bool | Binary)
      │           └─ "formula_text": String              # only when kind=formula
      ├─ "views": ensure_mergeable_map
      │   └─ "<view-stable-id>": ensure_mergeable_map    # §5.5
      └─ "tags": ensure_mergeable_movable_list? or map tag->true   # §5.5 TBD
```

Key modelling choices embedded above, each traced to §3 findings:

- **Everything entity-shaped is a mergeable child** of a stable parent map, so
  two peers lazily creating the same row/cell/field converge into one container
  instead of forking (§3.1), and undoing a deletion resurfaces the *same*
  identity with remote edits (§2.4). The parent maps themselves must never be
  regular children: reconstructing a regular ancestor re-IDs its mergeable
  descendants (§2.4).
- **Order is a movable list of ID strings**, mirroring `Dimension.order`:
  concurrent inserts of different rows both survive (list/Fugue semantics);
  concurrent moves/sets of the *same* entry converge to one outcome instead of
  duplicating (§3.2). A row/column *delete* is removal from the order list
  (entity map retained), so a remote cell edit landing after the delete
  resurfaces exactly when the order entry is restored by undo — whether that is
  desired is a product question (question 6), but the docs' soft-delete-field
  alternative (`"deleted": Bool` in the entity map, order entry retained but
  filtered) is a one-field variant of the same sketch.
- **Cells are mergeable maps with whole-value LWW fields**, not `LoroText`:
  concurrent edits to one cell converge to one winner (the map-String choice in
  <https://loro.dev/docs/concepts/choose_crdt_type>), which is spreadsheet
  semantics; character-merged cell text would be surprising. Long-text cells are
  the exception to revisit (question 5). Blank = absent cell key (or
  `kind:"blank"` — spike must pick one and test delete-vs-set-blank under
  concurrency, since Sheetah stores blanks as SQL `NULL` today).
- **Value encoding is lossy unless `kind` carries the width**: `LoroValue` has
  only `Null | Bool | Double | I64 | Binary | String | List | Map | Container`
  (<https://docs.rs/loro/1.20.0/loro/enum.LoroValue.html>). Sheetah's `Value`
  set includes `i128`, `f32`, `Date`, `Blank`, `FormulaValue`
  (`sheetah-model/src/value.rs`) — none of which map natively (i128/f32 need the
  `kind` tag plus `String`/`Binary` payloads via `Value::bytes()`; `Date` as ISO
  string). Round-trip fidelity is question 7.
- **Formula text syncs; cached results never do.** Store only the `=`-text
  (today's SQLite behaviour for `FormulaValue`), recompute locally after every
  projection — cached values from two peers would otherwise fight as LWW writes
  of derived data. Current formulas reference cells by A1 position against the
  stored grid, and row/column move/delete already does not rewrite references
  ([`table_roadmap.md`](table_roadmap.md) slice 5); stable row/field IDs would
  *enable* ID-based references later, but the spike should not redesign the
  formula language (question 8).

#### 5.4 Schema: inferred vs manual

- Sync only the **manual** override (`schema_manual` present iff
  `SchemaSource::Manual`); recompute the inferred kind locally from projected
  values with the existing `infer_column` (blanks/formulas skipped), then apply
  `ColumnSchema::refined` semantics (manual always wins)
  (`sheetah-model/src/schema.rs`). Syncing inferred kinds as LWW fields would
  let a peer's stale inference overwrite a manual choice, which LWW cannot
  arbitrate by source.
- Do **not** sync `ValueInfo` (`name`, `type_id_hash`, `OpticId` format in
  `sheetah-model/src/value.rs`): `type_id_hash` is an FNV hash of the Rust type
  name persisted for SQLite; across peers/builds it is a local storage detail.
  Derive `ValueInfo` locally from the synced `ColumnKind`.
- Concurrent manual overrides converge by LWW on the map key — one wins, no
  merge. Acceptable? Question 9.

#### 5.5 Views, tags, and what must stay local

Shared (in the Loro doc), sketch:

- `ViewDefinition` records (`name`, `ordinal`, spec) under `views` (§5.3).
  The spec references fields by ID, so it must store the new stable field IDs,
  not `u32 FieldId`s. Encoding the whole `ViewSpec` as one JSON string gives
  LWW whole-spec semantics (a concurrent sort edit and filter edit lose to each
  other); encoding sorts/filters as sub-containers is finer-grained but far
  more schema work. Spike question 10. `ordinal` under concurrency needs the
  same treatment as other ordering (movable list of view IDs, or accept LWW
  ordinal collisions and sort by (ordinal, id) as today).
- Tags: today tags are shared backend metadata via the `Tags` capability.
  Sketch: sync them (e.g. per-table mergeable map `tag → true`, or a movable
  list), with set semantics to decide in the spike (question 11).

Local-only (never in the Loro doc), mirroring today's split where
`SpreadsheetState` holds render/session state and `Backend` meta holds
per-install choices (`active_table`, per-table `active_view`):

- Active table, active view *choice*, selection `Pos`, drafts (cell edit,
  rename, filter, tag filter, path prompts), palette/flow state, display
  `row_order` (recomputed from the active view spec every load — already true
  today), search index/`cells_version`, backend/workspace selection, peer ID
  itself, and undo stacks (§2.5). Remote presence (§4.4) is the only
  session-state-adjacent data that crosses peers, and it must reference stable
  row/field IDs, not display indices, to render under a peer's different
  sort/filter.

#### 5.6 Where SQLite / `Backend` fit

Three placements, all spikeable behind the existing `BackendKind` registry:

1. **Loro as a `Backend` implementation** (new kind, e.g. "Loro"): implement
   the trait over a `LoroDoc` — `get`/`insert`/`list_tables` read/write the
   §5.3 subtree; `set_data`/`set_cell`/`add_row`/`remove_column`… translate
   index-based trait calls into container ops. Frontends and `dispatch` are
   untouched. Pain points: the trait is index-based (`Pos`, row indices)
   while Loro identity is container-based, so every call must resolve
   display-independent stored order from the order lists; `flush()` maps to
   commit + snapshot/update persistence.
2. **SQLite authoritative, Loro as sync sidecar**: session keeps writing the
   SQLite `Backend` as today, and a mirror layer translates each recorded
   mutating command into Loro ops (Sheetah already captures exactly this
   information for redo — `ReplayAction` in `sheetah-model/src/session.rs`).
   Risk: two writers (SQLite commit path and Loro op path) can drift; the
   mirror would need to be the *only* writer of both to stay consistent.
3. **Loro authoritative, SQLite as projection/cache**: `subscribe_root` diffs
   (§4.3) project into SQLite via the existing `Backend` write methods (or a
   rebuild-on-diff `load_table` cycle), so non-collaborative frontends/CLI keep
   working on the same files. SQLite then stores: the Loro snapshot blob(s),
   pending-import sidecar (§1.5), update log, version vector/frontiers, peer ID
   (§5.2), and the projected tables — i.e. it becomes the durable store *of*
   the CRDT, not a rival source of truth.

Whichever placement wins, **the #152 `RestorePoint` undo cannot run on top of a
Loro write path**: it captures the whole table before a command and restores it
wholesale, which would overwrite concurrent remote edits and generate a storm
of counter-ops. For Loro-backed tables, `Command::Undo`/`Redo` must dispatch to
that doc's `UndoManager` (with `group_start`/`group_end` around each mutating
dispatch, §2.2, and origin exclusion for projection writes, §2.2), while
non-Loro backends keep `RestorePoint` history. The existing refusal to undo
across a backend switch already enforces the right boundary
([`commands.md`](commands.md) § Undo / redo); per-table docs (option B) would
add an analogous rule for switching active table mid-history.

### 6. Claims not verified from primary sources fetched

Recorded here so the spike does not inherit them as facts:

- **`MapDelta` deletion encoding.** The field type is
  `HashMap<Cow<str>, Option<ValueOrContainer>>` but the fetched doc does not
  state that deletion is `None` (<https://docs.rs/loro/1.20.0/loro/event/struct.MapDelta.html>).
  *Resolved by the spike (§ Spike results): a deleted key arrives as
  `key=None` in `MapDelta.updated` under a `local` trigger.*
- **Live `UndoManager` vs shallow-snapshot import.** No fetched public page says
  whether existing stacks survive an import that truncates history (§1.5).
  The new-manager case *is* verified from source (§2.5).
- **Tree concurrent-move outcomes** (cycles, move-vs-delete races) beyond the
  named algorithm and delete-hides-subtree rule (§3.3).
- **Tombstone retention/GC timing** for list/text/map deletes beyond "state
  metadata does not store deleted element IDs" (§3.5).
- **`UndoManager` byte-limit default** in the public contract (§2.3).
- **`subscribe_local_update` firing for undo/redo ops and imports** (§4.2).
  *Resolved by the spike (§ Spike results): undo ops stream local updates
  exactly like edits; imports stream none.*
- **Rust `EphemeralStore` usability**, given the crate-root contradiction (§4.4).
- **MovableList overhead percentages and the JS `mergeInterval` default** —
  tutorial (JS) numbers that conflict with, or are absent from, the Rust docs
  (§2.2, §3.2).
- One loro.dev shallow-snapshot example's expected output comment appears
  inconsistent with its own operations; it was not relied on
  (<https://loro.dev/docs/tutorial/encoding>).
- **Platform support** (Android/parallax NDK build, WASM) was not investigated;
  no primary source fetched covers it. Sheetah ships Android via
  `sheetah-parallax`, so this is a spike build check, not a paper claim (question 18).
  *Resolved at build level by the Android smoke spike (§ Spike results):
  loro 1.20.0 checks and links for both Android targets under NDK r30;
  on-device execution and the full parallax integration build remain
  production checks.*
- **Heapless < 0.9.4 in Loro's tree (verified locally; upstream fix pending).**
  Loro 1.20.0 pulls heapless 0.7.17 via postcard (loro-internal/serde_columnar)
  and heapless 0.8.0 via loro-delta; nine advisories (RUSTSEC-2026-0574…0582)
  patch only in heapless >= 0.9.4, so `cargo audit --deny warnings` fails any
  workspace lockfile containing Loro (observed in CI on this PR before the
  spike was isolated into `spikes/loro-spike/`). Tracked upstream in
  [loro-dev/loro#818](https://github.com/loro-dev/loro/issues/818) (the
  atomic-polyfill/postcard thread): the postcard side likely needs
  loro-internal to enable postcard's existing `heapless-v0_9` feature instead
  of the default `heapless-cas`, and loro-delta needs a heapless 0.9 bump.
  Until then Loro cannot enter the shipped lockfile (question 18).

## Open questions for the spike

Each is phrased as a testable question with the Loro version pinned (1.20.0
unless the spike deliberately moves). Suggested spike shape: two `LoroDoc`s
exchanged through export/import only (no shared handles — beware §1.1 clone
hazard), one Sheetah-shaped table subtree (§5.3), driven by `Command`s through
a real `SpreadsheetSession` if placement 1 (§5.6) is prototyped.

1. **New-manager reset (pin-test of §2.5):** peer A edits, exports snapshot;
   fresh doc imports it, `set_peer_id(A)`, new `UndoManager` — is
   `can_undo()` false and `undo()` a no-op? Repeat with updates-only import,
   same-peer reuse after restart, and a live manager dropped/recreated on the
   same doc. Does the behaviour match the 1.20.0 source reading?
2. **Live manager + shallow import:** with a live `UndoManager` holding steps,
   import a shallow snapshot whose root is *after* some of those steps — do
   stacks survive, transform, or clear? What does `undo()` return, and does the
   doc stay consistent (`check_state_correctness_slow`)?
3. **Grouping vs Sheetah dispatch:** does wrapping each mutating `dispatch` in
   `group_start`/`group_end` + one `commit()` yield exactly one undo step per
   Sheetah command (including multi-op commands like paste/import-in-one-cell
   and `set_data` rects)? Confirm the Rust `merge_interval` default is 0 in the
   pinned build, and decide the intended typing-burst policy explicitly.
4. **Remote intervening edits:** A edits cell X, B edits X / a different cell /
   deletes X's row, A undoes — verify the §2.1 outcomes cell-by-cell (remote
   value stands; own value undone to the loser's value; row-delete case), and
   that each `Ok(false)` flavour maps to a comprehensible Sheetah status.
5. **Whole-value vs text cells:** concurrent cell edits as LWW map strings
   converge to one winner as expected? For a long-text cell mode, does
   `LoroText` merge in a way Sheetah would accept, or is LWW right everywhere?
6. **Delete row/column semantics:** delete-by-order-entry vs `deleted` flag —
   B edits a cell in a row A deleted (offline), then A undoes the delete: does
   B's edit resurface? Is that the product behaviour wanted? Same question for
   column delete vs a view that still sorts/filters on the column.
7. **Value round-trip:** encode every `Value` impl (`i8..i128`, `f32/f64`,
   `bool`, `SmolStr`, `Date`, `Blank`, `FormulaValue` text) through the §5.3
   `kind`+payload scheme and back — byte-identical `name()`/`bytes()`? Which
   widths can be recovered from `kind` alone, and is `Blank`-as-absent-key
   distinguishable from never-set under concurrency?
8. **Formulas under remote change:** sync formula text only; after importing a
   remote row move/delete/insert, what do A1 references in existing formulas
   evaluate to after local recalc, and can cycles/errors present as
   `error: circular reference` exactly as locally today?
9. **Schema convergence:** two peers infer different kinds from partially
   synced columns (including formula/blank cells); with manual-only sync
   (§5.4), do all peers converge to the same effective schema? Do concurrent
   manual overrides converge (LWW) without oscillation on re-import?
10. **Views:** encoding `ViewSpec` whole-string vs structured — concurrent
    sort-on-one-peer + filter-on-another: what survives each encoding, and do
    field references survive column delete/rename under the stable-ID scheme?
    Do two peers creating views offline (same ordinal) end with a deterministic
    (ordinal, id) order on both?
11. **Tags:** shared-sync tags as map vs list — concurrent add/remove of the
    same tag converges how? Should tags be shared at all, or local like the
    active view (today they are backend-shared)?
12. **ID allocation:** minted-string IDs (§5.2 option 1/3) — demonstrate two
    offline peers creating tables/fields/views/rows with zero collisions and
    deterministic merge, and the SQLite projection's sequential-ID translation
    surviving a merge that renumbers nothing.
13. **Projection:** confirm the `MapDelta` deleted-key encoding; measure
    rebuild-on-diff vs incremental `ListDiffItem` application for a
    1,000-row table; confirm `checkout` events can be ignored/paused correctly
    so a history preview never rewrites `SpreadsheetState` or the search index.
14. **Outbound streaming:** does `subscribe_local_update` fire for undo/redo ops,
    for `group_start` batches only at `group_end`, and never for imports? What
    bytes does an empty commit emit (if any)?
15. **Presence:** compile a minimal `loro::awareness::EphemeralStore` exchange
    in Rust (resolving the §4.4 contradiction), verify timeout/`remove_outdated`
    cadence needs, and design peer-scoped keys carrying stable row/field IDs +
    selection that render correctly under the receiver's sort/filter.
16. **Performance/memory:** encode/decode and RAM for `MovableList` vs `List`
    order lists at target table sizes (testing the tutorial's ~80%/~50% claim
    in Rust); oplog growth per cell edit; snapshot size and load time; effect
    of `set_change_merge_interval` defaults on change count.
17. **Tree (if workspace tree is in scope):** concurrent tree moves (including
    ancestor/descendant races) converge acyclically on both peers for the cases
    Sheetah's tree allows; fractional index on/off cost.
18. **Build/platforms:** does `loro = "1.20.0"` build and pass tests under
    Sheetah's workspace (`cargo test --locked`), and under the parallax
    Android/NDK toolchain (`sheetah-parallax`)? What is the binary-size and
    build-time cost per frontend?
19. **Persistence checkpoint:** implement snapshot + pending-sidecar (§1.5)
    persistence in SQLite as one transaction/generation; kill-and-restart
    mid-pending-import and verify nothing is lost or double-applied; verify
    the peer ID + local oplog are restored *before* any remote import
    (§1.1) in the real load path.
20. **Shallow policy:** at what table size/op count does shallow actually pay,
    which peers can still sync afterwards (frontiers after the root), and what
    does the UI do when a user asks for history/revert before the root?
21. **Trust/robustness:** forged or corrupted updates (checksum failures,
    ops referencing unknown containers, `UsedOpID` collisions from a buggy or
    malicious peer) — does import fail atomically per blob, and can a bad peer
    wedge the doc detached? No auth exists in the library; what must the
    transport layer promise?
22. **Undo across entity switches:** under per-table docs (option B), switching
    the active table must not leak one table's undo into another (today's rule
    is per-backend/workspace). With one workspace doc (option A), can grouping
    accidentally merge two tables' edits into one step, and does the §2.2
    container-disjointness rule save or hurt that case?

## Spike results

Prototype: `spikes/loro-spike/` (standalone crate with its own workspace
and lockfile, Loro pinned to 1.20.0; deliberately not a workspace member —
its transitive tree includes advisory-flagged heapless 0.7/0.8 via
postcard/loro-delta, which must not enter the shipped lockfile that CI
audits). Run from the repo root:

```bash
cargo run --manifest-path spikes/loro-spike/Cargo.toml
```

Model under test: root map `tables` → mergeable map per table (`t-1`);
table name as an LWW map value; `columns`/`rows` as movable lists of stable
string ids (`f-a`…, `r-1`…); cells as mergeable maps keyed by
(row id → field id → typed string, `i:`/`s:`/`f:` prefixes). Peers 11 and
22 sync offline edits via `ExportMode::updates(&oplog_vv)` both ways.
Row/column *existence* is presence in the order lists; deleting a row
removes its id from `rows` but retains its cell map. (No `fields` metadata,
views, or tags containers yet — see unanswered questions below.)

Observed (all scenario assertions held; full output is reproducible from
the command above):

- **Seeding from a live Sheetah session:** a table edited through the real
  `SpreadsheetSession` dispatch path seeded into a fresh Loro doc (orders
  from `column_field_ids`/cell rows, values from session state) with the
  edited cell intact. Production conversion inside the model would read
  typed values and the shape row order from the `Backend` instead of
  display strings.
- **Concurrent same-cell edits** converge to one winner on both peers
  (`i:200` from peer 22 won here; only convergence is asserted).
- **Peer-local undo:** after syncing, peer A's undo reverted only A's cell
  (`i:100` → `i:1`); peer B's concurrent edit (`i:200`) survived on both
  peers after re-sync.
- **Grouping:** `group_start`/`group_end` around two cell sets made them a
  single undo step (question 3, for the simple multi-op case).
- **Row delete vs concurrent edit:** deleting `r-1` from the `rows` list
  while B edited `r-1` merged to "row hidden, edit retained in the hidden
  cell map"; A's undo of the delete restored the row at its original
  position *with B's edit visible*. This validates the
  existence-by-list-presence + cells-keyed-by-stable-id model
  (question 6, row half).
- **Concurrent moves + rename:** A moving `f-a` to the end while B moved
  `f-c` to the front converged identically on both peers
  (`[f-c, f-b, f-a]`), as did concurrent renames (one winner).
- **Formulas:** formula text synced verbatim alongside the concurrently
  edited input cell; caches remain a per-peer recomputation
  (question 8's evaluation/cycle half is *not* covered — no recalc ran).
- **Projection plumbing works as documented:** a deleted map key arrives in
  `MapDelta.updated` as `key=None` (trigger `local`), answering the §6
  encoding question; `subscribe_local_update` fired once for a local edit
  and once for its undo, and not at all for an import (question 14); and a
  rebuild-on-diff projection (root subscription sets a dirty flag, then the
  whole table subtree is re-read) converged identically on both peers
  after offline edits and sync (question 13, encoding + rebuild halves —
  incremental projection and 1,000-row cost remain open).
- **Incremental projection works without rebuilds (follow-up spike):** a
  projector subscribed at the root applied every diff incrementally —
  path-routed `MapDelta` entries for name/cells and retain/delete/insert
  scripts for the order lists — across local edits, imports, a concurrent
  column move, a concurrent rename, and a row deletion, ending exactly
  equal to full rebuilds on both peers (`needs_rebuild` never set).
  Hidden rows' cells are retained by the projector (filtered out only by
  the render-visible view), matching the doc-side retention. At 1,000
  rows × 2 cols (debug build): full rebuild averaged ≈58 ms versus
  ≈0.5 ms for a single-cell edit including its incremental apply — an
  order-of-magnitude signal that rebuild-per-edit does not scale to
  interactive rates and incremental projection is required; snapshot for
  that table was 74,346 bytes. Release-build numbers remain unmeasured
  (question 16 partially answered).
- **Typed encoding scheme round-trips (scheme level):** a kind+payload
  encoding (`i8` via `I64`, `i128`/`date`/`formula` via `String`, `f32`
  via `Double`, `blank` via explicit `Null` kind) round-trips every
  `Value` family sample exactly. Pinning byte-identical
  `name()`/`bytes()` against the real `Value` trait is production work
  (question 7's remaining half).
- **Persistence checkpoint survives a pending import (follow-up spike):**
  importing a change whose parent is missing parks it
  (`ImportStatus.pending` names the missing range) with no visible state;
  checkpointing that doc to SQLite (snapshot + `export_pending_updates`
  sidecar + encoded VV in one transaction) and restarting with the peer
  id restored *before* import preserves the pending change and the exact
  version vector; delivering the missing parent afterwards resolves it
  with no loss or double-apply, and the restarted peer keeps editing and
  syncing under its restored identity. A second checkpoint generation
  cleanly supersedes the first. This is an in-process restart simulation,
  not an OS-level kill test (question 19 substantially answered).
- **Android build smoke passes (follow-up spike, gate 4):** a minimal
  loro-only crate (`spikes/loro-android-smoke/`, exercising map+text
  edits, commit, incremental export/import, and convergence asserts)
  runs on the host, then `cargo check` passes for both
  `aarch64-linux-android` and `x86_64-linux-android`, and a full
  `cargo build` (link) passes for `aarch64-linux-android` — all with
  NDK r30 API-26 clang wrappers on this machine. The release aarch64
  binary is 7.0 MB unstripped for the minimal bin (debug: 132 MB with
  debuginfo). Not covered: execution on a device/emulator, the full
  `sheetah-parallax` integration build with Loro in its dependency
  tree, and WASM (question 18's build half answered; runtime half open).
- **Deleted map child pitfall reproduced exactly as documented (§2.4):**
  undoing deletion of a *regular* child restored `{"x":"base"}` and lost
  the remote peer's `y` edit to the original container; the *mergeable*
  child restored `{"x":"base","y":"remote"}`.
- **Undo does not survive restart (question 1, pin-tested):** after
  importing snapshot (665 B), shallow snapshot (539 B), or all-updates
  (305 B) bytes into a fresh doc with the *same* peer id, a new
  `UndoManager` reported `can_undo() == false` and `undo() == false` in
  all three modes (state itself imports correctly). This matches the §2.5
  source reading. Persisting undo across restarts would need our own
  serialization of undo checkpoints/metadata on top of the doc — or
  accepting session-only undo, as the shipped spreadsheet undo does.
- **Manager-before-import ordering is a trap (removed from the runnable
  spike):** creating the `UndoManager` before importing a snapshot made
  `undo()` destructively revert imported state (cell became absent) in
  the snapshot variant, and panicked inside loro-internal (locking-order
  violation) on the shallow-snapshot variant. File-worthy upstream; the
  supported startup order is import-then-create-manager.

Sizes above are for a 2×3 toy table and say nothing about performance at
real grid sizes (question 16 unanswered).

Question coverage: answered or partly answered — 1 (new-manager reset,
all three export modes), 3 (grouping, simple cases), 4 (remote intervening
edit in a *different* cell; same-cell remote-wins undo not exercised),
5 (whole-value LWW only; text cells not tried), 6 (rows; columns/views
not), 7 (kind+payload scheme round-trips all families at scheme level;
byte-identical pin against the real `Value` trait outstanding), 8 (formula
text transport only), 13 (`MapDelta` deletion encoding, rebuild- and
incremental projection both verified), 14 (local-update streaming for
edits/undo/import), 16 (one debug-build scale point: 1,000-row rebuild
≈58 ms vs edit+incremental ≈0.5 ms; release numbers outstanding). Not yet
touched: 2 (live manager + shallow import), 9 (schema) beyond the seed, 10
(views), 11 (tags), 12 (offline ID minting — ids were pre-agreed literals),
15 (presence — the `loro::awareness` re-export was not compiled by this
spike), 17 (tree), 18 (Android build/link for both targets under NDK
r30; on-device execution and full parallax integration outstanding),
19 (persistence checkpointing — prototypically answered: pending import
survives checkpoint+restart via snapshot+sidecar+VV; process-kill
atomicity is SQLite's transaction guarantee, not separately crash-tested),
20–22 (shallow policy, trust, cross-table undo).

## Sources

### docs.rs — `loro` 1.20.0 (Rust API; governing for Sheetah)

- Crate index (incl. the ephemeral-state summary line discussed in §4.4):
  <https://docs.rs/loro/1.20.0/loro/>
- `LoroDoc` (peer ID, transactions, checkout/fork/revert, versions,
  import/export, subscriptions, clone hazard):
  <https://docs.rs/loro/1.20.0/loro/struct.LoroDoc.html>
- `UndoManager` (local-only semantics, grouping, limits, map-child pitfall):
  <https://docs.rs/loro/1.20.0/loro/struct.UndoManager.html>
- `ExportMode` (snapshot/updates/shallow/state-only/snapshot-at):
  <https://docs.rs/loro/1.20.0/loro/enum.ExportMode.html>
- `LoroMap` (LWW, `ensure_mergeable_*`, regular children):
  <https://docs.rs/loro/1.20.0/loro/struct.LoroMap.html>
- `LoroMovableList` (`set`/`mov`, element IDs):
  <https://docs.rs/loro/1.20.0/loro/struct.LoroMovableList.html>
- `LoroTree` (create/mov/delete, fractional index, deleted nodes):
  <https://docs.rs/loro/1.20.0/loro/struct.LoroTree.html>
- `LoroText` (unicode/utf8/utf16 positions, cursors):
  <https://docs.rs/loro/1.20.0/loro/struct.LoroText.html>
- `LoroCounter`: <https://docs.rs/loro/1.20.0/loro/struct.LoroCounter.html>
- `Frontiers`: <https://docs.rs/loro/1.20.0/loro/enum.Frontiers.html>
- `VersionVector`: <https://docs.rs/loro/1.20.0/loro/struct.VersionVector.html>
- `ID` / `PeerID`:
  <https://docs.rs/loro/1.20.0/loro/struct.ID.html>,
  <https://docs.rs/loro/1.20.0/loro/type.PeerID.html>
- `LoroValue` variants:
  <https://docs.rs/loro/1.20.0/loro/enum.LoroValue.html>
- `TreeID`: <https://docs.rs/loro/1.20.0/loro/struct.TreeID.html>
- `TextDelta`: <https://docs.rs/loro/1.20.0/loro/enum.TextDelta.html>
- `TreeDiffItem`: <https://docs.rs/loro/1.20.0/loro/struct.TreeDiffItem.html>
- Events (`DiffEvent`, `ContainerDiff`, `Diff`, `ListDiffItem`, `MapDelta`,
  `TreeDiff`):
  <https://docs.rs/loro/1.20.0/loro/event/struct.DiffEvent.html>,
  <https://docs.rs/loro/1.20.0/loro/event/struct.ContainerDiff.html>,
  <https://docs.rs/loro/1.20.0/loro/event/enum.Diff.html>,
  <https://docs.rs/loro/1.20.0/loro/event/enum.ListDiffItem.html>,
  <https://docs.rs/loro/1.20.0/loro/event/struct.MapDelta.html>,
  <https://docs.rs/loro/1.20.0/loro/event/struct.TreeDiff.html>,
  <https://docs.rs/loro/1.20.0/loro/event/index.html>
- Awareness (`EphemeralStore`, deprecated `Awareness`):
  <https://docs.rs/loro/1.20.0/loro/awareness/index.html>,
  <https://docs.rs/loro/1.20.0/loro/awareness/struct.EphemeralStore.html>,
  <https://docs.rs/loro/1.20.0/loro/awareness/struct.Awareness.html>
- Feature flags (`counter` default-enabled):
  <https://docs.rs/crate/loro/1.20.0/features>

### docs.rs — internal source (1.20.0; used only where noted, not public API)

- `loro_internal::undo` source view (`UndoManager::new` seeding, empty stacks
  by default, checkout/peer-change clearing, byte-bound initialization):
  <https://docs.rs/loro-internal/1.20.0/src/loro_internal/undo.rs.html>

### loro.dev (tutorial/concepts; JS-flavoured unless the Rust docs say otherwise)

- Getting started (save/load, events, string map keys):
  <https://loro.dev/docs/tutorial/get_started>
- Sync (version-vector exchange, `ImportStatus`):
  <https://loro.dev/docs/tutorial/sync>
- Export modes: <https://loro.dev/docs/tutorial/encoding>
- Persistence (snapshot+updates pattern, pending imports, convergence):
  <https://loro.dev/docs/tutorial/persistence>
- PeerID management: <https://loro.dev/docs/concepts/peerid_management>
- Shallow snapshots: <https://loro.dev/docs/concepts/shallow_snapshots>
- Undo/redo (local undo rationale, grouping, merge interval in JS):
  <https://loro.dev/docs/advanced/undo>
- Map (LWW by Lamport time): <https://loro.dev/docs/tutorial/map>
- List and Movable List (concurrent set/move examples, Fugue, overhead claim):
  <https://loro.dev/docs/tutorial/list>
- Tree (movable tree, fractional index, node meta, tree events):
  <https://loro.dev/docs/tutorial/tree>
- Counter: <https://loro.dev/docs/tutorial/counter>
- Version (`oplogVersion` vs state version):
  <https://loro.dev/docs/tutorial/version>
- Time travel (`checkout`, timestamps):
  <https://loro.dev/docs/tutorial/time_travel>
- Event handling (commit triggers, non-ACID transactions):
  <https://loro.dev/docs/tutorial/event>
- Ephemeral store: <https://loro.dev/docs/tutorial/ephemeral>
- Choosing CRDT types (whole-value vs text; mergeable-child guidance):
  <https://loro.dev/docs/concepts/choose_crdt_type>

### Sheetah sources (local, for §5)

- Backend trait: `sheetah-model/src/backend.rs`
- Session/state/undo: `sheetah-model/src/session.rs`,
  [`commands.md`](commands.md) § Undo / redo
- Tables/IDs: `sheetah-model/src/table.rs`
- Shape/fields/dimensions: `sheetah-model/src/shape.rs`
- Values/formulas: `sheetah-model/src/value.rs`
- Schema inference: `sheetah-model/src/schema.rs`
- Views: `sheetah-model/src/view.rs`
- Tags: `sheetah-model/src/tags.rs`
- Workspace/backends: `sheetah-model/src/workspace.rs`,
  [`current_state.md`](current_state.md)
- Roadmap/parking lot: [`table_roadmap.md`](table_roadmap.md)
