#!/usr/bin/env python3
"""Check the canonical synthetic Lean-terminal record used by the workflow example."""

import argparse
import json
from pathlib import Path


def canonical_record() -> dict[str, object]:
    return {
        "axiom_audit": {
            "expected": [],
            "observed": [],
            "status": "synthetic-placeholder",
        },
        "claim": "cor:example-terminal",
        "coverage": "conditional_deduction",
        "example_only": True,
        "external_premises": ["geometric_comparison"],
        "terminal": "Example.PaperInterface.conditionalConclusion",
        "trust_route": "kernel_checked_deduction_from_typed_premises",
    }


def encoded(value: dict[str, object]) -> bytes:
    return (json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n").encode()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", type=Path)
    args = parser.parse_args()
    expected = encoded(canonical_record())
    if args.check is None:
        print(expected.decode(), end="")
        return 0
    actual = args.check.read_bytes()
    if actual != expected:
        raise SystemExit(f"canonical terminal record mismatch: {args.check}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
