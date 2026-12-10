# Contract implementation plan

How the frontend/backend capability contract in
[`frontend_backend_traits.md`](frontend_backend_traits.md) (and the cross-surface
extensions in [`cross_surface_notes_tables.md`](cross_surface_notes_tables.md)) gets
built, tested, and kept honest — so every shell feels like the same tool on a
different screen: same hotkeys, same words, same look.

Related: [`frontend_backend_traits.md`](frontend_backend_traits.md),
[`cross_surface_notes_tables.md`](cross_surface_notes_tables.md),
[`commands.md`](commands.md), [`feature_status.md`](feature_status.md),
[`current_state.md`](current_state.md), [`settings.md`](settings.md).

## Goal restated as testable claims

1. **Same hotkeys everywhere.** A chord means the same `Command` on every shell,
   because shells only translate native input to `Key` and the shared
   `command_for_key` + user `keybindings` decide what it does
   (`docs/commands.md`, `docs/settings.md`).
2. **Same capabilities, declared.** No shell or backend silently lacks a feature:
   `supported_features()` lists capability groups exactly, and tests fail when a
   list, a probe, or `docs/feature_status.md` disagree.
3. **Same vibe.** Status text, prompts, glyphs, markdown semantics, palette
   labels, and theme tokens come from shared model code, not per-shell copies.
   Shells differ in widgets and event loops, never in wording or key meaning.

## Seams in use

- **Hotkey seam:** `Key` → `command_for_key(state, key)` → `Command` →
  `SpreadsheetSession::dispatch` (`sheetah-model/src/command.rs`,
  `sheetah-model/src/session.rs`). One adapter per shell translates native
  events; Parallax is the known gap (`docs/commands.md`).
- **Capability seam:** `Backend` / `Frontend` traits + `BackendFeature` /
  `FrontendFeature` enums in `sheetah-model` (contract D7), with the
  `sheetah_model::frontend` facade as the only import surface shells use.
- **Style seam:** shared design tokens and presentation helpers in
  `sheetah-model`; one adapter per shell (GPUI `Theme`, ratatui styles,
  Parallax theme). Today only GPUI has a token theme; TUI hardcodes ratatui
  `Color::*` and Parallax has its own colors — that is the Phase 4 work.

## Phases

### Phase 0 — Code is the source of truth (in progress)

- [x] Fix false `feature_status.md` rows: frontend facade, cross-frontend
  conformance scenarios, and golden output snapshots do not exist yet; they are
  now marked ⏳ Planned with pointers here. (Screenshot harness stays ✅ — the
  scripts under `scripts/` exist.)
- [x] Add doc cross-check tests in `sheetah-model`
  (`contract_docs_test.rs`): capability-matrix ids and backend-matrix ids in
  `feature_status.md` match the contract roster, marker cells use only the
  documented markers, and relative links in the contract docs resolve.
- [x] CI: existing `rust.yml` job now also runs each package's tests
  separately (`cargo test -p <package> --locked`). The per-backend-feature jobs
  from contract §9.2 (memory-only / SQLite / CSV) land with Phase 1, when the
  cargo features exist.
- [ ] Keep fixing rows as they are found wrong; update `feature_status.md` in
  the same commit as every change (AGENTS.md rule).

Exit gate: `cargo test -p sheetah-model contract_docs` passes; docs/fmt/clippy
clean; no ✅ row in `feature_status.md` points at code that does not exist.

### Phase 1 — Capability seam in `sheetah-model`

- [x] Create the `sheetah_model::frontend` facade (re-export wall; shells stop
  naming concrete backends). Landed on `main` before this plan; shells import
  through it today. Still to do: `docs/frontend_contract.md` (referenced as
  planned from `feature_status.md`).
- [x] **1a:** Add `BackendFeature` (`Tags`, `Views`) and the `FrontendFeature`
  roster with `id()`/`label()`/`ALL`; add `supported_features()`/`supports()`/
  `require()` to `Backend`. `InMemoryBackend` and `SqliteBackend` declare
  `Tags` + `Views`; backends using only defaults (CSV stub, test
  `MockBackend`/`DefaultsBackend`) declare none. The cross-check test now pins
  the enums against both `feature_status.md` matrices and the concrete
  backend declarations. No duplicate work found: no
  `BackendFeature`/`FrontendFeature`/`supported_features` existed on any
  branch before 1a.
- [ ] **1b:** Introduce the `Frontend` trait in `src/frontend.rs` and migrate
  shells' capability declarations. Decision taken: the trait is
  **declaration-only** (`name()`/`supported_features()`/`supports()`/
  `require()`) — the §7.3 `render_*`/spawn/dialog sketches are not
  implementable by GPUI/ratatui as drawn (no shared sync drawing seam), so
  per-group methods wait until a real sync seam exists in at least two
  shells. Done so far: trait + `CliFrontend` declaration in `sheetah-tui`
  (matrix ✅ cells only: `table-management`, `quit`). Remaining: TUI, GPUI,
  and Parallax declaration types in their migration slices.
- [x] Unsupported-call policy decided for 1a: keep behaviour graceful
  (defaults return empty/`Ok`) for session call sites that run today
  (`persist_view`'s `set_view`, `load_table`'s implicit-view fallback, tag
  reads/writes), unless a call site is changed deliberately in its own PR.
  `require()` exists for future callers that truly need a capability.
- [x] **1c:** Cargo features `backend-memory` / `backend-sqlite` (implies
  memory) / `backend-csv` on `sheetah-model` (§9.1 of the contract), forwarded
  by frontend crates (desktop default memory+SQLite, Parallax memory-only;
  model dependency is `default-features = false` in each frontend crate),
  with the per-package CI matrix jobs (§9.2) in `.github/workflows/rust.yml`
  — feature-unified workspace builds must not be the only evidence a platform
  set compiles. Backend modules and facade constructors are cfg-gated;
  the session test module is gated whole on `backend-sqlite` (finer gating
  is a follow-up). Verified locally: memory-only (375 tests), SQLite-only
  (500), CSV-only check, TUI/GPUI-Parallax checks; Parallax host *test*
  linking needs `libxkbcommon-x11-dev` (present in CI, absent in some local
  containers).

Exit gate: capability lists cross-check against both matrices in
`feature_status.md`; memory-only and SQLite test jobs pass per package. —
**Met for the backend half in 1a+1c**; frontend declarations (1b remainder)
and per-shell matrix columns follow in their migration slices.

### Phase 2 — Probe harness (`sheetah-conformance` crate)

- [x] `probe_frontend` / `probe_backend` with exhaustive matches (a new enum
  variant is a compile error until it has a probe), bidirectional
  `check_frontend` / `check_backend`, and a `TestFrontend` contract double,
  in the new `sheetah-conformance` crate. Backend probes follow the Phase 1a
  policy: listed groups must round-trip real data; unlisted groups must keep
  the graceful empty/`Ok` defaults. Frontend probes exercise `require()`
  (listed ⇒ no panic; unlisted ⇒ panic with the standard message), matching
  the declaration-only trait from 1b.
- [ ] Adapters: real CLI probes done (`CliFrontend` passes `check_frontend`
  via a `sheetah-tui` dev-dependency test); TUI probe and static
  `GPUI_FEATURES` / `PARALLAX_FEATURES` lists for GUI shells (contract D23)
  land with their 1b declaration types.
- [x] `MIGRATION_ALLOWLIST` starts with `tui`, `gpui`, `parallax` (CLI
  migrated) and only shrinks; every PR removes an entry or adds a feature.

Exit gate: every backend and headless shell passes its probe in both
directions; GUI shells pass the static list-vs-doc check.

### Phase 3 — Cross-shell key-script conformance (hotkey parity)

- Fixture scripts of `Key` sequences with expected command traces and session
  states. Each shell translates its native input and runs the same script;
  traces must match exactly. This is the enforcement behind claim 1.
- Extend to notes: move `notes_key_action` / `NotesKeyAction` into
  `sheetah-model` and run the same scripts for the notes keymap (contract D21;
  `docs/commands.md` Migration status).
- Cover user keybinding overrides (`Settings::keybindings`) in the scripts:
  a rebound chord must mean the same thing on every shell that reads settings.
- Wire Parallax to the command layer so scripts can run there too (host tests;
  on-device for UI).

Exit gate: one script file drives GPUI, TUI, and CLI (Parallax host adapter
when wired) with identical traces.

### Phase 4 — UI language and styles (the vibe)

- Shared style seam in `sheetah-model`: design tokens (background, panel,
  surface, border, selected, muted, danger, link, code) loaded from the same
  theme JSON GPUI uses today; adapters for GPUI, TUI (ratatui styles), and
  Parallax. TUI switches from hardcoded `Color::*` to adapter tokens.
- Shared presentation helpers: status-line and prompt wording, glyph set,
  palette entry labels (`palette_entries` already centralizes these), and
  markdown rendering via the shared `render_markdown` — shells must not
  reimplement copy or markdown semantics.
- Enforce with snapshots: TUI goldens (`ratatui::backend::TestBackend`),
  GPUI headless screenshots (`scripts/capture-screenshot.sh`), Parallax host
  tests plus on-device screenshots. A token-usage check (no raw `Color::` /
  hex colors outside the adapters) keeps shells from drifting.
- Regenerate every affected screenshot in the same commit (AGENTS.md
  screenshot rule) and update `docs/screenshots.md` captions.

Exit gate: same theme file restyles all shells; golden/screenshot diffs are
the review surface for any wording or layout change.

## How "healthy" stays enforced

- **Doc cross-checks** (Phase 0 test, extended in Phases 1–2): enums, capability
  lists, probes, and `feature_status.md` matrices cannot drift apart silently.
- **Probes both directions** (Phase 2): a listed feature that panics/no-ops or
  an unlisted feature that works fails CI.
- **Key scripts** (Phase 3): hotkey drift between shells fails CI.
- **Goldens and screenshots** (Phase 4): wording/style drift shows up as a diff
  a reviewer must approve.
- **Per-package CI matrix** (Phases 0–1): platform feature sets are proven
  per package, not hidden by workspace feature unification.
- **Deletion test:** deleting the contract module must make these tests fail
  loudly. If a "consistency" mechanism can be removed without anything
  breaking, it is not enforcing anything.

## Non-goals

- Shared widgets or rendering: shells keep their own widget trees, layouts, and
  event loops (contract §2, §7.2). Parity is about meaning and wording, not
  pixels per se — snapshots police the result, not the implementation.
- A runtime plugin/registry system for shells or backends.
