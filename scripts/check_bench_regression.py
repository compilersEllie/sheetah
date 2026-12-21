#!/usr/bin/env python3
"""Check criterion benchmark output for regressions.

This parses criterion's machine-readable bencher format
(``--output-format bencher``). The default gate is deliberately
machine-independent:

- every expected benchmark ran (executor, tree, and the perf-queue
  ``hot_paths`` measures for slices 1-3),
- architectural ratio checks hold on any machine (incremental tree path
  beats a full flatten; a one-table session clone stays well below an
  8-table owned clone; a one-cell flush in a 4-table database stays
  within 2x of the same flush in a 1-table database because dirty tracking
  rewrites only the touched table; a vault listing after one own write
  stays within 2x of the warm-cache listing),
- no median exceeds its per-benchmark ceiling (or the generic hung-workload
  ceiling), where ceilings are set from dev-profile medians with several-x
  headroom for shared runners: they catch blowups back to pre-slice costs,
  not ordinary noise.

Pass ``--baseline`` (JSON of ``name -> median nanoseconds``) to also compare
absolute times on a known machine; ``--tolerance`` is the allowed slowdown
factor before that comparison fails (default 3.0, i.e. fail only past a
4x slowdown).

Usage: scripts/check_bench_regression.py [OUTPUT] [--baseline FILE]
"""

import argparse
import json
import re
import sys

# Criterion can interleave an error line between the test name and its result,
# so the two are matched separately and associated in order:
#   test ComputePool round trip ... Criterion.rs ERROR: ...
#   bench:       6,123 ns/iter (+/- 200)
TEST_ROW = re.compile(r"^test\s+(.+?)\s+\.\.\.")
BENCH_ROW = re.compile(r"bench:\s+([\d,]+)\s+ns/iter")

EXPECTED = [
    "ComputePool round trip",
    "SessionWorker round trip",
    "TreeView full flatten (1k nodes)",
    "TreeView incremental rename",
    # Perf-queue hot paths (docs/performance.md slices 1-3).
    "dependency_order (1k chain)",
    "desired_column_widths (1k x 8)",
    "SpreadsheetState owned clone (1k x 8)",
    "session.state() owned clone (1k rows)",
    "TextSearchIndex find_literal (500 docs)",
    "TextSearchIndex find regex (500 docs)",
    "render_markdown_cached hit",
    "fuzzy_score (title match)",
    "sqlite flush after set_data one cell (4 tables x 1k rows)",
    "sqlite flush after set_data one cell (1 table x 1k rows)",
    "vault list_notes (200 notes, warm cache)",
    "vault list_notes after one put_note (200 notes)",
    # Command->ready dispatch (docs/performance.md: command->ready).
    "command dispatch MoveSelection (small 10 rows)",
    "command dispatch MoveSelection (medium 200 rows)",
    "command dispatch MoveSelection (1k rows)",
    "command dispatch edit cycle to ready (small 10 rows)",
    "command dispatch edit cycle to ready (medium 200 rows)",
    "command dispatch edit cycle to ready (1k rows)",
    "command dispatch StartEdit (1k rows)",
    "command dispatch AddRow (1k rows)",
    "command dispatch palette open+type+cancel (1k rows)",
    "command dispatch Undo/Redo (1k rows)",
    "command dispatch mixed sequence to ready (200 rows)",
    "command dispatch TreeCommand CreateDirectory (workspace)",
]

# A round trip or a 1k-node flatten should never take anywhere near this long.
# It only catches a hang or an accidental quadratic blow-up.
CEILING_NS = 100e6

# Per-benchmark ceilings in nanoseconds, from dev-profile medians measured
# 2026-12-14 with several-x headroom (the CI bench step runs `--profile dev`
# on shared runners, where these paths run far slower than release):
#   dependency_order      20.1ms median (landed slice 1; pre-slice >>60ms)
#   desired_column_widths 0.36ms
#   session.state()       135-176us across five 2026-12-15 CI runs (dev
#                         profile, shared runners; it is an owned clone
#                         since the Arc snapshot was removed, ~150us is
#                         normal there, so the ceiling is ~3x the worst
#                         observed median — a blowup toward cloning more
#                         than the one open table trips it, also caught
#                         by the ratio check below)
#   find_literal          3.8ms (landed slice 1; pre-slice 1.35ms in release)
#   find regex            9.3ms
#   markdown cache hit    17us
#   fuzzy_score           0.5us
CEILINGS_NS = {
    "dependency_order (1k chain)": 60e6,
    "desired_column_widths (1k x 8)": 2e6,
    "session.state() owned clone (1k rows)": 500e3,
    "TextSearchIndex find_literal (500 docs)": 15e6,
    "TextSearchIndex find regex (500 docs)": 40e6,
    "render_markdown_cached hit": 200e3,
    "fuzzy_score (title match)": 5e3,
    # Slice 4: dev medians 1.6ms warm / 1.8ms after one put_note; a return
    # to full rescan-and-reparse after a single own write costs far more.
    "vault list_notes (200 notes, warm cache)": 10e6,
    "vault list_notes after one put_note (200 notes)": 10e6,
    # Dev-profile dispatch ceilings (generous; catch blowups, not noise).
    "command dispatch MoveSelection (small 10 rows)": 50e6,
    "command dispatch MoveSelection (medium 200 rows)": 50e6,
    "command dispatch MoveSelection (1k rows)": 50e6,
    "command dispatch edit cycle to ready (small 10 rows)": 100e6,
    "command dispatch edit cycle to ready (medium 200 rows)": 100e6,
    "command dispatch edit cycle to ready (1k rows)": 100e6,
    "command dispatch StartEdit (1k rows)": 50e6,
    "command dispatch AddRow (1k rows)": 100e6,
    "command dispatch palette open+type+cancel (1k rows)": 100e6,
    # Undo/redo cycles 6 dispatches (select/edit/commit/undo/redo) on 1k rows;
    # dev-profile medians are noisy on shared runners, so keep generous headroom.
    "command dispatch Undo/Redo (1k rows)": 2000e6,
    "command dispatch mixed sequence to ready (200 rows)": 2000e6,
    "command dispatch seeded-random sequence to ready (200 rows)": 2000e6,
    "command dispatch TreeCommand CreateDirectory (workspace)": 100e6,
}

# (faster, slower, max_ratio): the first must stay below the second by at
# least this factor on any machine. Losing the underlying architecture
# (incremental tree cache, single-table session clone, dirty-tracked flush) collapses
# the ratio toward 1.
RATIO_CHECKS = [
    (
        "TreeView incremental rename",
        "TreeView full flatten (1k nodes)",
        1.0,
    ),
    (
        # One-table owned session clone vs an 8-table owned clone:
        # observed 0.27-0.39x across 2026-12-15 CI runs; 0.6 catches a
        # regression to cloning every table (~1x) with noise headroom.
        "session.state() owned clone (1k rows)",
        "SpreadsheetState owned clone (1k x 8)",
        0.6,
    ),
    (
        "sqlite flush after set_data one cell (4 tables x 1k rows)",
        "sqlite flush after set_data one cell (1 table x 1k rows)",
        2.0,
    ),
    (
        "vault list_notes after one put_note (200 notes)",
        "vault list_notes (200 notes, warm cache)",
        2.0,
    ),
]


def parse(text):
    medians = {}
    pending = None
    for line in text.splitlines():
        line = line.strip()
        test = TEST_ROW.search(line)
        if test:
            pending = test.group(1)
        bench = BENCH_ROW.search(line)
        if bench and pending:
            medians[pending] = float(bench.group(1).replace(",", ""))
            pending = None
    return medians


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", nargs="?", help="criterion output file (default: stdin)")
    parser.add_argument("--baseline", help="JSON object of benchmark name to median ns")
    parser.add_argument(
        "--tolerance",
        type=float,
        default=3.0,
        help="allowed slowdown factor for the baseline comparison (default 3.0)",
    )
    args = parser.parse_args()

    text = open(args.output, encoding="utf-8").read() if args.output else sys.stdin.read()
    medians = parse(text)

    failures = []
    missing = [name for name in EXPECTED if name not in medians]
    if missing:
        failures.append(f"missing benchmark output: {', '.join(missing)}")

    for faster, slower, max_ratio in RATIO_CHECKS:
        if faster in medians and slower in medians:
            ratio = medians[faster] / medians[slower] if medians[slower] else float("inf")
            if ratio > max_ratio:
                failures.append(
                    f"{faster} ({medians[faster]:.0f} ns) is {ratio:.2f}x "
                    f"{slower} ({medians[slower]:.0f} ns), past the {max_ratio}x bound"
                )

    for name, nanos in sorted(medians.items()):
        ceiling = CEILINGS_NS.get(name, CEILING_NS)
        if nanos > ceiling:
            failures.append(
                f"{name} took {nanos / 1e6:.1f} ms, past the {ceiling / 1e6:.2f} ms ceiling"
            )

    if args.baseline:
        baseline = json.load(open(args.baseline, encoding="utf-8"))
        for name, base in baseline.items():
            if name in medians and medians[name] > base * (1 + args.tolerance):
                failures.append(
                    f"{name} regressed from {base:.0f} ns to {medians[name]:.0f} ns "
                    f"(>{args.tolerance + 1:.1f}x)"
                )

    print(f"{'benchmark':<58} {'median':>12}")
    for name in EXPECTED:
        if name in medians:
            print(f"{name:<58} {medians[name]:>10.0f} ns")
    for name, nanos in sorted(medians.items()):
        if name not in EXPECTED:
            print(f"{name:<58} {nanos:>10.0f} ns")

    if failures:
        print("\nbenchmark regression check failed:", file=sys.stderr)
        for failure in failures:
            print(f"- {failure}", file=sys.stderr)
        return 1
    print("\nbenchmark regression check passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
