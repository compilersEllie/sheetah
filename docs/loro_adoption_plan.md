# Loro adoption plan (ADR)

- Status: **Accepted** (2026-12-13) — direction accepted; the production
  gates below (notably the heapless lockfile gate 5) still block shipping
  a Loro dependency in the workspace until they clear.
- Evidence base: [`loro_collaboration_research.md`](loro_collaboration_research.md)
  (primary-source findings + spike results) and the runnable spike in
  [`spikes/loro-spike/`](../spikes/loro-spike/src/main.rs).
- Prior art in-tree: per-session spreadsheet undo (#152,
  [`commands.md`](commands.md) § Undo / redo) and the notes editor's own
  history — both replaced on Loro-backed tables if this plan is adopted.

## Context

Sheetah is local-first: SQLite (via the async `Backend` trait) is the source
of truth, and every frontend drives one `SpreadsheetSession`. Collaboration
needs a replicated state model whose merge semantics are defined per entity,
not whole-table snapshots: the shipped undo restores a full table capture,
which would clobber a collaborator's concurrent edits, so it cannot sit on
top of a synced write path. The spike confirmed the Loro mechanics we need
(peer-local undo that leaves remote edits intact, grouping, order-list
existence with retained cell state, mergeable-child resurrection, incremental
update streaming) and the blockers (undo stacks do not survive restart;
Loro 1.20's tree pulls advisory-flagged heapless 0.7/0.8 — see
[loro-dev/loro#818](https://github.com/loro-dev/loro/issues/818)).

## Decision

Adopt Loro as the authoritative document model, **one doc per workspace**,
with SQLite demoted to durable store + projection (research §5.6 placement 3):

1. **Doc shape.** Root map `tables` → one mergeable map per table. Inside a
   table: name as an LWW value; `columns`/`rows` as movable lists of stable
   string ids; `fields`/`rows`/`cells`/`views` as mergeable maps keyed by
   those ids. Existence of a row/column is presence in its order list;
   entity containers are retained when unlisted, so undo (or a remote
   re-insert) resurfaces the entity *with* edits made while it was hidden.
2. **Identity.** Mint peer-safe string ids (128-bit random hex or
   `(peer_id, counter)`-derived) for tables, fields, rows, and views at
   creation. Current sequential `TableId`/`FieldId`/`ViewId` allocation is
   replica-local and collides offline; it may survive only inside the
   SQLite projection as a per-replica storage translation. Existing
   workspaces are seeded into Loro by one peer in a single transaction,
   preserving a mapping from stored ids to minted ids.
3. **Cells.** Whole-value LWW per (row id, field id) inside mergeable maps —
   spreadsheet assignment semantics, not character merging. Blank is an
   absent cell entry (to be pinned against the typed round-trip spike
   question). Formula cells sync only their `=`-text; cached results are
   recomputed locally per peer, exactly as SQLite stores them today.
4. **Schema/views/tags.** Sync only *manual* column-schema overrides;
   inference stays local (`infer_column` + `refined` semantics). View
   definitions and tags are shared entities under stable ids; active
   table/view choice, selection, drafts, and palette state stay local and
   never enter the doc.
5. **Undo.** One long-lived `UndoManager` per open doc, bound to a stable
   per-installation peer id (persisted locally, never synced, restored
   before any remote import). Each mutating `dispatch` runs inside one
   `group_start`/`group_end` + commit so a Sheetah command is one undo
   step. `RestorePoint` recording is disabled on Loro-backed tables.
   Acceptance for v1: undo is per-session, like #152 today — a fresh
   manager after load starts empty (spike-verified); persisting undo
   checkpoints is a later explicit feature, not an assumption.
6. **Persistence.** SQLite stores, in one transaction per checkpoint: the
   Loro snapshot blob, any pending-import sidecar, the last exported update
   range/version vector, the peer id, and the projected tables. Compaction
   to shallow snapshots is deferred until the checkpoint path is proven
   (research questions 19–20).
7. **Heapless workaround (until upstream bumps).** All spike/prototype code
   stays in the isolated `spikes/loro-spike/` crate with its own lockfile,
   outside the shipped workspace — CI's `cargo audit --deny warnings` stays
   green on the strength of heapless 0.9.4 already in the main lock.
   Production adoption is gated on Loro's tree dropping heapless < 0.9.4
   (loro#818: postcard `heapless-v0_9` feature + loro-delta 0.9 bump) or on
   an explicitly accepted audit exception with an affected-function
   analysis recorded here.

## Alternatives considered

- **Per-table docs (§5.1 option B).** Smaller sync units and selective
  sharing, but table lifecycle and cross-table references need a
  coordination layer, and undo/peer bookkeeping multiplies. Revisit if
  per-workspace oplog size becomes a problem at scale.
- **Loro as a `Backend` implementation (§5.6 placement 1).** Frontends
  untouched, but every index-based trait call must resolve identity through
  order lists, and `flush` semantics become commit+snapshot writes; the
  projection placement (3) gives the same frontend stability with Loro
  conversations kept in a session-level sync/projection layer instead of
  behind every backend call.
- **SQLite authoritative, Loro sidecar mirror (§5.6 placement 2).** Two
  writers to keep consistent; rejected as a production shape (kept only as
  a possible throwaway prototype trick).
- **Automerge instead of Loro.** Evaluated in
  [`crdt_alternatives.md`](crdt_alternatives.md): audit-clean today and a
  credible fallback if the heapless gate stalls, at the cost of
  app-built undo (no core undo manager), conflict-preserving cells
  needing a resolution policy, and autosurgeon's whole-value
  hydrate/reconcile model. Yrs is the second alternative there.
- **Stay snapshot-only.** #152 undo remains, no collaboration. This is the
  fallback if the gates below fail — the research doc and spike remain
  useful either way.

## Consequences and gates

Adoption slices, each mergeable independently and each gated on the named
research questions:

1. **Projection prototype** in `spikes/`: rebuild-on-diff (done in the
   spike) → incremental `ListDiffItem`/`MapDelta` application; measure at
   1,000 rows (Q13, Q16). Gate: incremental projection is correct under
   concurrent move/delete races, and rebuild cost is acceptable or
   incremental is proven needed.
   *Follow-up spike (done): incremental application handled every diff
   with no rebuilds across concurrent move/delete/rename races; at
   1,000×2 (debug) full rebuild ≈58 ms vs edit+incremental ≈0.5 ms, so
   incremental is required at interactive rates. Release numbers and
   10k-row scale remain open under Q16.*
2. **Typed value round-trip** for the `kind`+payload cell encoding,
   including i128/Date/Blank-vs-absent (Q7). Gate: byte-identical
   `name()`/`bytes()` round-trip for every `Value` impl.
   *Follow-up spike (partial): the scheme round-trips all families at
   scheme level; the byte-identical pin against the real `Value` trait
   remains production work.*
3. **Persistence checkpoint** prototype: snapshot + sidecar + VV in SQLite,
   kill-and-restart with a pending import in flight, peer-id-before-import
   ordering in the real load path (Q19). Gate: no lost/double-applied ops.
   *Follow-up spike (done, in-process): a change imported without its
   parent parks as pending (`ImportStatus.pending`), survives a
   snapshot+sidecar+VV checkpoint and restart with the peer id restored
   before import, resolves when the parent finally arrives, and the
   restarted peer keeps writing/syncing without op-id collisions.
   A true process-kill mid-write test remains production hardening.*
4. **Platform build:** `loro = "=1.20.0"` under the Parallax Android/NDK
   toolchain and binary-size delta per frontend (Q18). Gate: builds, or
   Android falls back to a non-Loro backend by design.
   *Follow-up smoke (done, build level): a minimal loro-only crate
   checks for both Android targets and links for aarch64 under NDK r30
   (API 26 wrappers); release binary 7.0 MB unstripped for the minimal
   bin. On-device execution and the full parallax integration build
   remain before gate 6.*
5. **Upstream heapless bump** (loro#818) or an accepted audit exception.
   Gate: `cargo audit --deny warnings` green with Loro in the shipped
   lockfile.
6. Only then: a `BackendKind`/session integration slice behind the command
   layer (`group_start`/`group_end` per mutating dispatch, `UndoManager`
   status mapping for the three `Ok(false)` flavours), with presence and
   transport as separate follow-up slices.

Explicitly out of scope here: transport/discovery/auth/encryption, presence
UX, cross-table formula references, and shallow-snapshot compaction policy.
