# Example notes layout

This directory is a synthetic demonstration of a small, public-friendly card system. `C` means
“card,” and a `C<ID>` card is a shared Claude/Codex work item. The `C123` records are fictional.
They show file shape and lifecycle, not a mathematical result from the research programme.

The `notes/` directory tracks both kinds of continuity explicitly: every C task gets a subdirectory
such as `notes/C123/`, and every lane gets a subdirectory such as
`notes/lean-formalization/`. A C task's card, reports, artifacts, and archive log live under its C
directory; a lane's routing, context, discovery track, and lane archive live under its lane
directory.

These synthetic records document the workflow itself. They are not examples of files that should be
exported into a scholarly Lean or paper release package: such exports exclude cards, lanes, session
logs, and C-IDs unless a separate public workflow demonstration deliberately includes them.

The two routing levels and the C-ID level have distinct jobs:

A C task is the unit of work. Its card is the live context and its reports are the durable outputs;
scripts, outputs, certificates, and manifests are task-owned evidence artifacts, while the archive
log is only a short supplemental session history. A lane is both an ownership boundary and a thread
of continuity between C tasks: it limits the paths and context for the current task, then carries
the mathematical or engineering frontier forward to the next task.

Some C tasks are short-lived. A longer `EXPLORATORY` parent such as `C999` may remain open across
several sessions, with smaller child tasks such as `C999-a`, `C999-b`, and `C999-z`. Each child has
its own card, reports, artifacts, and archive log; it normally stays in the parent's lane and within
the parent's path boundary. A child can close without closing the exploratory parent, which remains
open until the user decides to finish, pause, or split it.

- `notes/lanes.md` maps aliases to lane routing files. A lane's
  `notes/<lane-alias>/routing.md` is its open-work index and
  names its active frontier,
  routing rules, allowed paths, and context documents to load.
- `notes/<CID>/` is the task's durable unit. Its
  `notes/<CID>/index--<card-slug>.md` is the current card, including active task context; its
  `notes/<CID>/report--<report-slug>.md` records conclusions; its scripts, inputs, outputs, and
  checksums form the evidence bundle; and its `notes/<CID>/archive-log.md` is the only place for
  that task's session/log history. The card
  slug, report slugs, and experiment slugs are distinct; the C-ID directory is their primary
  ownership and discovery boundary.

Active routing and context appear only in the C-ID index cards and lane routing files. Every other
log fact—session summary, status transition, and report-file pointer—goes into an append-only
`notes/<CID>/archive-log.md` or `notes/<lane-alias>/archive-log.md` as one short line. Reports contain research conclusions and evidence interpretation,
not a running session diary. Because each lane owns its own short frontier, independent lanes do not
contend on a single global work-queue file.

The live lane frontier never becomes a completion ledger. When a card closes, append one short
completion line to `notes/<lane-alias>/archive-log.md`, verify that the C-ID occurs exactly once,
remove the open C row from `notes/<lane-alias>/routing.md`, update the lane routing, and append any
incidental observation to `notes/<lane-alias>/discovery-track.md` if one exists.

Cards may be `GATED` or `EXPLORATORY`. A gated card has an acceptance gate and follows that close/archive
transition. An exploratory card remains active until the user decides to stop, pause, or split it;
an intermediate result is not an implicit completion signal.

The example uses `C123` for a tiny Lean-terminal record check so that claim correspondence and the
replay contract are visible. It is not an actual Lean build. A real task would replace the toy
terminal with its fully qualified declaration and would record the precise theorem, coverage,
premises, axiom audit, and trust boundary.

Each mathematical lane may keep exactly one `notes/<lane-alias>/discovery-track.md`. It is an append-only catchment for
incidental observations only: it is not routing, a claim ledger, a validation log, or a second task
index. The lane's `notes/<lane-alias>/archive-log.md` remains the only session-history log.

Before publishing a notes-like repository, run the public-export audit over the proposed allowlist.
The export tool should reject internal task/process material unless it is deliberately part of the
public artifact; the example files here are synthetic and self-contained for that reason.
