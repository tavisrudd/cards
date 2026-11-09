# cards agent guide

This repository is `c`, the CLI for project-local Org cards (published as
`tavisrudd/cards`, MIT). `README.md` is the user overview; `ORG-CARDS.org`
specifies the CLI and card layout. Keep the tool and its documented contract
in agreement. `notes/research-workflow/` archives the original research
workflow guide and is not part of the tool.

## Repository boundary

Keep task work confined to this repository unless the user explicitly grants
permission to work elsewhere. Ask before inspecting, modifying, committing or
deploying another repository or changing its installed tools. A card's scope,
a dependency or another repository's instructions do not grant that permission.
This rule also applies to delegated work.

## Context routes

Read the context for each area you change before editing. Update it when your
change makes it inaccurate. Org context files declare their paths with
`#+routes:`; find them with `rg -n '^#\+routes:' docs/context`.

| Area                                                                                     | Read                        |
| ---------------------------------------------------------------------------------------- | --------------------------- |
| Cards, lane files, task lifecycle, Org links                                             | docs/context/cards.org      |
| Rust CLI, packets, mutations, provenance, related records, tests, Nix package, allocator | docs/context/cli.org        |
| README, user docs, changelog, spec prose, license, archived research workflow           | docs/context/repository.org |
| This guide or context routing                                                            | All three context docs      |

## Session workflow

The live lane is `main`, entered through `notes/main/index.org`. Use `c next`
to inspect work, then `c <ID>` to read the selected card. `c go <ID>` is an
optional explicit ownership-checked route; bare `c go` is not supported.

1. Inspect checkout ownership and available work with `c next` before selecting
   or mutating a card. In a linked worktree, continue only its assigned card;
   a completed/integration-pending allocation stops here. Never fall back to
   its branch-local queue. An unassigned worktree returns the primary-checkout
   assignment route. In primary, read the lane entry and resume started work;
   otherwise choose ready selected work by priority and review its scope/gate.
   In a legacy lane, review the authored sequence instead. Inspect TODO backlog
   when no selected work is ready;
   if no work is available, report that the queue is empty.
2. Read `c <ID>`, its scope and gate, and each applicable context doc.
   Start selected work with `c set <ID> started`.
3. Work the open task headings in order. Keep evidence under the task that
   produced it. Record unrelated discoveries as a new card rather than
   expanding the current task.
4. Run the relevant checks, update docs and task states, and commit explicit
   paths with the C ID in the message. Run `c check` before committing card
   or lane files.
5. When the gate is met, use `c set <ID> done --note ...` naming the result
   or commits, then commit the closeout. If a user decision or external
   dependency blocks work, use `c set <ID> waiting --note ...` stating it.

An instruction to work on a selected card authorizes commits and card
transitions within its scope. It
also authorizes a necessary fix to `c` when the tool blocks that work. Pushing,
rewriting history, and discarding someone else's changes need explicit user
instruction. End a work session with its outcome and the next route, usually
`go` when there is another ready card.

## Worktree ownership and shared coordination

- `_meta_c_state` is an orphan Git branch containing only ID reservations and
  card-to-branch/worktree ownership/integration receipts. No queue, lane order,
  card contract, task notes or full lifecycle belongs there.
- Upgrade installed `c` in every checkout before migration. Pause
  allocations while upgrading; do not run old allocators afterward. From the
  primary checkout run `c worktree init` once. It imports the committed legacy
  ledger under both legacy locks without switching branches or touching the
  index. Future reservations commit only `_meta_c_state`; stale checkout
  ledgers are ignored. `c worktree list` and allocator `check` inspect it.
- From primary, create a fresh task branch/worktree containing the card, then
  `c worktree assign <ID> --path PATH`. To move an unfinished assignment,
  create another fresh checkout and use `c worktree reassign <ID> --path PATH`;
  this retains the previous assignment as history and leaves its checkout
  untouched. A card in DONE or CANCELLED, or an assignment already completed
  or integrated, cannot be reassigned. Never reuse or infer an allocation from
  a branch name.
- In the task checkout, `set`, clocks, `todo` and `stamp` may edit only the
  assigned card directory. New allocations, other-card and shared-state edits
  are rejected, including through `--root`, absolute paths and symlinks.
  Local lifecycle transitions do not rewrite lane links, sequence or archive.
- Commit the completed card and implementation on its branch, then return to
  primary for `c worktree complete <ID>`. Integrate using an explicitly
  authorized Git operation; record `c worktree integrate <ID> --commit SHA`.
  Completion stays discoverable until that receipt. A task worktree never
  dispatches a different card after completion or integration.

## Cards and state

- Create tasks with `c new TITLE --origin TEXT`; never choose or reuse an ID.
  `c new` commits shared reservations automatically after migration (the legacy
  ledger before migration) and leaves the card
  uncommitted so its scope and gate can be filled before dispatch.
- Live cards are `notes/C<ID>/index.org`. Lane `active/` (legacy storage for STARTED) and `next/` symlinks
  plus card metadata own lifecycle state. Migrated lanes use card-local priority,
  prerequisites and groups; `sequence.org` remains authored context. Legacy
  lanes retain sequence ordering. `archive-log.org` records closeouts. Do not maintain another status list.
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
- `notes/research-workflow/` (including its C123 and C124 examples and Markdown
  lanes) is archived synthetic documentation, not live tasks. The allocator
  ledger keeps those IDs reserved.

## Checks and implementation

```sh
cargo test --locked --all-features
cargo fmt -- --check
cargo clippy --all-features --all-targets -- -D warnings
target/debug/c allocator check
c check
```

For allocator changes, also run `target/debug/c allocator self-test`.
For CLI changes, exercise the affected command against a temporary project or fixture; avoid
mutating unrelated real cards. Use `target/debug/c ...` after building to test the
working tree: an installed `c` may be an older snapshot. After committed tool
changes on a host that installs `c` from this checkout, upgrade and verify the
installed command. On the maintainer's shared build host, serialize Nix builds
with the host-wide lock and cap them; skip this elsewhere:

```sh
flock -w 3600 ~/.cache/peregrine/build.lock choom -n 1000 -- \
  nix profile upgrade c --cores 6 --max-jobs 1
```

Keep native Org edits serialized and atomic, preserve user content and literal
blocks, and test the observable behavior that changed. Add no dependencies
without a concrete need. Keep viewer behavior delegated to the `pere` on PATH;
this repo does not implement the viewer. Stage explicit paths, keep commits
focused, and retain unrelated user changes.
