# Lane routing

Aliases select ownership and the minimum context needed for the next action. A C task is a unit of
work identified by a `C<ID>` card; its card holds live context and its reports hold durable outputs.
A lane is both an ownership boundary and a continuity thread between successive C tasks. A `C<ID>`
is a shared card identifier for Claude or Codex; its lane peg is authoritative, while the number
itself carries no meaning. This file is only the alias map. Each lane's
`notes/<lane-alias>/routing.md` is its own short active-work queue/frontier, so independent lanes update separate files
and do not contend on a central queue.

Long-lived exploratory parents may route local child C tasks such as `C999-a` and `C999-b`. The
children normally inherit the parent's lane and allowed-path boundary, and each has its own card and
reports. Child closure does not imply parent closure; the parent remains on the lane frontier until
the user decides the exploration is complete or paused.

| Alias                | Routing file                          | Scope                                                     |
| -------------------- | ------------------------------------- | --------------------------------------------------------- |
| `lean-formalization` | `notes/lean-formalization/routing.md` | Lean statements, interfaces, claim maps, and trust audits |
| `research-repro`     | `notes/research-repro/routing.md`     | Computational evidence bundles and replay records         |

Each `notes/<lane-alias>/routing.md` contains only the active C-ID rows, lane-specific routing rules, allowed paths,
and names of context documents to load. It does not contain session summaries, report transcripts, or
completed-task history.

Startup protocol:

1. Select the explicit lane or exact C-ID row in that lane's routing file.
2. Read only that lane's `notes/<lane-alias>/routing.md` and the context documents it names.
3. Read the matching `notes/<CID>/index--<card-slug>.md` card.
4. Check allowed paths before editing.
5. Keep other lanes' changes and artifacts untouched.

When a task changes scope, allocate a new C-ID and route it normally. Do not turn a discovery note,
an interesting benchmark, or an incidental proof idea into active work by implication.
