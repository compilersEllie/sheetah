# Merge queue

`main` merges through a [GitHub merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue): an approved pull request is no longer merged directly, it joins a first-in-first-out queue. GitHub builds a temporary `gh-readonly-queue/main/...` branch combining the PR, the latest `main`, and every PR queued ahead of it, and merges only when the required checks pass on that combined state. `main` can no longer be broken by two PRs that each pass alone but conflict together, and nobody has to rebase-and-rewait by hand.

## Gates

The queue waits for these required checks, so both workflows trigger on `merge_group`:

| Check | Workflow | Covers |
| --- | --- | --- |
| `rust CI ubuntu-latest` | [`rust.yml`](../.github/workflows/rust.yml) | fmt, clippy, audit, tests, per-package and backend feature matrix, command dispatch |
| `check screenshots and gallery` | [`screenshots.yml`](../.github/workflows/screenshots.yml) | golden screenshots and the generated gallery ([screenshots.md](screenshots.md)) |

Docs-only changes still report both checks: the "Detect code changes" step in `rust.yml` short-circuits the build with success, and it diffs `merge_group` entries against `github.event.merge_group.base_sha` (the tip of `main` when the group was built), so only the queued changes count.

Informational workflows (bench, packaging lint, publish, pages, CodeQL) intentionally stay on `pull_request` only — they never block a merge.

## Setup state

Native merge queues require an **org-owned** repository, so this ships in two steps:

1. Done here: CI reports every required check on `merge_group` events.
2. After the repository is transferred to the Mimir Systems org (`mimirsystems`), a repository ruleset targets the default branch with the two required checks above plus a merge queue configured to match the repo's existing settings: **rebase** merges (squash and merge commits are already disabled repo-wide), minimum one entry per merge, and a 60-minute check timeout.

## Merging once the queue is live

1. Review and CI complete; a human approves the PR. The [AGENTS.md](../AGENTS.md) never-merge-without-approval rule is unchanged.
2. Enqueue instead of merging: **Merge when ready** on the PR page, or `gh pr merge <number>` — the CLI detects a queue-required branch and enqueues (enabling auto-merge when the PR is not yet eligible).
3. The queue merges the group when green, or removes the PR with an explanatory timeline entry when checks fail.

The queue is visible on the repository's Branches page ("N pull requests queued to merge") and on each PR timeline.
