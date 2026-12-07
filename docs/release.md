# Release

**One button:** **Actions → Release (manual) → Run workflow** (`publish.yml`).

```bash
gh workflow run publish.yml --ref main -f bump=auto -f channel=stable
# channels: stable | pre-alpha | alpha | rc
# bumps:   auto   | patch     | minor | major
gh workflow run publish.yml --ref main -f channel=pre-alpha
gh workflow run publish.yml --ref main -f dry_run=true
```

`dry_run` checks conventional commits and prints `X.Y.Z`; it creates nothing.
Stable tags are `X.Y.Z`; prereleases are `X.Y.Z-<channel>[.N]`.

## Flow

1. `publish.yml` (**kickoff**)
   - verify conventional commits
   - compute version; update `CHANGELOG.md` + every workspace crate version
   - push `release/vX.Y.Z`
   - open `chore(release): vX.Y.Z`
   - enable auto-merge (`rebase`); dispatch `rust.yml`
   - exit
2. `release-publish.yml` (**conditional**) runs when a `release/v*` PR from this
   repo merges. Or dispatch it manually.
   - tag merged commit `X.Y.Z`; refuse to move an existing tag
   - `cargo publish`: `sheetah-model` → `sheetah-tui` → `sheetah-gpui`
   - `.deb` + `.rpm`; create/update GitHub Release (`X.Y.Z-pre-alpha` = prerelease)
   - dispatch generated `release.yml` (cargo-dist)
3. `release.yml` builds/uploads binaries, installers, checksums, Homebrew.
   Regenerate it with `dist generate`; configure `dist-workspace.toml`.

Manual recovery:

```bash
gh workflow run release-publish.yml --ref main -f version=X.Y.Z
gh workflow run release-publish.yml --ref main   # version from Cargo.toml
gh workflow run release.yml --ref main -f tag=X.Y.Z   # cargo-dist only
gh workflow run release.yml --ref main -f tag=dry-run # cargo-dist dry run
```

## Requirements

- Protected `main`: merge via the release PR; repo **Allow auto-merge**; required
  checks (`rust`, `cog`, `plan`, etc.) must pass. Otherwise merge
  `release/vX.Y.Z`; `release-publish` still runs.
- Releases created with `GITHUB_TOKEN` need explicit dispatch (done for `rust`);
  checks may need **Approve workflows to run**. Optional `RELEASE_TOKEN` PAT can
  make release-PR checks + auto-merge run normally; it is used when present.
- `GITHUB_TOKEN`: `publish.yml` needs `contents`, `pull-requests`, `actions`;
  `release-publish.yml` needs `contents`, `actions`; `release.yml` needs `contents`.
- `CARGO_REGISTRY_TOKEN`; `HOMEBREW_TAP_TOKEN` (`compilersEllie/homebrew-tap`).
- Linux packages need the GTK/WebKit build deps in `README.md`.

`bash packaging/wizard.sh` covers human setup.
