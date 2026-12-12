# Parallax alignment: one shell or two?

Decision record (2026-12-12): **maintain both shells now, with Parallax as the
convergence target.** `sheetah-gpui` stays the desktop flagship until Parallax
reaches desktop parity; new features land in the shared model plus both shells
(or are recorded as Parallax gaps below), and GPUI is retired only when the
parity checklist in §4 is green. The TUI and headless CLI are unaffected by
this decision — they remain the terminal surfaces.

Related: [`frontend_contract.md`](frontend_contract.md),
[`contract_plan.md`](contract_plan.md), [`feature_status.md`](feature_status.md),
[`workspace_backends_plan.md`](workspace_backends_plan.md),
[`parallax_followups.md`](parallax_followups.md),
[`current_state.md`](current_state.md).

## 1. Where things stand

Both graphical shells already share everything below the UI:

- One domain/session layer (`SpreadsheetSession`, `NotesSession`,
  `WorkspaceSession`, the command layer) in `sheetah-model`.
- One import surface: since the facade-privatization refactor, every internal
  module is private and shells can only import `sheetah_model::frontend`
  (compile-enforced; `sheetah-conformance` uses a `test-support` feature).
- One workspace-tree model rendered by GPUI, TUI, and (in basic form) Parallax.

What differs is the shell code itself — and it is duplicated:

| | `sheetah-gpui` (desktop) | `sheetah-parallax` (Android) |
| --- | --- | --- |
| Framework | `gpui-fast` + platform | `parallax` 0.6 (GPUI-compatible API) |
| UI code | `main.rs` + `theme.rs` + `icons.rs` + `fonts.rs` (~4,200 lines) | `src/lib.rs` (~4,500 lines) |
| Runs on desktop | Yes (shipped .deb/.rpm/Homebrew/dist) | Yes in principle (`src/main.rs` desktop entry, host tests in CI), not packaged |
| Storage | SQLite workspace + `notes/` file vault | In-memory only (`frontend::memory()` / `memory_notes()`) |
| Notes editor | Full cursor/selection editor, rendered view, properties panel | Rendered view + whole-note raw `TextField` swap |
| Icons | Embedded Lucide-style SVG pack | Monochrome Unicode glyphs (no asset hook in `parallax::run` yet) |
| Screenshots | Opt-in headless capture harness | Manual emulator captures, no script |

Recent features illustrate the duplication cost: named views and structural
row/column edits landed in GPUI + TUI through commands, and Parallax has no
UI for either yet (no `select_adjacent_view`, `delete_row`, or view list in
`sheetah-parallax/src/lib.rs`). Every future surface feature otherwise has to
be built twice.

## 2. Why not converge on Parallax-for-desktop now

Parallax already *runs* on desktop (same `parallax::run` entry, host-tested),
so the blocker is not the framework — it is parity:

1. **No desktop storage.** Parallax opens in-memory sessions only. Desktop
   users need the SQLite workspace and the file-backed notes vault, which
   waits on the workspace filesystem backends
   ([`workspace_backends_plan.md`](workspace_backends_plan.md) Phase B) and
   Android storage paths.
2. **Notes editor maturity.** GPUI has the slice-B editor (cursor, selection,
   paste, undo/redo, properties panel). Parallax swaps between rendered view
   and a raw multi-line field; the per-line rendered editor is still an open
   investigation ([`parallax_followups.md`](parallax_followups.md)).
3. **Keyboard parity.** Desktop workflows are keyboard-first (structural
   keys, filter drafts, palette chords). Parallax is touch-first (tap, pad,
   palette button); its command dispatch exists but the key surface does not.
4. **Icons and chrome.** No SVG asset hook in `parallax::run`, so the desktop
   icon pack and titlebar behaviours GPUI has today have no equivalent yet.
5. **Distribution.** GPUI ships via cargo-dist (.deb/.rpm/Homebrew/installers)
   with packaging metadata; a Parallax desktop binary is not in any dist
   target. Screenshot capture is manual emulator captures, with no script.

Switching the desktop shell today would regress persistence, editing, and
distribution for desktop users.

## 3. Why not maintain both forever

The model layer is shared, but every user-visible feature now costs two shell
implementations (grid chrome, sidebar/tree rendering, editors, palette,
prompts). The gap list in `feature_status.md`'s Parallax column grows with
each desktop feature (views, structural edits, tag filter, quick switch,
search). One GPUI-compatible framework that targets Android *and* desktop is
also the only realistic path to a single graphical-shell codebase — two
hand-maintained rendering implementations of the same session state will keep
drifting.

## 4. The plan: align now, converge when parity lands

**Near term (both maintained, no new GPUI-only features):**

- Every new feature lands in `sheetah-model` commands/state first, then GPUI
  and Parallax renderings in the same change (or a recorded Parallax gap in
  `feature_status.md` with the slice that closes it).
- Close the known Parallax parity gaps in order: named views, structural
  edits, tag filter, quick switch, full-text search (already listed as Parallax
  "next" in `sheetah-parallax/README.md`), plus a screenshot capture script.
- Keep the capability matrix honest: a shell claims a `FrontendFeature` group
  only when all of its methods are implemented (contract D4).

**Convergence gate — Parallax becomes the desktop shell when all of these hold:**

1. Desktop storage: workspace-attached SQLite + file vault (Phase B backends),
   vault-path config, last-open-note restore (notes slice E items).
2. Notes editor parity: cursor/selection/paste/undo in the Parallax editor,
   or a decision that the rendered/raw swap is sufficient on desktop too.
3. Icon pack: an asset hook in `parallax::run` (or vendored `AssetSource`
   construction) so the Lucide pack renders on both platforms.
4. Keyboard parity: shared command keymap drives Parallax desktop (structural
   keys, filter/tag drafts, palette chords) with no touch-only paths.
5. Distribution: Parallax desktop binary in cargo-dist targets with
   .deb/.rpm/Homebrew metadata matching GPUI's current packaging.
6. Screenshot harness: scripted captures (emulator for Android, headless for
   desktop) replacing manual captures.

When the gate is green, GPUI is retired in one slice: delete `sheetah-gpui`,
point dist/packaging at the Parallax desktop binary, and keep TUI/CLI as-is.
Until then GPUI remains the reference desktop experience and the parity target.

## 5. What this means for in-flight work

- `frontend_contract.md` known exceptions shrink as Parallax gains storage
  and editor parity; the facade exception is already closed (privatization).
- The trait migration (`Frontend` implementations for GPUI/TUI/Parallax)
  applies to both graphical shells equally; Parallax's declaration can land
  alongside its existing facade usage without waiting for convergence.
- Cross-surface notes↔tables work should design for the shared
  `WorkspaceSession`/tree model both shells already render, not for either
  shell's widgets.
