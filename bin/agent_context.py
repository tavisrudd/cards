"""Resolve observed agent provenance or the ordinary shell user's identity."""

from __future__ import annotations

from dataclasses import asdict, dataclass
import json
import os
import pwd
from pathlib import Path
import re
import shlex
from typing import Iterator, Mapping


@dataclass
class AgentContext:
    session_id: str | None
    agent: str
    harness: str | None = None
    model: str | None = None
    effort: str | None = None
    observed_at: str | None = None
    source: str | None = None
    agent_id: str | None = None
    coordinator: bool = False
    user: str | None = None

    def json(self) -> dict:
        return asdict(self)


def reverse_records(path: Path) -> Iterator[dict]:
    """Read recent JSONL records first; tolerate an incomplete streaming tail."""
    with path.open("rb") as stream:
        stream.seek(0, 2)
        remaining = stream.tell()
        pending = b""
        while remaining:
            size = min(remaining, 64 * 1024)
            remaining -= size
            stream.seek(remaining)
            lines = (stream.read(size) + pending).split(b"\n")
            pending = lines[0]
            for line in reversed(lines[1:]):
                try:
                    record = json.loads(line)
                except (ValueError, UnicodeDecodeError):
                    continue
                if isinstance(record, dict):
                    yield record
        try:
            record = json.loads(pending)
        except (ValueError, UnicodeDecodeError):
            return
        if isinstance(record, dict):
            yield record


def signature(model: str, effort: str) -> str:
    """Use readable Claude versions; preserve other model IDs verbatim."""
    match = re.fullmatch(r"claude-(opus|sonnet|haiku|fable)-(\d+)-(\d+)(?:-\d{8})?", model)
    if match:
        family, major, minor = match.groups()
        model = f"{family}-{major}.{minor}"
    else:
        model = model.removeprefix("claude-")
    return f"{model}-{effort}"


def session_record(harness: str, session_id: str, env: Mapping[str, str],
                   agent_id: str | None = None) -> tuple[dict, Path]:
    # A session identifier is a file basename, never a path or glob pattern.
    if not re.fullmatch(r"[A-Za-z0-9_-]+", session_id):
        raise ValueError("invalid session ID for transcript lookup")
    if agent_id and not re.fullmatch(r"[A-Za-z0-9_-]+", agent_id):
        raise ValueError("invalid subagent ID for transcript lookup")
    if harness == "claude-code":
        home = Path(env.get("CLAUDE_CONFIG_DIR", str(Path.home() / ".claude")))
        explicit = env.get("C_TRANSCRIPT_PATH")
        pattern = (f"*/{session_id}/subagents/agent-{agent_id}.jsonl" if agent_id
                   else f"*/{session_id}.jsonl")
        paths = [Path(explicit)] if explicit else list((home / "projects").glob(pattern))
    else:
        home = Path(env.get("CODEX_HOME", str(Path.home() / ".codex")))
        paths = list((home / "sessions").glob(f"*/*/*/*-{session_id}.jsonl"))
        paths += list((home / "archived_sessions").glob(f"*-{session_id}.jsonl"))
    latest = None
    for path in paths:
        for record in reverse_records(path):
            if harness == "claude-code":
                if record.get("type") != "assistant":
                    continue
                if record.get("sessionId") != session_id:
                    continue
                if agent_id:
                    if record.get("agentId") != agent_id:
                        continue
                elif record.get("isSidechain"):
                    continue
                message = record.get("message")
                model = message.get("model") if isinstance(message, dict) else None
                if not model or model == "<synthetic>":
                    continue
                value = {"model": model,
                         "effort": record.get("perTurnEffort") or record.get("effort"),
                         "observed_at": record.get("timestamp"), "coordinator": not agent_id}
            else:
                if record.get("type") != "turn_context":
                    continue
                payload = record.get("payload")
                if not isinstance(payload, dict) or not payload.get("model"):
                    continue
                # Codex subagents have their own session UUID and turn context.
                # Only a positively identified top-level session controls tmux titles.
                with path.open() as stream:
                    meta = json.loads(stream.readline())
                coordinator = (meta.get("type") == "session_meta"
                               and meta.get("payload", {}).get("id") == session_id
                               and meta.get("payload", {}).get("source") in ("cli", "vscode", "exec", "sdk"))
                value = {"model": payload["model"], "effort": payload.get("effort"),
                         "observed_at": record.get("timestamp"), "coordinator": coordinator}
            if latest is None or (value["observed_at"] or "") > (latest[0]["observed_at"] or ""):
                latest = value, path
            break
    if latest is None:
        raise ValueError(f"no model record for {harness} session {session_id}; "
                         "supply --agent or --model and --effort")
    return latest


def resolve(args, environ: Mapping[str, str] | None = None) -> AgentContext:
    env = os.environ if environ is None else environ
    # A Codex child launched from Claude gets a new native UUID; inherited
    # Claude hook variables describe its parent, not the new caller.
    if env.get("C_HARNESS") == "claude-code" and env.get("CODEX_SESSION_ID"):
        env = {key: value for key, value in env.items()
               if not key.startswith("C_") and not key.startswith("CLAUDE_")}
    harness = getattr(args, "harness", None) or env.get("C_HARNESS")
    if harness is None:
        claude = env.get("CLAUDE_SESSION_ID") or env.get("CLAUDE_CODE_SESSION_ID")
        codex = env.get("CODEX_SESSION_ID") or env.get("CODEX_THREAD_ID")
        if claude and codex:
            raise ValueError("both Claude and Codex session variables are set; set C_HARNESS")
        harness = "claude-code" if claude else "codex" if codex else None
    if harness not in (None, "claude-code", "codex"):
        raise ValueError("C_HARNESS/--harness must be claude-code or codex")
    native_session = (env.get("CLAUDE_SESSION_ID") or env.get("CLAUDE_CODE_SESSION_ID")
                      if harness == "claude-code" else
                      env.get("CODEX_SESSION_ID") or env.get("CODEX_THREAD_ID")
                      if harness == "codex" else None)
    session_id = getattr(args, "session_id", None) or env.get("C_SESSION_ID") or native_session
    agent_id = getattr(args, "subagent_id", None) or env.get("C_AGENT_ID") or None
    agent = getattr(args, "agent", None) or env.get("C_AGENT")
    model = getattr(args, "model", None) or env.get("C_MODEL")
    effort = (getattr(args, "effort", None) or env.get("C_EFFORT")
              or (env.get("CLAUDE_EFFORT") if harness == "claude-code" else None))
    agent_signals = (harness, session_id, agent_id, agent, model, effort,
                     getattr(args, 'turn_id', None), getattr(args, 'msg_idx', None),
                     env.get('C_TRANSCRIPT_PATH'), env.get('CLAUDECODE'))
    if not any(value is not None and value != '' for value in agent_signals):
        user = env.get('USER') or pwd.getpwuid(os.getuid()).pw_name
        if not isinstance(user, str) or not user or any(ord(char) < 32 or ord(char) == 127 for char in user):
            raise ValueError('USER must be a nonempty single-line identity')
        return AgentContext(None, 'human:' + user, harness='human',
                            source='USER' if env.get('USER') else 'operating-system account', user=user)
    if not session_id:
        raise ValueError("no caller session ID; supply --session-id or C_SESSION_ID")
    if agent:
        context = AgentContext(session_id, agent, harness, model, effort, source="explicit/environment")
    else:
        observed_at = None
        coordinator = False
        source = "explicit/environment"
        if not model or not effort:
            if not harness:
                raise ValueError("no caller harness; supply --agent or C_HARNESS/--harness")
            record, path = session_record(harness, session_id, env, agent_id)
            model = model or record["model"]
            effort = effort or record["effort"]
            observed_at = record["observed_at"]
            source = str(path)
            coordinator = record["coordinator"]
        if not model or not effort:
            raise ValueError("session record lacks model/effort; supply --agent or --model and --effort")
        context = AgentContext(session_id, signature(str(model), str(effort)), harness, model, effort,
                               observed_at, source)
        context.coordinator = coordinator
    context.agent_id = agent_id
    if harness == "claude-code" and agent_id:
        # Keep subagent clock ownership distinct from its parent session.
        context.session_id = f"{session_id}/agent:{agent_id}"
    for value in (context.session_id, context.agent, context.model, context.effort):
        if value is not None and (not isinstance(value, str) or "\n" in value or "\r" in value):
            raise ValueError("provenance fields must be single-line strings")
    return context


def claude_hook(data: dict) -> dict | None:
    """Inject per-call identity into Bash, including Claude's subagent ID."""
    if data.get("hook_event_name") != "PreToolUse" or data.get("tool_name") != "Bash":
        return None
    tool = data.get("tool_input", {})
    command = tool.get("command")
    if not isinstance(command, str) or not data.get("session_id"):
        return None
    agent_id = data.get("agent_id") or ""
    transcript = data.get("transcript_path")
    if transcript and agent_id and Path(transcript).stem == data["session_id"]:
        transcript = str(Path(transcript).with_suffix("") / "subagents" / f"agent-{agent_id}.jsonl")
    values = {"C_HARNESS": "claude-code", "C_SESSION_ID": data["session_id"],
              "C_AGENT_ID": agent_id, "C_TRANSCRIPT_PATH": transcript or "",
              "C_EFFORT": (data.get("effort") or {}).get("level") or ""}
    prefix = "unset CODEX_SESSION_ID CODEX_THREAD_ID\nexport " + " ".join(f"{key}={shlex.quote(value)}" for key, value in values.items())
    return {"hookSpecificOutput": {"hookEventName": "PreToolUse",
                                  "updatedInput": {**tool, "command": prefix + "\n" + command}}}


def apply(args) -> AgentContext:
    context = resolve(args)
    # Reuse the clock ownership property without inventing an agent session.
    args.session_id = context.session_id if context.user is None else 'human:' + context.user
    args.user = context.user
    args.agent = context.agent
    args.model = context.model
    args.effort = context.effort
    return context
