# cards

`cards` is a task tracker built for working effectively with coding agents.
It organizes and tracks work in plain-text files kept in your Git repository,
so that neither the agents nor the people directing them lose track of what is
planned, what is in flight and what is done. Each piece of work is a **card**:
one Org file under `notes/` that holds what the work is for, what it may
touch, what counts as done, its sub-tasks, and the notes and evidence gathered
while doing it. Its command-line tool and shorthand name is `c`, which agents
and people use to find the next card, read it, move it and its sub-tasks
through their states, and check that the whole queue is consistent.

```text
$ c next
* main :: next:1 todo:2
** next 1
- C3 Add retry to the sync client [#A]
** todo 2
- C2 Write the first feature
- C4 Document the retry policy (blocked: C3 (NEXT))
```

## Why it exists

A coding agent forgets everything when its session ends. Without a durable
record, each new session starts by rediscovering what the last one knew. The
usual stopgaps each fail in a different way:

- A plan kept in the chat or in the agent's own to-do list disappears with
  the session.
- Handoff files and `PLAN.md` documents drift, because nothing checks them and
  nobody knows which one is current.
- An issue tracker such as GitHub Issues, Linear or Jira lives outside the
  repository. Agents need network access and credentials to reach it, its
  contents are not versioned with the code, and it was designed for people
  writing short tickets, not for agents writing up long investigations.

`cards` treats the card as the handoff. Any session, human or agent, can pick
up a card cold: `c 42` prints why the work exists, its scope and gate, the
current task and the linked material it depends on, within a token budget. The
agent records its results under the task it worked on and commits them with
the code. The next session starts from that file, and a reviewer reading the
commit sees the reasoning next to the change.

The rest of the tool exists to keep that record complete and trustworthy as
many agents work on many cards over time:

- **State at the card and the sub-task level.** Cards and the task headings
  inside them share one set of Org TODO states: TODO, NEXT, STARTED, WAITING,
  DONE and CANCELLED. `c set` moves a card and `c todo` moves a single task,
  and each change is logged on the heading it applies to.
- **Context hyperlinked between code and work.** Cards link to each other, to
  specific headings, and to code and documents pinned to the commit they
  describe. Commits that put the card ID in their message are found again by
  `c related`. When an agent reads a card, `c` includes the material it links
  to, so the agent gets what the card depends on without wandering the
  repository.
- **Who asked for the work.** Every card records its origin and its creator.
  A card filed at a person's request is marked as created by that person; a
  card an agent filed on its own, such as a bug it found while working on
  something else, is marked with that agent's model, so requested work and
  agent discoveries stay distinguishable.
- **Who did each step.** Every state change, down to individual tasks within
  a card, and every clock entry logs the person, or the agent session, model
  and effort level that made it. When agents from Claude Code and Codex work
  on one card over days, its history shows which model and session did each
  step.
- **Grouping and sequencing.** Cards can declare prerequisites and membership
  in group cards, forming a hierarchy or dependency graph. Marking a group
  NEXT or starting it selects all its members at once, which turns a group
  into a batch, sprint or epic of work. `c next` orders ready work by
  priority and shows what each blocked card is waiting on.
- **A defined finish line before work starts.** Every card has a Context
  section and a Scope and gate section: the paths the work may change and the
  evidence that means it is finished. `c` refuses to close a card while those
  still hold placeholder text, a task is unfinished or a clock is running.
- **Parallel work without collisions.** Card IDs are reserved atomically on a
  dedicated Git branch, so agents in separate worktrees never pick the same
  number. A task worktree may edit only the card assigned to it.
- **One source of status.** Card state lives in the card and in lane
  symlinks that `c` maintains. `c check` validates the whole queue, so there
  is no second status list to fall out of date.

`cards` runs daily on several projects, from a large Rust terminal application
to a NixOS configuration repository, and on itself. Most of the card text in
those repositories is written by agents; a person sets priorities, reviews
gates and closes cards.

## Design choices

### Text documents, not JSON

Cards are plain-text documents rather than JSON, a database or another
machine-native format, for three reasons:

- **People can read and navigate them.** A card opens in any editor or pager
  and reads as a document, and its history reads as an ordinary diff.
- **Ordinary tools work on them.** Search, search and replace, editors and an
  agent's own file-editing tools all apply directly, with no special client
  or schema.
- **One document per card keeps parallel work apart.** Agents working on
  different cards edit different files, so their changes do not conflict.

`c` still produces JSON where scripts need it: card packets, related commits
and files, group members, scheduling properties and the `c fs` resources all
have a JSON form.

### Org, not Markdown

Markdown would be just as readable, but cards rely on features that
[Org](https://orgmode.org/) defines and Markdown does not:

- **Explicit outline structure.** Org headings form a real tree and carry TODO
  states, priorities and tags, so each task on a card is a heading that `c`
  can find, change and validate.
- **A strong hyperlink model.** Every heading has an `ID`, and `id:` links
  still reach it after it is renamed or moved. Org also allows custom link
  types: `c` uses `file-rev:SHA:path` to pin a link to the commit it refers
  to, and expands linked material when an agent reads a card.
- **Hideable metadata on every outline node.** Property and `LOGBOOK` drawers
  keep a heading's ID, timestamps, state changes, clock entries and the person
  or agent behind each one beside the heading they describe. The card can
  record the provenance of its work and decisions in full, and readers still
  see only the prose: `c` leaves the drawers out of what it hands an agent, so
  they cost no tokens, and the
  [peregrine](https://github.com/tavisrudd/peregrine) viewer (commands `p` and
  `pere`) hides them until you press `d`.
- **Org Babel.** Source blocks name their language, and in Emacs they can be
  run in place to reproduce the commands and output a card records as
  evidence. `c` itself never runs them.
- **Org tables.** Measurements and comparisons go in plain-text tables that
  Emacs aligns and can compute over.
- **Emacs integration.** When a person needs to edit cards by hand, Emacs's
  Org mode provides folding, link following, table editing, clocking and
  agenda views over the same files.

Emacs is optional. `c` makes every structural edit itself (states, IDs,
timestamps, logbook entries) and validates the result with `c check`, so
people and agents write only headings and prose, in any editor. The peregrine
viewer displays cards in the terminal, and GitHub renders Org files.

The choice also comes from practice. The author has tracked work and notes in
Org mode in Emacs for almost twenty years, and `cards` follows much the same
workflow the author used as a coder before agents: one outline per piece of
work, with its tasks, notes and evidence kept together. The project itself
began as a Markdown workflow for reproducible, machine-checked mathematics
research, archived in
[notes/research-workflow/](notes/research-workflow/README.md), and moved to
Org when its conventions for states, IDs and metadata kept multiplying.

### State in Git

Cards, lanes and the ID allocator all live in Git, with no server or database
to run. By default they sit in the project's own `notes/` directory, so a
commit can carry a code change together with the card notes that explain it,
and Git history tracks the code and the cards in step. A project can instead
keep its notes in a separate Git repository named in `.c.toml`; see
[shared notes stores](docs/guide.md#shared-notes-stores).

## How it compares

| Tool                             | Where the data lives                         | Fit for agent work                                                                   |
| -------------------------------- | -------------------------------------------- | ------------------------------------------------------------------------------------ |
| GitHub Issues, Linear, Jira      | A hosted service                             | Needs network and credentials; not versioned with the code; short tickets            |
| Agent to-do lists and plan files | The session, or an unchecked Markdown file   | Lost when the session ends, or drifts without validation                             |
| Beads (`bd`)                     | JSONL in the repository, with a local cache  | Built for agents, with a dependency graph; issues are records, not working documents |
| Backlog.md                       | One Markdown file per task in the repository | Built for agents, with a Kanban board; structure is front matter plus conventions    |
| `cards` (`c`)                    | One Org file per card in the repository      | Scope, notes and evidence in one file; provenance; worktree ownership                |

Choose `cards` when tasks are substantial enough that their notes and evidence
matter as much as their status, and when several agents work in parallel and
you need to know which one did what. For a short list of small tickets, a
lighter tool is enough.

## Install

From source (Rust 1.89 or newer, plus Git):

```sh
cargo install --locked --git https://github.com/tavisrudd/cards
```

With Nix (Linux and macOS):

```sh
nix profile add github:tavisrudd/cards#c
```

Interactive views open in the
[peregrine](https://github.com/tavisrudd/peregrine) Org viewer when its `pere`
command is on `PATH`. It is optional: every command can print plain Org text
with `--print`, and output that isn't going to a terminal is always plain.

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

Once its context and scope are filled in, a card looks like this (property
drawers trimmed):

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

## Layout of `notes/`

Cards and lanes are files under `notes/`, committed with the code:

```text
notes/
├── C1/
│   └── index.org              # a finished card: no lane symlink points to it
├── C2/
│   ├── index.org              # the card itself
│   ├── report--load-test.org  # a long write-up, linked from the card
│   └── bench.py               # scripts or data the work produced
├── C3/
│   └── index.org
└── main/                      # the "main" lane
    ├── index.org              # what the lane is for and how to work in it
    ├── active/
    │   └── C3 -> ../../C3     # started cards
    ├── next/
    │   └── C2 -> ../../C2     # open cards not yet started
    ├── archive-log.org        # one dated line per closed card
    └── sequence.org           # optional hand-written plan for the lane
```

- **Card directories.** Each card has a permanent ID allocated by `c new` and
  gets `notes/C<ID>/`. `index.org` is the card: its state, origin and
  scheduling fields in a hidden meta heading, then Context, Scope and gate,
  and one heading per task. A write-up long enough to bury the tasks goes
  beside it as `report--<slug>.org`, and anything else the work produced
  (scripts, data, mockups) can live in the same directory.
- **Lanes.** A lane is a queue of cards in its own directory, `notes/<lane>/`.
  Most projects need only the `main` lane that `c init` creates. The
  `active/` and `next/` directories hold symlinks to open cards, so `ls`
  shows what is in flight and what is waiting. A closed card drops out of
  both and gains a line in `archive-log.org`. `c` maintains the symlinks and
  the archive log from card state; never edit them by hand.
- **Shared coordination.** Card ID reservations and worktree assignments are
  not in `notes/`. They live on a separate orphan Git branch,
  `_meta_c_state`, which `c` commits to directly without switching branches.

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

This is the first public release (0.1). This repository's own development is
tracked in [notes/](notes/main/index.org). The command surface may still
change before 1.0, and [CHANGELOG.md](CHANGELOG.md) will record those changes.

## Building and contributing

```sh
cargo build --locked --release
cargo test --locked --all-features
```

Optional features: `fuse` (Linux only) adds `c-fuse fs mount` for browsing
cards as a filesystem. The default `socket-viewer` feature drives peregrine
over a socket; `--no-default-features` falls back to piping documents to
`pere -`.
See [CONTRIBUTING.md](CONTRIBUTING.md) for code standards and checks.

## License

MIT. See [LICENSE](LICENSE).
