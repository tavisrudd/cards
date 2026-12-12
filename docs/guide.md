# User guide

This guide explains how `c` organizes work and how to use it day to day. For
exact behavior of every command and file, see the reference,
[ORG-CARDS.org](../ORG-CARDS.org).

You don't need Emacs. Cards are ordinary [Org](https://orgmode.org/) text files
and any editor works. `c` makes all of its own edits natively.

## Concepts

**Project.** `c` finds the project by walking up from the current directory to
a folder containing `AGENTS.md` and `notes/`, or a `.c.toml`. Pass
`--root PATH` to choose one explicitly.

**Card.** A unit of work with a permanent ID such as `C42`. It lives in
`notes/C42/`, and `index.org` is its entry point. Larger write-ups go beside it
as `report--<slug>.org`, and scripts or data the work produced go in the same
directory. IDs come from the allocator and are never chosen or reused by hand.

**Lane.** A queue of cards, stored in `notes/<lane>/`. Most projects need only
the `main` lane that `c init` creates. A lane holds:

| File               | Purpose                                                          |
| ------------------ | ---------------------------------------------------------------- |
| `index.org`        | Lane description, routing guidance and the lane format marker.   |
| `next/`, `active/` | Symlinks to open cards, kept in step with card state.            |
| `archive-log.org`  | One dated line per completed or cancelled card.                  |

`c` maintains the symlinks and the archive log itself; don't edit them by
hand. The lane's `index.org` declares `SCHEDULING_SCHEMA: 1` in its meta
drawer; `c init` writes it, and `c` refuses a lane without it. With several
lanes, `c` and `c list` show every lane under its own heading (`--lane NAME`
narrows them), `main` or else the lane named after the repository first, while `c new`, `c sequence` and `c repair` need `--lane NAME`. `c lanes rename OLD NEW`
renames a lane together with its cards' metadata.

### Anatomy of a card

```org
* COMMENT meta
:PROPERTIES:
:CARD_ID:  C42
:LANE:     main
:TODO_STATE: STARTED
:ORIGIN:   Flaky uploads reported
:CREATED_BY: human:alex
:END:
#+title: C42 — Add retry to the sync client
#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED

* Context
Why the work exists, what it depends on, links to related cards.

* Scope and gate
What may change, and the evidence that means "done".

* DONE Wrap uploads in exponential backoff
Notes and evidence for this task.

* TODO Document the retry policy
```

- The **meta** heading holds the card's state, origin and scheduling
  properties, plus a `LOGBOOK` of every logged change. It is bookkeeping, so
  `c` hides it from views and nothing should link to it.
- **Context** says why the work exists; **Scope and gate** says what may
  change and what evidence means it is done. `c new` seeds both with
  placeholders, and the card can't be closed as DONE until you
  replace them.
- **Task headings** are the actual work, done in order. Keep each task's notes
  and evidence under it. Change a task's state with
  `c todo notes/C42/index.org org:HEADING-ID DONE`, which also logs who made
  the change.
- Every heading carries an Org `ID` and an `ADDED` timestamp. If you add
  headings by hand, run `c stamp FILE` to fill them in. `c check` reports any
  that are missing.

### States

| State       | Meaning                                                 |
| ----------- | ------------------------------------------------------- |
| `TODO`      | Backlog.                                                |
| `NEXT`      | Selected to be worked on soon.                          |
| `STARTED`   | In progress.                                            |
| `WAITING`   | Blocked on a person or external event (needs a reason). |
| `DONE`      | Finished, with a result note.                           |
| `CANCELLED` | Abandoned, with a reason.                               |

Change state with `c set ID STATE`. Closing a card requires `--note`, naming
the result, commits or report. DONE also requires every task heading to be
finished, the placeholders replaced and no clock left open. To reopen a closed
card, run `c set ID started --reopen --note REASON`.

`c park ID --note REASON` sets a card aside without changing its state. Parked
cards are listed separately and never offered as next work.
`c unpark ID` reverses it.

**Activity** is separate from state. A started card is *active* if it has an
open clock or logged work within the last 24 hours, and *stale* otherwise.
`c stale` lists stale cards, oldest first.

## Everyday commands

```sh
c next                    # open work: next, started (active/stale), waiting, todo
c list                    # everything, including closed cards
c list --state ready      # selected work whose prerequisites are done
c 42                      # bounded summary of a card ("packet")
c 42 43 --tokens 3000     # several cards, each with its own token budget
c show-full 42            # the whole card
c peek id:org:UUID        # just the section an Org link points to
c new "Title" --origin "Why this exists"
c set 42 started
c clock-in 42             # Org CLOCK entries; clock-out closes them
c clock-out 42
c set 42 done --note "Result in abc1234; tests pass"
c check                   # validate the whole queue before committing
```

`c 42` is the main way to read a card. It shows the header, Context, Scope
and gate, the current task with its notes, and an outline of the other open
tasks, all within an estimated-token budget (1500 by default). Completed-task
bodies in long cards are omitted, and linked Org sections are expanded one
level deep. This is meant for agents but works well for people too.

`c` opens rich views in the
[peregrine](https://github.com/tavisrudd/peregrine) viewer (commands `p` and
`pere`) when you're at a terminal and it is installed. `--print` (or
`--plain`) always prints Org text instead, and output piped to another program
is plain automatically. Mutations print a one-line receipt such as
`- C42 → started`.

## Scheduling

Each card can declare a priority, prerequisites and group membership:

```sh
c 42 priority A           # A, B (default) or C
c 42 deps add 40          # C42 can't start until C40 is DONE
c 42 groups add 50        # C42 is a member of group card C50
c 50 members              # list a group's members
```

A card is *selected* when it is NEXT or STARTED, or when it belongs to a group
that is. Selecting a group selects all of its members without changing their
own states. *Ready* means selected with every prerequisite DONE; *blocked*
means a prerequisite isn't done yet or the card is WAITING. `c next` lists
selected work first, sorted by priority and then ID, with blockers shown
inline. Starting a card with unmet prerequisites fails.

To fix an order by hand as well, `c sequence enable` lets a lane's
`sequence.org` list cards in a preferred order alongside priorities; see the
reference for details.

## Linking

Link cards to each other with `[[file:../C40/index.org][C40]]`. Link to content
headings by Org ID (`[[id:org:UUID][label]]`). To link to other files in the
repository, use `file-rev:` links pinned to a commit, so the link keeps
pointing at what you read even after the file changes. `c` expands these links
when it builds packets.

## Git and committing

`c new` reserves the ID and commits that reservation immediately. The new card
itself is left uncommitted, so you can fill in its context and scope first.
Everything else `c` writes is an ordinary working-tree change: commit card
files with your code, ideally with the card ID in the commit message.
`c related 42 commits` then finds those commits, and `c related 42 files` the
files they touched.
`c related 42 sessions` lists the agent sessions that worked on the card; it
needs [asg](https://github.com/tavisrudd/asg) (coming soon) and reports
nothing without it.

ID reservations and worktree ownership live on a separate branch,
`_meta_c_state`, which `c init` creates. `c` updates that branch without
checking it out. If other clones of the repository will create cards, push
`_meta_c_state` along with your work and fetch it in those clones. A clone
without it refuses to allocate rather than risk reusing an ID.

Run `c check` before committing card or lane files. Edits are serialized and
atomic. If a multi-file change is interrupted, `c repair --lane NAME` recovers
it.

## Shared notes stores

By default the notes live in the project's own `notes/` directory. To keep them
in a separate Git repository, for example one shared by several checkouts or
kept private, add a `.c.toml` to the project:

```toml
[project]
id = "my-project"
[notes]
path = "../my-project-notes"
mode = "shared"
```

The commands are the same either way. Before the store holds cards, run
`c worktree init` in the project's primary checkout to create the store's
`_meta_c_state` (or attach another project to an existing store). The reference
covers adoption, worktree attachment and the `--notes-dir` override.

## Viewer and filesystem resources

With peregrine installed, `c fs view cards:C42 cards:waiting/` opens a live,
read-only view of cards that updates as files change. `c fs read`, `c fs list`
and `c fs resolve` return the same resources as JSON for scripts. On Linux, the
`c-fuse` build can mount them as a filesystem with `c-fuse fs mount DIR`.
