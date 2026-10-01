# agentic-workflow agent guide

This repository documents reproducible research workflows and implements the
project-local `c` CLI for Org cards. `README.md` explains the broader workflow;
`ORG-CARDS.org` specifies the current CLI and supersedes the older Markdown
card and routing layouts in the examples. Keep the tool and its documented
contract in agreement.

## Context routes

Read the context for each area you change before editing. Update it when your
change makes it inaccurate. Org context files declare their paths with
`#+routes:`; find them with `rg -n '^#\+routes:' docs/context`.

| Area | Read |
| --- | --- |
| Cards, lane files, task lifecycle, Org links | docs/context/cards.org |
| Python CLI, packets, mutations, provenance, related records, tests, Nix package, allocator | docs/context/cli.org |
| Workflow prose, research guides, templates, synthetic examples | docs/context/repository.org |
| This guide or context routing | All three context docs |

## Session workflow

The live lane is `main`, entered through `notes/main/index.org`. `go`, `next?`,
and `go main` select it. `go C<ID>` or a bare `C<ID>` selects that card.

1. Read the lane entry. Resume its started card; otherwise read
   `notes/main/sequence.org` and select the first sequenced card whose gate is
   met. If there is no sequenced card, use `c next` to inspect unsequenced work;
   if no work is available, report that the queue is empty.
2. Read `c C<ID>`, its scope and gate, and each applicable context doc.
   Start selected work with `c set C<ID> started`.
3. Work the open task headings in order. Keep evidence under the task that
   produced it. Record unrelated discoveries as a new card rather than
   expanding the current task.
4. Run the relevant checks, update docs and task states, and commit explicit
   paths with the C ID in the message. Run `c check` before committing card
   or lane files.
5. When the gate is met, use `c set C<ID> done --note ...` naming the result
   or commits, then commit the closeout. If a user decision or external
   dependency blocks work, use `c set C<ID> waiting --note ...` stating it.

`go` authorizes commits and card transitions within the selected scope. It
also authorizes a necessary fix to `c` when the tool blocks that work. Pushing,
rewriting history, and discarding someone else's changes need explicit user
instruction. End a work session with its outcome and the next route, usually
`go` when there is another ready card.

## Cards and state

- Create tasks with `c new TITLE --origin TEXT`; never choose or reuse an ID.
  `c new` commits the allocation ledger automatically and leaves the card
  uncommitted so its scope and gate can be filled before dispatch.
- Live cards are `notes/C<ID>/index.org`. Lane `active/` (legacy storage for STARTED) and `next/` symlinks
  plus card metadata own lifecycle state; `sequence.org` sequences only next cards and
  `archive-log.org` records closeouts. Do not maintain another status list.
- Activity is separate: an open clock or recorded work within the last 24
  hours makes an unfinished card active. `c list --state started` shows durable
  started work; `c list --state active` shows recent activity; `c stale` lists
  started work with no recent activity, oldest known work first.
- Change card state with `c set`; change task or finding headings with
  `c todo FILE ID STATE`. Never edit existing TODO states by hand.
- Use `c stamp FILE...` for missing Org heading IDs and ADDED timestamps.
  Provenance is inferred from the harness; never invent a session, model,
  effort, or agent identity. `c agent` inspects the observed signature.
- Keep notes in the card. Use `report--<slug>.org` in its directory only when
  a substantial report would bury the task. Link to content, never metadata.
- `notes/C123/`, `notes/C124/`, and the Markdown lane examples are synthetic
  documentation, not live tasks. Their IDs are protected by the allocator.

## Checks and implementation

```sh
python3 -m unittest discover -s tests
python3 notes/scripts/allocate_codex_task_ids.py check
c check
```

For allocator changes, also run its `self-test` command. For CLI changes,
exercise the affected command against a temporary project or fixture; avoid
mutating unrelated real cards. Use `python3 bin/cards.py ...` to test the
working tree: installed `c` runs a Nix snapshot. After committed tool changes,
run `nix profile upgrade c` and verify the installed command.

Keep native Org edits serialized and atomic, preserve user content and literal
blocks, and test the observable behavior that changed. Add no dependencies
without a concrete need. Keep viewer behavior delegated to the `ov` on PATH;
this repo does not implement the viewer. Stage explicit paths, keep commits
focused, and retain unrelated user changes.
