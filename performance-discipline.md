# Performance discipline

“Tiger-style” names a measured, boring hot loop with an explicit correctness boundary.

Performance work follows correctness and semantics. The order of attack is:

1. Preserve exact results, witnesses, and certificate verification.
2. Find a theorem, quotient, bound, or traversal that reduces states or transitions.
3. Improve representation, memory traffic, compilation, and artifact loading.
4. Profile the retained workload before changing instructions, branches, ISA, or scheduling.

## Hot-loop engineering contract

The hot search kernel should be deliberately boring and measurable:

- zero allocation after setup, including hidden growth, formatting, cloning, logging, and error paths;
- explicit bounded iterative stacks instead of recursion;
- contiguous, presized storage and range-sized integer IDs;
- plain hot records with explicit representation and compile-time size/alignment assertions;
- no dynamic containers, trait objects, reference-counted records, linked structures, or pointer
  chasing in the loop;
- no locks, I/O, environment reads, serialization, formatting, or logging in the loop;
- run-constant choices dispatched outside the loop, ideally through specialized/monomorphized kernels;
- no per-node instrumentation in production builds;
- no raw `unsafe` merely for speed; any unavoidable `unsafe` has a local safety invariant and a
  measured benefit; and
- no repeated calculation when a cheap maintained aggregate can be reconciled at a boundary.

Hot data layout is an invariant, not a style preference. Choose a compact or cache-line-sized
stride, order hot fields deliberately, isolate worker-written records, and assert size and
alignment so an innocent field change fails loudly. Keep serialization in a cold boundary with a
versioned schema.

Parallel search owns mutable state per worker, shares immutable compiled data, avoids busy polling,
and checks for false sharing and contention. Use deterministic coarse partitions and post-join
reduction first. Add work stealing, pulses, or cross-worker propagation only after measuring
imbalance and proving that stale information can add work but cannot change a verdict, witness, or
certificate.

## Measure an optimization as a scientific claim

Every hot-loop change needs:

- exact old/new result, witness, certificate, and work-count parity;
- a retained executable or implementation as the control, never a rebuilt baseline tree;
- deterministic inputs and interleaved or rotated multi-round A/B runs;
- compiler, flags, features, source revision, dirty-state flag, and executable hashes;
- kernel-scoped profiles, not process-wide harness profiles;
- instructions, cycles, branches, branch misses, relevant cache events, and peak RSS;
- sample count, medians or geometric-mean ratios, and uncertainty for paired comparisons;
- separate cold startup, compiled-artifact load, warm search, and end-to-end boundaries; and
- single-thread and parallel results when the change can affect solving.

An executable in a local cache is a measurement control, not evidence. Public evidence cites the
source revision and exact build recipe; measured executable hashes may be recorded as measurements.
Interrupted or timed-out controls are lower bounds, never completed ratios.

Benchmark the operating workload: representative geometry, noise/model family, input density,
window size, and latency/deadline. A toy grid or a stress row may be useful, but it must be labelled.
Do not tune a deployed route to benchmark coordinates that the deployed system cannot observe. If
the best solver varies, route on a per-instance observable such as size or defect count, dispatch
once outside the hot loop, and rebenchmark the routed default against the relevant external baseline.

Keep negative controls and rejected variants. A slower elegant method, a misleading profiler, a
larger cache, or a filter that does not pay is valuable evidence when its exact semantics and
measurement boundary are recorded.
