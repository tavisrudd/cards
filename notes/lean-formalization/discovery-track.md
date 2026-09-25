# Lean formalization discovery track

This is the lane's one append-only companion for incidental observations. It is not an active
frontier, claim ledger, validation log, or task index. A discovery allocates no C-ID and authorizes
no investigation.

### 2026-09-13 — reviewer facade and axiom audit make a useful pair

**Provenance:** while recording the synthetic C123 terminal example.  
**Was I looking for this?:** no — C123 was only trying to pin one claim to one terminal.  
**Observed / musing:** a thin reviewer-facing `PaperInterface` and a separate `AxiomAudit` give a
reader two different views: the declaration intended for use and the transitive trust surface
intended for inspection.  
**Why it may matter / strongest question:** this separation may make partial Lean coverage easier
to review than one large aggregate with mixed theorem and machinery terminals.  
**Evidence:** REASONED | synthetic architecture example.  
**Status:** open lead

### 2026-09-13 — duplicate terminal signatures could detect claim drift

**Provenance:** comparing the two C123 record checkers.  
**Was I looking for this?:** no — the planned work was to demonstrate canonical output naming.  
**Observed / musing:** repeating the claim, coverage, explicit premise, and fully qualified
terminal in a compact signature creates a cheap drift signal before a full Lean build.  
**Why it may matter / strongest question:** could a public checker reject a stale claim row without
pretending that a signature proves the theorem?  
**Evidence:** OPEN | schema-level observation only.  
**Status:** open lead
