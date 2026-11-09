# Using c with coding agents

`c` is designed so that an agent can pick up a card cold, do the work, record
evidence and close it, with no context beyond the repository. This page covers
the instructions to give agents, provenance setup for Claude Code and Codex,
and running several agents in parallel worktrees.

## Instructions for your AGENTS.md

`c init` writes a starter `AGENTS.md` when the project has none. If you already
have one (or a `CLAUDE.md`), add a section like this:

```markdown
## Task cards

Work is tracked as cards with the `c` CLI. Card files live in
`notes/C<ID>/index.org`.

1. Run `c next` to see open work. Pick a card and read it with `c <ID>`,
   including its Scope and gate.
2. Start it with `c set <ID> started`.
3. Work the open task headings in order. Keep notes and evidence under the
   task that produced them. Mark a task finished with
   `c todo notes/C<ID>/index.org <HEADING-ID> DONE`.
4. Record unrelated discoveries as new cards with
   `c new "TITLE" --origin "where it came from"` instead of widening the
   current card.
5. Run `c check` before committing card files. Put the card ID in commit
   messages.
6. When the gate is met, run `c set <ID> done --note "RESULT, commits"`. If a
   decision or external dependency blocks you, run
   `c set <ID> waiting --note "REASON"`.

Never edit card states, lane symlinks or the archive log by hand; use `c set`
and `c todo`. Never choose a card ID yourself.
```

Adjust the details to taste. The essentials are to read before starting,
change state only through `c`, and close with a note that names the evidence.

## What agents get from c

- **Bounded packets.** `c 42` prints the card's contract, its current task and
  one level of linked context within an estimated-token budget (`--tokens`,
  default 1500). Long cards don't flood the context window.
- **Plain output.** When stdout is not a terminal, every command prints lean
  Org text. Agents never need the interactive viewer.
- **Refusals with repair commands.** Invalid transitions fail before writing
  anything, with a message saying what to fix (for example, "C42 has
  unfinished tasks ... finish them with c todo"). `c check` names the file and
  the fix for each problem it finds.
- **Help with examples.** `c help COMMAND` gives an example for each command
  and works outside a project.

## Provenance

Every logged change records who made it. Human shells are identified by
`$USER`. Inside an agent harness, `c` records the harness, session ID and,
where available, the model, effort and subagent ID. Mutations from an agent
fail if that context is incomplete, rather than silently logging them as a
human. Run `c agent` to see the signature `c` observes, or `c agent --json` for
the details.

### Claude Code

Claude Code exposes its session ID to shell commands, which is enough for basic
provenance. To also record subagent IDs and the live effort level, add a
`PreToolUse` hook for the Bash tool to `.claude/settings.json` (per project) or
`~/.claude/settings.json` (for all projects):

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": "c claude-hook" }]
      }
    ]
  }
}
```

The hook prefixes each Bash command with the call's context variables. It
never makes a permission decision and leaves the other tool input fields
unchanged. Subagents get their own clock ownership, so a subagent can't close
its parent's clock.

### Codex

Codex is detected from its native session variables, and its model and effort
are read from the session transcript. No setup is needed.

### Other harnesses

Set these environment variables, or pass the matching hidden flags
(`--harness`, `--session-id`, `--agent`, `--subagent-id`, `--model`,
`--effort`):

| Variable            | Meaning                                         |
| ------------------- | ----------------------------------------------- |
| `C_HARNESS`         | `claude-code` or `codex`                        |
| `C_SESSION_ID`      | Session identifier                              |
| `C_AGENT`           | Agent signature, for example `opus-5.5-medium`  |
| `C_AGENT_ID`        | Subagent identifier                             |
| `C_MODEL`           | Model name                                      |
| `C_EFFORT`          | Reasoning effort                                |
| `C_TRANSCRIPT_PATH` | Transcript file used to infer the model         |

## Parallel agents and worktrees

When several agents work at once, give each one its own Git worktree and
branch, bound to a single card. Ownership is recorded on the orphan branch
`_meta_c_state`, which also holds ID reservations. `c` updates it under a lock
without touching any checkout.

From the primary checkout:

```sh
git worktree add -b c42-retry ../task-C42
c worktree assign 42 --path ../task-C42
c worktree list
```

Inside the task worktree, `c next` shows only the assigned card, and `set`,
clocks, `todo` and `stamp` may edit only that card's directory. Creating cards,
editing other cards and changing lane files are refused, including through
`--root`, absolute paths or symlinks. This keeps parallel branches from
conflicting in shared files.

When the agent has committed the work and the card's DONE state on its branch,
go back to the primary checkout:

```sh
c worktree complete 42
git merge c42-retry          # or however you integrate
c worktree integrate 42 --commit "$(git rev-parse HEAD)"
```

Completed work stays visible in `c next` until its integration receipt is
recorded.

Known limitation in 0.1: after integration, the primary checkout's lane still
has the card's status symlink and no archive line, so `c check` reports
"closed card has status link". A fix that reconciles these on
`c worktree integrate` is planned. `c worktree reassign 42 --path ../task-C42-b` moves unfinished work
to a fresh checkout and keeps the old assignment in the history.

A project created by an older version of `c`, with a ledger file committed on
its branches, migrates once with `c worktree init` from the primary checkout.
Projects created with `c init` start on `_meta_c_state` directly.
