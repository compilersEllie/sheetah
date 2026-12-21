# AGENTS.md

Operating notes for AI coding agents working in the Sheetah repository.

## Project

Sheetah is a local-first tool combining Markdown notes/PKM, a spreadsheet/database grid, forms,
charts, and Borg backup/restore. It is a Rust workspace with four crates: `sheetah-model` (the
shared domain and session layer), `sheetah-gpui` (desktop shell on `gpui-fast`), `sheetah-tui`
(terminal shell on `ratatui`) and `sheetah-parallax` (Android shell on `parallax`). `sqlx`,
Postgres and Borg are planned and not yet implemented.

## Commands

Run from the workspace root:

- Build: `cargo build --locked --verbose`
- Release build: `cargo build --release --locked --verbose`
- Test: `cargo test --locked --verbose`
- Coverage (`sheetah-model`): `cargo tarpaulin -p sheetah-model --locked --out Stdout --engine llvm`
- Lint: `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
- Format check: `cargo fmt --all -- --check`
- Link check: `python3 scripts/check_links.py` (every relative Markdown link must resolve)

Linux desktop-shell dependencies (see `README.md`):

- `sudo apt install libfontconfig-dev librust-xkbcommon-dev`

CI additionally installs GTK/WebKit development packages for the gpui shell.

## Android builds

- Build the Android shell with `cargo parallax build android` from `sheetah-parallax/`
  (Rust 1.100, JDK 17, Android SDK/NDK and `cargo-parallax` are required).
- After building the Android app, install the latest APK on the Wi-Fi phone when it is connected:
  `adb -s <serial> install -r <apk>`.
- If the phone is locked or in use, fall back to the headless emulator:
  `android emulator start --headless Pixel_7` (then target `emulator-5554`).

## Testing & Coverage

- **Strategy**: Focus on comprehensive unit testing. Use `proptest` for property-based testing of complex, critical data structures (e.g., `Value`, `Optic`).
- **Coverage Goals**:
  - **100% Coverage** for Critical Core: `value.rs`, `optic.rs`, `shape.rs`, `table.rs`, `editor.rs`, `workspace.rs`.
  - **>80% Coverage** for Supporting Modules: e.g., `backends/in_memory.rs`.
- **Prioritization**: Work proceeds module-by-module through the Phase 1 "Critical Core" list.

## Screenshots

- **Every user-visible feature ships with screenshots**: capture a new image for a new view and regenerate every existing image whose UI the change alters.
- **Generate screenshots on an emulator**, not a physical or remote test device.
- Capture through the opt-in harness (e.g. `scripts/capture-screenshot.sh NAME`); see [`docs/screenshots.md`](docs/screenshots.md) for every script and variable. Commit the updated PNGs in `docs/screenshots/` and their `docs/screenshots.md` captions together with the change. The GPUI PNGs are goldens: `golden_screenshots_match_committed` re-renders every state in CI and fails on drift — after an intentional UI change, regenerate with `SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-gpui golden_screenshots_match_committed` and commit the rewritten PNGs.
- **Regenerate the gallery with the screenshots**: after any capture/golden refresh, run `python3 scripts/build-gallery.py` and commit `docs/gallery.md` + `docs/gallery.html` in the same change (new PNGs need a manifest entry in the script first). CI runs `build-gallery.py --check` beside `check_links.py` and fails on uncovered PNGs or stale outputs.
- **GitHub Pages site**: `scripts/build-site.py` renders the marketing home/install/roadmap pages (`site/*.md`), the integrated gallery at `/gallery/` (the one gallery — no separate app page), the curated user docs in `USER_DOCS`, a client-side docs search (`/search/` over generated `search-index.json`, linked from the header form), a custom `404.html`, and OpenGraph/social-preview tags into `_site/` (deployed by `.github/workflows/pages.yml` on push to `main`); internal `docs/` plans/research stay repo-only and are linked via GitHub blobs. Build locally with `python3 scripts/build-site.py` (needs the `Markdown` PyPI package) and keep its internal links/anchors valid — the builder fails on broken ones. Canonical domain is the `mimir.systems` apex (Hover DNS A/AAAA + www CNAME must point at GitHub Pages before a domain-change deploy).

## Serving a Parallax Android build (one-tap install)

Whenever a new `sheetah-parallax` Android build is produced on the dev machine (`lego`) —
e.g. after `cargo parallax build android` in a parallax worktree — make it installable on
Ellie's phone and **prompt her with the link; do not just leave the APK on disk**:

1. Run `./scripts/serve-apk.sh --release-arm64` (from the main checkout). Phone builds are
   ALWAYS the release arm64 pipeline (~27MB), never the universal debug APK (203MB — two
   ABIs of unoptimised code). The script builds the release APK (adding a temporary local
   `[android.release]` debug-key signing config to `parallax.toml` and restoring it after),
   repacks it arm64-only, re-signs with the machine debug key so it installs as an update
   over any previous build, copies it to `~/sheetah-apk/` under the canonical name
   `sheetah-parallax-debug.apk`, verifies it contains `arm64-v8a`, and serves only that
   directory on the Tailscale IP (default port 8811). It is idempotent and survives SSH
   disconnects. (Plain `./scripts/serve-apk.sh [APK]` still serves an existing APK under
   the same canonical name.)
2. Give Ellie the printed `http://<tailscale-ip>:8811/sheetah-parallax-debug.apk` URL in your
   reply: on her Pixel (`pixel-6`, on the tailnet) she taps it → downloads → **Install**.
3. After she confirms the install, stop the server:
   `./scripts/serve-apk.sh --stop`.

Never bind the server to `0.0.0.0` when Tailscale is available, and never serve anything from
outside `~/sheetah-apk/`. Builds are debug-signed (sideloadable); the phone build is
release-optimised and arm64-only via the pipeline above (a proper upload keystore for
store distribution is still open — see `docs/tasks.md` §8). Storage in the shell is
in-memory until the workspace filesystem backends land (see `sheetah-parallax/README.md`
Status). From another machine over SSH:
`ssh ellie@100.111.131.121 '<main-checkout>/scripts/serve-apk.sh --release-arm64'`.

## Layout

- `sheetah-model/`
  - Domain and storage: `backend.rs` (async `Backend` trait) plus `backends/` (in-memory, sqlite, csv).
  - Commands: `command.rs` (platform-neutral `Key` / `Command`, the default keymap, and the palette registry), dispatched by `session.rs`.
  - Editor types: `editor.rs` (`Index`, `Editor`, `Tab`, `Pos`, `Rect`, `View`).
  - Errors: `error.rs` (`SheetahError`, `Result<T>`).
  - Optics: `optic.rs` / `optics.rs` (Iso, Lens, Prism, Traversal, Affine, `OpticId`, `Compose`).
  - Shapes, tables, values, workspace state: `shape.rs`, `table.rs`, `value.rs`, `workspace.rs`.
  - Settings: `settings.rs` (typed layered configuration, global + workspace JSON overlays, key chords).
  - Colocated unit tests: `*_test.rs` files.
- `sheetah-gpui/`
  - Desktop shell: `main.rs` (the GPUI app, following the Parallax layout: tab strip, Files
    drawer, spreadsheet grid, notes pane, bottom bar/sheets, Settings tab and titlebar) and
    `fonts.rs`.
- `sheetah-tui/`
  - Terminal shell: `main.rs` (event loop and tab switching), `ui.rs` (pure rendering helpers) and
    `cli.rs` (the headless commands).
- `sheetah-parallax/`
  - Android shell: `src/lib.rs` (Parallax views over the shared `SpreadsheetSession` and
    `NotesSession`), `src/main.rs` (desktop entry for quick checks), `parallax.toml` (app id) and
    `docs/screenshots/` (on-device captures). Its own `README.md` covers building and running.

## Key patterns

- **Errors**: Flow through the `Result<T>` alias over `SheetahError`. Add new variants in `error.rs`.
- **Commands**: Every user action is a `Command` in `command.rs`, dispatched by `SpreadsheetSession::dispatch`. Frontends translate native input and render; they do not call session mutators directly. See [`docs/commands.md`](docs/commands.md).
- **Persistence**: Flows through the async `Backend` trait behind `BackendKind` / `BackendOptions`. `Workspace` composes backend, tables, and editor state.
- **Immutability**: Data updates use the functional optics pattern; reference optics via `OpticId`.
- **Cell Data**: Uses the `Value` trait with `Values` / `Values2D` grid types.

## Reference docs

- `README.md` — goals, functional and non-functional requirements, Linux dependencies.
- `docs/current_state.md` — what is actually implemented, crate by crate, with database paths,
  test counts and validation commands. Start here.
- `docs/implementation_plan_v1.0.md` — historical implementation plan, domain sketch, phases, MVPs, open questions.
- `docs/ui_plan_v1.0.md` — Wayfinder UI/DSL spec (navigation hierarchy, `#tag` system, chart DSL, editing rules).
- `docs/notes_pkm_roadmap.md` — Notes MVP → PKM slices A–E, each slice one stacked branch + PR.
- `docs/commands.md` — the shared command layer and how each frontend dispatches it.
- `docs/settings.md` — where settings files live, their precedence, and every setting.
- `docs/workspace_backends_plan.md` — workspace/filesystem backends epic (phased plan; Phase A shipped).
- `docs/parallax_followups.md` — Parallax follow-up investigations (verified findings vs. model work needed).
- `docs/gallery.md` — every interface in one place (generated by `scripts/build-gallery.py`; `docs/gallery.html` is the same render for local browsing, and the site integrates it at `/gallery/`).
- `docs/screenshots.md` — the screenshot harnesses and how to regenerate images (repo-only; not published to the site).
- `site/index.md` / `site/install.md` + `scripts/build-site.py` + `.github/workflows/pages.yml` — the GitHub Pages site (marketing home, integrated gallery, curated user docs) published at <https://mimir.systems/> (apex custom domain; Hover DNS A/AAAA + www CNAME must point at GitHub Pages before a domain-change deploy).

## Current state

- The implemented state is tracked in `docs/current_state.md`; the v1 plans are historical
  targets. Coverage work continues module by module through the Phase 1 "Critical Core" list.

## Agent Guidelines

- **Never merge without human approval**: MUST NEVER merge a pull request, enable
  auto-merge, or push directly to `main` without explicit human approval in the
  current conversation for that specific change. Opening a PR, running CI, rebasing,
  and leaving the PR ready for review are allowed; merging is not. "Upload the PR"
  means open it and stop. If approval is ambiguous, ask — CI passing is never
  approval. This rule overrides any earlier general instruction to ship.
- **Use the `question` tool for questions/options/confirmations**: When you need the
  user to choose, clarify, approve, or confirm anything, ask via the `question` tool
  (with clear options where possible) instead of free-form back-and-forth. This keeps
  decisions explicit and fast. If the choice is open-ended, still use the `question`
  tool and rely on its built-in custom-answer path.
- **Non-interactive git**: this environment has no interactive editor. Commands that
  would open one (e.g. `git rebase --continue`, `git commit` without `-m`, `git merge`
  without `--no-edit`) will hang. Use `GIT_EDITOR=true` (or `-c core.editor=true`) for
  editor-opening git commands, and prefer explicit flags like `git commit -m ...` and
  `git merge --no-edit`.
- **Research First**: Before proposing architectural changes, consult `docs/implementation_plan_v1.0.md` and `docs/ui_plan_v1.0.md`.
- **Command-Driven Features**: A user-facing feature is not complete until its commands exist. Add or reuse a `Command` in `sheetah-model/src/command.rs`, map its default keys in `command_for_key`, handle it in `SpreadsheetSession::dispatch`, add a `PaletteEntry` when it takes no arguments, and make every frontend (TUI, GPUI, CLI) dispatch it instead of calling session mutators. Notes use `NotesCommand` / `NotesSession::dispatch`. Session mutators are `pub(crate)`; read/query/construct/dispatch APIs stay public. Shell tab state uses `TabCommand` / `Tabs::dispatch`. `scripts/check_command_dispatch.py` (wired into `rust.yml`) enforces the frontend no-direct-mutator rule; keep it passing. If something genuinely cannot be a command yet, state the gap in the change description.
- **Screenshots/goldens for every user-visible feature**: A user-visible feature is not complete until it has screenshots for goldens, docs, and advertising materials. Capture a new image for a new view and regenerate every affected image; update `docs/screenshots/` and captions in `docs/screenshots.md`, refresh GPUI goldens when the UI changed (`SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-gpui golden_screenshots_match_committed`), and regenerate the gallery/site (`python3 scripts/build-gallery.py` and `python3 scripts/build-site.py`) in the same change. See “Screenshots” above.
- **Test-Driven Implementation**: When adding features or increasing coverage, prioritize writing tests that reflect the intended behavior and use `proptest` where appropriate.
- **Build Integrity**: Always ensure `cargo test` passes before concluding a task.
- **Consistency**: Adhere to existing patterns (errors, optics, persistence) to maintain codebase harmony.
- **Merge queue for wave0 PRs**: Every pull request targets `main` and is processed one at a time in queue order. Queue branches may be stacked on the previous queue PR's branch (rebasing onto that branch's head instead of `main`). Each item merges as a rebase-merge onto `main`; the next queue branch is then rebased onto the new `main` tip and kept mergeable before it merges. Never merge out of queue order, and keep auto-merge enabled on the queue head only.

## Commit conventions

Use conventional commits with crate-scoped prefixes, e.g. `feat(sheetah-model):`, `fix(sheetah-gpui):`, `docs(sheetah-gpui):`, `chore:`, or `style(sheetah-gpui):`.
