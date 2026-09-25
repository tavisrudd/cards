# C124 — proposed claim and trust audit

> Synthetic queued example only. This file models the report format and review questions for a
> future Lean audit; it is not a performed review and contains no source-correspondence finding.

## Review objective and boundary

**Question:** does the paper's claim map state exactly what the Lean package proves, what it assumes,
and what its reviewer-facing terminals expose?

**Status:** not run. The example tree contains no Lean package, manuscript claim row, source
annotation, reviewer interface, transitive declaration closure, or `Verification.AxiomAudit`.
Consequently, no source-correspondence pass, axiom result, or scholarly-review finding is claimed.

**Hypothetical review scope:** in a real package, the reviewer would read the claim row, its source
annotation, the manuscript-specific entrypoint, the top-level `PaperInterface`, the transitive
imported declarations, and `Verification.AxiomAudit`. None of those artifacts is included here, so
this report records a plan rather than evidence.

## Planned review questions

| Question to answer                                     | Evidence required                                    | Status           |
| ------------------------------------------------------ | ---------------------------------------------------- | ---------------- |
| Does the claim row name the exact terminal?            | Fully qualified declaration and terminal digest      | not demonstrated |
| Is the coverage strength honest?                       | Objects, hypotheses, conclusion, and limitation      | not demonstrated |
| Are imported results explicit typed premises?          | Interface declaration and source annotation          | not demonstrated |
| Does the terminal partition cover the public surface?  | Claim rows plus an explained machinery bucket        | not demonstrated |
| Does the expected trust record match observation?      | Built `AxiomAudit` output from the pinned toolchain  | not demonstrated |

The last question cannot be answered from an empty fictional record. A real audit must capture the
observed output and compare it with the reviewed expected record; an empty list is acceptable only
when the built audit actually observes no additional axioms.

## Acceptance matrix

| Gate                  | Required evidence                                       | Synthetic status |
| --------------------- | ------------------------------------------------------- | ---------------- |
| Source correspondence | annotation, claim row, terminal list, and digests agree | not run          |
| Elaboration           | pinned package builds through the reviewer aggregate    | not run          |
| Trust audit           | built `AxiomAudit` matches the reviewed expected record | not run          |
| Scholarly review      | full closure read for scope, docs, citations, leakage   | not run          |

These gates are intentionally separate. A source-only pass would not establish elaboration or the
observed axiom surface, and a successful interface build would not prove an imported geometric or
physical premise.

## Trust boundary to preserve

The intended pattern is a kernel-checked deduction from an explicit typed premise. The premise must
remain visible in the reviewer interface and claim row rather than being hidden in an unexamined
axiom. The audit should disclose `sorryAx`, `native_decide`, imported certificates, external
oracles, generated data whose semantics or coverage is not checked, and other trust-relevant
dependencies according to the package policy.

The report checker, if one is used, may catch stale names, schema drift, and digest mismatches. It
cannot promote an imported premise to a theorem or establish the package's actual declaration-level
trust surface.

## `ej` / `tt` closeout and mystery ledger

**ej — extra juice:** when the real package is available, minimize the typed interface to the
methods used by the terminal and separate reusable machinery from the paper claim. This may be a
separate C task; it need not begin during the review session.

**tt — skeptical-expert challenge:** can a first-time reader distinguish a successful reviewer
interface build from a proof of the imported input? Check the source annotation, terminal partition,
and `AxiomAudit` from that reader's point of view.

**Vibe:** not started; the synthetic example provides the review shape but no Lean source or
observed audit output.

| Mystery                                    | Current disposition                | Exact remaining gate                   |
| ------------------------------------------ | ---------------------------------- | -------------------------------------- |
| Is the conclusion unconditional?           | Not assessed in this queued task.  | Classify the typed premises.           |
| Are hidden axioms in the closure?          | Not assessed in this queued task.  | Build and inspect `AxiomAudit`.        |
| Does the record checker prove the theorem? | No such claim is made.             | Keep any checker role narrowly scoped. |

No result-bearing finding is recorded until the source, pinned toolchain, and guarded verification
entrypoints are available.
