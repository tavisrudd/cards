# Public note templates

These templates are deliberately small. Copy one into the relevant `notes/<CID>/` or lane
directory, replace prompts with evidence, and delete prompts that do not apply. A template never
authorizes work or changes a claim's strength.

| Template                         | Use for                                      | Durable location                        |
| -------------------------------- | -------------------------------------------- | --------------------------------------- |
| `card.md`                        | current C-ID state and next step             | `notes/<CID>/index--<card-slug>.md`     |
| `lane-routing.md`                | lane-local active frontier and context       | `notes/<lane-alias>/routing.md`         |
| `archive-log.md`                 | one-line session history                     | `notes/<CID>/archive-log.md` or lane    |
| `research-report.md`             | dated mathematical or research conclusion    | `notes/<CID>/report--<report-slug>.md`  |
| `reproducibility-report.md`      | computation, certificate, or replay evidence | `notes/<CID>/report--<report-slug>.md`  |
| `lean-claim-audit.md`            | claim map, terminals, and trust surface      | `notes/<CID>/report--<report-slug>.md`  |
| `discovery-track.md`             | incidental observations in a math lane       | `notes/<lane-alias>/discovery-track.md` |
| `literature-audit.md`            | bounded source and novelty review            | `notes/<CID>/report--<report-slug>.md`  |
| `review-report.md`               | cold reader, red team, or expert review      | `notes/<CID>/report--<report-slug>.md`  |
| `performance-experiment.md`      | predeclared Tiger-style measurement          | `notes/<CID>/report--<report-slug>.md`  |
| `ej-tt-mystery-closeout.md`      | final extra-juice and mystery pass           | appended to a dated report              |

Keep active routing and loaded context only in the card and lane routing document. Keep session
history only in `archive-log.md`; keep findings, evidence interpretation, and review conclusions in
reports. The placeholders are intentionally different: `<card-slug>` names the current index,
`<report-slug>` names one conclusion, and `<experiment-slug>` pairs one script with its output.
Do not substitute one slug across all file types. In examples, `C` means “card,” shared by Claude or
Codex.
