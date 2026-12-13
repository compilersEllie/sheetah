# Frontend and backend trait contract

Status: **implemented** — the `sheetah_model::frontend` facade shipped
(see [`frontend_contract.md`](frontend_contract.md) for the short contract);
this document is the design rationale the implementation followed.

Related: [`feature_status.md`](feature_status.md),
[`cross_surface_notes_tables.md`](cross_surface_notes_tables.md),
[`workspace_tree.md`](workspace_tree.md), [`commands.md`](commands.md),
[`current_state.md`](current_state.md), [`contract_plan.md`](contract_plan.md),
[`AGENTS.md`](../AGENTS.md).

## 1. Purpose

Sheetah has four frontend surfaces (GPUI desktop, TUI, headless CLI, Parallax Android) and two
live storage implementations (`SqliteBackend`, `InMemoryBackend`), plus a test `MockBackend` and a
planned CSV stub (`backends/csv.rs`; see `docs/current_state.md`). Today frontends import shared
code through the `sheetah_model::frontend` facade, but there is no type-level statement of what a
shell or backend can do (capability lists land in Phase 1 of
[`contract_plan.md`](contract_plan.md)). Missing features are discovered by reading code.

This change introduces a capability contract with two trait families:

- `Backend` + `BackendFeature` for storage implementations.
- `Frontend` + `FrontendFeature` for UI shells.

Each user-facing capability becomes one or more functions on the relevant trait. An
implementation either provides the functions or does not claim the capability; the default body
panics with a `todo!` and `supported_features()` lets callers ask first. Parity is then a property
the test suite can check instead of a promise in a document.

The work is expected to span many PRs. This document specifies the end state and the first slice.

## 2. Goals and non-goals

### Goals

- **Parity gate.** Every shell and backend declares what it supports, and tests prove the
  declaration matches behaviour in both directions.
- **Pluggable storage.** Backends are cargo features, so a frontend can ship only the storage
  that works on its platform.
- **Testable frontends.** Capabilities are expressed with platform-neutral types, so a shared
  harness can exercise them.
- **Simplicity.** Two trait families, hand-written traits, no macro or plugin machinery until the
  boilerplate proves painful.

### Non-goals

- Moving domain logic out of `SpreadsheetSession` / `NotesSession`. They remain the shared engine.
- Making GPUI, ratatui and Parallax share widgets. Shell rendering stays shell-specific.
- Runtime plugins or a dynamic shell registry. `dyn Frontend` exists for tests.
- Changing the SQLite schema or table identity rules.
- Adding Postgres, Borg or encryption in this change.

## 3. Decisions from the grilling session

| # | Decision |
| --- | --- |
| D1 | Goal is parity **and** pluggable backends **and** testable frontends; parity is the gate. Many PRs are acceptable. |
| D2 | Two trait *families* (`Backend`, `Frontend`), each allowed a small core plus capability groups. Simplicity wins over theoretical purity. |
| D3 | The `Frontend` trait is a **capability declaration** consumed by shared helpers and tests, not a full UI abstraction. Shell-specific code is allowed. |
| D4 | A feature is a **capability group** with one or more functions. A group is supported only when all of its functions are implemented. |
| D5 | `supported_features()` returns `&'static [Feature]`; a `supports()` helper answers queries. Two enums: `BackendFeature`, `FrontendFeature`. |
| D6 | Traits are hand-written. A **bidirectional probe harness** enforces that listed features do not panic and unlisted features do. |
| D7 | Traits live in `sheetah-model`: `Backend`/`BackendFeature` in `backend.rs`, `Frontend`/`FrontendFeature` in `frontend.rs`. The frontend trait may only use platform-neutral types. |
| D8 | Both traits are object-safe (`dyn Backend`, `dyn Frontend`). `dyn Frontend` is used by tests/conformance only. |
| D9 | Unsupported calls use `todo!("feat: <name> not implemented for <shell>")`. Callers gate on `supported_features()`; the default body also guards. A user-reachable panic is a bug. |
| D10 | The existing sessions stay the domain engine. The traits describe implementation capabilities, not domain operations. |
| D11 | The backend keeps today's required methods. Optional capabilities get default `todo!` bodies and appear in `supported_features()`. |
| D12 | Frontend methods are **sync**; long-running work is owned by the shell's event loop and fed back through sync resolve methods. |
| D13 | Shells own their event loops; shared controller helpers in `sheetah-model` reduce duplication. The trait has no `run()`. |
| D14 | The minimal trait surface is `name()`, `supported_features()`, and feature methods. `supported_features` is a method, not an associated const, so runtime configuration can affect it. |
| D15 | Fallible frontend methods reuse `sheetah_model::Result<T>` / `SheetahError`. Infallible intents return `()`, cancellable prompts return `Option<T>`. |
| D16 | `docs/feature_status.md` is the source of truth for the feature roster; enum variants mirror its rows and a cross-check test keeps code and doc in sync. A backend matrix section mirrors `BackendFeature`. |
| D17 | Cargo features are named `backend-sqlite`, `backend-memory`, `backend-csv` on `sheetah-model`, forwarded by frontend crates. Frontends choose their platform set; multiple backends in one binary are allowed. |
| D18 | `sheetah-model` defaults to memory + SQLite so today's tests keep working. Android/wasm shells opt out and enable memory only. CI builds each package with its own feature set. |
| D19 | First-class platforms: desktop (Linux/macOS/Windows) and Android. wasm builds but is not shipped. SQLite and memory are the live backends (CSV is a planned stub); Postgres/Borg come later. |
| D20 | Parallax joins the contract design now; its CI matrix and migration land in its own slice. The crate is already in the workspace (see `docs/current_state.md`). |
| D21 | Notes is part of the `Frontend` family. GPUI wraps its existing notes behaviour first; `notes_key_action` moves into `sheetah-model` in a later PR. |
| D22 | Shell implementations live in an in-crate module (`src/frontend.rs`) per shell; the shared probe harness lives in the `sheetah-conformance` crate (§8.2). No other new library targets yet. |
| D23 | Probe harness is hybrid: real implementations for headless shells (CLI, TUI), static capability-list checks for GUI shells (GPUI, Parallax), plus a shared contract double. |
| D24 | The first PR is a vertical slice: contract types + probe harness + in-memory backend + CLI frontend. After that: all backends, then all frontends. |

## 4. Concepts and invariants

- **Capability group** (`Feature`): a named set of trait functions that must be implemented
  together. A group is either fully supported or not supported; partial support is a bug.
- **Capability list** (`supported_features`): the implementation's declared groups. It must be
  exact, not aspirational.
- **Probe**: the canonical minimal call sequence for a group. The harness runs it against an
  implementation and expects success iff the group is listed.
- **Shell**: a frontend binary or module implementing `Frontend`.
- **Backend**: a storage implementation of `Backend`.
- **Required core**: functions that define what a `Backend` is, always available and not listed as
  features.
- **Session**: `SpreadsheetSession` / `NotesSession`, the shared domain engine both families serve.

Invariants:

1. A listed feature never panics with `todo!`.
2. An unlisted feature always panics with `todo!` before doing work.
3. `docs/feature_status.md`, the capability lists, and the probe expectations agree.
4. Required-core backend methods are available on every backend.
5. No frontend names a backend or imports shared code outside `sheetah_model::frontend`.

## 5. Architecture

```
 native event / argv / widget tap
            │
            ▼
  Frontend implementation (shell-specific)
            │  declares FrontendFeature list
            │  implements feature methods
            ▼
  Frontend trait (sheetah-model::frontend)  ──► shared helpers
            │
            ▼
  SpreadsheetSession / NotesSession (domain engine, unchanged)
            │
            ▼
  Backend trait (sheetah-model::backend)
            │  declares BackendFeature list
            ▼
  SqliteBackend / InMemoryBackend / CsvBackend / ...
```

The traits sit at the *edges*: `Frontend` describes the shell's observable capabilities,
`Backend` describes the storage's. The session in the middle stays concrete and shared.

## 6. Backend family

### 6.1 Trait shape

```rust
#[async_trait]
pub trait Backend: Debug + Send + Sync {
    fn name(&self) -> &str;
    fn kind(&self) -> &str;

    /// Capability groups this backend implements. Exact, not aspirational.
    fn supported_features(&self) -> &'static [BackendFeature] {
        &[]
    }

    fn supports(&self, feature: BackendFeature) -> bool {
        self.supported_features().contains(&feature)
    }

    fn require(&self, feature: BackendFeature) {
        if !self.supports(feature) {
            todo!("feat: {} not implemented for backend {}", feature.id(), self.name());
        }
    }

    // Required core: unchanged from today.
    // Optional capabilities: default bodies call require() then todo!().
}
```

`Backend` stays object-safe through `async_trait`, because `BackendKind` stores
`Arc<RwLock<dyn Backend>>`. `supported_features` and the helpers are sync.

### 6.2 Required core

Everything currently required stays required:

`name`, `kind`, `setup`, `flush`, `destroy`, `get`, `get_mut`, `insert`, `list_tables`,
`rename_table`, `remove_table`, `active_table`, `set_active_table`, `snapshot`, `get_data`,
`set_data`, `add_row`, `add_column`, `set_column_schema`, `rename_field`.

These are what it means to be a backend and are not feature-gated.

### 6.3 Capability groups

Optional methods keep default `todo!` bodies and are grouped:

| Group | Functions | Initial support |
| --- | --- | --- |
| `Tags` | `list_tags`, `tags_for`, `set_tags`, `items_with_tag` | SQLite ✅, memory ✅, CSV ⏳ |
| `Views` | `list_views`, `set_view` | SQLite ✅, memory ✅, CSV ⏳ |

Future groups (not in this change): `Transactions`, `BulkWrite`, `Attachments`, `Encryption`.

Rules:

- A backend that implements one function of a group must implement all of them and list the group.
- Callers must gate: the session's opportunistic tag/view reads during `open()` and table loading
  check `supports(...)` and fall back to empty data.
- `MockBackend` in tests declares exactly the groups its tests need; a test that expects tag data
  must list `Tags`.

### 6.4 Backend matrix

`docs/feature_status.md` has a backend matrix section:

| Group | SqliteBackend | InMemoryBackend | CsvBackend |
| --- | --- | --- | --- |
| Tags | ✅ | ✅ | ⏳ |
| Views | ✅ | ✅ | ⏳ |

The conformance test parses this table and compares it with `supported_features()` on each
concrete backend.

## 7. Frontend family

### 7.1 Trait shape (object-safe)

```rust
pub trait Frontend {
    fn name(&self) -> &'static str;

    fn supported_features(&self) -> &'static [FrontendFeature];

    fn supports(&self, feature: FrontendFeature) -> bool {
        self.supported_features().contains(&feature)
    }

    fn require(&self, feature: FrontendFeature) {
        if !self.supports(feature) {
            todo!("feat: {} not implemented for {}", feature.id(), self.name());
        }
    }

    // Feature methods. Every default body guards, then panics.
    fn render_grid(&mut self, state: &SpreadsheetState, area: Rect) {
        self.require(FrontendFeature::Grid);
        todo!("feat: grid rendering not implemented for {}", self.name());
    }

    // ...
}
```

Object-safety constraints: no generic methods, no `impl Trait` arguments, no associated types,
no `Self` return types. Concrete types only (`&SpreadsheetState`, `Rect`, `PathPrompt`,
`PathBuf`, `String`, `Option<T>`, `Result<T>`).

Every override starts with `self.require(FEATURE)` so an unlisted call panics even when the
override exists. The probe harness checks the same property from outside.

### 7.2 What stays shell-specific

- The event loop, focus handling, window/terminal setup.
- Native event parsing into `Key` (already per shell and unit-tested).
- Widget tree, layout, styling, scroll position, hover.
- Async runtime and how a file dialog or long task completes.
- Screenshot capture.

### 7.3 Capability groups (proposed roster)

Each group maps to one or more rows in `docs/feature_status.md`. Rows marked `session` are pure
domain behaviour with no frontend capability; they stay ✅/⏳ in the table but map to no variant.
This roster is the part of the spec most likely to change during review.

| Group | Methods | Feature-status rows it covers |
| --- | --- | --- |
| `Grid` | `render_grid(state, area)` | Grid rendering and selection |
| `CellEditing` | `render_cell_editor(state, area)` | Cell editing, validation, commit/cancel |
| `TableManagement` | `render_table_list(state, area)`, `render_rename_prompt(state, area)`, `render_delete_confirm(state, area)` | Multi-table list/create/rename/delete; table switching |
| `ColumnSchema` | `render_column_headings(state, area)` | Column schema inference and manual override |
| `ColumnEditor` | `render_column_editor(state, area)` | Column editor (rename + type) |
| `Views` | `render_sort_filter(state, area)` | Display sort and filters |
| `TableTags` | `render_tag_filter(state, area)` | Table tag filter |
| `Csv` | `render_path_prompt(state, area)`, `pick_csv_file(prompt) -> Option<PathBuf>` | CSV import/export; path prompt |
| `CommandPalette` | `render_command_palette(state, area)` | Command palette |
| `NotesBrowse` | `render_note_list(state, area)`, `render_backlinks(state, area)` | Notes browsing, links, backlinks, tag filter |
| `NotesEdit` | `render_note_editor(state, area)` | Markdown rendering, frontmatter, cursor/selection |
| `NotesSearch` | `render_notes_search(state, area)` | Quick switcher, full-text search |
| `Clipboard` | `read_clipboard() -> Option<String>`, `write_clipboard(text)` | Editor paste/copy |
| `FileDialog` | `pick_file(prompt) -> Option<PathBuf>` | Native file picking (GUI only) |
| `TaskSpawn` | `spawn(task: Box<dyn Future<Output = ()> + Send + 'static>)` | Async shell work |
| `Quit` | `request_quit()` | Quit command |
| `WorkspaceTree` | `render_tree(state, area)`, `toggle(node)` | Workspace file tree |
| `NodeCrud` | `create_node`, `rename_node`, `move_node`, `remove_node` | Node create/rename/delete/move |
| `NodeLinks` | `render_links(node, area)`, `link_nodes`, `unlink_nodes` | Node links and backlinks |
| `AttachmentPreview` | `render_attachment(node, area)` | Attachment preview (image/PDF) |

`Save`, `Add row / add column`, sort/filter application, tag application and CSV parsing are
session behaviour: the shell translates input and the session acts. They map to `session` unless a
renderer method is needed.

Cross-surface embedding (notes ↔ tables) adds `TableEmbed`, `NoteEmbed`, `NestedNavigation` and
`NoteColumn` to this family when it lands. Its storage, identity and nesting rules are specified
separately in [`cross_surface_notes_tables.md`](cross_surface_notes_tables.md); those groups are
not part of PR1.

### 7.4 Error semantics

- Render/intent methods: `()`.
- Prompts that can be cancelled: `Option<T>`.
- Anything that touches I/O: `sheetah_model::Result<T>`.
- No new frontend error type. If `SheetahError` needs a variant, add it in `error.rs` with the
  rest of the domain errors.

### 7.5 Notes

Notes enters the family now. GPUI overrides the notes methods by delegating to its current notes
code (the TUI notes tab already runs over `NotesSession` too; see `docs/current_state.md`).
`notes_key_action` / `NotesKeyAction` stay in GPUI until the follow-up PR moves them into
`sheetah-model`; the capability list reflects what actually works. Parallax's notes tab already
runs over `NotesSession<InMemoryNoteStore>` (see `docs/current_state.md`); its wrapper reflects
that in-memory session until Android storage lands.

### 7.6 Object safety and async

`dyn Frontend` is used by the conformance harness and tests, nowhere in production. Methods are
sync; the shell owns async work. A GUI that cannot synchronously show a dialog simply does not
claim `FileDialog` and uses its own overlay/text prompt instead. That difference is visible in
the capability matrix instead of hidden.

## 8. Capability declaration and probe harness

### 8.1 Feature identity

```rust
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum FrontendFeature {
    Grid,
    CellEditing,
    // ...
}

impl FrontendFeature {
    /// Stable id used by docs, probes and panic messages.
    pub fn id(self) -> &'static str { /* "grid" */ }
    /// Human label matching the feature-status row.
    pub fn label(self) -> &'static str { /* "Grid rendering and selection" */ }
    /// Every variant, in declaration order.
    pub const ALL: &'static [Self] = &[Self::Grid, Self::CellEditing /* ... */];
}
```

`BackendFeature` follows the same shape.

### 8.2 Probe registry

In `sheetah-conformance`:

```rust
pub fn probe_frontend(feature: FrontendFeature, frontend: &mut dyn Frontend) {
    match feature {
        FrontendFeature::Grid => frontend.render_grid(&state(), area()),
        // No wildcard: a new variant is a compile error until it has a probe.
    }
}

pub fn probe_backend(feature: BackendFeature, backend: &mut dyn Backend) { /* exhaustive */ }
```

Each probe performs the smallest valid call sequence for the whole group.

### 8.3 Bidirectional assertion

```rust
pub fn check_frontend(frontend: &mut dyn Frontend) {
    for feature in FrontendFeature::ALL {
        let outcome = catch_unwind(AssertUnwindSafe(|| probe_frontend(feature, frontend)));
        if frontend.supports(feature) {
            assert!(outcome.is_ok(), "{} lists {} but its probe panicked",
                frontend.name(), feature.id());
        } else {
            assert!(outcome.is_err(), "{} does not list {} but its probe succeeded",
                frontend.name(), feature.id());
        }
    }
}
```

Async backend probes use `futures::FutureExt::catch_unwind` on the runtime.

### 8.4 Shell coverage

| Shell | How capabilities are checked |
| --- | --- |
| CLI | Real `CliFrontend`, full bidirectional probe. |
| TUI | Real `TuiFrontend` in a `TestBackend` terminal, full bidirectional probe. |
| GPUI | `const GPUI_FEATURES`, checked against the doc and the trait's probe expectations; no window is opened. |
| Parallax | `const PARALLAX_FEATURES`, same static check. |
| Contract double | `TestFrontend` in `sheetah-conformance` exercises the harness itself. |

### 8.5 Document consistency

`docs/feature_status.md` is the source of truth. Each row in the frontend capability matrix and
the backend matrix carries the feature id in backticks, e.g.:

```
| Grid rendering and selection `grid` | ✅ | ✅ | ➖ | Sheet… |
```

Marker mapping (per `docs/feature_status.md`): ✅ means supported; 🚧 (partial) and 🌿
(branch-only) do not count as supported — a group is listed only when complete and landed (D4);
⏳ and ➖ mean unsupported. A row that covers
several groups lists several ids (or is split into several rows). A conformance test parses the
tables, finds each id, and compares each shell column with that shell's capability list. Shells not
yet migrated are listed in a shrinking `MIGRATION_ALLOWLIST`; adding a shell to that list requires
a documented reason.

## 9. Cargo features and CI

### 9.1 Feature names

`sheetah-model`:

```toml
[features]
default = ["backend-memory", "backend-sqlite"]
backend-memory = []
# The SQLite backend wraps the in-memory store, so it implies memory.
backend-sqlite = ["dep:rusqlite", "backend-memory"]
backend-csv = []
```

Each frontend crate forwards the same names:

```toml
[features]
default = ["backend-memory", "backend-sqlite"]   # desktop shells
# Parallax:
# default = ["backend-memory"]
```

Multiple backends may be enabled in one binary; exclusivity is a packaging choice. `csv` stays a
codec module, not a live `Backend`, until a CSV backend exists.

### 9.2 CI matrix

| Job | Command |
| --- | --- |
| Workspace default | `cargo test --workspace --locked` |
| Model, memory only | `cargo test -p sheetah-model --no-default-features --features backend-memory` |
| Model, SQLite (implies memory) | `cargo test -p sheetah-model --no-default-features --features backend-sqlite` |
| Model, CSV only | `cargo check -p sheetah-model --no-default-features --features backend-csv` |
| CLI/TUI desktop | `cargo test -p sheetah-tui --locked` |
| GPUI desktop | `cargo test -p sheetah-gpui --locked` |
| Parallax | `cargo test -p sheetah-parallax --no-default-features --features backend-memory` |
| wasm build-only | `cargo check -p sheetah-model --target wasm32-unknown-unknown --no-default-features --features backend-memory` (target support to be verified; target-specific dependency work may be needed) |

Per-package jobs matter because cargo unifies features across a workspace build. `cargo test
--workspace` must not be the only evidence that the Android feature set compiles.

## 10. Migration plan

### PR 1 (vertical slice)

- Add `BackendFeature`, `FrontendFeature`, `supported_features`, `supports`, `require`.
- Add the probe registry, `TestFrontend`, `check_frontend`, and async backend probe helper in
  `sheetah-conformance`.
- Gate the session's opportunistic tag/view calls in `sheetah-model`.
- Migrate `InMemoryBackend` (lists `Tags` + `Views`) and the CLI frontend.
- Wire the cross-check test for the feature-status capability annotations, with a migration
  allowlist for the other shells.
- Add `frontend_contract.md` (referenced from `feature_status.md` but not yet present), and update
  `feature_status.md` and `AGENTS.md`.

### PR 2 onward

1. `SqliteBackend` behind `backend-sqlite`; CI matrix.
2. `CsvBackend` behind `backend-csv` (or mark it unsupported if it remains a stub).
3. TUI frontend.
4. GPUI frontend.
5. Notes wrappers, then move `notes_key_action` into `sheetah-model`.
6. Parallax frontend.
7. Delete the migration allowlist and any temporary `memory()`-only comments.

Each PR keeps the workspace green and updates the status doc in the same commit.

## 11. Testing plan

| Layer | What it proves |
| --- | --- |
| Model unit/property tests | Domain rules unchanged; gated calls behave when a capability is absent. |
| Facade tests | Local/memory session constructors and `LocalSession`/`MemorySession`. |
| Probe harness | Listed features work; unlisted features panic. |
| Doc cross-check | Capability lists, status tables and enum roster agree. |
| Conformance scenarios | Cross-shell key scripts still match. |
| Golden output | TUI/CLI rendering unchanged after migration. |
| Cargo feature matrix | Each platform/backend combination compiles. |
| Parallax tests | Android shell behaviour, run on host where possible; on-device for UI. |

## 12. Acceptance criteria

- `BackendFeature` and `FrontendFeature` exist with ids and labels, and every variant has a probe.
- Every backend declares an exact capability list, cross-checked against the backend matrix.
- Every shell declares an exact capability list, cross-checked against the frontend matrix.
- Headless shells pass the real bidirectional probe; GUI shells pass the static list check.
- Unsupported calls panic with the `todo!("feat: ...")` message; supported calls never do.
- Each feature/backend cargo combination in the CI matrix compiles and the relevant tests pass.
- `docs/feature_status.md` has no unannotated capability rows and no migration allowlist entries.
- Frontends import shared code only through `sheetah_model::frontend`.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`
  and `cargo fmt --all -- --check` pass.

## 13. Risks and mitigations

| Risk | Mitigation |
| --- | --- |
| Trait bloat and stubs everywhere | Capability groups, required core, start with one vertical slice. |
| `todo!` reachable in release | Callers gate; probes assert both directions; a user-reachable panic is treated as a bug. |
| Cargo feature unification hides Android breakage | Per-package CI jobs; never rely on `--workspace` alone. |
| GUI shells cannot be probed for real | Static capability lists + screenshots; probe real headless shells. |
| Notes double implementation during migration | Timebox the wrapper, keep `notes_key_action` as the only allowed exception, migrate it next. |
| Enum and status doc drift | Exhaustive probes and the parsed-doc cross-check. |
| Migration stalls halfway | The allowlist only shrinks; every PR removes at least one entry or adds a feature. |

## 14. Items for review in this spec

These are the places where I filled in detail beyond the grilling answers. They need your sign-off
before implementation:

1. The exact `FrontendFeature` roster and method signatures in §7.3.
2. The `BackendFeature` initial set (`Tags`, `Views`) in §6.3.
3. The feature-id annotation format in `feature_status.md` (§8.5).
4. The CI matrix jobs and the wasm target command (§9.2).
5. The PR 1 contents (§10).
