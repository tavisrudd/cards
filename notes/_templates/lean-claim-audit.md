# C<ID> — <report title>

## Claim map row

| Field              | Record                                                       |
| ------------------ | ------------------------------------------------------------ |
| Manuscript label   | `<stable label>`                                             |
| Coverage           | `absent` / `fragment` / `conditional_deduction` / `complete` |
| Lean terminal(s)   | `<fully qualified declarations>`                             |
| Objects            | `<formal objects>`                                           |
| Hypotheses         | `<explicit typed premises>`                                  |
| Conclusion         | `<exact formal conclusion>`                                  |
| Limitations        | `<what remains external or partial>`                         |
| Statement digest   | `<digest>`                                                   |
| Terminal digest    | `<digest>`                                                   |

## Module and interface review

- Definitions-only base: `<module(s)>`
- Bounded semantic leaves: `<module(s)>`
- Manuscript-specific reviewer entrypoint: `<module>`
- Thin top-level `PaperInterface`: `<module>`
- Machinery facade and reason it is not a paper terminal: `<module/bucket>`
- `Verification.AxiomAudit`: `<module>`
- Pinned Lean toolchain and dependency identity: `<record>`

Every public terminal must be assigned either to a claim row or to an explicitly explained
machinery bucket. Keep external geometric or physical input as explicit typed hypotheses. Do not
upgrade a conditional deduction to `complete` by hiding the premise in an axiom.

## Acceptance matrix

| Gate                    | Evidence required                                   | Status     |
| ----------------------- | --------------------------------------------------- | ---------- |
| Source correspondence   | annotations, claim map, terminal list, digests      | `<status>` |
| Elaboration             | pinned reviewer aggregate build                     | `<status>` |
| Trust audit             | built `AxiomAudit` vs reviewed expected record      | `<status>` |
| Scholarly review        | transitive closure, docs, citations, scope, leakage | `<status>` |
| Release reproducibility | public revision, manifest, replay, paper outputs    | `<status>` |

## Trust route

For each terminal state the actual route: kernel reduction, proved checker, native evaluation,
imported certificate, external oracle/data, or explicit axiom. Record whether generated data and
schemas were regenerated, whether `sorryAx` or `native_decide` appears, and what the reviewer must
run. A source-only pass does not establish a built axiom audit.

## Review closeout

<Record adversarial failures tested, corrections made, `ej`, `tt`, mystery ledger, and exact
remaining gates.>
