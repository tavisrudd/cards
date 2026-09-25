# Worked Lean example: a conditional quantum-code consequence

This is an adapted excerpt from a real Lean development about balanced MDS extensions, absolutely
maximally entangled (AME) states, and quantum MDS codes. It keeps the mathematical shape and proof
terms of the source module while omitting its project-specific imports, so it is not presented as a
standalone file. The example is included to show how a serious formalization records a useful
quantum consequence without overstating what has been formalized.

## The claim

An abstract finite type of `1116` objects is assumed to satisfy a predicate named `isMDS`. An
explicit dictionary transports that predicate to a minimum-support AME predicate and then to a
quantum MDS predicate. The formal theorem is conditional: it does not identify the abstract type
with a certified field-eight family, prove that the family exists, or hide the meanings of those
predicates and bridges in an opaque axiom.

## The Lean proof shape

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

The proof is short because the semantic work is in the typed interface. `omega` discharges only
the arithmetic consequence `1116 = 360 + 756`; it does not prove a quantum statement. The two
dictionary fields are ordinary proof-producing functions, so the second conjunct visibly composes
the classical premise with the two declared correspondence steps.

## Claim record

| Field                 | Value                                                                                               |
| --------------------- | --------------------------------------------------------------------------------------------------- |
| Coverage              | `conditional_deduction`                                                                             |
| Reviewer terminal     | `RelativeConicArcs.PRSBalancedQuantumExtension.certifiedBalancedExtensions_haveQuantumConsequences` |
| Objects               | `Extension`, its finite family, and `D`                                                             |
| Explicit premises     | `hcount`, `hMDS`, and `dictionary`                                                                  |
| Kernel-checked part   | cardinality arithmetic and dictionary composition                                                   |
| Imported boundary     | meanings of all three predicates and both bridges                                                   |
| Stronger claim barred | field-eight identification, existence, or physical construction                                     |

In the source development from which this shape was adapted, a field-eight row is reported as
balanced arithmetically while the corresponding concrete extension is infeasible at those
parameters. That result is not supplied or evidenced by this repository. It is contextual
motivation only: the theorem above has an abstract `Extension` and abstract predicates. This
distinction is exactly why the coverage label must remain conditional: a theorem can be formally
correct under an unsatisfiable intended premise without constituting evidence that the premise has a
model.

## Module architecture

In a trustable package, the generic MDS/AME definitions and correspondence interfaces live in
semantic modules. The manuscript-specific module supplies the field-eight record and this theorem.
A thin paper interface imports the intended terminal. A separate `AxiomAudit` imports the same
reviewer surface and reports the transitive dependencies. The claim map assigns this terminal to one
row and places reusable dictionary machinery in an explicitly named machinery bucket.

## Trust audit

| Layer                 | What must be checked                                      | This excerpt |
| --------------------- | --------------------------------------------------------- | ------------ |
| Source correspondence | claim annotation, row, terminal, and coverage agree       | shown        |
| Elaboration           | pinned package accepts the exact theorem                  | omitted      |
| Trust audit           | built `AxiomAudit` matches the reviewed expected record   | omitted      |
| Scholarly scope       | infeasibility and imported quantum boundary are disclosed | stated       |

The empty or absent axiom list in a prose example is not an audit result. A real report captures
the actual pinned-toolchain output and records any `Classical.choice`, imported certificate,
external oracle, `sorryAx`, `native_decide`, or other dependency according to the package's policy.

## What `ej` and `tt` do here

These are mathematical closeout questions applied to the accumulated context, not process labels.
They may reveal latent potential that deserves a separately queued C task rather than immediate
work.

**ej — extra juice:**

- The source development from which this example was adapted extracts the balance calculation as a
  reusable theorem characterizing `q + 2 = 2r` over the intended finite range; preserve that as
  separate arithmetic value rather than presenting it as future work. This repository does not
  include or independently verify that theorem.
- Split “the row is certified” from “an extension exists,” so the negative existence theorem cannot
  be mistaken for a consequence of the quantum transport theorem.
- Minimize `QuantumDictionary` to the exact methods used by the terminal, then audit whether the
  generic interface can be implemented by the cited MDS–AME correspondence rather than remaining
  an imported proposition-valued premise.

**tt — Terence-Tao-style challenge:**

- Is the balanced row mathematically informative after the extension is known to be impossible, or
  is the useful result the obstruction and its exact boundary?
- Does the interface make a classical certificate look like an independently formalized quantum
  theorem? If so, move the dictionary to the imported-source boundary and make the conditionality
  prominent in the paper claim.
- Is the right alternate route to formalize the small finite certificate, the MDS-to-AME semantic
  bridge, or the nonexistence theorem? Each route has a different coverage and trust result.

## Mystery ledger

| Question / surprise                             | Closeout disposition                                                 | Exact remaining gate or successor                                   |
| ----------------------------------------------- | -------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Why is the count split `360 + 756`?             | `omega` checks the arithmetic; the record supplies the row.          | Audit the record's provenance.                                      |
| Does the concrete extension exist?              | Not established here; the source row is infeasible.                  | Keep extension claims conditional; formalize the obstruction.       |
| What binds `Extension` to field-eight objects?  | Nothing in this terminal connects them.                              | Add a typed bridge or state the correspondence is imported.         |
| Is MDS → AME formalized here?                   | No; it is an explicit dictionary premise.                            | Add a semantic bridge only as a separate theorem.                   |
| Does the short proof prove physics?             | No; it proves typed proposition-valued transport.                    | Preserve the paper's exact coverage and scope.                      |

No stronger quantum or physical conclusion is inferred from the proof. The open items are named
mathematical/formalization opportunities, not hidden evidence of failure.

## Reproduction boundary

To reproduce this example in a real repository, place the theorem in the manuscript-specific module,
import it through the thin reviewer interface, and run the repository's guarded source check,
reviewer aggregate, and `AxiomAudit` entrypoints under the pinned Lean toolchain. Do not run a
handwritten substitute command or hand-edit generated claim records. Record the actual commands and
outputs in the dated report, hash any generated or load-bearing artifacts, and keep this theorem's
conditional boundary in the claim row and manuscript annotation.
