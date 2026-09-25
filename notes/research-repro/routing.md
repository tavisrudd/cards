# Lane routing: `research-repro`

**Lane:** `research-repro`

## Active frontier

- No active C-ID. The Lean terminal record belongs exclusively to the `lean-formalization` lane.

## Routing rules

- Load `context-reproducibility.md` before changing a C-ID evidence bundle.
- Keep each task's report, exact replay source, compact output, and checksum manifest under its
  own `notes/<CID>/` directory when this lane is active.
- State the exact domain and stop condition for a negative result.
- Treat an untracked run, temporary log, or local cache as insufficient evidence.
- Before closing, perform the replay/check, review the report's trust boundary, and record the next
  step or the precise open gap in the task card.

## Allowed paths for the example

- `notes/research-repro/**`

`C123` is owned exclusively by `lean-formalization`. This lane may reuse the public evidence
conventions, but it may not modify `notes/C123/**`.
