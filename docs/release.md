# Release

**One button:** **Actions → Release (manual) → Run workflow** (`release-manual.yml`).

```bash
gh workflow run release-manual.yml --ref main -f bump=auto -f channel=stable
# channels: stable | pre-alpha | alpha | rc
# bumps:   auto   | patch     | minor | major
gh workflow run release-manual.yml --ref main -f channel=pre-alpha
gh workflow run release-manual.yml --ref main -f dry_run=true
```

`dry_run` checks conventional commits and prints `X.Y.Z`; it creates nothing.
Stable tags are `X.Y.Z`; prereleases are `X.Y.Z-<channel>[.N]`.

## Flow

1. `release-manual.yml` (**kickoff**)
   - verify conventional commits
   - compute version; update `CHANGELOG.md` + every workspace crate version
   - push `release/vX.Y.Z`
   - open `chore(release): vX.Y.Z`
   - enable auto-merge (`rebase`); dispatch `rust.yml`
   - exit
2. `publish.yml` (**automatic**) runs when a `release/v*` PR from this repo
   merges. Or dispatch it manually.
   - tag merged commit `X.Y.Z`; refuse to move an existing tag
   - `cargo publish`: `sheetah-model` → `sheetah-tui` → `sheetah-gpui`
   - `.deb` + `.rpm`; create/update GitHub Release (`X.Y.Z-pre-alpha` = prerelease)
   - dispatch generated `release.yml` (cargo-dist)
3. `release.yml` (**internal artifacts**, generated) builds/uploads binaries,
   installers, checksums, Homebrew. Regenerate it with `dist generate`; configure
   `dist-workspace.toml`.

### Linux package contents

- `sheetah-tui` `.deb` + `.rpm`: `sheetah-tui`, README + LICENSE,
  `sheetah-tui.1`, Bash + Zsh + Fish + PowerShell completions.
- `sheetah-gpui` `.deb` + `.rpm`: `sheetah-gpui`, README + LICENSE,
  `sheetah-gpui.1`, `sheetah-gpui.desktop`, placeholder `sheetah.svg` +
  `sheetah.png`. The desktop entry uses `Icon=sheetah`; replace placeholder
  artwork with final design. `sheetah.ico` + `sheetah.icns` are included for
  later Windows/macOS packaging.
- Generate completions yourself: `sheetah-tui completions bash`, `zsh`, `fish`,
  or `powershell`. `pwsh` + `ps` are accepted aliases for `powershell`.

Manual recovery:

```bash
gh workflow run publish.yml --ref main -f version=X.Y.Z
gh workflow run publish.yml --ref main   # version from Cargo.toml
gh workflow run release.yml --ref main -f tag=X.Y.Z   # cargo-dist only
gh workflow run release.yml --ref main -f tag=dry-run # cargo-dist dry run
```

## Discord notifications

- `.github/workflows/discord-pr-merged.yml` posts when a PR is merged. It uses
  `pull_request` + `closed` because GitHub blocks `pull_request_target` by
  default on public repositories; fork PRs get no secrets, so their merges are
  not announced.
- `.github/workflows/discord-release.yml` posts when a GitHub Release is
  published, or when dispatched with a `tag`. `publish.yml` dispatches it after
  creating the release, because releases created with `GITHUB_TOKEN` do not
  trigger `release` events.

Create a webhook per channel in Discord (channel settings → Integrations →
Webhooks) and store the URLs as `DISCORD_PR_WEBHOOK_URL` and
`DISCORD_RELEASE_WEBHOOK_URL`. If a secret is missing, that notification is
skipped instead of failing the workflow.

## Requirements

- Protected `main`: merge via the release PR; repo **Allow auto-merge**; required
  checks (`rust`, `cog`, `plan`, etc.) must pass. Otherwise merge
  `release/vX.Y.Z`; `publish` still runs.
- Releases created with `GITHUB_TOKEN` need explicit dispatch (done for `rust`);
  checks may need **Approve workflows to run**. Optional `RELEASE_TOKEN` PAT can
  make release-PR checks + auto-merge run normally; it is used when present.
- `GITHUB_TOKEN`: `release-manual.yml` needs `contents`, `pull-requests`,
  `actions`; `publish.yml` needs `contents`, `actions`; `release.yml` needs `contents`.
- `CARGO_REGISTRY_TOKEN`; `HOMEBREW_TAP_TOKEN` (`compilersEllie/homebrew-tap`).
- `DISCORD_PR_WEBHOOK_URL`, `DISCORD_RELEASE_WEBHOOK_URL` (optional Discord
  notifications; skipped when unset).
- Linux packages need the GTK/WebKit build deps in `README.md`.

`bash packaging/wizard.sh` covers human setup.
