# cards

`c` is a command-line tool for project-local task cards stored as Org files in
Git. It is built for repositories where people and coding agents (Claude Code,
Codex and their subagents) share one work queue. Each card is a directory
holding its contract, task headings, evidence and reports. Lanes order the work,
lifecycle changes are logged with provenance, and branch/worktree ownership is
coordinated through Git.

The full contract — layout, states, scheduling, allocation, worktrees, shared
notes stores and viewer resources — is specified in
[ORG-CARDS.org](ORG-CARDS.org). This README covers building, a tour of the
commands, and the structure of the code.

## Build and install

Requires Rust 1.89 or newer and Git. Interactive views are delegated to the
`pere` viewer from peregrine, resolved from `PATH` and installed separately;
printing (`--print`) and all card mutations work without it.

```sh
cargo build --locked --release
./target/release/c --help
./target/release/c --root /path/to/project next --print
cargo install --locked --path .
```

With Nix, `nix profile add github:tavisrudd/cards#c` installs the CLI and
`nix profile upgrade c` upgrades it. `nix build` builds the default package on
Linux and macOS (Apple Silicon and Intel). These builds need no FUSE and keep
the default `socket-viewer` feature for socket control of `pere`. Do not use
`--no-default-features` to avoid FUSE: FUSE is already optional, and that flag
disables the interactive socket handoff instead.

The Linux-only `c-fuse` Nix package builds the same crate with the optional
`fuse` feature and installs it as `c-fuse`. Intel macOS uses a separate
Nixpkgs 26.05 input because newer Nixpkgs dropped that platform.

## Projects and lanes

A project contains `AGENTS.md` and a `notes/` directory, or configures its
notes location in `.c.toml`. Each card lives at `notes/C<ID>/index.org`; each
lane has `notes/<lane>/index.org`, `active/` and `next/` symlink directories and
`archive-log.org`. Card IDs come from an allocator ledger and are never chosen
by hand. A separate notes Git repository is attached with:

```toml
[project]
id = "my-project"
[notes]
path = "../my-project-notes"
mode = "shared"
```

Bootstrapping a brand-new project is not yet automated; the layout and
allocator requirements are in [ORG-CARDS.org](ORG-CARDS.org). This repository's
own `notes/` directory is a working example: it tracks the development of `c`.

## Working with cards

Bare `c` lists cards. `c 123` (or `c show-brief 123`) loads a bounded Org work
packet: scope, current task, notes, and one level of linked context. The work
loop is `c next`, `c ID`, `c set ID started`, do and check the work, then
`c set ID done --note RESULT`.

```sh
c next                           # open work, with checkout ownership
c status                         # non-overlapping open-work state sections
c list --state started           # durable started tasks
c list --state active            # started, with an open clock or work in the last 24 hours
c stale                          # started tasks without recent activity
c 123 124 --plain --tokens 1500  # lean Org packets for agents
c show-full 123                  # complete card through pere
c peek id:org:example            # destination context for an Org link
c new "Investigate a failure" --origin "User request"
c set 123 next
c set 123 started
c set 123 done --note "Fixed in abc1234"
c park 123 --note "Resume on a measured need"
c clock-in 123; c clock-out 123
c 123 priority A
c 123 deps add 122
c 123 groups add 200
c stamp notes/C123/index.org     # add missing heading IDs and ADDED stamps
c todo notes/C123/index.org org:HEADING-ID DONE
c worktree list                  # shared branch/worktree ownership receipts
c check                          # validate cards, lanes and coordination
```

Every command's help includes an example and works outside a project
(`c help set`). `--print` (alias `--plain`) emits Org text directly, including
on a terminal; `--pretty` renders through `pere`.

### States, scheduling and activity

Cards move through `TODO`, `NEXT`, `STARTED`, `WAITING`, `DONE` and
`CANCELLED`. Lane `active/` and `next/` symlinks agree with each card's metadata
state, and `c check` enforces that. Card-owned scheduling (priority,
prerequisites, groups) is opt-in per lane: preview with
`c migrate-scheduling`, then apply with `--apply`. An authored `sequence.org`
plan can stay as context or be enabled alongside selection with
`c sequence enable`. Activity is separate from state: a started card is active
when it has an open clock or recorded work in the last 24 hours, and stale
otherwise.

### Provenance

Mutations record caller provenance. In Claude Code and Codex (including
subagents) the session, model and agent are inferred from the harness; humans
use their account identity. `c agent` prints the observed signature. Agents
must also supply an origin when creating a card.

### Worktrees and shared allocation

`_meta_c_state` is an orphan Git branch holding ID reservations and
card-to-branch/worktree ownership receipts. From the primary checkout,
`c worktree init` migrates a legacy ledger once; `c worktree assign ID --path
PATH` binds a card to a task checkout, and `complete`/`integrate` record its
closeout. A task checkout may edit only its assigned card.

### Viewer resources

`c fs view cards:C149 cards:waiting/` launches `pere` with a read-only socket
provider, without a mount. `c fs read URI`, `c fs list URI` and
`c fs resolve URI TARGET` expose the same resources as JSON. On Linux,
`c-fuse fs mount MOUNTPOINT` mounts them through FUSE; it needs an accessible
`/dev/fuse` and `fusermount3`. Default interactive views hand synthetic
documents to `pere` over its socket; `cargo build --release
--no-default-features` builds the older stdin handoff instead.

## Structure and verification

`cli` defines arguments; `app` and `commands` orchestrate one invocation.
`command_context` captures caller and project facts lazily. `org`, `model`,
`activity` and `scheduling` own parsing and the card graph. `lifecycle`,
`store`, `allocator` and `coordination` enforce mutation, ownership and
recovery; `lane_rename` implements `c lanes rename`. `packet`, `overview`,
`output` and the provider modules own views and viewer protocols. Org writes
are serialized and atomic; literal blocks and metadata examples never become
live queue entries.

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked --all-features
```

Tests use temporary projects and native executables. Optional retained-control
tests accept `C_TEST_CONTROL=/absolute/path/to/control/c`; this is not a runtime
dependency. On macOS, run `cargo test --locked` and
`cargo clippy --all-targets -- -D warnings` to check the default build without
FUSE; the three lock-queue tests run only on Linux because they inspect
`/proc/locks`. See [CONTRIBUTING.md](CONTRIBUTING.md) for implementation
standards and [bench/](bench/README.md) for performance reproduction.

## History

`c` grew out of a reproducible research workflow for machine-checked
mathematics. That original guide, its templates and its synthetic examples are
kept for reference under
[notes/research-workflow/](notes/research-workflow/README.md); they describe an
older Markdown card layout that [ORG-CARDS.org](ORG-CARDS.org) supersedes.

## License

MIT. See [LICENSE](LICENSE).
