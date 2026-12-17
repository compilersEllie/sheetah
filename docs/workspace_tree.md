# Workspace tree: one navigable surface over backends, files and links

Status: **in progress**; slice 1 (tree model, commands, incremental view, capability groups),
workspace/vault sync, and the TUI/GPUI tree rendering merged to `main` in PR #136. Remaining
work is tracked in §9 (attachment store/preview, CRUD keys, Parallax renderer, persistence).

Related: [`frontend_backend_traits.md`](frontend_backend_traits.md),
[`cross_surface_notes_tables.md`](cross_surface_notes_tables.md),
[`commands.md`](commands.md), [`ui_plan_v1.0.md`](ui_plan_v1.0.md),
[`feature_status.md`](feature_status.md).

## 1. Purpose

Every frontend should navigate and mutate the same hierarchy:

```
workspace
├── backend: Finance                       (a live Backend)
│   ├── directory: 2026
│   │   ├── table: Budget                   (db table)
│   │   └── table: Forecast
│   └── file: statements.pdf               (attachment)
├── backend: Vault
│   ├── directory: notes
│   │   ├── note: Inbox                    (Markdown)
│   │   └── note: Guide
│   └── file: cover.png
└── backend: Imports
    └── file: leads.csv                    (CSV)
```

Each frontend can perform CRUD on every backend, directory, file and on the contents and links
between them. Every action is a command, and the UI updates from events plus cached,
incremental view state rather than re-reading the world.

## 2. Node model

```rust
pub enum NodeId {
    Backend(String),          // backend name (the Workspace key today)
    Directory(DirectoryId),   // virtual, allocated by the tree
    Table(TableId),           // persisted SQLite/table id
    Note(NoteUid),            // stable UUID from note frontmatter
    File(FileId),             // attachment or plain file, allocated by the tree
}

pub enum NodeKind {
    Backend,
    Directory,
    Table,
    Note,
    File(FileKind),
}

pub enum FileKind { Csv, Image, Pdf, Other }
```

- Backends are roots. Everything else has exactly one parent, and only a backend or a
  directory can contain children.
- Tables, notes and files are leaves in the tree; their contents belong to their sessions or
  stores, not to the tree.
- `TableId` is the persisted id, never the content-derived `Table::id()`. `NoteUid` is the
  frontmatter UUID, never the name-derived `NoteId`.
- `DirectoryId` and `FileId` are tree-allocated ids. A later slice can persist them; slice 1 is
  in-memory and deterministic for tests.

## 3. CRUD matrix

| Node | Create | Read | Update | Delete |
| --- | --- | --- | --- | --- |
| Backend | `Workspace::create_backend` | `list_backends` | rename backend (future) | `Workspace::remove_backend` |
| Directory | tree command | children | rename, move | remove subtree |
| Table | `SpreadsheetSession` | open, grid state | cell/schema/view edits | `DeleteTable` (undoable) |
| Note | `NotesSession` | open, render | edit, rename | delete |
| File / attachment | content store + tree command | preview by kind | replace content | remove file |
| Link | tree command | `links`, `backlinks` | retarget (unlink + link) | unlink |

The tree owns structural operations for directories and the *index* of table/note/file nodes.
It never re-implements table or note editing: a table node points at a `TableId` whose content
is edited through `SpreadsheetSession`, and a note node points at a `NoteUid` handled by
`NotesSession`.

## 4. Commands

All structural mutations go through one command enum. It is folded into the shared
`Command::Tree(TreeCommand)` vocabulary when `WorkspaceSession` lands; slice 1 applies it
directly to the tree.

```rust
pub enum TreeCommand {
    AddBackend { name: String },
    RemoveBackend { name: String },
    CreateDirectory { parent: NodeId, name: String },
    AttachTable { parent: NodeId, table: TableId, name: String },
    AttachNote { parent: NodeId, note: NoteUid, name: String },
    AttachFile { parent: NodeId, name: String, kind: FileKind, content: ContentRef },
    Rename { node: NodeId, name: String },
    Move { node: NodeId, parent: NodeId },
    Remove { node: NodeId },
    Link { from: NodeId, to: NodeId, kind: NodeLinkKind },
    Unlink { from: NodeId, to: NodeId },
}
```

`TreeCommand::apply(&mut tree)` returns a `TreeDelta` or a `SheetahError`; there is no other
public mutator on `WorkspaceTree`.

## 5. Links

```rust
pub struct NodeLink {
    pub target: NodeId,
    pub kind: NodeLinkKind, // Link | Embed | Attachment
    pub label: Option<String>,
}
```

Links are stored on the source node and indexed in reverse, so `backlinks(target)` is cheap.
Removing a node removes outgoing links and backlink entries for its whole subtree. Slice 1
keeps links in memory; persisting them (a reserved link table or frontmatter) is a later slice.

## 6. Capability groups

Added to `FrontendFeature` in slice 1:

| Group | Id | Meaning |
| --- | --- | --- |
| `WorkspaceTree` | `workspace-tree` | Render and expand the node tree. |
| `NodeCrud` | `node-crud` | Create, rename, move, delete nodes. |
| `NodeLinks` | `node-links` | Show and edit links/backlinks. |
| `AttachmentPreview` | `attachment-preview` | Render image/PDF/other file nodes. |

Future `BackendFeature` groups: `Blobs` (binary attachment content) and `Directories` if a
backend wants to own directory metadata instead of the tree. Slice 1 stores attachment content
as a `ContentRef::{File, Url}` and adds no backend method.

A shell declares a group only when every function in it works. The capability matrix in
`feature_status.md` records each shell, and the probe harness in `sheetah-conformance` checks
the declaration in both directions.

## 7. Events, caching and incremental compute

```rust
pub struct TreeDelta {
    pub revision: u64,
    pub events: Vec<TreeEvent>,
}

pub enum TreeEvent {
    Added { node: NodeId, parent: Option<NodeId> },
    Changed { node: NodeId },
    Removed { node: NodeId, parent: Option<NodeId>, subtree: Vec<NodeId> },
}
```

- `WorkspaceTree` bumps a monotonic revision on every command and returns the events.
- `TreeView` caches the flattened visible rows (`NodeId`, depth) and the expansion set. It
  consumes a `TreeDelta` and recomputes only the visible subtree under each dirty node; root
  changes trigger a full flatten because there is no stable position to splice at.
- Shell adapters map the delta onto their own notification system: GPUI `cx.notify()` on the
  entity, the TUI's redraw loop, a Parallax signal, or a one-shot CLI print.
- Content caches are separate: `SpreadsheetSession` and `NotesSession` already cache their
  loaded state; the tree caches only structure and link indexes.
- No shell should poll storage on every frame. It applies deltas and redraws.

## 8. Platform notes

| Platform | Tree host | Content source |
| --- | --- | --- |
| GPUI desktop | Entity with `TreeView` | SQLite backends + file note vault |
| TUI | Redraw loop over `TreeView` | SQLite backends + file note vault |
| CLI | One-shot command output | Same stores |
| Parallax Android | Reactive UI over `TreeView` | In-memory backends now, Android storage later |

## 9. Migration slices

1. ✅ `tree.rs` node model, `TreeCommand`, `TreeDelta`, `TreeView`, capability groups, matrix
   rows and tests.
2. ✅ Mirror real `Workspace` backends/tables into the tree (`sync_workspace`).
3. ✅ Index the note vault into the tree (`sync_notes`).
4. 🚧 Attachment content store (`FileContentStore`) and the `AttachmentPreview` capability;
   shell preview UI still pending.
5. 🚧 TUI tree sidebar and pane navigation shipped (Workspace pane beside the grid); CRUD keys
   pending.
6. 🚧 GPUI tree sidebar shipped, synced from spreadsheet state; entity-subscription polish
   pending.
7. ⏳ Parallax tree renderer.
8. ✅ Persist directories, links and file ids: `TreePersistence` writes the
   persisted subset (directories and files, with their tree-allocated ids) to the reserved
   `_sheetah_tree` table and every link to `_sheetah_links`, re-resolving both tables by name
   per call; `WorkspaceTree::restore_*` replays rows with their original ids, provisions
   backend/vault roots on demand, resumes allocation above every persisted id, and skips
   (with a warning) rows whose parent or link endpoints are missing. `WorkspaceSession`
   saves after every applied `Command::Tree` (write-through). See
   [`cross_surface_notes_tables.md`](cross_surface_notes_tables.md) §6.1 for the reserved
   table pattern.
9. ✅ `TreeCommand` folded into `Command::Tree` and dispatched by `WorkspaceSession`; remaining
   sync/controller wiring follows from slices 4–8.

## Migration seam (current)

The shells should migrate to the **existing** `WorkspaceSession` as the single owner of
`SpreadsheetSession + NotesSession + WorkspaceTree` state, draining `TreeDelta`s into a
`TreeView`. This is the "tree coordinator" migration: it removes per-shell tree sync code and
makes persistence/write-through automatic.

This is intentionally separate from the *future* `WorkspaceSession` shape proposed in
[`cross_surface_notes_tables.md`](cross_surface_notes_tables.md) (surface stack / nested
note↔table navigation). Do not conflate the two: land the coordinator migration first, then
evolve it toward the cross-surface surface stack once that model seam settles.

Notes remain a known exception: note key dispatch is still shell-side (`docs/commands.md`), so
shells may keep calling `NotesSession` directly while routing tree/spreadsheet commands through
`WorkspaceSession`.

## 10. Acceptance criteria for slice 1

- `NodeId`, `NodeKind`, `WorkspaceTree`, `TreeCommand`, `TreeDelta` and `TreeView` are public
  from `sheetah-model`.
- Every mutation is a `TreeCommand`; tests use no private tree mutator.
- Directory create/rename/move/delete, table/note/file attachment, links and backlinks work with
  duplicate-name, cycle and missing-node errors.
- Removing a subtree removes its links and backlinks.
- `TreeView` updates incrementally from a delta and matches a full rebuild after every command.
- `FrontendFeature` has the four new groups, the feature-status matrix has matching rows, and
  `cargo test -p sheetah-model contract_docs` passes.
- `cargo test -p sheetah-model`, clippy and fmt pass.

## 11. Open questions

1. Answered (slice 8): directories persist in the reserved `_sheetah_tree` table. Path
   reconstruction is not possible — tables have no paths and the note vault is flat — and the
   reserved-table pattern matches the notes store.
2. Answered (slice 8): user-created tree links persist in the reserved `_sheetah_links`
   table. Note-to-note links stay in note sources (frontmatter/wiki links), which are
   persisted by being the notes themselves.
3. Should attachment content be content-addressed (hash) from the start?
4. Does the CLI gain tree subcommands, or stay table-oriented until the TUI tree ships?
5. When should `TreeCommand` move into `Command::Tree` and `WorkspaceSession`?
