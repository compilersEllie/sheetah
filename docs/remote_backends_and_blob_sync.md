# Remote backends and large-workspace sync (design stub)

Status: **draft / brainstorming**. Owner items: [`tasks.md`](tasks.md) §10.6
"0..N remote storage databases in a workspace" and "CRDT P2P storage for large
workspaces" (also informs §9.10 sync and §10.6 CRDT history/collaboration).

This note captures the direction agreed so far and the open questions to resolve
before implementation. It is intentionally small; promote to a full plan once the
choices below are made.

## Goals

- A workspace may include **0, 1, or many remote storage databases** alongside
  local backends.
- Remote databases are modeled as **workspace backend kinds** (not ad-hoc sync
  sidecars), with explicit capability/sync policy.
- Large workspaces (notes, tables, attachments/media) can sync peer-to-peer
  without forcing large binaries through a CRDT document.
- Local-first remains the default: offline work is normal; sync is additive.

## Non-goals (for now)

- Hosted Sheetah sync service / accounts.
- Storing credentials in workspace config.
- Treating large binary blobs as CRDT state.

## Decisions (initial, 2026-12-19 brainstorming)

- **First remote backend kind:** Postgres/sqlx (spike first; fits existing §6
  direction and exercises real remote DB latency/auth/capabilities).
- **Routing/consistency:** multi-master (advanced). Multiple writable
  homes/backends may accept edits; convergence requires CRDT/merge rules for
  structured state and explicit conflict handling for non-CRDT backends.
- **CRDT scope (first):** notes + file tree/attachment metadata first (fits Loro
  plan); tables remain single-home/replicated until table CRDT is proven.
- **P2P transport/trust (first target):** trusted peers over internet.
  Trust model: per-user identity keys (supports multiple devices per person);
  devices/peers authorized by identity, with encrypted transport.
- **Identity enrollment/recovery:** recovery phrase/master identity + device
  enrollment (new devices enroll by approval from an existing device or via
  recovery phrase).
- **Key format/storage (initial):** Ed25519 identity/signing keys; private keys
  stored in OS keyring/secure enclave where available, with encrypted export for
  recovery.
- **Blob/content split:** CRDT manages file creation/deletion/modification (and
  rename/move metadata). Large file content is not stored as CRDT state; CRDT
  state points to content-hash-addressed data in a blob store.
- **Blob defaults (sane initial):** inline small files (e.g. <= 256 KiB) in
  CRDT/metadata; larger files stored as content-addressed chunks (default 2 MiB,
  tunable) for resumable/deduped sync.
- **Blob integrity/encryption:** BLAKE3 content hash for addressing/integrity/
  dedupe. Encryption is optional: workspace chooses workspace-level encryption
  or per-file opt-in. When enabled, a workspace key wraps per-file/blob keys
  (supports rotation without re-encrypting all content), and blobs use
  XChaCha20-Poly1305 AEAD (content-addressed encrypted blobs).
- **Local cache policy:** always keep a local SQLite cache for mounted remote
  backends; reads/writes hit local first, sync in background (offline-first).
  Cache is disposable/rebuildable from remote backends or trusted peers; missing
  blobs are marked for fetch and integrity is checked on load.
- **Partial sync default:** select by folder/backend plus attachment size/type
  rules (large media on demand/pinned). Pinned items stay local; unpinned blobs
  use an LRU cache with a configurable disk budget and safe eviction
  (re-fetchable).
- **Blob GC/dedupe:** dedupe within workspace scope; GC deletes blobs only when
  unreachable from any root (current state, pins, conflict copies, version
  history) after a grace period.
- **History layering:** undo/redo remains command-level UX; local version
  snapshots provide human restore; CRDT op log provides sync/audit/time travel
  where enabled.
- **Conflict UX posture:** surface conflicts, never lose data. Auto-merge when
  safe; otherwise create conflict copies/records with metadata (origin
  device/time/base) and show sync status/queue/errors with repair tools.
  For non-auto-mergeable conflicts, preserve both/all copies and mirror
  subsequent commands/edits targeting the conflicted item to BOTH/ALL copies by
  default until resolved (including structural edits; if a structural edit
  cannot apply to a copy, record a per-copy conflict/error but keep others
  applied). The user can switch to "edit this copy only". Resolving
  merges/chooses a winner and stops mirroring (no silent data loss).

## Agreed direction

### Remote storage databases (0..N)

- Represent remotes as `BackendConfig` entries / backend kinds with capability
  flags (remote, readable/writable, latency class, sync/cache policy).
- A workspace may mount multiple remotes at once; routing is explicit (per
  workspace default, per table/note store, or replication target — TBD).
- Credentials live outside the workspace file (OS keyring / env / named
  credential reference). The workspace config stores only a reference.
- Offline-first posture: local cache/replica as configured; remote operations
  surface clear status/errors and never silently drop writes.
- Multi-master implies every writable backend needs a convergence story: CRDT
  where possible, deterministic merge/conflict records where not (no silent
  last-write-wins for user-visible conflicts without surfacing).
- Non-auto-mergeable conflicts preserve both/all copies as conflict records and
  apply subsequent commands to BOTH/ALL copies until resolved (semantics TBD in
  open question 10).

### Large-workspace P2P storage

- Split concerns:
  - **Structured metadata/state**: CRDT-managed (candidate: Loro, gated by
    [`loro_adoption_plan.md`](loro_adoption_plan.md)). Includes file/tree
    create/delete/modify/rename/move metadata.
  - **Large attachments/media**: content-addressed blob store (hash-identified
    chunks/objects), referenced by CRDT metadata; integrity verification and
    resumable transfer.
- Support partial/subset sync (selected backends/folders/attachments).
- Conflicts: metadata via CRDT/merge rules; blobs by content address (immutable)
  with metadata pointers. Missing blobs are a sync/pin state, not data loss.
- Transport: trusted peers over internet first (user identity keys, device
  enrollment, encrypted sessions); LAN discovery can be an optimization later.

## Open questions

1. **Remote backend kinds (partly decided):** first spike is Postgres/sqlx.
   Remaining: which next (libsql/Turso, SQLite-over-file/share, S3/object store,
   generic HTTP)? Which are "real" queryable backends vs sync targets?
2. **Routing model (partly decided):** multi-master selected; notes+file tree
   CRDT-converged first, tables single-home/replicated until proven. Remaining:
   can one table/note store span remotes, or is each store/backend single-homed
   with multi-master replication between backends? What is the minimal first
   topology?
3. **Consistency (partly decided):** multi-master selected for notes+file tree
   first. Remaining: conflict UX for non-CRDT backends (tables), merge
   granularity, and the promotion criteria for table CRDT.
4. **Auth/credentials (partly decided):** Ed25519 identity/signing keys;
   recovery phrase/master identity + device enrollment (approve existing device
   or recovery phrase); private keys in OS keyring/secure enclave where
   available, encrypted export for recovery. Remaining: rotation/revocation,
   private-key storage details per platform (desktop/Android), and how
   CLI/headless obtains credentials.
5. **P2P transport (partly decided):** trusted peers over internet first, user
   identity keys. Remaining: pairing/enrollment flow, relay/NAT traversal,
   fallback to LAN, protocol.
6. **Blob format (partly decided):** inline small files (e.g. <= 256 KiB);
   larger files as content-addressed chunks (default 2 MiB, tunable); BLAKE3
   hash for addressing/integrity/dedupe; encryption optional (workspace-level or
   per-file opt-in) with workspace key wrapping per-file/blob keys;
   XChaCha20-Poly1305 AEAD when encrypted. Remaining: final inline threshold,
   nonce/key-derivation details, and integrity verification policy.
7. **Partial sync (partly decided):** folder/backend + attachment size/type
   rules; pinned items stay local, unpinned blobs use LRU cache with
   configurable disk budget and safe eviction (re-fetchable). Remaining: exact
   UI/setting model, on-demand fetch semantics, and default budget.
8. **Local cache (decided default):** always local SQLite cache for mounted
   remotes; local-first reads/writes with background sync; cache disposable/
   rebuildable from remotes or trusted peers with integrity checks. Remaining:
   compaction and rebuild UX.
9. **History interaction (partly decided):** layered model (undo/redo =
   command-level UX; local version snapshots = human restore; CRDT op log =
   sync/audit/time travel where enabled). Remaining: boundaries/format and how
   CRDT time travel coexists with command undo.
10. **Observability/conflicts (direction decided):** surface conflicts/queue/
    errors, never lose data, provide repair tools. Non-auto-mergeable conflicts
    create conflict copies/records; post-conflict commands targeting the
    conflicted item mirror to BOTH/ALL copies by default until resolved
    (including structural edits; impossible per-copy structural edits record a
    per-copy conflict/error but keep others applied); user can switch to "edit
    this copy only"; resolving merges/chooses winner and stops mirroring.
    Remaining: exact conflicted-item boundary, resolution/merge UX, and concrete
    conflict record format.

## Proposed next step

Write a short ADR after questions 1-3 are answered (backend kind + routing +
consistency), then spike one remote kind behind the existing `Backend` trait and
one blob-sync prototype for attachments.
||||||| parent of b9893e2 (feat(sheetah-model): add generic remote sync seam types)

## Wave 0 sync decisions (confirmed)

- **Sync unit:** whole-backend snapshot (one sync transaction/cursor per mounted
  backend), not per-table.
- **Conflict rule (v0):** keep both, **row-level**. Divergent rows are preserved
  by keeping the original row and inserting the conflicting row as a separate
  conflict copy (new row id / conflict marker). No silent overwrite.
- **Mechanism:** Postgres-native replication is the *transport* inside the
  Postgres backend (logical replication/WAL/LSN where applicable), exposed
  behind a **generic trait-level sync seam**. The seam provides a small set of
  replication methods usable by any backend (snapshot export/import, cursor,
  optional incremental changes since cursor). The workspace/cache wrapper drives
  sync through this seam; no Postgres-only bypass of the backend abstraction.
- **Cache:** local SQLite cache remains always on for mounted remotes; reads/writes
  hit cache, sync reconciles cache <-> remote using the seam.

## Model seam (v0, landed as types)

`sheetah-model::sync` defines the generic seam:
- `ReplicationCursor { kind, token }` — opaque backend cursor (LSN/version).
- `BackendSnapshot` / `TableSnapshot` — whole-backend snapshot payload.
- `SyncReport` / `RowConflict` / `ConflictResolution::KeptBoth` — row-level
  keep-both conflict reporting.
- `ReplicationSync` trait (extends `Backend`): `replication_cursor()`,
  `export_snapshot()`, `import_snapshot()`, optional `changes_since()` /
  `apply_changes()` (defaulting to snapshot import).

This is intentionally small; concrete snapshot encoding, row-merge identity
rules, and the `CachedRemoteBackend` wrapper are follow-up slices.

## Landed in code (Wave 0, partial)

- `BackendConfig` carries optional remote `connection`/`sync`/`cache` fields (serde-defaulted; no inline secrets, `password_env` ref). `BackendOptions` carries the non-secret `RemoteConnectionConfig` for remote backend kinds.
- Feature-gated `backend-postgres` kind is registered (`Postgres (remote, spike)`) with a minimal real `sqlx` path: connect from `RemoteConnectionConfig`, resolve password from `password_env`, create schema, persist/load whole-backend snapshots, and round-trip through the `Backend` + `ReplicationSync` surface (spike storage shape, not the final normalized Postgres schema).
- `sheetah_model::sync`: generic replication seam (`ReplicationCursor`, `BackendSnapshot`/`TableSnapshot` with stable stored table id, `RowConflict`/`SyncReport`, `ReplicationSync`) plus `export_backend_snapshot()` for plain `Backend` snapshots.
- `ReplicationSync` is implemented for in-memory, SQLite, and Postgres backends.
- `sheetah_model::cached_remote`: `CachedRemoteBackend` (local cache always on) and `apply_snapshot_keep_both()` for whole-backend pull/import with row-level keep-both conflict copies, identical-shared-row dedupe, schema-drift detection, and non-fatal row-append failures.
- Workspace config/open mounts remote+cached backends via a local SQLite cache and exposes `RemoteMount` pull/push helpers.
- Real temporary-Postgres coverage uses `pg-embed` (gated behind `backend-postgres`), and CI runs the DB lane only for DB-related changes.

Still pending: logical-replication cursor/LSN transport, richer row/column merge and delete/tombstone semantics, workspace/UI/CLI sync flows, non-snapshot incremental sync, and fuller Postgres schema/migrations.
