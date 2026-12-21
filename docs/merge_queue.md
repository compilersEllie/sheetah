# Merge queue

`main` merges through a [GitHub merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue): an approved pull request is no longer merged directly, it joins a first-in-first-out queue. GitHub builds a temporary `gh-readonly-queue/main/...` branch combining the PR, the latest `main`, and every PR queued ahead of it, and merges only when the required checks pass on that combined state. `main` can no longer be broken by two PRs that each pass alone but conflict together, and nobody has to rebase-and-rewait by hand.

## Gates

The queue waits for these required checks, so all three workflows trigger on `merge_group`:

| Check | Workflow | Covers |
| --- | --- | --- |
| `rust CI ubuntu-latest` | [`rust.yml`](../.github/workflows/rust.yml) | fast lane everywhere: fmt, clippy, audit, workspace tests; full lane on merge groups: per-package and backend feature matrix |
| `cog-status-check` | [`cog.yml`](../.github/workflows/cog.yml) | conventional commits on PRs and merge groups alike — the queue-aware workflow replaced the cocogitto-bot app, which never reported on merge groups |
| `check screenshots and gallery` | [`screenshots.yml`](../.github/workflows/screenshots.yml) | golden screenshots and the generated gallery ([screenshots.md](screenshots.md)) |

The gates run in two lanes. PR refs get the fast lane — quick author feedback — while the merge group runs the full depth against the combined state that will actually land. A required check must report on both events (otherwise PRs could never enter the queue), so the lane split changes depth, never presence.

Docs-only changes still report every check: the "Detect code changes" step in `rust.yml` short-circuits the build with success, and it diffs `merge_group` entries against `github.event.merge_group.base_sha` (the tip of `main` when the group was built), so only the queued changes count.

Advisory checks never block a merge. Benchmarks (`benchmark regression check`, `continue-on-error`) run on merge groups and on push to `main`, with in-job relevance detection because the `merge_group` event only supports branch filters — branches never pay their ~11 minutes. Packaging lint, publish, pages, and CodeQL stay `pull_request`-only.

## Setup state

Complete as of 2026-12-21: the repository lives in the Mimir Systems org (`mimirsystems`), and the `safe main` ruleset enforces required PRs (rebase-only, linear history, no force-push or deletion), the three required checks above, and a merge queue matching the repo's settings: **rebase** method, ALLGREEN grouping, a 60-minute check timeout, and one entry minimum.

## Merging once the queue is live

1. Review and CI complete; a human approves the PR. The [AGENTS.md](../AGENTS.md) never-merge-without-approval rule is unchanged.
2. Enqueue instead of merging: **Merge when ready** on the PR page, or `gh pr merge <number>` — the CLI detects a queue-required branch and enqueues (enabling auto-merge when the PR is not yet eligible).
3. The queue merges the group when green, or removes the PR with an explanatory timeline entry when checks fail.

The queue is visible on the repository's Branches page ("N pull requests queued to merge") and on each PR timeline.
