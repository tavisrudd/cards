# Org cards

A standalone Rust implementation of `c`, using clap for arguments. Copy this
directory into its own repository to build it; it does not depend on Python,
the surrounding workflow repository, or peregrine sources. Keep `Cargo.lock`.

## Build and use

Requires Rust 1.89 or newer and Git. Install `pere` separately for interactive
viewing; printing and card mutations work without it.

```sh
cargo build --locked --release
./target/release/c --help
./target/release/c --root /path/to/project next --print
cargo install --locked --path .
```

In the workflow repository, `nix profile add .#c` installs the CLI;
`nix profile upgrade c` upgrades an existing profile. On macOS (Apple Silicon or
Intel), build with `nix build .#c` or `nix build` for the same default package.
These builds need no FUSE and keep the default `socket-viewer` feature enabled
for socket control of `pere`. The Cargo commands above also build without FUSE;
do not use `--no-default-features` to disable FUSE, since that disables the
interactive socket handoff instead. Interactive viewing requires a compatible
`pere` installed separately.

The Linux-only `c-fuse` Nix package builds the same crate with the optional FUSE
feature and installs it as `c-fuse`. Intel macOS uses a separate Nixpkgs 26.05
input because newer Nixpkgs has dropped that platform.

Rust is the only supported implementation. The executable is named `c`.
Projects contain `AGENTS.md` and `notes/`, or
configure notes with `.c.toml`. Checkout-local notes need no configuration.
A separate notes Git repository uses:

```toml
[project]
id = "my-project"
[notes]
path = "../my-project-notes"
mode = "shared"
```

The implementation reads existing cards, lane schemas, allocator ledgers and
`_meta_c_state` receipts. It does not migrate scheduling or coordination
automatically. Pause allocations when changing installed versions and upgrade
all installed allocator versions together. Use the Rust allocator directly;
the former `notes/scripts/allocate_codex_task_ids.py` entry point is removed.

```sh
c allocator peek
c allocator check
c allocator self-test
```

```sh
c next                       # status overview
c list --state started --print
c 123                        # brief card
c show-full 123 124           # one pere invocation for multiple files
c new "Investigate a failure" # human origin defaults to User request
c set 123 next
c set 123 started
c park 123 --note "Resume on a measured need"   # file tag :parked:, state unchanged
c unpark 123
c clock-in 123
c clock-out 123
c 123 priority A
c 123 deps add 122
c 123 groups add 200
c 200 members
c --lane main sequence enable # combine an authored plan with NEXT and groups
c sequence                   # inspect active/context mode
c sequence disable           # keep the plan as context
c check
```

Agents require observed harness/session provenance and a new-card origin.
Humans use account identity. Short mutation receipts print directly on a TTY;
larger Org views use `pere`. `--print` forces text; `--plain` is its visible alias. Every command's help
includes an example and runs outside a project (`c help set`). The unused
`--verbose` option has been removed; omit it from old invocations and run
`c check` explicitly when needed. Default scheduling fields are
omitted; default overviews show each card once, dividing started into active
and stale. Active sequence entries order cards independently of NEXT/group
selection. Sequenced TODO cards and TODO groups stay in the TODO backlog unless
selected by a NEXT/STARTED group. Within each state section, authored order comes
first, followed by priority/CID order. Members nest beneath displayed
selecting groups, except explicitly sequenced members retain their own position.
Migrated sequences remain context until enabled; starting or closing removes
active forward entries while retaining headings and prose. Status/next default to
five cards per section; list defaults to 20 plain or 2000 rich, and stale to
20 in both modes. `--limit` overrides these caps. Brief packets default to
1500 estimated tokens per card; peek defaults to 1500 across its destinations.
Printed full cards default to 5000 per card; all token budgets accept 250–250000.
Linked Org IDs are indexed from heading metadata; rich packet generation
resolves revision links only in selected destination documents, avoiding Git
queries for unrelated documents during ID lookup. `--no-links` skips linked
context while retaining interactive socket viewing.
Brief output also skips revision lookups in omitted completed-task bodies and
reuses repository discovery within each source preparation pass. Explicit links
to those tasks still expand their evidence.
Generated `L:` links point directly to `file:PATH::*Heading`, so following them
does not require an Org ID catalog. Historical excerpts retain their revision
pins; headings with brackets use a direct file line selector.

`c fs view cards:C123` uses the viewer frontend socket protocol on Linux and
macOS. Optional Linux FUSE support builds with
`cargo build --release --features fuse`; mounting requires
accessible `/dev/fuse` and `fusermount3`. Ordinary CLI and socket use need no FUSE.

The default `socket-viewer` feature hands synthetic viewer documents to pere
with the initial immutable resource in socket initialization, avoiding initial
resolution/read round trips. Published live overviews use their launch text
once, then refresh from cards for watches and reloads. Synthetic URI resolution
alone does not refresh a packet.
On Linux, filesystem notifications trigger watched-resource refreshes, including
atomic saves, new cards and Git coordination changes. Idle connections wait on
the socket and notification descriptor. Live overviews also refresh once per
minute for time-dependent values; other platforms use minute polling.
The inherited socket is used for the interactive TUI only; the `c` and `c-fuse`
Nix packages both include it. `--pretty` renders (including
`show-full --pretty`) pipe to `pere -` on stdin, raw full-card viewing and plain
full output keep ordinary file handoff, and receipts, `--print` packets and
JSON stay direct, so agents never touch the socket. A
viewer that exits before reading reports its own exit status. Generated
documents appear in pere as `cards:<project>/<label>.org` (for example
`cards:agentic-workflow/next.org` or `cards:agentic-workflow/C170-C171-full.org`);
links followed out of them open the real file from disk, as with stdin packets.
This requires pere with socket print initialization, `producer_context` support,
and originless generated-resource `navigation` metadata support.
Synthetic packets and their query originals have a 4 MiB limit; larger ones
fail explicitly. Raw full-card file handoff keeps its ordinary input limits. Retained content remains bounded to 16 MiB/128 snapshots.
`cargo build --release --no-default-features` builds the older stdin handoff,
which pipes synthetic documents to `pere -` instead.

## Structure and verification

`cli` defines arguments; `app` and `commands` orchestrate one invocation.
`command_context` captures caller and project facts lazily. `org`, `model`,
`activity` and `scheduling` own parsing and the graph. `lifecycle`, `store`,
`allocator` and `coordination` enforce mutation, ownership and recovery;
`lane_rename` implements `c lanes rename`.
`packet`, `overview`, `output` and provider modules own views and viewer protocols.
`c check` fails with layout guidance when the notes store has no lanes;
missing required files name their path and restoration action. Org writes are
serialized and atomic; literal blocks and metadata examples do
not become live queue entries.

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked --all-features
```

Tests use temporary projects and native executables. Optional retained-control
tests accept `C_TEST_CONTROL=/absolute/path/to/control/c`; this is not a runtime
dependency. See [CONTRIBUTING.md](CONTRIBUTING.md) for implementation standards
and `bench/` for performance reproduction.

On macOS, run `cargo test --locked` and `cargo clippy --all-targets -- -D warnings`
to check the default socket-enabled build without FUSE. Three lock queue tests
run only on Linux because they inspect `/proc/locks`; other contracts retain
their existing platform and feature guards.
