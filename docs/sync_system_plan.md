# Sync system plan (Loro, multi-device / multi-user)

Design/ADR companion to [`loro_adoption_plan.md`](loro_adoption_plan.md) and
[`loro_collaboration_research.md`](loro_collaboration_research.md). This maps the
requested sync product features to Loro primitives and Sheetah's command/session
architecture, and breaks delivery into gated increments. It is a design slice, not
an implementation: no Loro runtime dependency is added here.

## Requested capabilities

1. Multi-device and multi-user sync.
2. Checkpoints (like GitHub branches).
3. Per-user undo/redo history.
4. A log of actions and changes.
5. A revert tool.
6. Branch off to do work without other users, then interactively bring those
   changes back into the main line when ready.
7. (Replace-flow case) when syncing, pause at invalid commands and let the user
   skip/make edits and then resume syncing; those edits must sync too (may need
   a second client ID so they sync together properly).

## Grounding (existing decisions)

- Loro is the planned authoritative document model, **one doc per workspace**
  (`loro_adoption_plan.md`). SQLite is durable store + projection, not the
  collaboration source of truth.
- Identity is peer-safe stable string ids for tables/fields/rows/views; current
  sequential ids are replica-local only.
- Cells are whole-value LWW per (row id, field id); formula cells sync `=` text,
  results recompute locally. Manual schema overrides sync; inference stays local.
- Undo is one `UndoManager` per open doc, bound to a stable per-installation peer
  id, with each mutating `dispatch` wrapped in one `group_start/group_end + commit`.
- Shipping gates remain: heapless/audit (gate 5), typed value round-trip (gate 2),
  persistence checkpoint (gate 3), platform build (gate 4), then session
  integration (gate 6). The spike stays isolated until gate 5 clears.

## Feature mapping

### 1. Multi-device and multi-user sync

**Loro primitives:** `LoroDoc` peer ids, `export(ExportMode::updates/snapshot)`,
`import`, version vectors/frontiers, subscriptions.

**Design:**
- One stable **device identity** (`peer_id`, persisted locally, never synced) per
  installation/profile; one **user identity** (display name + public key/id) mapped
  to one or more device peer ids. Loro's peer id is the CRDT actor; user id is
  attribution metadata.
- Transport is out of scope for the CRDT layer: sync moves opaque Loro bytes over
  any channel (LAN, file, relay, server). The app stores/imports bytes; it does not
  depend on a network protocol inside the doc model.
- Per-document sync state: last exported VV/range, pending imports (sidecar) and a
  checkpoint transaction (snapshot + sidecar + VV + projected SQLite) as proven by
  the spike.
- Conflict semantics follow the data model, not "last writer wins" for structure:
  row/column existence is order-list membership; entity containers are mergeable maps
  retained when unlisted so resurrection keeps edits (adoption plan §1).

**Replace/sync case (#7):** "Pause syncing" means pause *applying imported remote
updates* (and/or pause emitting local updates) for the affected scope while a local
interactive repair is in progress. It does **not** mean mutating the CRDT out of
band. Invalid-command resolution produces normal local Loro operations (skip = no op,
edit = new op) committed by the same local peer; therefore the fixes are ordinary
syncable changes. A "second client ID" is only needed if the repair must be
represented as a distinct actor for attribution/review; prefer a normal edit
attributed to the same user/device plus an action-log entry `repair_of:<op id>`.
If product requires a separate actor, allocate a *repair session peer* derived from
the device identity (never reuse a peer id across concurrent writers) and record the
mapping in the action log. Do not create concurrent writers sharing one peer id.

### 2. Checkpoints (like GitHub branches)

**Loro primitives:** frontiers/version vectors, snapshots (`ExportMode::Snapshot` /
shallow snapshot), forks (`fork_at` / doc fork APIs), tags/bookmarks if available.

**Design:**
- A **checkpoint** is a named immutable record: `{id, name, doc_frontiers, vv,
  snapshot_blob_ref, created_by, created_at, parent_checkpoint_id, note}`.
- "Main line" is a named branch ref pointing to a moving frontier/head plus a
  mutable Loro doc. Creating a checkpoint captures frontiers + snapshot without
  truncating history needed by active peers.
- Checkpoints are stored in SQLite metadata (and optionally exported as files).
  Shallow snapshots are an optimization only after checkpoint/restore paths are
  proven (adoption plan consequence 7 / research Q19-20).
- Checkpoint restore modes:
  - **Preview**: load snapshot into a read-only/forked doc.
  - **Revert main line**: create a new commit that restores checkpoint state (do
    not rewrite history shared with peers).
  - **Branch from checkpoint**: fork a new branch doc/ref at checkpoint frontiers.

### 3. Per-user undo/redo history

**Loro primitives:** `UndoManager` (local-peer only), stable peer id, group
boundaries.

**Design:**
- One undo stack per *(user/device peer, doc/branch)*. `UndoManager` tracks only the
  local peer's ops; this naturally gives per-user undo in collaborative sessions.
- Each mutating Sheetah command = one undo group (`group_start/group_end + commit`),
  preserving the current "one command = one undo step" invariant.
- UI shows "Undo my last change" (local peer). Remote changes are never undone by a
  local undo; if local undo would conflict with remote-owned parts, Loro's
  partial-skip semantics apply and the UI reports the no-op/partial result.
- Redo is local-peer stack state, cleared when a new local change is recorded.
- Persistence of undo stacks across restart is **not** assumed (research finding:
  new manager starts empty). v1 keeps per-session undo (current behavior). Later
  slice may persist undo checkpoints only with an explicit format/version test.

### 4. Action log

**Loro primitives:** event subscriptions (`subscribe_root`/container diffs), commit
metadata, version vectors/frontiers.

**Design:**
- Maintain an append-only **action log** in SQLite, separate from Loro oplog:
  `{id, branch, peer_id, user_id, vv/frontiers, timestamp, command_name,
  summary, affected_entities, status, linked_checkpoint, repair_of}`.
- Source of truth for data = Loro doc; source of truth for human-readable history =
  action log + Loro version metadata. The log is derived from command dispatch
  (for intent) and Loro events (for actual diffs) so it survives projection reloads.
- Syncing the log: either derive locally from imported ops (deterministic) or sync
  log records as normal replicated metadata; prefer deriving human summary locally
  and syncing only structured attribution metadata to avoid log conflicts.

### 5. Revert tool

**Loro primitives:** frontiers/versions, fork + export/import, inverse commits (or
reapply snapshot state), undo manager (local only).

**Design:**
- Revert is a **new forward change** that restores selected prior state; never
  rewrite shared history.
- Granularities:
  - revert my last command(s): local undo manager (when session stack available).
  - revert a selected action/log entry: compute inverse from stored diff/frontier
    context or apply inverse patch as a new commit.
  - revert to checkpoint: materialize checkpoint snapshot in fork, diff/apply to
    current branch as a new commit (or replace projected state via controlled
    transaction) with explicit conflict preview.
- Revert operations are logged as `revert_of:<action/checkpoint id>`.

### 6. Branch off and interactively merge back

**Loro primitives:** fork at frontier, two docs/branches, export/import updates,
diff/subscribe, mergeable container semantics.

**Design:**
- A **branch** is a named ref + Loro doc state (snapshot/checkpoint base + updates)
  with its own checkpoint chain and action log view.
- Branch creation: fork at selected frontier (normally main head checkpoint).
- Working on a branch does not emit updates to main; it can sync among a branch's
  own devices/users.
- Interactive merge-back:
  1. Compute divergence (base frontier, main head, branch head).
  2. Build a change preview from action log + structural/data diffs (tables/rows/
     columns/cells/views/schema/tags).
  3. User chooses per-change or per-entity resolution: accept branch, keep main, or
     manual edit.
  4. Apply selected resolutions as **new commits on main** (a merge commit record
     referencing both heads). Do not fast-import branch history blindly when user
     requested interactive control; instead import selected changes or construct a
     reviewed result commit.
  5. Record merge result and unresolved conflicts in action log.
- Because Loro merge is automatic for CRDT ops, "interactive" merge means
  *reviewed selection/gating* before importing/applying branch ops to main.

## Gated implementation slices

1. **Doc/model foundation (gate 5 prerequisite honored).**
   - Keep Loro work in isolated spike/prototype until heapless/audit gate is green.
   - Define stable id scheme and value encoding round-trip (gates 1-2).

2. **Local sync core (single user, multi-device).**
   - One doc per workspace, stable peer id, checkpointed snapshot+VV+sidecar.
   - Command-dispatch group boundaries + local undo manager.
   - Action log records (local only).

3. **Collaboration sync.**
   - User/device identity mapping, remote import/apply loop, attribution.
   - Per-user undo semantics in UI; remote-change indicators.

4. **Checkpoints & revert.**
   - Named checkpoints, preview, revert-as-forward-commit.

5. **Branches & interactive merge-back.**
   - Branch refs/forks, divergence preview, reviewed merge commits.

6. **Replace-flow integration (depends on slice 2+).**
   - Replace becomes an interactive command session with explicit scope/mode/target.
   - On invalid replacement (schema/type), pause batch application, surface conflict,
     allow skip/edit value/resume; record repair actions in action log. No second
     Loro peer id unless attribution requires it; never share peer ids.

## Open decisions

- Is the transport peer-to-peer only, or also a relay/store-and-forward service?
- How are user identities authenticated and displayed?
- What is the canonical interactive-merge granularity (cell/row/table/action)?
- Do we need encrypted snapshots/update blobs at rest/in transit in v1?
- Should checkpoints be shareable refs or local-only by default?
- How does "whole DB across all backends" map when some backends are non-Loro?
