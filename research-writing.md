# Research writing, cold reads, and expert review

Before editing manuscript prose, keep the paper's statement, formal artifact, evidence, and
literature boundary aligned. Verification detail should support the mathematics without obscuring
it.

## Reader-first paper architecture

The paper should lead with the mathematical object, question, and principal theorem at its natural
strength. Explain the governing mechanism before an extended literature survey or verification
ledger. Use a two-track architecture: give an adjacent expert a first-pass route through the problem
and mechanism, then retain the exact proof and trust boundary for the specialist.

Keep four rhetorical levels distinct: problem, mechanism, proof, and verification boundary. Use one
model case when it genuinely illuminates the general construction. Separate conceptual reduction
from finite exclusion, and distinguish an unconditional structural theorem from a conditional
computational or geometric consequence. Do not let a README, claim table, evidence appendix, or
formal artifact carry the mathematical explanation that belongs in the paper.

Use stable semantic labels for theorems and equations; rendered numbers are presentation output and
must not be used as identifiers. Before a substantial proof, state the strategy and the classical or
finite inputs it uses. Inside the proof, identify where each input enters. Do not interrupt the
mathematical argument with checker filenames, hashes, archive promises, or review history. State
the trust boundary once at the right level, then link to the verification record.

The prose standard is reader-first and calm: explain conventions where adjacent fields can disagree,
define notation before it carries a claim, expand the genuine bottleneck, compress routine algebra,
and avoid “clearly” or “obviously” where the omitted bridge is what a referee will test. A result
should be described at exactly the strength the proof and audit support.

## Cold-reader and red-team protocol

Use fresh-context readers for serious review: do not show them the drafting conversation, prior
reviews, or the intended answer. Ask a cold reader to find the main theorem, follow every change of
mathematical language, identify the trust boundary, and skip secondary detail without losing the
argument. Request a complete report covering contribution, significance and scope, correctness,
exposition and organization, major/minor comments, and a reasoned recommendation—not just a defect
list.

Run a separate red-team pass on every new overview, diagram, table, theorem statement, and claim
map. Check hypotheses, quantifiers, field or domain ranges, branch qualifications, exceptional
cases, terminology at first use, conditionality, and evidence boundaries against the proof spine.
For revisions, inspect the diff for accidental changes to hypotheses, quantifiers, notation,
citations, and claims; build from clean source; inspect warnings, references, page count, floats,
tables, and figures; and compare rendered versions page by page.

For important exposition changes, obtain independent choices from a primary-discipline specialist
and an adjacent-field reader. Record specialist confidence and generalist accessibility separately;
the goal is a clearer argument, not equal scores. Promote only high-impact fixes first, then polish
sentences. This is the operational meaning of a cold read: an independent reader must be able to
reconstruct the argument without inheriting the author's context.

## Named expert personas and independent review

Named experts are design lenses, not authorship claims and not evidence. For a nontrivial proof,
load the smallest relevant set:

- a domain specialist for the mathematical structure;
- a Lean/API maintainer for library idioms and semantic bridges;
- a skeptical referee for hidden hypotheses and overclaims;
- a certificate engineer for finite-search and witness design; or
- a computational/performance specialist for measurement and systems constraints.

Keep cited results separate from tactics or questions inspired by the persona. Do not preload
unrelated dossiers. The persona context improves the attack plan; only the formal artifact,
literature record, and reproducible evidence support the published claim.

Use fresh-context cold reads for serious referee review. Ask for a complete journal-style report:
summary and contribution, significance and scope, correctness, exposition and organization, major
and minor comments, and a reasoned editorial recommendation. A defect checklist alone is not an
independent review.

A practical persona set is:

| Persona                | Questions it should force                                                                                 |
| ---------------------- | --------------------------------------------------------------------------------------------------------- |
| Domain specialist      | Are the objects, conventions, and exceptional cases mathematically right?                                 |
| Lean/API maintainer    | Is the formal statement expressed through the intended library semantics rather than an ad hoc surrogate? |
| Skeptical referee      | Which hypothesis, quantifier, or claimed strength is silently missing?                                    |
| Certificate engineer   | Does the finite witness cover the stated domain, and can it be independently replayed?                    |
| Performance specialist | Is the speed claim measured on the right workload with an honest boundary?                                |

Load only the personas relevant to the question. Their output is design guidance and review
pressure, never a substitute for a theorem, citation, certificate, or benchmark.
