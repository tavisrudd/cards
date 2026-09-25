# C123 — terminal audit report

> Synthetic example only. This report models terminal-level work in a real Lean development; the
> declaration names and audit result are fictional fixtures.

## Goal

Expose one reviewer-facing Lean terminal for `cor:example-terminal`, record its exact coverage, and
make the external premise visible. The intended conclusion is an algebraic consequence of the
typed premise `geometric_comparison`; it is not a complete formalization of that premise.

## Where trust enters

The terminal is `Example.PaperInterface.conditionalConclusion`. Its honest coverage is
`conditional_deduction`. The expected proof shape is:

```text
typed premise: geometric_comparison
        │
        ▼
kernel-checked deduction: conditionalConclusion
```

The premise is not hidden in an axiom merely to make the interface shorter. In a real package,
the reviewer-facing terminal would be imported through a thin manuscript-specific interface, while
`Verification.AxiomAudit` would expose the transitive trust surface. Those are separate surfaces:
successful elaboration does not by itself explain what the declaration depends on.

## Files and records changed

This C-ID deliberately contains more than one report and more than one checker/output pair:

| Record                            | Role                                      | Status in this example |
| --------------------------------- | ----------------------------------------- | ---------------------- |
| `report--terminal-audit.md`       | main terminal and trust interpretation    | written                |
| `report--terminal-review.md`      | narrower signature review                 | written                |
| `replay--terminal-record.py`      | canonical full-record checker             | replayed               |
| `replay--terminal-record.json`    | full terminal record                      | replayed               |
| `replay--terminal-signature.py`   | compact correspondence checker            | replayed               |
| `replay--terminal-signature.json` | compact correspondence record             | replayed               |

The output names share the experiment prefixes. This matters when a C-ID owns dozens of
experimental scripts: a report can refer to `replay--foo.py` and `replay--foo.json` without an
ambiguous bare output filename.

## Claim correspondence

The claim row and source annotation should agree with this record:

| Item                | Value                                          |
| ------------------- | ---------------------------------------------- |
| Manuscript claim    | `cor:example-terminal`                         |
| Lean terminal       | `Example.PaperInterface.conditionalConclusion` |
| Coverage            | `conditional_deduction`                        |
| Objects             | the example algebraic structure                |
| Explicit hypothesis | `geometric_comparison`                         |
| Conclusion          | the conditional algebraic consequence          |
| Limit               | geometric comparison remains external          |

Every theorem-like manuscript statement in a real package gets the same treatment: stable label,
coverage, fully qualified terminal(s), objects, hypotheses, conclusion, limitations, and statement
and terminal digests. A `\coverage` annotation does not prove anything; it pins the prose to the
claim map so that a checker and reviewer can detect drift.

## Validation and provenance

Source revision: not applicable; these are standalone synthetic fixtures with no source repository.  
Record working directory: repository root  
Checksum working directory: `notes/C123`  
Checksum command: `sha256sum -c SHA256SUMS` (run from `notes/C123`)  
Record check: `nix shell nixpkgs#python3 --command python3 notes/C123/replay--terminal-record.py --check notes/C123/replay--terminal-record.json`  
Signature check: `nix shell nixpkgs#python3 --command python3 notes/C123/replay--terminal-signature.py --check notes/C123/replay--terminal-signature.json`  
Expected result: both commands exit 0 and do not modify the worktree.

The checkers serialize an internal expected record canonically and require the tracked JSON to match
those bytes exactly. They do not parse and normalize arbitrary supplied JSON, so equivalent JSON with
different whitespace or key order is rejected. There is no independent cross-check here: both
checkers use hard-coded synthetic fixtures. The reports interpret the records; neither report is
substituted for the records or a Lean build. The package's guarded Lean source check, reviewer
aggregate, and built `AxiomAudit` would be the real validation commands and outputs in a public
formalization. They are not run here because this directory is a self-contained workflow example,
not a Lean package.

## Load-bearing artifact identity

The committed manifest records the same identities; byte counts make accidental truncation visible:

| Artifact                          | Bytes | SHA-256                                                             |
| --------------------------------- | ----- | ------------------------------------------------------------------- |
| `replay--terminal-record.py`      | 1293  | `b5425c247ef8cdbb7376d340ab9aae082db4e0959feb7c50e9026185e03c9c38`  |
| `replay--terminal-record.json`    | 329   | `34522131710e272ea3f91ef41925281f6172168193d024323f26fe2a47932a98`  |
| `replay--terminal-signature.py`   | 1049  | `4a3e1711cef5e2f0fef524f09b384c5fd80895a22291604b6a48e8429b3d70bd`  |
| `replay--terminal-signature.json` | 171   | `cff89d912a50ced84134e7226fa0dbe390c1ee79baa8dc3f396cd9ef779e3a38`  |

## Axiom audit boundary

The fictional record contains an empty expected/observed list only to demonstrate the schema. It is
not an axiom-audit result. A real report must capture the actual pinned-toolchain audit output, compare
it with the reviewed expected record, and name any `sorryAx`, `native_decide`, imported theorem,
external oracle, or other trust-relevant dependency. An empty record is acceptable only when the
built audit supports it.

## Out of scope and status

No actual theorem is claimed, no geometric input is formalized, no source correspondence is proved
by the JSON checker, and no performance or scholarly conclusion follows from this toy. The terminal
record work is complete at the schema level; the real package build and trust audit remain the exact
next gate for C124.
