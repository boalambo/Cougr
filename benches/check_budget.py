#!/usr/bin/env python3
"""Compare ECS budget measurements from stdin against the committed baseline."""

import argparse
import json
import sys
from pathlib import Path

BASELINE = Path(__file__).with_name("ecs_budget.json")
METRICS = ("cpu", "memory")
LIMIT_PERCENT = 10


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate key {key!r}")
        result[key] = value
    return result


def read_budgets(stream):
    try:
        budgets = json.load(stream, object_pairs_hook=unique_keys)
    except ValueError as error:
        raise ValueError(f"{stream.name}: {error}") from error
    if not isinstance(budgets, dict) or not budgets:
        raise ValueError(f"{stream.name}: expected a nonempty object of operations")
    for operation, costs in budgets.items():
        if not operation.strip():
            raise ValueError(f"{stream.name}: operation name cannot be blank")
        if not isinstance(costs, dict) or costs.keys() != set(METRICS):
            raise ValueError(
                f"{stream.name}: {operation!r} needs exactly cpu and memory, "
                f"got {costs!r}"
            )
        for metric, value in costs.items():
            if type(value) is not int or value < 0:
                raise ValueError(
                    f"{stream.name}: {operation}.{metric} must be a nonnegative "
                    f"integer, got {value!r}"
                )
    return budgets


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--baseline", type=Path, default=BASELINE)
    parser.add_argument(
        "--update", action="store_true", help="write measurements as the new baseline"
    )
    args = parser.parse_args()
    actual = read_budgets(sys.stdin)
    if args.update:
        data = json.dumps(actual, indent=2, sort_keys=True) + "\n"
        args.baseline.write_text(data, encoding="utf-8")
        print(f"Updated {args.baseline} with {len(actual)} operations.")
        return 0

    with args.baseline.open(encoding="utf-8") as stream:
        baseline = read_budgets(stream)

    failures = []
    for name in sorted(baseline.keys() - actual.keys()):
        failures.append(f"Missing operation: {name}")
    for name in sorted(actual.keys() - baseline.keys()):
        failures.append(f"Unexpected operation: {name}")
    for name in sorted(actual.keys() & baseline.keys()):
        for metric in METRICS:
            old, new = baseline[name][metric], actual[name][metric]
            # Integer arithmetic keeps the boundary exact, including a zero baseline.
            limit = old * (100 + LIMIT_PERCENT) // 100
            if new > limit:
                failures.append(
                    f"{name}.{metric} regression: baseline {old}, actual {new}, "
                    f"limit {limit} (+{LIMIT_PERCENT}%)"
                )
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    print(f"ECS budget passed for {len(actual)} operations (limit +{LIMIT_PERCENT}%).")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
