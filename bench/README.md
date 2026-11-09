# Retained CLI comparison

`retained_ab.py` is Python-standard-library developer tooling. The `c` executable
does not invoke it or require Python. Retain the installed Rust executable
before changing source; its dependencies must also remain immutable. Build and
retain the candidate from the exact revision being assessed.

```sh
CARGO_BUILD_JOBS=6 choom -n 1000 -- cargo build --release
cp target/release/c /tmp/cards-candidate
choom -n 1000 -- python3 bench/retained_ab.py \
  --control /path/to/retained-control \
  --candidate /tmp/cards-candidate \
  --control-revision BASELINE_REVISION \
  --candidate-revision CANDIDATE_REVISION \
  --cpu UNUSED_CPU --rounds 12 --output /tmp/cards-comparison.json
```

Run after other builds and tests finish. Choose a CPU inside the available
affinity set that other work is not using. The harness records CPU affinity,
load, binary hashes, compiler, release profile, output hashes, corpus hashes,
counter enable percentages, and permission probes. Record source dirty status
and the retain recipe alongside the receipt in the task report.

The harness generates deterministic Git-backed projects at N and 2N, at three
path lengths. Graph cases vary card count; brief cases vary the selected card's
body while retaining one card. Each case warms control, candidate, and an
independent control-null arm once, then rotates through all six arm orders.
Every output must match byte-for-byte. The baseline is never rebuilt.

The requested PMU group is `instructions:u,cycles:u,branches:u,branch-misses:u,
page-faults,minor-faults`; enabled fractions must be 100%. `setarch -R` is used
when its permission probe succeeds. Failed probes are explicitly recorded;
without PMU access, wall data does not establish an instruction improvement.
With PMU access, read instructions first, and check the A/A null before reading
candidate ratios. Cycle and wall intervals describe variability, not acceptance
alone. The summary includes paired ratios with bootstrap median intervals and
N/2N differencing. A small delta needs inspection across paths and the control's
own spread.

These cases measure plain CLI output through a pipe at fixed 100×30 dimensions.
They do not measure `pere` rendering, input latency, frame budgets, coloured output,
mutation commits, allocations, or peak RSS. `c --pretty` delegates presentation
to the separately installed viewer and is a different experiment. Run
`--parity-only` to validate fixtures without measurement rounds.

Receipts and output dumps are disposable. Keep the measured conclusion,
restrictions, exact revisions, and useful reproduction instructions in a dated
task report. Do not commit bulk observations or temporary executables.

`startup_ab.py` compares retained `c`/`pere` pairs through the first complete,
populated synchronized terminal frame at desktop and phone widths. It uses
one warm-up per arm, rotates control/candidate/A-A order, pins runs to one
core, checks ANSI-stripped first-frame parity, and records binary hashes and
load. Choose a marker visible in both initial viewports. Time spent viewing
and quitting is excluded. This is PTY wall latency, not CPU-counter evidence
or terminal-emulator painting time. Run after builds finish:

```sh
flock -w 3600 ~/.cache/peregrine/measurement.lock choom -n 1000 -- \
  python3 cards/bench/startup_ab.py \
  --control-c /path/to/retained/c --candidate-c /path/to/candidate/c \
  --control-pere /path/to/retained/peregrine --candidate-pere /path/to/candidate/peregrine \
  --root /path/to/project --marker C154 --cpu 18 \
  --receipt /path/to/disposable/startup.json
```
