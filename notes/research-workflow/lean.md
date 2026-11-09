# Lean: formalization, trust, and claims

Lean proves that a formal conclusion follows from its formal assumptions. It does not prove that a
result is new, first, optimal in an unstated sense, or absent from the literature. Keep those
historical claims in the paper and its [literature audit](literature-audit.md).

### State the formal coverage honestly

A useful claim map distinguishes at least:

- `absent`: no formal terminal;
- `fragment`: a strictly weaker or surrogate statement is formalized;
- `conditional_deduction`: Lean proves the conclusion from an additional typed premise representing
  a substantive result or semantic correspondence not itself formalized in the audited closure; and
- `complete`: the Lean terminal formalizes the paper statement's mathematical objects and stated
  hypotheses and proves its stated conclusion, with no unstated semantic bridge left external.

Ordinary hypotheses that are already part of the paper statement do not by themselves force
`conditional_deduction`. The distinction is about an additional imported result or semantic bridge,
not about whether a theorem has hypotheses.

An `AxiomAudit` reports declaration-level logical dependencies visible to Lean. It does not remove
trust in Lean's kernel, the pinned toolchain, source correspondence, generators, native execution,
or the interpretation of explicit hypotheses. In particular, `Classical.choice`, quotient
soundness, and `propext` may be ordinary policy-approved dependencies, whereas `sorryAx`, an opaque
oracle, or an unreviewed external certificate needs explicit disclosure. The expected classification
belongs in the package's trust policy and the observed list must come from the pinned build.

For each paper statement, track its objects, hypotheses, conclusion, cautions, formal terminals,
conceptual/logical dependencies, imported sources, and computational evidence. Keep the detail in
registries rather than hiding it in macro arguments or prose copied in several places.

### Model package: thin interfaces over semantic modules

The layout below follows a useful pinned Mathlib-only companion pattern. Its README gives a
reviewer-facing aggregate, manuscript-specific public entrypoints, and a separate axiom-audit
module. The aggregate is intentionally thin: it imports the public interfaces for each manuscript
and the reusable semantic/machinery facades beneath them. A reviewer can therefore inspect a small
stable surface without guessing which implementation file happens to contain a theorem. The pattern
is summarized here so no companion checkout is required.

A general package layout is:

```text
<package-root>/
  <Namespace>/                         # semantic modules, grouped by mathematical subject
    <Area>/Definitions.lean             # objects and basic laws
    <Area>/...                          # bounded lemmas and constructions
    PaperInterface/<Manuscript>.lean    # public terminals for one manuscript
    PaperInterface.lean                 # thin reviewer-facing aggregate
    Verification/AxiomAudit.lean       # imports/prints the audited public surface
  verification/
    claims.json                         # claim-to-terminal inventory
    expected_axioms.txt                 # reviewed trust expectation
    check_formal_artifact.py            # source and audit gate
    refresh_claim_digests.py            # explicit post-review digest update
  lean-toolchain                        # exact Lean version
  lake-manifest.json / lock file        # exact dependency revisions
  README.md                             # scope, trust boundary, and verification recipe
```

The names are illustrative; the structural rules are the point:

- Keep definitions, reductions, and reusable algebra in semantic namespaces rather than in a
  manuscript section's monolithic file.
- Put expensive or generated finite work behind bounded leaf modules. Use a definitions-only base,
  domain-partitioned leaves, and a light aggregator. A tactic split inside one module does not bound
  elaborator memory or make failures local.
- Keep paper-specific terminals in a reviewer facade and machinery terminals in a separate facade.
  The claim map can then partition every public terminal into a claimed terminal or an explicitly
  explained machinery bucket.
- Make the top-level `PaperInterface` an import aggregate, not a second proof implementation. It
  should expose the exact public entrypoints a reviewer is expected to build.
- If one package serves several manuscripts, give each manuscript a named entrypoint and keep their
  terminal lists and claim rows distinct, even when they share semantic machinery.
- Make external geometric or physical inputs explicit typed hypotheses in conditional interfaces.
  Do not hide them in an axiom declaration merely to make the top-level theorem shorter.
- Pin the Lean toolchain and dependency commits. The public README must identify the reviewer
  aggregate, the axiom-audit module, the source-only correspondence check, the built-audit check,
  and the exact limits of the formalization.

The model's README distinguishes kernel-checked algebraic deductions from deep imported comparison
theorems supplied as hypotheses. That distinction is part of the package architecture: a theorem
can be a useful conditional interface without being presented as an independently formalized
geometric result.

In the concrete model, the top-level `PaperInterface` imports separate public entrypoints for the
primary manuscript and its companion manuscripts, while `Verification.AxiomAudit` is the named
surface for trust inspection. The package README states which interface a reviewer should build,
which terminals are reusable machinery, which claims are partial, and which geometric inputs remain
assumptions. That README is part of the verification boundary, not merely onboarding prose.

### Pin the correspondence

The formal claim map should be checked from both ends:

1. The manuscript statement names its formal coverage, terminals, dependencies, sources, and
   evidence.
2. The claim-map row records the same objects, hypotheses, conclusion, and cautions.
3. A statement digest and terminal-signature digest pin the row to what was actually reviewed.
4. A checker rejects unregistered terminals, orphaned claims, missing evidence manifests or replay
   commands, stale dependency graphs, and digest mismatches.

A digest mismatch is a review trigger, not a nuisance to clear. Re-read the statement against the
terminals, update the row if appropriate, then refresh the digest. Establish a digest baseline only
after that review. Author conceptual dependencies; do not infer them only by harvesting textual
cross-references.

### Claim tracking in the manuscript package

The model keeps the correspondence inside the manuscript source and repeats it in a machine-checked
claim map. The annotations are deliberately empty at typesetting time; they are identifiers for the
checker, not a second prose layer:

| Annotation  | Meaning                                                      | Registry or target            |
| ----------- | ------------------------------------------------------------ | ----------------------------- |
| `\coverage` | `absent`, `fragment`, `conditional_deduction`, or `complete` | claim map                     |
| `\lean`     | reviewer terminals carrying the statement                    | claim map and paper interface |
| `\uses`     | conceptual or logical statement dependency                   | manuscript labels             |
| `\proves`   | a detached proof's statement                                 | manuscript labels             |
| `\imports`  | external mathematical input                                  | imported-source registry      |
| `\evidence` | computational bundle used by the statement                   | evidence registry             |

The minimal reference implementation is included as
[formal-annotations.tex](formal-annotations.tex). It defines the six non-printing annotation
macros; the claim map and verification checker give those identifiers their meaning.

Every theorem-like manuscript environment receives a claim row. A row records the manuscript label,
coverage, fully qualified Lean declarations, objects, hypotheses, conclusion, cautions/limitations,
and the statement and terminal digests. The declarations are an exact partition: each reviewer
terminal is assigned to the claim it supports or to a machinery bucket with a stated reason. This
prevents both orphaned paper claims and impressive but unused formal machinery from being mistaken
for coverage of the paper.

The registries keep detail in one place:

- An imported-source entry records the bibliography key, exact pinpoint, the form in which the
  result is used, and every load-bearing convention—framing, coordinates, normalization, sign,
  hypotheses, or domain—together with how the current formalization matches it.
- An evidence entry records the bundle's role, its tracked checksum manifest, and its replay/check
  commands. A bundle is still subject to the computational reproducibility rules in the
  [main workflow](README.md#3-reproducible-computational-research); the annotation layer does not
  turn a computation into a proof.
- A paper with no computational premise keeps an explicit empty evidence registry and reason, so a
  later computational claim must be added deliberately rather than appearing only in prose.

Place statement annotations immediately after the statement's label. Place proof annotations at
the end of the proof, immediately before its closing delimiter; inserting them after the proof
header can change deterministic typesetting. The build gate should check this placement as well as
the semantic correspondence.

The checker is intentionally adversarial. It refuses a coverage or terminal disagreement, unknown
annotation, unknown dependency label, detached proof mismatch, missing source convention, missing
evidence manifest or replay command, stale dependency graph, digest mismatch, orphaned claim,
unregistered terminal, missing docstring, forbidden workflow token, or axiom-list mismatch. Each
important refusal should be tested by introducing the defect, confirming the diagnostic, and
restoring the clean tree. A green checker is therefore evidence that the correspondence was tested,
not merely that JSON parsed.

The dependency graph is deterministic and separates conceptual dependencies, logical proof
dependencies, imported literature, and computational evidence. Author `\uses` edges from the
mathematical argument; do not harvest only cross-references, because a derivation can depend on a
previous environment without citing it by name. The graph is a view of the authored claim record,
not an authority above it.

The correspondence is deliberately two-way but the trust direction is one-way: internal reports
may cite an exact Lean module and declaration, while Lean source and enduring formal artifacts may
not cite a private report, task, session, or internal process record as authority. A theorem's
authority flows from its declaration and audited dependencies toward the paper, never backward from
project management prose.

### Audits and acceptance states

The model has separate acceptance questions, and the guide should keep them separate too:

1. **Source correspondence:** every theorem-like statement, annotation, claim row, terminal, source,
   and evidence identifier agrees. This can run without building Lean.
2. **Elaboration:** the pinned package builds through its reviewer-facing aggregate and all required
   gates.
3. **Trust audit:** the dedicated `AxiomAudit` surface is built through the guarded entrypoint; its
   captured output is compared with the reviewed expected-axiom record. A source-only pass does not
   establish this.
4. **Scholarly review:** the full transitive closure has been read for scope, documentation,
   names, generated sources, citations, trust assumptions, and private workflow leakage.
5. **Release reproducibility:** the committed package, paper, PDFs, manifests, and evidence replay
   reproduce from the pinned public revision.

The claim's status should say which of these states has been reached. “Builds” is not synonymous
with “fully formalized,” and “source-only correspondence passes” is not synonymous with “the
observed axiom dependencies were audited.”

### Make the trust route explicit

For each computationally discharged claim, state whether checking happens by:

- kernel reduction;
- a proved checker evaluated by Lean;
- native evaluation;
- an imported certificate;
- an external oracle or data set; or
- an explicit axiom or other trusted assumption.

State the finite domain and the theorem that transports the computation to the mathematical claim.
Disclose `sorry`, axioms, opaque oracles, native/non-kernel execution, imported certificates, and
any generated data whose semantics or coverage is not checked by Lean. Build an axiom audit from the
pinned toolchain's actual output; do not infer the trust route from an old axiom name or an old Lean
version.

The dedicated axiom-audit module should import the same reviewer-facing aggregate that the README
advertises and expose the complete public terminal surface. The audit record has an expected row for
each terminal, not one broad statement that the package is “axiom free.” The observed output from
the pinned toolchain is compared with that reviewed record. A source correspondence pass, a green
elaboration, and a successful external computation are all different facts; none silently replaces
the axiom audit.

Conditional formalization is a trust-preserving design, not an embarrassment. If a geometric
comparison theorem, realization, or vanishing result is not formalized, make it an explicit premise
with the exact type needed by the deduction and say so in the claim's cautions. Do not declare the
premise as an unexamined Lean axiom and then label the resulting geometric theorem complete. Keep
the algebraic consequence fully checked while making the imported boundary visible.

For finite computations, say which layer is trusted: the kernel's reduction, a Lean-proved checker,
native evaluation, a certificate parser, the generator, an external solver, or the input data. If
Lean checks only a certificate's local conditions, state the coverage theorem that connects those
conditions to the claim. Externally generated data is not “proved by Lean” unless both its semantics
and its coverage are checked in the formal dependency closure.

Generated Lean is part of the scholarly record. Track the generator, schema, certificate/data
inputs, and checker. Generated output is never hand-edited; fix the source and regenerate in an
owned, validated build window.

### Worked quantum-information example

The following is adapted from a real Lean development's balanced MDS/AME module. The surrounding
imports and concrete code families are omitted, so this is a proof-shape example rather than a
standalone file. It is useful because the quantum dictionary is an explicit proposition-valued
interface: the Lean proof checks transport from classical MDS data to AME and quantum-code
conclusions, while the imported dictionary remains visible.

```lean
structure QuantumDictionary (Extension : Type*) where
  isMDS : Extension → Prop
  isMinimumSupportAME10 : Extension → Prop
  isQuantumMDS915 : Extension → Prop
  mds_to_ame : ∀ D, isMDS D → isMinimumSupportAME10 D
  ame_to_quantumMDS : ∀ D, isMinimumSupportAME10 D → isQuantumMDS915 D

theorem certifiedBalancedExtensions_haveQuantumConsequences
    {Extension : Type*} [Fintype Extension]
    (dictionary : QuantumDictionary Extension)
    (hcount : Fintype.card Extension = 1116)
    (hMDS : ∀ D, dictionary.isMDS D) :
    Fintype.card Extension = 360 + 756 ∧
      ∀ D, dictionary.isMinimumSupportAME10 D ∧
        dictionary.isQuantumMDS915 D := by
  constructor
  · omega
  · intro D
    have hAME := dictionary.mds_to_ame D (hMDS D)
    exact ⟨hAME, dictionary.ame_to_quantumMDS D hAME⟩
```

The terminal is `RelativeConicArcs.PRSBalancedQuantumExtension.certifiedBalancedExtensions_haveQuantumConsequences`.
It proves exactly two things: the reported cardinality decomposition, and the two
quantum consequences for every element of an abstract finite type satisfying the explicitly assumed
predicate `dictionary.isMDS`. It does not connect that abstract type to the certified field-eight
objects, prove that an extension exists, or formalize the meanings of the three predicates. In the
source development from which this shape was adapted, the intended concrete parameter row is
reported as infeasible. That result is not included or evidenced in this repository, so it is
contextual motivation only. Extension-dependent statements in this example are conditional (and
potentially vacuous), not evidence of a physical construction.

For this kind of theorem, `ej` means extra juice in the accumulated mathematical context: the
existing development has already extracted the reusable balance lemma
`fieldEight_uniqueBalancedPrimePowerRow`; the next cheap gain is to separate that arithmetic fact
from the abstract transport theorem and minimize the typed interface to the methods actually used.
`tt` asks whether the interface accidentally makes an arbitrary predicate named `isMDS` look like a
classical certificate or makes the dictionary predicates look like independently formalized quantum
semantics. Can the AME/MDS correspondence be proved in the package, or must it remain a cited
premise? Another `tt` question is whether the cardinality statement carries any information once
infeasibility is established. These may become separately queued C tasks; they do not need to be
started during the closeout session.

The performance analogue applies only when the proof or certificate is expensive: preserve the
semantic theorem and trust boundary first, then reduce the finite state space, shard bounded leaves,
and only afterward optimize representation or kernel reduction. A faster evaluator cannot upgrade
the coverage classification or hide an imported quantum dictionary.

The worked prose example is in `notes/lean-formalization/quantum-example.md`. It is not a
reproducible Lean artifact: a complete package would additionally need the source files, claim-map
and annotation rows, statement/terminal digests, pinned toolchain, exact replay commands, captured
`AxiomAudit` output, and checksum manifest described above.

### Review the whole verification closure

Before landing or publishing a Lean change, review the entire touched module and its verification
closure, including generated modules, generators, schemas, certificates, banners, names, and
diagnostics. Check that:

- public definitions and theorems have self-contained mathematical documentation;
- comments agree with elaborated statements and explain conventions and trust boundaries;
- module headers identify the objects, ambient structures, quantifier domains, notation,
  normalization/degeneracy conventions, scope, and (where relevant) the terminal and trust boundary;
- names describe stable mathematical objects, not tasks, dates, agents, or workflow status;
- limitations are precise restrictions on hypotheses, conclusion, coverage, or trust, not plans;
- public artifacts contain no `TODO`/`FIXME`, “future work,” or workflow-status prose masquerading as
  a mathematical limitation;
- external citations have authors, title, year, stable identifier/version, and a pinpoint; and
- no source or enduring verification artifact mentions private queues, reports, lanes, sessions,
  agents/models, paths, commits, task IDs, or internal review identifiers.

This is a scholarly review, not just a successful build. A public Lean checkout should make sense
to a referee who has never seen the project management system.

### Use guarded, content-based validation

Every Lean checkout should have one canonical nested guide, such as `lean/AGENTS.md`, with any
other agent-facing name pointing to the same file. Read that guide completely before any Lean edit,
generator run, build, staleness probe, or process intervention. Discussion and document review do
not trigger the operational rules; changing or validating Lean does.

Use the repository's guarded Lean and aggregate-build entrypoints. The project has scripts to solve
the practical problems around resource envelopes, serialized build ownership, quiet output capture,
cache restoration, detached runs, and bounded status reporting. Those scripts are implementation
helpers, not scholarly evidence; the public contract is the source tree, pinned toolchain,
verification command, and recorded trust boundary. Do not hand-compose replacement Lean/Lake
commands or a check-then-act build sequence. A lock/status query is informational; ownership must
be acquired atomically by the build runner.

Use content traces and exact-target no-build checks to determine staleness; timestamps and existing
compiled artifacts are not proof of freshness. Do not use an old-dependency smoke test as a release
gate. Compile new dependencies before placing a module in a long aggregate gate.

For finite certificates, shard across module boundaries: a definitions-only base, bounded leaf
modules, and a light aggregator. Splitting tactics inside one module does not bound elaborator
memory. Prefer exhaustive predicates on a small parameter space with a proved transport to image
membership, rather than repeatedly materializing and filtering a much larger image.

Other proof-engineering rules make the same resource boundary visible in the mathematics:

- If a finite operation is opaque to `decide` or `norm_num`, introduce one reducible table
  evaluator, prove a symbolic bridge, and use the bridge instead of unfolding the operation in
  every case.
- Freeze narrow generated checker/schema cores for a certificate generation; put transport and
  paper-facing convenience theorems downstream so prose/API changes do not invalidate the leaves.
- In a focused target, build a dependency before its consumer. Wide gates may co-schedule unrelated
  siblings, so use the profile's serial-first boundary rather than assuming all workers have equal
  peaks.
- Import graphs describe modules, not declarations. A module that opens a namespace may contribute
  declarations whose qualified module name never appears at a use site. Before moving a declaration,
  inspect declaration-level uses, including opened namespaces, and distinguish mentions in a type
  from proof dependencies.

### Shared-library gates and generated artifacts

A paper-facing Lean lane should exit through an import-only gate that imports every terminal it
claims, followed by an exact-target freshness check and the documented axiom audit. If a change
touches a module imported by another gate, widen validation to every affected gate found by the
reverse-import closure, or defer the aggregate check to a quiescent build window. A whole-library
health check is not a substitute for the lane's paper-facing gate.

Regenerate certificate sources only while holding the build window and only with explicit input and
output roots. Commit the checker/schema change, every regenerated tracked leaf, and the green
subtree gate together. Snapshot or pack build artifacts only through the guarded packaging command;
do not copy a partial build directory or treat a local compiled cache as proof.

Export planning and mirror synchronization are specified in
[export-and-mirror.md](export-and-mirror.md).

### Recovery and failure discipline

Content traces and exact-target no-build checks are authoritative. Mtime checks, existing `.olean`
files, and an old-dependency elaboration are only hints or smoke tests. Never use the old-dependency
mode as a release gate. If a large run must restart, stop only the verified process owned by that
run and use the project's restart/pack helpers; a checkpoint is not a backup. If a run fails,
inspect the first error before changing the source or invocation. Do not rerun an unchanged failed
build, clean a shared Lean tree, or treat a local cache and temporary log as evidence.

### Referee-facing Lean artifact

The formal artifact includes every tracked `.lean` file plus generators, schemas, templates,
certificates, data, banners, and diagnostics needed to understand or check it. It must stand alone
without queues, cards, reports, agent/model names, sessions, private URLs, commits, or local
filesystem paths. This applies to generated files and private helpers as well as polished theorem
modules.

Generated sources identify themselves as generated and name the semantic data they encode. A
generation timestamp, shard number, task ID, or internal path is not scholarly metadata. A generated
banner never replaces a mathematical description or trust statement. Workflow history belongs in
private records; a formal limitation belongs in the artifact only when it is a precise restriction
on hypotheses, conclusion, coverage, or trusted base.

The review checks the entire transitive verification closure, not only changed lines. Search is a
backstop, not the review: inspect names, paths, comments, public diagnostics, generated output, and
all trust-bearing inputs semantically. Public names should remain meaningful after the current task
or paper section disappears. Strength-bearing words such as `complete`, `unique`, `optimal`, or
`canonical` require a theorem over an explicit domain and comparison relation; a definition that
merely chooses a representative should say `chosen` or `normalized` instead.

Do not put novelty or priority language in Lean. Formalize the implication and its assumptions;
keep “new,” “first,” “only known,” and literature-absence claims in the paper's audited record.

Export the public artifact only through the [export and mirror protocol](export-and-mirror.md).
