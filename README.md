# A Reproducible Workflow for Machine-Checked Research

This guide describes a research workflow for projects that combine mathematics, computation,
performance engineering, papers, and Lean formalization.

The central rule is simple:

> Every important claim has one durable home, an explicit boundary, and a replayable check.

The workflow is designed to make a result useful even after the original researcher, machine, or
conversation has disappeared.

The current Org implementation for C cards, symlink lane queues, and the
Nix-profile `c` command is in [ORG-CARDS.org](ORG-CARDS.org). Its file layout
supersedes the Markdown card and routing filename examples below for projects
that adopt it.


### C cards

Bare `c` runs `c list`. `c show-brief 123` (also `c 123`) loads a bounded Org work packet: scope, current task, notes, and one
level of linked context. `c 123 124` batches cards; `--tokens` sets an estimated tokens cap per card
(default 1500). Cards whose `index.org` has fewer than 50 lines show all their
content directly, including completed tasks, without expanding linked context.
Longer cards hide completed task bodies. Bookkeeping is always hidden. Pretty packet headings link
to their source files with Org `file:PATH::*Heading` locators; plain brief packets
omit heading locators, and linked files have foldable headings. `c peek`
accepts raw UUIDs, `org:UUID`, `id:org:UUID`, and `CUSTOM_ID` names (bare,
`#name`, or `custom-id:name`). It shows the containing file, outline parents,
and selected node; a level-3 node becomes level 4 under the file heading.

```sh
c next                           # inspect work with checkout ownership
c worktree list                  # shared branch/worktree allocation receipts
c status                         # non-overlapping open-work state sections
c stale                          # aged started tasks without recent activity
c list --state started           # durable started tasks
c list --state active            # STARTED with open clock or work in the last 24 hours
c list --state stale             # started tasks without recent activity
c list --state waiting           # cards on hold, even with recent activity
c list --state TODO              # queued cards excluding waiting
c 123 124 --plain --tokens 1500  # lean Org for agents or a saved file
c peek id:org:example             # destination context from the project
c show-brief 123 --json         # metadata
c show-full 123                 # complete card through pere
c stamp notes/C123/index.org     # missing ID and ADDED on every heading
c todo notes/C123/index.org org:HEADING-ID DONE  # logged heading transition
```

`c` also supports an explicitly attached, separate notes Git repository via
`.c.toml` (`[project] id`, `[notes] path` and `mode = "shared"`). Existing
checkout-local `notes/` projects need no configuration. The commands stay the
same; shared allocation lives in notes Git and completion records notes and
application commits separately. See [ORG-CARDS.org](ORG-CARDS.org) for adoption,
worktree attachment, `--notes-dir` and recovery.


Plain `show-full` starts each card with `* C123 - Title:` and preserves content
heading levels. Its default cap is 5000 estimated tokens per card; `--tokens`
overrides it. `show-full --pretty` combines cards with file-linked card headings,
nests content beneath each card and carries per-source `BASE-DIRECTORY`
properties so relative links resolve correctly.

Install `peregrine` separately; `c` uses the `pere` found on `PATH` for every viewer command.
The standalone Rust implementation is in [cards/](cards/README.md). Build with
`cargo build --locked --release --manifest-path cards/Cargo.toml`, or extract
that directory. Nix `c` and default packages install Rust;
`nix profile upgrade c` updates an existing installation.
On macOS, `nix build .#c` (or `nix build`) builds without FUSE and retains
socket control of `pere`; both Apple Silicon and Intel Macs have Nix package
definitions. See the [build instructions](cards/README.md) for Cargo builds.
`c fs view cards:C149 cards:waiting/` launches the viewer with a read-only socket
provider, without a mount. `cards:C149` aliases `cards:C149/index.org`; report
files use `cards:C149/report--name.org`. `c fs read URI`, `c fs list URI` and
`c fs resolve URI TARGET` expose JSON for inspection. Mutations remain ordinary
`c` commands. The viewer needs the frontend protocol support from peregrine.

For an optional filesystem mount on Linux, install the `c-fuse` Nix package and run
`c-fuse fs mount MOUNTPOINT` in the foreground. The normal user needs an accessible
`/dev/fuse` and a working unprivileged `fusermount3` helper. Unmount with
`fusermount3 -u MOUNTPOINT`. The mount mirrors project files and notes; root card
names and active/waiting entries are internal symlinks. Each open file retains
its captured bytes. Mounted and socket source reads carry the same source origin,
and generated status views carry no physical source position.

Card-owned scheduling is opt-in per lane: preview `c migrate-scheduling`,
then apply with `--apply`. Migration preserves card states, including sequenced
TODO cards and existing NEXT selection. Existing projects keep their authored
sequence until that explicit migration. Migrated `c next` shows pending selected work once under `next`, with
blockers inline; `c list --state ready` filters work ready to start. `c 123 priority A`,
`c 123 deps add 120`, `c 123 groups add 200` and `c 200 members` manage card
properties and generated membership. DONE satisfies prerequisites; CANCELLED
and WAITING do not. Selecting a group selects members without changing their
states. The complete state model, guards and recovery are in `ORG-CARDS.org`.
Migrated lanes retain `sequence.org` as historical context by default.
Use `c --lane main sequence enable` to maintain an active authored plan alongside
NEXT and groups; `c sequence` inspects its mode and `c sequence disable` makes it
context again. Sequencing is independent of selection: a sequenced TODO card or
TODO group remains in the TODO backlog. NEXT/STARTED cards and their groups
select work. Within each state section, explicit order comes first, followed by
priority and numeric ID order. Unlisted members of selecting groups inherit the
group's sequence position; explicitly listed members retain their own position.
Prerequisites and WAITING holds still apply. Editing a sequence leaves card and
group selection intact; demoting NEXT to TODO preserves sequence membership.
Starting or closing a card removes its forward entry while preserving authored
headings and execution rules. Existing preserved plans stay inert until enabled.

Short mutation receipts print directly, including on a TTY.
Default interactive generated views use pere's socket provider; explicit
`--pretty` uses `pere -` on stdin. Raw full-card viewing opens original files.
`--plain` is the visible alias for `--print`; both emit Org text directly,
including on a TTY. Rust no longer accepts the unused `--verbose` flag;
remove it from old commands and run `c check` explicitly when needed.
`list` defaults to 2000 cards per section for rich output and 20 for plain;
`status`/`next` default to five, and `stale` defaults to 20 in either mode.
`--limit` overrides these limits. `list` includes the complete sequenced list
from `sequence.org`, preserving its
authored grouping headings, context, subtrees, titles and dependency notes.
Source headings nest beneath the sequenced section, with metadata hidden
and literal blocks preserved. Status/next retain context around their
limited entries; rich context links resolve from sequence.org. This section is outside the
card limit and state filter; its rich heading links to the sequence document.
Plain listings use bare CIDs; rich listings link them to the card
files, so opening a card keeps its metadata and drawers hidden.
`c check` validates the lane; `c status` reports nonzero open-work counts and non-overlapping next, started, waiting and todo sections. Started contains
active and stale subsections; empty subsections and parents are omitted.
Each section lists its cards, with a link to the lane sequence. It omits
done tasks; `c list` includes them. `--limit` bounds each section.
Started is a durable lifecycle state (`c set 123 started`; `active` remains
an alias). Activity is derived separately from an open clock or recorded
clock/state work within the last 24 hours in the card or its Org reports.
Active requires STARTED; TODO cards stay in todo even with recent work or
an open clock. Packet and route activity labels follow the same rule.
WAITING cards appear in their own section, excluded from active and todo
even with recent work. `c list --state waiting` selects them; authored
sequence entries remain visible independently of these groups.
Park deferred work with `c park CID --note REASON` (it adds the Org file tag
`parked`; `c unpark CID` removes it). The card keeps its TODO state, is listed
under `parked` in `c next`, `c status` and `c list`, and is never offered as
the next card.
The backlog is labelled `todo`, matching the stored Org `TODO` state.
Use `c set CID todo` to return a card to it and `c list --state todo` to
select it; uppercase `TODO` is also accepted. The `next/` storage directory
and `c next` status alias remain in use.
`c stale` shows started but inactive tasks, oldest known work first, with
last-work time, creation date and elapsed inactivity; missing evidence is shown as unknown.
Use `--lane NAME` to select a lane and `--limit` to bound the report.

Org mutations run natively without Emacs. Rust generates UUIDv7 heading IDs internally.
`c stamp FILE...` preserves existing properties; `--clock-id` supplies
`CLOCK-WHEN-ADDED` on newly dated headings. `c todo FILE ID STATE` changes a
content heading and logs its provenance; `c set` changes card state.

To reopen completed work explicitly, run
`c set CID started --reopen --note "Reviewed reason"` from the primary
checkout. This logs the reason and preserves the earlier closeout history.
Task worktrees cannot use reopening to change their allocation.

Mutations infer caller provenance in Claude Code and Codex, including subagents.
`c agent` prints the signature. Clock commands accept several cards or ranges;
coordinator tmux titles stay within 10 characters and preserve manual names.
See [ORG-CARDS.org](ORG-CARDS.org) for provenance overrides and the Claude hook.

![Workflow from question to public artifact](workflow.svg)

## 1. The shape of the programme

Keep four kinds of work separate, while linking them explicitly:

| Layer                         | Purpose                                                                 | Durable output                                                 |
| ----------------------------- | ----------------------------------------------------------------------- | -------------------------------------------------------------- |
| Research question             | Decide one bounded mathematical, computational, or engineering question | A task specification and acceptance criteria                   |
| Formal or executable artifact | Define and check the object being studied                               | Lean modules, programs, generators, schemas, tests             |
| Evidence record               | Preserve what was run and what it establishes                           | A dated report, certificate/output, replay command, and hashes |
| Scholarly artifact            | Explain the result to a reader                                          | Paper, public README, verification map, and release manifest   |

Do not use a queue as a proof ledger, a current-state card as a transcript, a benchmark log as a paper, or a
cached binary as evidence. Each record should answer a different question:

- What is open? The live task index—preferably one short index per lane.
- What is the current state? The lane routing file or C-ID card.
- What happened? A dated research report.
- What did a session do? One short line in the relevant `notes/<CID>/archive-log.md` or
  `notes/<lane-alias>/archive-log.md`, naming its report file.
- What does the public artifact claim? Its claim/evidence map.
- What can an outsider rerun? The checked-in source, inputs, certificate, and verifier.

The distinction prevents both clutter and silent drift.

## 2. Task tracking and lifecycle

### C tasks, cards, reports, and lanes

A C task is the unit of work: one question, exploration, review, experiment, or bounded change
that can be routed, discussed, and eventually continued or closed. `C` means “card,” and the C-ID
is the stable address shared by Claude and Codex. The task's records have different jobs:

We track both C tasks and lanes with directories under `notes/`. Each C task gets a subdirectory
`notes/<CID>/`; each lane gets a subdirectory `notes/<lane-alias>/`. The files below are rooted in
those directories—for example, the C123 card is
`notes/C123/index--<card-slug>.md` and a lane's active routing file is
`notes/<lane-alias>/routing.md`.

- The card (`notes/<CID>/index--<card-slug>.md`) is the live context: scope or exploratory question, mode,
  status, parent/child relationship, lane, allowed paths, active context, acceptance gate or
  user-defined stopping point, and next step.
- Reports (`notes/<CID>/report--<report-slug>.md`) are durable outputs: conclusions, evidence interpretation,
  reviews, negative results, and exact remaining gaps. A C task may have several reports with
  different report slugs.
- Scripts, outputs, certificates, and manifests are task-owned artifacts. Their experiment slugs
  pair the files that belong together; they do not replace the report's interpretation.
- The archive log (`notes/<CID>/archive-log.md`, or the corresponding lane archive) is a short
  supplemental session history. It is not a second card or report.

A lane is both an ownership boundary and a thread of continuity. Its boundary says which work and
paths belong together and which context may be changed. Its continuity lets a sequence of C tasks
build on a shared mathematical or engineering frontier: a completed C task leaves its durable
reports and a short archive entry, while the lane routes the next C task and names the context it
should load. The lane is therefore broader than any one task but narrower than the whole programme.
It carries the thread forward without turning one C task's card into a transcript or an unbounded
work queue.

C tasks need not have the same lifespan. A short-lived task may answer one narrow question in a
single session and close. A longer exploratory task may remain open for several sessions or about a
week while the user decides where the investigation should go. When smaller units need independent
scope and status, nest them under the parent with local suffixes such as `C999-a`, `C999-b`, and
`C999-z`. The parent `C999` remains the continuity thread; each child is a real C task with its own
card, reports, artifacts, and archive log.

Child tasks normally stay in the parent's lane and inherit its allowed-path boundary unless the
scope is explicitly rerouted. Their cards name the parent C-ID and their child label. A child may be
gated and closed independently while the exploratory parent remains open. Closing the parent is a
separate user decision: first account for active children, then archive the parent and remove its
frontier entry. The suffix is a local child address, not a replacement for the parent's C-ID or a
new global work queue.

The nesting is logical rather than necessarily a nested directory. With the `notes/<CID>/` layout,
the records would be `notes/C999/`, `notes/C999-a/`, `notes/C999-b/`, and so on; the parent field and
suffix preserve the relationship without requiring a second filesystem hierarchy.

### Choose the task mode

Every C task declares one of two modes:

- `GATED`: a bounded question with an acceptance gate. The task closes when the gate is met, the
  result is recorded, and the card is archived from the lane frontier.
- `EXPLORATORY`: an open-ended investigation with a question or area, allowed paths, and a current
  next step, but no invented stopping condition. It remains open until the user decides that the
  exploration is done, paused, or should become a separate gated task.

Exploratory work is still tracked: keep its current state in the card and lane routing, put
session history in the archive log, and put findings in reports. A promising intermediate result
does not close an exploratory card or silently create a new obligation.

### Frame a bounded task

For a `GATED` task, start with a one-line question, an explicit scope, an owner, and an acceptance
gate. Say what would count as success, what would count as a bounded negative, and which paths or
artifacts it may change. Split unrelated questions rather than allowing a successful experiment to
grow a new programme around itself. For an `EXPLORATORY` task, state the question or area and the
current frontier instead; the user supplies the stopping decision.

Allocate `C<ID>` values from one monotone allocator. A C task is a shared Claude/Codex work item,
not a model-specific task number. Never infer a card ID from a filename, reuse an old ID, or choose
a number by searching the repository. A card carries exactly one lane or workstream peg; that peg
is authoritative. A C-ID is an address, not evidence and not part of the mathematical name of a
theorem.

### Enter and work in a lane

A lane is an ownership boundary, not merely a topic label. At entry:

1. Read `notes/<lane-alias>/routing.md` for the current frontier and lane rules.
2. Load only the rules and references needed for the task.
3. Read the matching `notes/<CID>/index--<card-slug>.md` card and check its allowed paths and the
   worktree state.
4. Make small, coherent changes and validate them at the narrowest useful gate.
5. Keep other lanes' edits, builds, generated files, and processes untouched.

The lane routing file is a compact active-state map: current frontier and routing rules. In the
simpler public layout, `notes/<lane-alias>/routing.md` owns the lane state, while the C-ID
`notes/<CID>/index--<card-slug>.md` card owns the task's current metadata, active context, and next
step. Neither is a transcript or a place to paste build output. Put research conclusions in
`notes/<CID>/report--<report-slug>.md`; put session/log history only in the relevant append-only
`notes/<CID>/archive-log.md` or `notes/<lane-alias>/archive-log.md`.

Each archive-log entry is a short single line with a date, session summary, and report-file pointer,
for example:

```text
2026-09-13 | session: terminal-record review | report: notes/C123/report--terminal-audit.md | summary: canonical terminal record checked; status remains IN_PROGRESS
```

Do not put active routing, speculative context, or a second current-state map in an archive log.

### Close a gated task archive-first

For a `GATED` task, completion is a state transition, not just a status word. In one coherent
documentation commit:

1. Write the dated report and attach the evidence bundle.
2. Append one short completion line to `notes/<lane-alias>/archive-log.md` and verify the C-ID occurs
   there exactly once.
3. Remove the completed C row from `notes/<lane-alias>/routing.md`. Do not leave a `[REPORTED]` row
   there.
4. Update the owning card and lane routing file with the current conclusion and remaining frontier.
5. Review the work for incidental discoveries and append those to
   `notes/<lane-alias>/discovery-track.md`.
6. Record the next concrete move, or the precise gate that prevents allocating one.

For a substantial proof or research item, add two explicit mathematical closeout questions after
the main gate. `ej` means **extra juice**: look at the accumulated context and think hard about what
additional mathematical value or latent potential is now available. `tt` means a
**skeptical-expert challenge** (called a Terence-Tao-style challenge internally): what opportunity,
hidden assumption, or alternate method did we miss? This is a review lens, not an endorsement or
authorship claim. Take the
cheap upgrades that belong to the current task, then keep a small mystery ledger. Mark each surprise
as settled by evidence or leave its exact gap, gate, or successor named. Some latent potential needs
a new C task rather than immediate work; record the proposed successor and route/allocate it through
the normal lane process when appropriate. When a proof is stuck, use a separate `aa` (alt-attacks)
pass to lay out distinct alternative attack routes rather than pushing harder on one failing
approach.

Use this closeout for mathematical, formalization, and performance-optimization work. It is not a
ceremony for routine routing, export, or administrative C items.

An `EXPLORATORY` task may use the same mathematical closeout prompts at a user-chosen session
boundary, but that session close does not close the C task. Keep the card active until the user
decides to finish or pause the exploration; only then apply the appropriate archive transition.

The user-facing chat-session report should end with a short vibe check (good/bad, blocked/unblocked)
and a copy-pasteable next route. A chat session can close while an exploratory C task remains open.
The durable card keeps only its current next step. These closeout
prompts improve the use of a finite agent context window; they do not silently expand the current
task. If they reveal work that deserves a new C task, record and route it normally, even if it starts
in a later session.

### Example: `ej`, `tt`, and the mystery ledger

These are mathematical closeout prompts, not process checklists or new task types. A good closeout records what was actually
settled and leaves every remaining uncertainty with a precise boundary:

```text
ej: The reviewer terminal is already a conditional deduction from an explicit typed premise.
    The cheap upgrade is to expose that premise in the claim row and add the missing expected-axiom
    entry, so the paper cannot accidentally call the result complete.

tt: Would a skeptical reader confuse the terminal's successful build with a proof of the imported
     geometric input? Check the interface, source annotation, and AxiomAudit from that reader's
     point of view. An alternate route is a definitions-only example that tests the same interface.

mystery ledger:
| Question                                     | Disposition                                       | Status / next gate                       |
| -------------------------------------------- | ------------------------------------------------- | ---------------------------------------- |
| Is the terminal unconditional?               | No; it consumes `geometric_comparison`.           | Settled; retain `conditional_deduction`. |
| Does the build hide an extra axiom?          | Not yet known until the aggregate audit is built. | Open; run `AxiomAudit`.                  |
| Does the finite checker prove the theorem?   | No; it checks a record's schema and bytes only.   | Settled; do not upgrade coverage.        |
```

The ledger should include surprises, apparent contradictions, and tempting simplifications—not
just defects. “No genuine mystery remains” is a valid conclusion when the remaining items are
ordinary review or release gates. Do not manufacture an open problem to make the section look
substantial. A useful `ej`/`tt` result may be a later C task, and it need not be started in the same
session; what matters is that the opportunity and its boundary are preserved.

Commit validated task-owned work promptly. Stage explicit paths, never unrelated work. A clean
worktree is useful only when it is clean for the correct reason; it must not be achieved by resetting
or cleaning someone else's changes.

### Discovery is not scope expansion

Maintain exactly one append-only discovery companion per mathematical lane once proof or
mathematical work begins. Log something there only when it was incidental: “Was I looking for this
as part of the current task?” If yes, it belongs in
the task report or claim ledger. If no, record the provenance, observation, why it may matter, the
evidence level, and its status as an open lead.

A discovery entry allocates no work and authorizes no investigation. If it later becomes a real
project, allocate it normally and add a graduation pointer; keep the original observation intact.

This preserves serendipity without turning every interesting side fact into an unreviewed obligation.

The append-only and one-companion rules in this demonstration are documented conventions, reviewed
manually here. A production repository may add a validator for them; they must not be confused with
kernel-checked theorem evidence or a Lean source-correspondence checker.

### Chat-session closeout

The copyable route belongs in the user-facing chat-session report, not in a durable research report
or archive-log entry. End that session report with a short vibe check and one route, for example:

```text
Vibe: correspondence green; the real trust audit is the remaining gate.

go C124 review the example claim map against its Lean terminals and expected axiom boundary
```

### A simple public filesystem

The example tree in `notes/` demonstrates a deliberately smaller public version of the
project's internal routing system. It keeps the useful shape without exposing private transcripts:

```text
notes/
  lanes.md                              # lane aliases and startup routing rules
  C123/
    index--lean-terminal.md             # C card / current state (card slug)
    report--terminal-audit.md           # dated conclusion (report slug)
    report--terminal-review.md          # second conclusion (another report slug)
    replay--terminal-record.py          # checker (experiment slug)
    replay--terminal-record.json        # paired output, same experiment slug
    replay--terminal-signature.py       # second checker (another experiment slug)
    replay--terminal-signature.json     # paired output, same experiment slug
    SHA256SUMS                           # hashes for load-bearing artifacts
    archive-log.md                       # append-only history for this C item
  lean-formalization/
    routing.md                           # active frontier and lane rules
    context-lean-standards.md            # context loaded by those rules
    discovery-track.md                   # incidental observations only
    quantum-example.md                   # worked conditional quantum Lean proof
    archive-log.md                       # lane history
  research-repro/
    routing.md
    context-reproducibility.md
    archive-log.md
```

The `notes/<CID>/index--<card-slug>.md` file is the compact card: start date, research summary,
status, task type, lane alias, allowed paths, acceptance gate, active context, and next step. A
report uses its own `notes/<CID>/report--<report-slug>.md`; a script/output pair uses a shared
`replay--<experiment-slug>` under `notes/<CID>/`.
These slugs are independent. The C-ID directory is the primary ownership and discovery boundary.
Reports explicitly name the artifacts they interpret, while a shared experiment slug pairs a
generator with its output. All reports and task-owned artifacts stay under that C-ID. Each lane's
`notes/<lane-alias>/routing.md` is its short active-work index;
completion moves history to the relevant archive and removes the row from that lane's routing file.
Lane routing decides what context to load, while a `notes/<CID>/` folder owns the evidence and its
one-line session history. Session summaries and report-file pointers never belong in routing files.

The C-ID supplies the association: a card, its reports, replay sources, outputs, and checksum
manifest are found by their conventional names under the same C-ID. Lane routing files carry the
active C-ID frontier, so a separate central work-queue file and duplicated file links are
unnecessary. Keeping the frontier lane-local reduces contention between independent workstreams.

### Public note templates

The `notes/_templates/` directory provides copyable starting points for the durable record types:
cards, lane routing, archive logs, research reports, evidence bundles, Lean claim/trust audits,
discovery tracks, literature audits, reviews, performance experiments, and `ej`/`tt` closeouts.
Templates contain prompts rather than results. Keep active routing and loaded context in the card or
lane routing document; keep session history in one-line `archive-log.md` entries; keep conclusions
and evidence interpretation in reports.

## 3. Reproducible computational research

Treat every computation supporting a paper or public conclusion as an atomic, git-visible evidence
bundle. The minimum bundle is:

```text
<date>-<task-or-topic>.md       # interpretation and limits
<date>-<task-or-topic>.py       # exact script or generator
<date>-<task-or-topic>.json     # compact canonical output/certificate
SHA256SUMS                      # hashes and byte counts
```

The names may be adapted to the public project. The important property is that the report, exact
program, and load-bearing output are versioned together. An untracked temporary file, local cache,
terminal transcript, or claimed successful run is never the sole evidence.

Every report backed by computation records:

- the exact replay or check command and working directory;
- source revision, generator and schema versions, dependency/toolchain versions when relevant;
- all load-bearing inputs, parameters, conventions, and random seeds;
- exact counts, dimensions, domains, and stop conditions;
- what each output certifies and what it does not certify;
- the trusted boundary: kernel, proved checker, native evaluator, imported certificate, oracle, or
  external data;
- SHA-256 and byte count for every script, input, and load-bearing output; and
- an independent replay, reference implementation, invariant check, or an explicit reason none is
  available.

Prefer deterministic canonical enumeration. Sort unordered objects, fix serialization, omit
timestamps and host-specific paths, and make schema drift fail loudly. Provide a `--check` mode when
possible: regenerate in a temporary disk-backed location, compare bytes or hashes with the tracked
artifact, and leave the worktree unchanged. Never hand-edit generated evidence.

When a generator, schema, or load-bearing input changes, regenerate the complete affected output
set, update the manifest and report, rerun the checks, and commit the whole bundle atomically.

### Certificates and large outputs

A certificate is not automatically a proof. State the proposition it checks, the domain it covers,
the theorem connecting the certificate to the proposition, and the code or assumptions still
trusted. If the raw output is too large for Git, commit a compact manifest containing generator and
input hashes, schema version, shard/root hashes, byte counts, and durable storage information,
plus any compact independently checkable certificate. Do not replace a missing artifact with a
description of what a local run supposedly did.

For negative computational results, write the exact searched domain and the exact exhaustion or
stopping rule. “No example was found in this finite search” must not become an unrestricted
nonexistence theorem.

### C-task reports and public records

An internal programme may use reports named after card IDs such as `C123`. `C` means “card,” and
the card is a shared Claude/Codex work item. That is useful for routing, but an external reproduction
package must not depend on private C reports. Publish the
report's self-contained content under a stable public name, include all required scripts and
outputs, and make public source files free of private IDs, lane names, session identifiers, and
machine-local paths. A public reader should be able to start from the repository README and reach
the exact replay without knowing the internal task that produced it.

## 4. Companion protocols

The detailed protocols live in focused companion documents:

- [Literature and novelty audit](literature-audit.md)
- [Lean formalization, trust, and claims](lean.md)
- [Research writing, cold reads, and expert review](research-writing.md)
- [Performance discipline](performance-discipline.md)
- [Export and mirror protocol](export-and-mirror.md)

## 5. Public release checklist

Before calling a result reproducible, an external reader should be able to answer “yes” to all of
these:

- Is the mathematical or computational claim stated with an explicit domain and limitations?
- Is there one claim/evidence record rather than duplicated, drifting prose?
- Are the source revision, toolchain/dependencies, inputs, parameters, and seeds pinned?
- Are the exact replay and verification commands given with their working directories?
- Are scripts, generators, schemas, certificates, and load-bearing outputs tracked together?
- Can hashes and byte counts be checked from a clean clone?
- Is an independent replay, reference, invariant, or honest gap recorded?
- Does a negative result name its finite search space and stop condition?
- For Lean, has the [formalization and trust protocol](lean.md) been satisfied?
- For performance, has the [performance protocol](performance-discipline.md) been satisfied?
- Does the public artifact contain no private workflow identifiers or machine-local paths?
- Can the reader verify the released tree from a committed revision without relying on a local
  cache, transcript, or unpublished report?

If any answer is no, the result may still be interesting, but it is not yet a complete reproduction
package.

## 6. A compact template

Use this as the skeleton for a public evidence report:

```markdown
# Result: <precise claim>

## Scope and status
- Claim:
- Domain / workload:
- Status: proved | checked | measured | bounded negative | open

## Reproduction
- Source revision:
- Working directory:
- Command:
- Toolchain and dependencies:
- Inputs, conventions, parameters, seeds:

## Artifacts
- Generator/script:
- Schema:
- Output/certificate:
- Checksum manifest:

## What the check establishes
...

## What it does not establish
...

## Trust boundary
...

## Independent cross-check
...

## Review and limitations
...
```

The template is intentionally explicit. Reproduction is not a promise that a command once worked;
it is a chain from a precise claim to public bytes, a verifier, and a stated boundary of trust.

For task worktrees, register ownership from the primary checkout with
`c worktree assign CID --path PATH`. Move an unfinished assignment to a fresh
checkout with `c worktree reassign CID --path PATH`; the previous assignment
stays in coordination history, and its branch and checkout are left untouched.
`c next` shows only the current task checkout, and card mutations cannot target
other cards or shared lane/allocation state. After
upgrading every allocation entry point, `c worktree init` moves shared
reservations to orphan `_meta_c_state`; see `ORG-CARDS.org` for migration,
completion and integration commands. No Git integration happens automatically.
