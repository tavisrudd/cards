#!/usr/bin/env python3
"""Check the compact signature that pins a claim to its Lean terminal."""

import argparse
import json
from pathlib import Path


def canonical_signature() -> dict[str, object]:
    return {
        "claim": "cor:example-terminal",
        "coverage": "conditional_deduction",
        "external_premises": ["geometric_comparison"],
        "terminal": "Example.PaperInterface.conditionalConclusion",
    }


def encoded(value: dict[str, object]) -> bytes:
    return (json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n").encode()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", type=Path)
    args = parser.parse_args()
    expected = encoded(canonical_signature())
    if args.check is None:
        print(expected.decode(), end="")
        return 0
    actual = args.check.read_bytes()
    if actual != expected:
        raise SystemExit(f"canonical terminal signature mismatch: {args.check}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
