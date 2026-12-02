# Release pipeline

Sheetah releases are cut by `.github/workflows/release.yml` using
[cocogitto](https://github.com/cocogitto/cocogitto) (`cog`) for conventional-commit
validation, semantic-version bumps, and changelog generation. The workspace crates
are published to [crates.io](https://crates.io) (our main distribution mechanism) and
pre-built binaries are attached to the GitHub Release for each mainline OS.

## Trigger

- **Manual:** GitHub Actions -> `release` -> *Run workflow* on `main`. Pick `auto`
  (derive from conventional commits) or force `major` / `minor` / `patch`.
- **Automatic:** every push to `main`. The pipeline's own release commit is marked
  `[skip ci]` (see `cog.toml` `skip_ci`) so it doesn't re-trigger itself.

The workflow runs on `main`, which is required because `cog.toml`'s post-bump hook
calls `cargo workspaces version --allow-branch main`.

## What it does

1. **Verify** (`release` job, Ubuntu):
   - `actions/checkout@v6` with `fetch-depth: 0` (cocogitto needs full history + tags).
   - `cargo test --locked` (+ `-- --ignored`), `cargo clippy --all-features -- -D warnings`, `cargo fmt --all -- --check`, `cargo build --release --locked`.
   - **Conventional-commit gate:** `cocogitto-action@v4 command: check args: --from-latest-tag`.
   - Linux system packages for GPUI/WebKit are installed (see `README.md`).
   - Installs [`cargo-workspaces`](https://crates.io/crates/cargo-workspaces) for `cog.toml`'s post-bump hook.
2. **Cut release** (`cog bump` via `cocogitto-action@v4`):
   - computes the next semver, regenerates `CHANGELOG.md`, runs `cog.toml`
     pre/post bump hooks, commits `chore(version): ...`, creates + pushes a tag,
     pushes `main`, outputs `version`.
3. **Binaries** (`binaries` job, matrix over `ubuntu-latest` / `macos-latest` / `windows-latest`):
   - `cargo build --release --locked`, packages `sheetah-tui` + `sheetah-gpui`
     (`.tar.gz` on Unix, `.zip` on Windows), uploads to the GitHub Release for the tag
     (`softprops/action-gh-release@v2`).
4. **crates.io** (`publish-crates` job): `cargo publish --locked`, in dependency
   order: `sheetah-model`, `sheetah-tui`, `sheetah-gpui`.

## `cog.toml`

Cocogitto is configured in `cog.toml`: monorepo mode
(`generate_mono_repository_global_tag` + `generate_mono_repository_package_tags`),
`pre = "alpha.*"`, `CHANGELOG.md`, conventional-commit links, and bump hooks. The
existing `post_bump_hooks` run `git add CHANGELOG.md`, `cargo workspaces version`,
and `git push`. `cargo publish` is intentionally left to the `publish-crates` job
(the hook in `cog.toml` is commented out).

## Conventional commits

`cog check` enforces [Conventional Commits](https://www.conventionalcommits.org/).
Use crate-scoped types per `AGENTS.md`, e.g. `feat(sheetah-model): ...`,
`fix(sheetah-gpui): ...`, `chore: ...`. Non-conventional commits on `main` will fail
the `release` job. Install a local hook with `cog install-hook` if you want early
feedback (separate from `scripts/` pre-commit hooks).

## Required repository secrets / permissions

| Secret / setting | Used for |
| --- | --- |
| `GITHUB_TOKEN` | checkout, `cog` pushing version commit + tag, GitHub Release (needs `permissions: contents: write`, already set) |
| `CARGO_REGISTRY_TOKEN` | `cargo publish` to crates.io (crates.io API token with publish scope) |

No secret is needed for `cog check`, tests, or binary uploads.

## Human-only setup (cannot be done from the workflow)

1. Create a crates.io API token and add it as repo secret `CARGO_REGISTRY_TOKEN`
   (Settings -> Secrets and variables -> Actions). Reserve the crate names
   `sheetah-model`, `sheetah-tui`, `sheetah-gpui` on crates.io.
2. Ensure `permissions: contents: write` is allowed for `GITHUB_TOKEN` (or a PAT/app
   token with `contents:write` + `packages` as needed).
3. The first `cargo publish` for `sheetah-gpui` requires `gpui-fast` /
   `gpui-fast-platform` to be available on crates.io; confirm before relying on it.
4. crates.io rejects re-publishing an existing version; a failed partial publish
   must be re-run from the first crate that wasn't uploaded.

## Future distribution (not yet implemented)

crates.io is the primary mechanism. Planned later: `.deb`/`.rpm` packages (e.g.
`cargo-deb`, `nfpm`) for Ubuntu/Debian, Homebrew tap, and Chef/Ansible packaging.
The `binaries` job is structured so those formats can be added per-OS without
changing the `release` or `publish-crates` jobs.
