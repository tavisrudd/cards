# C<ID> — <report title>

## Predeclaration

**Question:** <one measurable performance claim>  
**Baseline:** <unchanged implementation and workload>  
**Variants:** <named alternatives, including one predicted loss>  
**Metric:** <throughput/latency/RSS/instructions/etc.>  
**Acceptance threshold:** <predeclared threshold and fairness rule>  
**Workload:** <sizes, distribution, repetitions, seeds, CPU and thermal controls>

## Hot-loop engineering contract (Tiger-style internally)

State the exact semantic boundary before optimizing. For a hot search kernel, preserve exact
results and witnesses, then prefer theorem/reduction, representation, memory traffic, and only then
instruction-level tuning. Record allocation, layout, synchronization, instrumentation, and
serialization assumptions. No raw `unsafe` is justified by speed alone.

## Measurements

| Arm       | Workload    | Repetitions | Result    | Variance / control | Decision          |
| --------- | ----------- | ----------- | --------- | ------------------ | ----------------- |
| baseline  | `<fixture>` | `<n>`       | `<value>` | `<range>`          | retain            |
| variant A | `<fixture>` | `<n>`       | `<value>` | `<range>`          | `<retain/reject>` |

Retain paired A/B comparisons, failed variants, and measured negatives. Do not convert one host's
timing into a universal speedup. Hash load-bearing source, generated data, and summaries.

## Attribution and closeout

<Separate work saved by the algorithm from work saved by representation or hardware. Include
independent replay, `ej`, `tt`, mystery ledger, and the exact next discriminator.>
