# Context: trustable Lean

Load this context for Lean claim work:

- Use semantic modules, a thin reviewer-facing `PaperInterface`, manuscript-specific entrypoints,
  and a named `AxiomAudit` surface.
- Track every theorem-like manuscript statement in a claim map with its coverage, fully qualified
  terminals, objects, hypotheses, conclusion, cautions, and statement/terminal digests.
- Keep external results as explicit typed premises when they are not formalized. Never turn a
  conditional deduction into a complete theorem by hiding the premise in an axiom.
- Record the actual trust route: kernel reduction, proved checker, native evaluation, imported
  certificate, external oracle/data, or explicit axiom. Compare the built axiom audit with a
  reviewed expected record for every public terminal.
- Keep generated sources, schemas, certificates, and checker inputs under review; never hand-edit
  generated output.
- Public Lean sources contain mathematical documentation and stable names, not task IDs, lanes,
  sessions, agents, private paths, chronology, or planning prose.
- A claim-map digest mismatch triggers re-examination. It is not cleared mechanically.
