#!/usr/bin/env python3
"""Check criterion benchmark output for regressions.

This parses criterion's machine-readable bencher format
(``--output-format bencher``). The default gate is deliberately
machine-independent:

- every expected benchmark ran,
- the incremental tree path is faster than a full flatten,
- no median exceeds a hung-workload ceiling.

Pass ``--baseline`` (JSON of ``name -> median nanoseconds``) to also compare
absolute times; ``--tolerance`` is the allowed slowdown factor before that
comparison fails (default 3.0, i.e. fail only past a 4x slowdown).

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
]

# A round trip or a 1k-node flatten should never take anywhere near this long.
# It only catches a hang or an accidental quadratic blow-up.
CEILING_NS = 100e6

# The incremental view must beat a full rebuild; losing the cache would make
# it roughly equal or slower.
RATIO_CHECKS = [
    (
        "TreeView incremental rename",
        "TreeView full flatten (1k nodes)",
    )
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

    for faster, slower in RATIO_CHECKS:
        if faster in medians and slower in medians and medians[faster] >= medians[slower]:
            failures.append(
                f"{faster} ({medians[faster]:.0f} ns) is not faster than "
                f"{slower} ({medians[slower]:.0f} ns)"
            )

    for name, nanos in sorted(medians.items()):
        if nanos > CEILING_NS:
            failures.append(
                f"{name} took {nanos / 1e6:.1f} ms, past the {CEILING_NS / 1e6:.0f} ms ceiling"
            )

    if args.baseline:
        baseline = json.load(open(args.baseline, encoding="utf-8"))
        for name, base in baseline.items():
            if name in medians and medians[name] > base * (1 + args.tolerance):
                failures.append(
                    f"{name} regressed from {base:.0f} ns to {medians[name]:.0f} ns "
                    f"(>{args.tolerance + 1:.1f}x)"
                )

    print(f"{'benchmark':<32} {'median':>12}")
    for name in EXPECTED:
        if name in medians:
            print(f"{name:<32} {medians[name]:>10.0f} ns")
    for name, nanos in sorted(medians.items()):
        if name not in EXPECTED:
            print(f"{name:<32} {nanos:>10.0f} ns")

    if failures:
        print("\nbenchmark regression check failed:", file=sys.stderr)
        for failure in failures:
            print(f"- {failure}", file=sys.stderr)
        return 1
    print("\nbenchmark regression check passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
