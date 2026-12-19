<p align="center">
  <img src="packaging/icons/sheetah.svg" width="96" height="96" alt="Sheetah app icon: five rising bars ending in cheetah orange">
</p>

# Sheetah

**A local-first workspace for spreadsheets, notes, and data.**

[![Live site](https://img.shields.io/badge/Live%20site-mimir.systems-2ea043)](https://mimir.systems/)
[![Discord](https://img.shields.io/badge/Discord-Join%20the%20server-5865F2?logo=discord&logoColor=white)](https://discord.gg/sRyBUerCc6)
[![rust CI](https://github.com/compilersEllie/sheetah/actions/workflows/rust.yml/badge.svg)](https://github.com/compilersEllie/sheetah/actions/workflows/rust.yml)
[![release](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases)](https://github.com/compilersEllie/sheetah/releases)
[![crates.io](https://img.shields.io/crates/v/sheetah-model?label=crates.io)](https://crates.io/crates/sheetah-model)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

[![GitHub Sponsors](https://img.shields.io/badge/GitHub%20Sponsors-Support-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/compilersEllie)
[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-Support-FFDD00?logo=buymeacoffee&logoColor=black)](https://www.buymeacoffee.com/compilersEllie)

[![Sheetah desktop shell with the table grid and file tree](docs/screenshots/multi-table.png)](docs/gallery.md)

Sheetah is a local-first alternative to the spreadsheet/notes stack you would otherwise split
across apps like Excel, Google Sheets, Obsidian, and Logseq. There is no server: tables, notes, and
settings live on your machine. The desktop (GPUI), terminal (`ratatui`), headless CLI, and Android
(Parallax) shells all share one Rust model/session layer.

## Status

Sheetah is **pre-alpha** (`0.x`): features land incrementally and the storage format may still
change. [`docs/feature_status.md`](docs/feature_status.md) tracks what each frontend can do today;
[`docs/current_state.md`](docs/current_state.md) is the implemented-state snapshot.

## Install

| Platform | Packages | Latest release |
| --- | --- | --- |
| Linux x86_64 | `.deb`, `.rpm`, `.tar.gz`, shell installer | [![Linux x86_64](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases&label=Linux%20x86_64&logo=linux&logoColor=white)](https://github.com/compilersEllie/sheetah/releases) |
| Homebrew (macOS/Linux) | formula in [compilersEllie/homebrew-tap](https://github.com/compilersEllie/homebrew-tap) | [![Homebrew](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases&label=Homebrew&logo=homebrew&logoColor=white)](https://github.com/compilersEllie/homebrew-tap) |
| Windows | MSI + PowerShell installer (configured, not built yet) | [![Windows (planned)](https://img.shields.io/github/v/release/compilersEllie/sheetah?include_prereleases&label=Windows%20%28planned%29&logo=windows&logoColor=white&color=lightgrey)](https://github.com/compilersEllie/sheetah/releases) |
| Android | Parallax shell, built from source | — |

Download packages from [GitHub Releases](https://github.com/compilersEllie/sheetah/releases), or
install from crates.io:

```bash
cargo install sheetah-tui    # terminal UI + headless CLI
cargo install sheetah-gpui   # desktop shell (needs the Linux system packages below)
```

cargo-dist currently targets only `x86_64-unknown-linux-gnu`; Windows and macOS binaries are
future work. The Homebrew tap is not populated yet - cargo-dist publishes the formula there on
release. The Android shell builds with `cargo parallax run android` from `sheetah-parallax/` (see
its [`README.md`](sheetah-parallax/README.md)); it uses in-memory storage today.

## Quick start

From the workspace root:

```bash
cargo run -p sheetah-gpui   # desktop shell
cargo run -p sheetah-tui    # terminal UI
```

Both open the same `sheetah.sqlite` in the current working directory. The terminal binary also runs
headless against that database:

```bash
cargo run -p sheetah-tui -- tables
cargo run -p sheetah-tui -- show Sheet1
cargo run -p sheetah-tui -- new
cargo run -p sheetah-tui -- import leads.csv
cargo run -p sheetah-tui -- export Sheet1 out.csv
cargo run -p sheetah-tui -- commands
```

Settings live in `~/.config/sheetah/settings.json` (global), overridden by `sheetah.settings.json`
in a workspace and by `sheetah.workspace.json` when present (workspace config, which can also
carry settings and backends). The active workspace comes from `SHEETAH_WORKSPACE_DIR`,
`active_workspace`, or the current directory (the CLI also accepts `--workspace DIR`). See
[`docs/settings.md`](docs/settings.md).

## Features

- **Spreadsheets** - editable grid, multiple tables, typed SQLite columns with inferred or manual
  schemas, a column editor, CSV import/export, per-view sort/filter, table tags, and a command
  palette.
- **Notes / PKM** - Markdown notes with frontmatter (title, tags, aliases), wiki links and
  backlinks, embeds, transclusion, task checkboxes, a quick switcher, and full-text search in the
  GPUI and TUI apps.
- **Frontends** - GPUI desktop, `ratatui` terminal UI, a headless CLI, and an experimental
  Android/Parallax shell sharing the same `sheetah-model` session layer.
- **Storage** - local SQLite via `rusqlite`; in-memory backends for tests and Android. Postgres
  (`sqlx`), a CSV backend, Borg backup, and encryption at rest are planned.

## Goals

- Local-first and offline-first: everything runs on your machine, with SQLite as the source of
  truth.
- One workspace for spreadsheet grids, Markdown notes/PKM, forms, charts, and backups.
- Fast on large notes and large sheets, with Rust's compile-time safety and clear error messages.

Planned work includes a query console, charts, forms, a graph view, and
backup/restore. See [`docs/feature_status.md`](docs/feature_status.md) and the
[implementation plan](docs/implementation_plan_v1.0.md) for the roadmap.

## Documentation

- [`docs/feature_status.md`](docs/feature_status.md) - what works in each frontend
- [`docs/current_state.md`](docs/current_state.md) - implemented crates, database paths, validation
- [`docs/spreadsheet_mvp.md`](docs/spreadsheet_mvp.md) - spreadsheet controls, scope, validation
- [`docs/multi_table.md`](docs/multi_table.md) - table management, storage, identity rules
- [`docs/auto_schema.md`](docs/auto_schema.md) - typed columns, inference, manual overrides
- [`docs/notes_pkm_roadmap.md`](docs/notes_pkm_roadmap.md) - notes/PKM slices
- [`docs/table_roadmap.md`](docs/table_roadmap.md) - table roadmap
- [`docs/commands.md`](docs/commands.md) - the shared command layer
- [`docs/settings.md`](docs/settings.md) - settings files and keybindings
- [`docs/gallery.md`](docs/gallery.md) - every interface in one place: desktop goldens, terminal, and Android (or open [`docs/gallery.html`](docs/gallery.html) in a browser)
- [`docs/screenshots.md`](docs/screenshots.md) - screenshot captions in depth and regeneration commands; the [live site](https://mimir.systems/) renders this documentation and the gallery
- [`docs/release.md`](docs/release.md) - release pipeline
- [`docs/implementation_plan_v1.0.md`](docs/implementation_plan_v1.0.md) and
  [`docs/ui_plan_v1.0.md`](docs/ui_plan_v1.0.md) - v1 plans and UI specification

## Development

Rust is pinned by [`rust-toolchain.toml`](rust-toolchain.toml). From the workspace root:

```bash
cargo build --locked
cargo test --locked
cargo test -p sheetah-tui --locked
cargo test -p sheetah-parallax --locked
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
```

Issues and pull requests are welcome - use the templates in `.github/ISSUE_TEMPLATE/`, and ask in
the [Discord server](https://discord.gg/sRyBUerCc6) if you get stuck. See
[`CHANGELOG.md`](CHANGELOG.md) for what changed between releases.

### Workspace

- `sheetah-model` - domain model, storage backends, sessions, commands, and settings
- `sheetah-gpui` - GPUI desktop shell
- `sheetah-tui` - terminal UI and headless CLI
- `sheetah-parallax` - experimental Android/Parallax shell

### Linux dependencies

Install the packages used by CI (including the gpui/WebKit stack):

```bash
sudo apt install \
  libfontconfig-dev \
  librust-xkbcommon-dev \
  libxkbcommon-x11-dev \
  libglib2.0-dev \
  libgtk-3-dev \
  libjavascriptcoregtk-4.1-dev \
  libsoup-3.0-dev \
  libwebkit2gtk-4.1-dev
```

## Releasing

One manual button: **Actions → Release (manual) → Run workflow**
([`release-manual.yml`](.github/workflows/release-manual.yml)). Pick a `bump` (`auto`, `patch`,
`minor`, `major`) and a `channel` (`stable`, `pre-alpha`, `alpha`, `rc`), or set `dry_run` to only
check commits and print the version.

The kickoff opens an auto-merged `release/vX.Y.Z` PR with an updated `CHANGELOG.md` and crate
versions. Once it merges, [`publish.yml`](.github/workflows/publish.yml) tags the commit, publishes
to crates.io, builds `.deb`/`.rpm`, creates the GitHub Release, and dispatches cargo-dist for
platform binaries. See [`docs/release.md`](docs/release.md) for the full flow, secrets, and
auto-merge requirements.

## License

Sheetah is licensed under the [MIT License](LICENSE) © 2026 Ellie Pratt.

## Support

If Sheetah is useful to you, you can support development:

[![GitHub Sponsors](https://img.shields.io/badge/GitHub%20Sponsors-Support-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/compilersEllie)
[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-Support-FFDD00?logo=buymeacoffee&logoColor=black)](https://www.buymeacoffee.com/compilersEllie)

Or join the [Sheetah Discord server](https://discord.gg/sRyBUerCc6) to ask questions, share ideas,
or follow release announcements.
