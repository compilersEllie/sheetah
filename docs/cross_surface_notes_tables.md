# Cross-surface notes and tables

Status: **partially implemented** — UUID note identity and the `BackendNoteStore` adapter
(§6.1) have landed; references, the note column kind, the surface stack and embeds remain
proposed.

Related: [`frontend_backend_traits.md`](frontend_backend_traits.md),
[`AGENTS.md`](../AGENTS.md), [`feature_status.md`](feature_status.md),
[`notes_pkm_roadmap.md`](notes_pkm_roadmap.md), [`commands.md`](commands.md).

## 1. Purpose

Notes and tables are separate systems today:

- Notes go through `NoteStore` (`FileNoteStore` on desktop, `InMemoryNoteStore` in tests) and
  `NotesSession`.
- Tables go through `Backend` (`SqliteBackend`, `InMemoryBackend`) and `SpreadsheetSession`.
- Nothing connects them. Note embeds are note-only, and no table cell can reference a note.

This specification makes the relationship bidirectional and nestable:

- A **note can access a table**: embed a live table preview or open it as a surface.
- A **table can access a note**: store note references in cells and preview or open them.
- **Nesting**: note → table → note → … is a bounded, shared surface stack with one interactive
  surface at a time.
- **Notes can live in the backend too**: a `NoteStore` adapter stores notes in a reserved table
  for platforms without a filesystem or for indexed search, while plain Markdown files remain
  the desktop source of truth.

## 2. Goals and non-goals

### Goals

- One shared model for cross-references, resolution, navigation and dangling references.
- Identical nesting semantics in every frontend; shells only render and translate input.
- Notes and tables remain usable independently; embedding is additive.
- Plain Markdown files remain readable outside Sheetah.
- Feature capability groups make missing embed/nesting support explicit.

### Non-goals

- Editing a table inline inside a note. Embeds are read-only previews with an Open action.
- Arbitrary code execution or formula evaluation inside note content.
- Full graph/backlink semantics between notes and tables beyond what is specified here.
- Real-time collaboration or multiple windows on one stack.
- Moving the desktop vault into SQLite. The backend note store is an additional adapter.

## 3. Decisions from the grilling session

| # | Decision |
| --- | --- |
| C1 | Notes storage: keep `FileNoteStore` on desktop and add a `BackendNoteStore` adapter for platforms without a filesystem or for indexed search. Markdown stays plain files. |
| C2 | Note → table: render a live **read-only** table preview with an Open action that pushes a table surface. No inline editing inside a note. |
| C3 | Table → note: add a native **Note column kind** storing note references, plus a **detail pane** that previews the selected note and an Open action. |
| C4 | The nested surface stack is owned by a shared **`WorkspaceSession`** in `sheetah-model`; frontends render it and never decide what Escape means. |
| C5 | Only the **top surface** is interactive. Embeds are previews. A visited set shows a cycle placeholder, and stack depth is capped at **3**. |
| C6 | Note identity is a persisted UUID plus the note name (`NoteId { uid, name }`). Stored references use the UUID, so a rename never rewrites table references; cached labels update lazily. Name-based wiki links are still rewritten on rename to keep plain Markdown valid. Delete leaves a broken-reference placeholder with a remove action. |
| C7 | A note reference is a native `ColumnKind::Note` with a typed value, not text with a schema hint. |
| C8 | `BackendNoteStore` keeps notes in a **reserved table** using the existing table API; no new `Backend` methods. |
| C9 | Embed syntax: `![[table:Name]]` for a plain include, `sheetah:table/<id>` links, and a fenced block for configured embeds (view, sort, columns, filters, formulas). |

Under this specification, `NoteId` becomes `{ uid: NoteUid, name }`, where `uid` is the stable
UUID and `name` is a cached display label. The store and session key by `NoteUid`; a link resolves
a name or alias to a `NoteId`. Because stored references are UUIDs, a rename is a file move plus a
label refresh, and a reference left dangling by an external deletion still renders as a placeholder.

## 4. Terms

- **Reference**: a stored or parsed pointer to a note or table. Kinds: `NoteRef`, `TableRef`.
- **Holder**: anything that stores a reference (a note body, a Note column cell, frontmatter).
- **Surface**: one navigable UI state, e.g. a note, a table, a table preview.
- **Stack**: the bounded list of surfaces in `WorkspaceSession`; the last is the top.
- **Embed**: a preview of another surface rendered inside the current one.
- **WorkspaceSession**: the shared coordinator over `SpreadsheetSession` and `NotesSession`
  (new; distinct from the existing `Workspace` backend registry in `workspace.rs`).
- **BackendNoteStore**: a `NoteStore` implementation backed by a reserved table.

## 5. Identity and references

### 5.1 Identity rules

- Table references use the **persisted** `TableId` (the SQLite key), never `Table::id()`: the
  latter is a content hash that changes on rename or schema growth.
- Note references use `NoteUid`, a UUID persisted in the note's frontmatter (`uid: ...`).
- `NoteId` becomes `{ uid: NoteUid, name: SmolStr }`: the UUID is identity and the name is a cached
  label. `NoteStore` and `NotesSession` key by `NoteUid`; name/alias lookup produces a `NoteId`.
- A missing `uid` is assigned on first scan and written to frontmatter. A copied file with a
  duplicate uid gets a fresh uid for the copy, and the scan reports it.
- A rename:
  1. `NotesSession` moves the file; its uid does not change.
  2. The name index and cached labels update; a lazy refresh refreshes `NoteId.name` in visible
     state.
  3. Name-based wiki links inside notes are rewritten (existing behaviour) so Markdown stays
     portable. Stored UUID references in table cells are untouched.
  4. Name-based table embeds are rewritten when a table is renamed, because a name-based embed
     carries no stable id (unlike a `sheetah:table/<id>` link).
- A dangling uid (deleted file) renders as a **broken reference** placeholder
  (`Note 'name' is missing`) with a Remove action. Deletion never blocks, and references are
  never silently dropped.

#### Refresh (lazy label resync)

`NotesSession::refresh()` is the pull-based resync that makes visible state match the store:
frontends call it when the user **enters the notes surface** (GPUI switching to the Notes view,
TUI Tab into the notes tab, Parallax selecting the notes tab). There is no file watcher.

- The note list, cached `NoteId` labels (selection, pending delete, backlinks, search hits,
  transclusions), and the identity report reload from the store; the selection is preserved by
  uid, so an external rename keeps the same note selected under its new name.
- While editing — body editor **or** a frontmatter property edit in progress — refresh updates
  the list and labels only; drafts, cursor, and selection anchor are never clobbered.
- If the selected note was deleted externally and the user is not editing, the selection clears.
  If the user *is* editing, the draft is kept and a later save resurrects the file under the
  same uid.
- An open quick-switch/full-text search re-runs against the reloaded list.
- An active tag filter and a pending delete confirmation survive (the filter re-applies to the
  new list; the pending id's label refreshes).
- A successful refresh preserves an existing `error:` status instead of overwriting it with
  `ready`; identity repairs found by the scan surface via the status line and
  `NotesState::identity_report`.
- A store error leaves state unchanged apart from `status = "error: …"`. Refresh is
  version-guarded like the other session commands: a newer select/save wins over a stale
  refresh completion.

### 5.2 Reference representation

In stored table cells:

```
NoteRef { uid: NoteUid }   // serialized as the UUID string in a TEXT column
```

The column schema is `ColumnKind::Note`. Parsing validates through `NoteUid::parse`, so a cell
cannot hold a path or an arbitrary string. The note's name is not stored in the cell; it is
resolved lazily from the note store and cached for display.

Inside Markdown:

```md
![[Inbox]]                       <!-- note embed (existing syntax) -->
![[table:Budget]]                <!-- plain table include -->
[Budget](sheetah:table/1)         <!-- standard link, id-based -->
[Inbox](sheetah:note/inbox)       <!-- standard note link -->
```

Resolution order for a reference: numeric/stored id first, then display name. The rendered label
is always the current display name, so a renamed target shows the new name even for name-based
references that have not been rewritten yet.

### 5.3 Configured embeds

A fenced block embeds a table with display options. It never mutates the stored table.

````md
```sheetah-table
table: Budget
view: active            # use the active stored view (default)
sort: Amount desc       # overrides the view's sort for this embed only
columns: Item, Amount
filter: Amount > 10
limit: 20
```
````

Parsed into:

```rust
pub struct TableEmbedOptions {
    pub table: String,              // id or name
    pub view: Option<String>,
    pub sort: Vec<(String, SortOrder)>,
    pub columns: Option<Vec<String>>,
    pub filter: Vec<String>,
    pub limit: Option<usize>,
    /// Reserved: parsed and displayed, never evaluated in this slice.
    pub formulas: Vec<String>,
}
```

Rules:

- Unknown keys are a render error shown in the embed, not a silent ignore.
- Filters and sorts are display-only and reuse the stored `ViewSpec` machinery on a clone.
- Formulas are reserved syntax; this slice renders them as text and does not evaluate them.
- A `sheetah-note` fenced block is the note equivalent (`note:`, `mode: preview|full`,
  `heading:`).

## 6. Storage

### 6.1 Notes

`FileNoteStore` stays the desktop source of truth. `BackendNoteStore` is a `NoteStore` adapter
over a reserved table:

| Column | Type | Purpose |
| --- | --- | --- |
| `uid` | Text | `NoteUid` UUID, primary key. |
| `name` | Text | Last known note name (label cache). |
| `source` | Text | Full Markdown source. |
| `title` | Text | Cached frontmatter title. |
| `tags` | Text | Cached normalized tags. |
| `updated` | Text | Last write timestamp. |

The table is created lazily and hidden from the spreadsheet's table list. This specification
proposes a reserved table-name prefix (`_sheetah_notes`) plus a filter in the session's table
list; a table-role metadata flag would be cleaner but changes `Table`/`BackendSummary` and is
listed as a review item.

The adapter parses links on read, exactly like the file store, so the cache columns are only for
search and display. It is selected by a frontend or platform configuration, not by a cargo
feature: a platform without a filesystem enables the adapter; desktop keeps files.

### 6.2 Table references in notes

No storage change: references live in the Markdown source and are parsed on load. The parsed
reference list is part of `Note` metadata (alongside links and embeds).

### 6.3 Note references in tables

`ColumnKind::Note` stores a `NoteRef` value in a TEXT SQLite column, like the other native kinds.
The value type validates on parse. Display resolves the name/title through the
`WorkspaceSession` and caches it lazily in `SpreadsheetState`; until resolution, the short uid is
shown. `NoteRef` is a new `Value` implementation alongside the existing scalar types.

## 7. WorkspaceSession and the surface stack

```rust
pub enum Surface {
    Note { id: NoteId },
    Table { id: TableId },
    // Previews are rendered inside the surface below; they are not pushed.
}

pub struct SurfaceLabel {
    pub kind: SurfaceKind, // Note | Table
    pub id: String,
    pub title: String,
    pub broken: bool,
}

pub struct WorkspaceSession<B: Backend, N: NoteStore> {
    spreadsheet: SpreadsheetSession<B>,
    notes: NotesSession<N>,
    stack: Vec<Surface>,          // length 1..=3
    visited: BTreeSet<Surface>,   // surfaces currently in stack (cycle detection; maintained on push/pop/replace)
}
```

Responsibilities:

- `open_table(id)`, `open_note(id)`: push if not already in the stack; at the depth cap, replace
  the top surface (see Depth and cycles below).
- `back()`: pop; the previous surface becomes interactive again.
- `breadcrumbs() -> Vec<SurfaceLabel>`: one label per stack entry, with broken targets marked.
- `embed_table(id, options) -> Result<SpreadsheetState>`: a read-only snapshot for preview.
- `embed_note(id) -> Result<NotesState>`: a read-only snapshot for the detail pane.
- `rename_note(old, new)`: delegate to `NotesSession`, refresh the name index, and let cached
  labels update lazily. No table rewrite.
- `remove_reference(surface, holder)`: the Remove action for a broken reference.

Depth and cycles:

- `MAX_DEPTH = 3` surfaces.
- At the cap, Open **replaces the top surface** and keeps the breadcrumb history of the lower
  entries; it never silently drops the stack. A status line says the view was replaced.
- If the target is already in the stack (in `visited`), the embed shows `Already open: <title>`
  with a "focus" action that pops back to it instead of pushing a duplicate.

Commands (shared keymap, not shell-specific):

```rust
Command::OpenReference(Reference)
Command::Back
Command::RemoveReference(Reference)
```

`Escape` maps to `Back` on non-editing surfaces and `Enter` opens the selected reference. This is
proposed `WorkspaceSession`-level dispatch: notes key handling is not yet unified with the
spreadsheet command layer (see Migration status in [`commands.md`](commands.md)), and per that
document palette entries are added for no-argument commands (`Back`); `OpenReference` and
`RemoveReference` take the selected `Reference` at dispatch time.

## 8. Interaction model

### 8.1 Note surface

- Rendered Markdown with a live table preview: heading, column headings, up to 5 rows, and an
  Open button/command.
- A configured embed shows its chosen columns/sort/filter and a small "view options" caption.
- Editing the note edits the Markdown source. Embeds are never edited in place.
- Clicking Open pushes a `Table` surface.

### 8.2 Table surface

- The grid as today. Cells of kind `Note` render as a chip with the resolved title (or a broken
  marker).
- Selecting a Note cell fills a **detail pane** on the right with a read-only note preview and an
  Open action. The detail pane is not a surface and cannot receive editing focus.
- Open pushes a `Note` surface.
- Clicking a table embed's Open from a note behaves like selecting the table in the stack.

### 8.3 Shared navigation semantics

- Only the top surface accepts editing input. The breadcrumb and the detail pane are read-only.
- `Back`/`Escape` pops when not editing or renaming; the shared keymap decides, not the shell.
- Breadcrumbs are always visible when the stack is deeper than one, with the current entry
  highlighted and broken entries marked.
- The stack is per window/shell instance, not persisted. On launch it starts at the last active
  table or note as today.

## 9. Capability groups

New `FrontendFeature` variants (added when each slice lands, not in PR1):

| Group | Methods | Meaning |
| --- | --- | --- |
| `TableEmbed` | `render_table_embed(state, options, area)` | Render a read-only table preview inside a note. |
| `NoteEmbed` | `render_note_embed(state, area)` | Render a read-only note preview in the table detail pane. |
| `NestedNavigation` | `render_breadcrumbs(path, area)` | Render the surface stack and broken markers. |
| `NoteColumn` | `render_note_cell(value, title, area)` | Render a `ColumnKind::Note` cell. |

`BackendFeature` does not change: `BackendNoteStore` uses the existing table API.

A shell may support one direction without the other (for example, a note viewer that cannot open tables). The capability matrix records it, and `WorkspaceSession` degrades to a status message instead of calling an unsupported method.

## 10. Testing

| Layer | What it proves |
| --- | --- |
| Model unit tests | Reference parsing, resolution order, NoteRef validation, embed option parsing, stack push/pop/cycle/depth, UUID adoption and duplicate handling, rename keeping UUID references valid while labels refresh, broken placeholders. |
| Backend tests | `BackendNoteStore` round-trips through memory and SQLite; reserved table stays hidden. |
| Conformance scenarios | A scripted note → table → note → back sequence driven through shared commands. The runner may need a `Step::Command` in addition to keys. |
| TUI goldens | Breadcrumbs, table embed, note cell, detail pane, broken reference, cycle placeholder. |
| GPUI screenshots | The same views in the desktop shell. |
| Parallax | On-device screenshots; host tests for the session-facing helpers. |

## 11. Migration plan

1. ✅ **Note identity**: `NoteUid` in frontmatter, store/session key migration, name index, lazy label cache, adoption of existing vaults.
2. 🚧 **Reference types and parsing**: table wiki/`sheetah:`/fenced parsing and `TableEmbedOptions` are implemented in `sheetah-model/src/reference.rs`; the note-cell `NoteRef`, `Note` column value and resolution helpers remain.
3. **Note column kind**: `ColumnKind::Note`, `NoteRef` value, SQLite mapping, schema inference rules.
4. **WorkspaceSession**: surface stack, commands, breadcrumbs, cycle/depth rules, label refresh.
5. **TUI rendering**: embeds, breadcrumbs, note cells, detail pane, broken/cycle placeholders; goldens.
6. **GPUI rendering**: the same surfaces with screenshots.
7. **BackendNoteStore**: reserved table adapter and selection.
8. **Parallax/Android**: memory-only backend note store until Android storage lands.

Each slice updates `docs/feature_status.md` and the capability matrix.

## 12. Acceptance criteria

- A note can embed a table preview and open it; a table Note cell can preview and open a note.
- Nesting note → table → note works, with only the top surface interactive.
- Cycles show a placeholder and depth never exceeds 3.
- Renaming a note keeps every stored UUID reference valid and refreshes labels lazily; renaming
  a table rewrites name-based embeds.
- Existing vaults adopt generated UUIDs, and duplicate UUIDs are resolved with a report.
- Deleting a target shows a broken-reference placeholder with a Remove action.
- `BackendNoteStore` passes the same `NoteStore` tests as `FileNoteStore` and its table is hidden.
- Every new capability has a probe, a matrix row, and a status entry.
- `cargo test --workspace`, clippy and fmt pass.

## 13. Risks and mitigations

| Risk | Mitigation |
| --- | --- |
| UUID adoption corrupts or duplicates identity | Write uid only when missing; detect duplicates on scan; never rewrite without a recoverable path; tests for copied files and external edits. |
| Cached labels go stale | Resolution always falls back to the store; refresh lazily on load and after rename; the cache is never authoritative. |
| Note column kind changes SQLite storage | Treat it like existing native kinds; migration tests; legacy values parse under the Note schema only. |
| Reserved notes table leaks into the UI | Filter in the session table list; test it; revisit a table-role flag. |
| Nested interaction state diverges between shells | Stack semantics live in `WorkspaceSession`; shells only render it. |
| Embed options grow into a scripting language | Structured keys only; formulas reserved and not evaluated. |
| Cross-surface work stalls the trait migration | Separate spec and slices; capability groups land only when implemented. |

## 14. Items for review

1. The exact wiki/`sheetah:`/fenced grammar and the `TableEmbedOptions` fields.
2. The reserved notes table name/prefix versus adding table-role metadata.
3. How `NoteRef` display titles are resolved and cached in `SpreadsheetState`.
4. UUID adoption policy for externally edited files and duplicate uids.
5. `MAX_DEPTH` behaviour is decided in §7 (replace the top surface at the cap, with a status
   line); review only the replacement status-line wording.
6. Whether the table detail pane should be a fixed side pane or a collapsible panel.
7. Whether the name → uid index for `FileNoteStore` is in-memory or persisted.
