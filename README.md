# cards

`c` keeps a project's task queue in the repository, as plain Org files that
people and coding agents both read and write.

Each task is a **card**: a directory under `notes/` holding the task's
contract, its working notes and its evidence. `c` allocates card IDs, moves
cards through their lifecycle, checks that the queue is consistent, and gives
agents short, bounded summaries of the work they are about to do. Everything is
committed with the code, so the history of why something was done stays next to
the change itself.

It was built for repositories where Claude Code, Codex and their subagents pick
up work in parallel alongside a human, but it works fine for one person in a
terminal.

```text
$ c next
* main :: next:1 todo:2
** next 1
- C3 Add retry to the sync client [#A]
** todo 2
- C2 Write the first feature
- C4 Document the retry policy (blocked: C3 (NEXT))
```

## Why

- **The queue lives in Git.** Cards are text files reviewed and merged like
  code. There is no server and no account, and the queue works offline.
- **Agents get bounded context.** `c 3` prints a card's scope, gate and current
  task within a token budget, instead of the whole file and everything it links
  to.
- **Every change says who made it.** State changes and clocks log the human
  user or the agent session, model and subagent that made them.
- **Parallel work doesn't collide.** IDs are reserved atomically on a dedicated
  Git branch. A task worktree may edit only the card assigned to it.
- **It refuses bad states.** A card can't be marked done with unfinished tasks,
  placeholder text or an open clock. `c check` validates the whole queue.

## Install

From source (Rust 1.89 or newer, plus Git):

```sh
cargo install --locked --git https://github.com/tavisrudd/cards
```

With Nix (Linux and macOS):

```sh
nix profile add github:tavisrudd/cards#c
```

Interactive views open in the `pere` Org viewer from
[peregrine](https://github.com/tavisrudd/peregrine) when it is on `PATH`. It is
optional: every command can print plain Org text with `--print`, and output
that isn't going to a terminal is always plain.

## Quick start

```sh
cd my-project            # any Git repository
c init                   # create notes/main/, the ID allocator and AGENTS.md
git add AGENTS.md notes && git commit -m "Start tracking work with c"
c new "Add retry to the sync client" --origin "Flaky uploads reported"
c next                   # what's open
c 1                      # read the card
$EDITOR notes/C1/index.org   # fill in its scope and gate
c set 1 started
# ...do the work, record evidence under the task heading...
c todo notes/C1/index.org org:TASK-HEADING-ID DONE
c set 1 done --note "Retry with backoff in 1a2b3c4; tests pass"
```

Once its contract is filled in, a card looks like this (property drawers trimmed):

```org
#+title: C1 — Add retry to the sync client
#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED

* Context
Uploads fail intermittently on slow links.

* Scope and gate
Retries cover upload and download; a unit test injects two failures.

* TODO Add retry to the sync client
Notes and evidence for this task go here.
```

## Using it with coding agents

Add the work loop to your project's `AGENTS.md` or `CLAUDE.md` (`c init`
writes a starter `AGENTS.md` if you don't have one), and for Claude Code add
the provenance hook. [docs/agents.md](docs/agents.md) has the instructions to
paste, the hook configuration and how worktree ownership works.

## Documentation

- [docs/guide.md](docs/guide.md) covers concepts and everyday use: lanes,
  states, scheduling, clocks and shared notes stores.
- [docs/agents.md](docs/agents.md) covers integration with Claude Code, Codex
  and parallel worktrees.
- [ORG-CARDS.org](ORG-CARDS.org) is the complete reference for the file
  layout and every command's behavior.
- `c help` and `c help COMMAND` list commands, each with an example. Help works
  outside a project.

## Status

This is the first public release (0.1). The on-disk format is used daily on
real projects, including this repository: its own development is tracked in
[notes/](notes/main/index.org). The command surface may still change before
1.0, and [CHANGELOG.md](CHANGELOG.md) will record those changes.

## Building and contributing

```sh
cargo build --locked --release
cargo test --locked --all-features
```

Optional features: `fuse` (Linux only) adds `c-fuse fs mount` for browsing
cards as a filesystem. The default `socket-viewer` feature drives `pere` over
a socket; `--no-default-features` falls back to piping documents to `pere -`.
See [CONTRIBUTING.md](CONTRIBUTING.md) for code standards and checks.

`c` grew out of a workflow for reproducible, machine-checked mathematics
research. That original guide is archived in
[notes/research-workflow/](notes/research-workflow/README.md).

## License

MIT. See [LICENSE](LICENSE).
