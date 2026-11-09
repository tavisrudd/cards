# Changelog

## 0.1.0 — unreleased

First public release.

- Cards as Org files under `notes/C<ID>/`, grouped into lanes, with a
  validated lifecycle: TODO, NEXT, STARTED, WAITING, DONE and CANCELLED.
- `c init` sets up a new project with a `main` lane and ID allocation.
- Bounded, token-budgeted card packets for agents (`c ID`, `c peek`).
- Card-owned scheduling with priorities, prerequisites and groups, plus an
  optional authored sequence.
- Logged provenance for humans and for Claude Code and Codex sessions,
  including subagents.
- Atomic ID allocation and worktree ownership on the `_meta_c_state` branch.
- Separate or shared notes repositories configured with `.c.toml`.
- Optional `pere` viewer integration, read-only `cards:` resources, and FUSE
  mounting on Linux.
