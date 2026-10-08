#!/usr/bin/env python3
"""Read project-local Org C cards and lane status symlinks."""

from __future__ import annotations

from types import SimpleNamespace
from contextlib import contextmanager, redirect_stdout
from datetime import datetime
import fcntl
import json
import io
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import uuid
from org_edit import TERMINAL_STATES

from card_locations import notes_root, project, discover
from card_display import display_text, display_streams

try:
    import click
except ModuleNotFoundError as exc:
    if exc.name != "click":
        raise
    raise SystemExit(display_text(
        "c: Click is missing from this Python environment.\n"
        "For source work: nix develop path:" + str(Path(__file__).resolve().parents[1]) +
        "\nThen run python3 bin/cards.py, or install requirements.txt in your Python environment."
    )) from None


CARD_RE = re.compile(r"C[0-9]+$")
NUMBER_RE = re.compile(r"[0-9]+$")
HEAD_RE = re.compile(r"^\* (TODO|NEXT|STARTED|WAITING|DONE|CANCELLED) (C[0-9]+) [—-] (.+)$", re.M)
PROP_RE = re.compile(r"^:([A-Z_]+):[ \t]*(.*)$", re.M)
ID_RE = re.compile(r"\bC[0-9]+\b")
ORG_HEADING_RE = re.compile(r"^\*+ [^\n]+$", re.M)
META_HEADING_RE = re.compile(r"^\* (?:COMMENT )?meta[ \t]*$", re.M)
RICH_LIMIT = 2000


def meta_span(text: str) -> tuple[int, int]:
    """Locate a top-level metadata subtree in either supported layout."""
    match = META_HEADING_RE.search(text)
    if match is None:
        raise ValueError("missing * COMMENT meta or * meta")
    following = re.search(r"^\* ", text[match.end():], re.M)
    return match.start(), match.end() + following.start() if following else len(text)


def meta_properties(text: str) -> dict[str, str]:
    start, end = meta_span(text)
    section = text[start:end]
    drawer = re.search(r"^:PROPERTIES:\n(.*?)^:END:$", section, re.M | re.S)
    if drawer is None:
        raise ValueError("metadata heading has no properties")
    return dict(PROP_RE.findall(drawer.group(1)))


def normalize_card_id(value: str) -> str:
    task_id = f"C{value}" if NUMBER_RE.fullmatch(value) else value.upper()
    if not CARD_RE.fullmatch(task_id):
        raise ValueError(f"invalid card ID: {value}")
    return task_id


def heading_ids(path: Path, text: str | None = None) -> list[str]:
    from org_edit import Document
    document = Document(path.read_text() if text is None else text)
    entries = document.entries()
    if not entries:
        raise ValueError(f"no Org headings: {path}")
    ids = []
    for entry in entries:
        props = document.properties(entry)
        if not props.get("ID") or not props.get("ADDED"):
            raise ValueError(f"heading lacks ID or ADDED: {path}: {entry.title}; run c stamp {path}")
        ids.append(props["ID"])
    return ids


def root_from(path: Path) -> Path:
    return discover(path)


def lane_from(root: Path, name: str | None) -> tuple[str, Path]:
    notes = notes_root(root)
    if name:
        lane = notes / name
        if not (lane / "index.org").is_file():
            raise ValueError(f"no lane entry: {lane / 'index.org'}")
        return name, lane
    lanes = [p for p in notes.iterdir() if p.is_dir() and (p / "index.org").is_file() and (p / "active").is_dir() and (p / "next").is_dir()]
    if len(lanes) != 1:
        raise ValueError("select a lane with --lane")
    return lanes[0].name, lanes[0]


def lane_names(root: Path) -> list[str]:
    notes = notes_root(root)
    return sorted(p.name for p in notes.iterdir() if p.is_dir() and
                  (p / "index.org").is_file() and (p / "active").is_dir() and (p / "next").is_dir())


def card(path: Path, text: str | None = None) -> dict[str, str]:
    text = path.read_text() if text is None else text
    heading_ids(path, text)
    try:
        props = meta_properties(text)
    except ValueError as exc:
        raise ValueError(f"{path}: {exc}; restore the COMMENT meta heading and its PROPERTIES drawer") from None
    task_id = path.parent.name
    if props.get("CARD_ID") != task_id or not props.get("LANE"):
        raise ValueError(f"bad card properties: {path}; set metadata CARD_ID to {task_id} and LANE to its owning lane")
    if state := props.get("TODO_STATE"):
        if state not in ("TODO", "NEXT", "STARTED", "WAITING", "DONE", "CANCELLED"):
            raise ValueError(f"bad card TODO_STATE: {path}: {state}; expected TODO, NEXT, STARTED, WAITING, DONE or CANCELLED")
        title_match = re.search(r"^#\+title:[ \t]*(.+)$", text, re.M | re.I)
        context = re.search(r"^\* Context[ \t]*$", text, re.M)
        if title_match is None or context is None or not props.get("ID"):
            raise ValueError(f"card needs a title, Context and metadata ID: {path}")
        title = re.sub(rf"^{re.escape(task_id)}\s*[—-]\s*", "", title_match.group(1))
        tail = text[context.end():].split("\n* ", 1)[0]
        org_id = props["ID"]
        created = props.get("ADDED")
    else:
        # Historical card layouts remain readable while each project migrates.
        match = HEAD_RE.search(text)
        if match is None or match.group(2) != task_id:
            raise ValueError(f"bad card heading: {path}")
        state, _, title = match.groups()
        tail = text[match.end():].split("\n** ", 1)[0]
        heading_props = dict(PROP_RE.findall(tail.split(":END:", 1)[0]))
        if not heading_props.get("ID"):
            raise ValueError(f"missing heading ID: {path}")
        org_id = heading_props["ID"]
        created = heading_props.get("ADDED")
    tail = re.sub(r"\A\s*:PROPERTIES:.*?:END:\s*", "", tail, flags=re.S)
    tail = re.sub(r"^:(?:CLOCK|LOGBOOK):\n.*?^:END:\n?", "", tail, flags=re.M | re.S)
    summary = " ".join(line.strip() for line in tail.splitlines() if line.strip())
    from card_scheduling import tokens, waiting_reason
    from org_edit import read_filetags
    try:
        tags = read_filetags(text)
    except ValueError as exc:
        raise ValueError(f'{path}: {exc}') from None
    priority = props.get('CARD_PRIORITY', 'B')
    if priority not in ('A', 'B', 'C'):
        raise ValueError(f'{task_id}: CARD_PRIORITY must be A, B or C')
    return {"id": task_id, "org_id": org_id, "todo": state, "title": title, "summary": summary, "lane": props["LANE"], "mode": props.get("MODE", ""), "path": str(path), "created": created, "tags": tags,
            'priority': priority, 'deps': tokens(props.get('DEPENDS_ON', ''), task_id, 'DEPENDS_ON'),
            'groups': tokens(props.get('GROUPS', ''), task_id, 'GROUPS'),
            'waiting_reason': waiting_reason(text, org_id) if state == 'WAITING' else None}


def cards(root: Path) -> dict[str, dict[str, str]]:
    from card_scheduling import read_graph
    return read_graph(root, _cards)


def _cards(root: Path) -> dict[str, dict[str, str]]:
    result = {}
    for directory in (notes_root(root)).iterdir():
        if directory.is_dir() and CARD_RE.fullmatch(directory.name):
            index = directory / "index.org"
            if not index.is_file():
                # Markdown demonstration cards are outside the live Org queue.
                if any(directory.glob("index--*.md")):
                    continue
                raise ValueError(f"missing card: {index}")
            result[directory.name] = card(index)
    return result


def links(lane: Path) -> dict[str, str]:
    result = {}
    for state in ("active", "next"):
        for link in (lane / state).iterdir():
            if link.name == ".gitignore" and link.is_file() and not link.is_symlink():
                continue
            if not CARD_RE.fullmatch(link.name) or not link.is_symlink():
                raise ValueError(f"unexpected status entry: {link}; status directories allow only C-ID symlinks and .gitignore; relocate other entries")
            if link.name in result:
                raise ValueError(f"duplicate status link: {lane / 'active' / link.name} and {lane / 'next' / link.name}; retain only the link matching card TODO_STATE")
            if link.resolve() != (lane.parent / link.name).resolve():
                raise ValueError(f"wrong status target: {link} -> {os.readlink(link)}; expected {lane.parent / link.name}")
            result[link.name] = state
    return result


@contextmanager
def lane_lock(lane: Path):
    """Serialize card edits that also change lane symlinks or log files."""
    from card_store import lane_paths
    lockfile, _ = lane_paths(lane)
    with lockfile.open('a') as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        yield


def sequence_document(lane: Path, *, strict=True) -> tuple[list[str], list[tuple[int, str, str]]]:
    """Read visible sequence structure and locate real top-level card rows."""
    from card_packet import sections
    path = lane / "sequence.org"
    if not path.is_file():
        return [], []
    lines = []
    hidden_level = None
    for section in sections(path.read_text()):
        if hidden_level is not None and section.level > hidden_level:
            continue
        hidden_level = section.level if section.title == 'meta' or section.title.startswith('COMMENT ') else None
        if hidden_level is not None:
            continue
        if section.title:
            lines.append('*' * section.level + ' ' + section.title)
        lines.extend(section.body)
    lines = '\n'.join(lines).strip('\n').splitlines()
    entries = []
    block = None
    for index, line in enumerate(lines):
        if block:
            if re.match(r'^\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                block = None
            continue
        begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
        if begin:
            block = begin[1]
            continue
        if line.startswith('- '):
            match = ID_RE.search(line)
            if match:
                entries.append((index, match.group(), line[2:]))
    if strict and len(entries) != len({task_id for _, task_id, _ in entries}):
        raise ValueError(f"duplicate C ID in sequence: {path}; keep one sequence entry per card")
    return lines, entries


def sequence_entries(lane: Path) -> list[tuple[str, str]]:
    return [(task_id, body) for _, task_id, body in sequence_document(lane)[1]]


def sequence(lane: Path, all_cards: dict | None = None) -> list[str]:
    """Sequenced IDs; with all_cards, parked cards are left out of the eligible queue."""
    return [task_id for task_id, _ in sequence_entries(lane)
            if not (all_cards and task_id in all_cards and is_parked(all_cards[task_id]))]


def check(root: Path, lane_name: str, lane: Path, all_cards: dict[str, dict[str, str]], states: dict[str, str], *, pending=True) -> str:
    from card_scheduling import enabled, validate_project, assert_clean
    if pending:
        assert_clean(root)
    validate_project(root, all_cards)
    from card_store import assert_clean
    if pending and project(root).mode == 'shared':
        assert_clean(lane)
    locations = {}
    required = ('index.org', 'archive-log.org') if enabled(root, lane_name) else ('index.org', 'sequence.org', 'archive-log.org')
    for path in [*(lane / name for name in required),
                 *(Path(data["path"]) for data in all_cards.values())]:
        for org_id in heading_ids(path):
            if org_id in locations:
                raise ValueError(f"duplicate Org heading ID {org_id}: {locations[org_id]} and {path}; "
                                 "give the duplicated heading a fresh unique ID and update links to it")
            locations[org_id] = path
    from card_coordination import ownership, snapshot
    snapshot(root)  # Validate shared reservation/ownership schema too.
    owner = ownership(root)
    for task_id, data in all_cards.items():
        if owner and project(root).mode != 'shared' and task_id == owner['card']:
            continue
        if data["lane"] != lane_name:
            continue
        linked = task_id in states
        if data["todo"] not in TERMINAL_STATES and not linked:
            raise ValueError(f"open card has no status link: {task_id}; create {lane / ('active' if data['todo'] == 'STARTED' else 'next') / task_id} -> {Path(data['path']).parent} to match {data['todo']}")
        if data["todo"] in TERMINAL_STATES and linked:
            raise ValueError(f"closed card has status link: {task_id}; remove {lane / states[task_id] / task_id} because TODO_STATE is {data['todo']}")
        if linked and data["todo"] == "STARTED" and states[task_id] != "active":
            raise ValueError(f"STARTED card is not in active/: {task_id}; move {lane / states[task_id] / task_id} to {lane / 'active' / task_id}")
        if linked and data["todo"] in ("TODO", "NEXT", "WAITING") and states[task_id] != "next":
            raise ValueError(f"TODO/NEXT/WAITING card is not in next: {task_id}; move {lane / states[task_id] / task_id} to {lane / 'next' / task_id}")
    for task_id in states:
        if task_id not in all_cards or all_cards[task_id]["lane"] != lane_name:
            raise ValueError(f"status link has no lane card: {task_id}; inspect {lane / states[task_id] / task_id} and the card metadata LANE; remove or relocate the stray link")
    sequenced = [] if enabled(root, lane_name) else sequence(lane)
    for task_id in sequenced:
        if owner and project(root).mode != 'shared' and task_id == owner['card']:
            continue
        if states.get(task_id) != "next":
            raise ValueError(f"sequenced card is not in next/: {task_id}; remove its entry from {lane / 'sequence.org'} or restore its next/ link if the card is TODO/NEXT/WAITING")
    count = sum(data["lane"] == lane_name for data in all_cards.values())
    todo_count = sum(data['lane'] == lane_name and data['todo'] == 'TODO' for data in all_cards.values())
    waiting_count = sum(data['lane'] == lane_name and data['todo'] == 'WAITING' for data in all_cards.values())
    return f"PASS {lane_name}: {count} cards, {sum(s == 'active' for s in states.values())} started, {todo_count} todo, {waiting_count} waiting, {len(sequenced)} sequenced"


def edit_card(data: dict[str, str], action: str, args: SimpleNamespace, todo: str = "") -> None:
    from org_edit import edit_heading
    edit_heading(data["path"], data["org_id"], action, args, todo, card=True)


def update_links(lane: Path, task_id: str, state: str) -> None:
    active, next_ = lane / "active" / task_id, lane / "next" / task_id
    wanted = active if state == "active" else next_ if state == "next" else None
    for link in (active, next_):
        if link == wanted:
            continue
        if link.is_symlink():
            link.unlink()
    if wanted is not None and not wanted.is_symlink():
        wanted.symlink_to(Path("..") / ".." / task_id, target_is_directory=True)


def remove_from_sequence(lane: Path, task_id: str) -> None:
    from card_scheduling import enabled_lane
    if enabled_lane(lane):
        return
    path = lane / "sequence.org"
    old = path.read_text()
    lines = old.splitlines(keepends=True)
    kept = [line for line in lines if not (line.startswith("- ") and ID_RE.search(line) and ID_RE.search(line).group() == task_id)]
    if len(kept) != len(lines):
        from card_store import atomic_text
        atomic_text(path, "".join(kept))


def card_link_target(lane: Path, task_id: str) -> str:
    """Card index targets stay live, including newly created cards."""
    return f"file:../{task_id}/index.org"


def append_archive(lane: Path, task_id: str, note: str) -> None:
    path = lane / "archive-log.org"
    text = path.read_text()
    line = (f"- [{datetime.now().strftime('%Y-%m-%d %a %H:%M')}] "
            f"[[{card_link_target(lane, task_id)}][{task_id}]] — {note}\n")
    card = re.escape(task_id)
    if re.search(rf"^\s*- \[[^\n]+\] \[\[(?:file:\.\./{card}|file-rev:[0-9a-f]+:[^\]\n]*/{card})/index\.org\]",
                 text, re.M):
        return
    start, end = meta_span(text)
    if start == 0:
        # Metadata precedes the archive body; append within the body's last heading.
        if end == len(text):
            raise ValueError(f"archive has no body heading: {path}")
        from card_store import atomic_text
        atomic_text(path, text.rstrip("\n") + "\n" + line)
    else:
        from card_store import atomic_text
        atomic_text(path, text[:start].rstrip("\n") + "\n" + line + text[start:])


def allocate(root: Path, lane_name: str, count: int, purpose: str) -> dict:
    from card_coordination import primary_only, snapshot, reserve
    primary_only(root)
    if snapshot(root) is not None:
        return reserve(root, count, lane_name, purpose)
    from card_allocator import reserve_block
    location = project(root)
    if location.mode == 'shared':
        raise ValueError('shared notes coordination not initialized; commit the notes allocation ledger, then run c worktree init in primary')
    ledger = location.notes / 'codex-task-id-allocations.json'
    repo = location.notes_repo
    if not ledger.is_file() or repo is None:
        raise ValueError('project has no C allocation ledger or Git repository')
    from card_coordination import git
    relative = ledger.relative_to(repo[0]).as_posix()
    with (repo[2] / 'c-allocate-commit.lock').open('a') as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        if git(repo[0], 'status', '--porcelain', '--', relative).stdout.strip():
            raise ValueError('allocation ledger is dirty; commit or resolve it first')
        if git(repo[0], 'cat-file', '-e', 'HEAD:' + relative, check=False).returncode:
            raise ValueError('allocation ledger must be tracked and committed')
        reservation = reserve_block(ledger, repo[2] / 'codex-task-id-allocations.lock', count, lane_name, purpose)
        git(repo[0], 'commit', '--only', '-m', f"Reserve C{reservation['first']}" +
            (f"-C{reservation['last']}" if count > 1 else '') + f' for {lane_name}', '--', relative)
        return reservation


def create_card(root: Path, lane_name: str, task_id: str, title: str,
                origin: str, agent: str, session_id: str, priority=None, user=None) -> Path:
    fields = (title, origin, agent, session_id) + ((user,) if user is not None else ())
    if any("\n" in field or "\r" in field for field in fields):
        raise ValueError("card fields must be one line")
    folder = notes_root(root) / task_id
    folder.mkdir()
    path = folder / "index.org"
    priority_line = ':CARD_PRIORITY: ' + priority + '\n' if priority else ''
    caller_line = ':USER: ' + user + '\n' if user is not None else ':SESSION_ID: ' + session_id + '\n'
    path.write_text(f"""* COMMENT meta
:PROPERTIES:
:CARD_ID:  {task_id}
:LANE:     {lane_name}
:TODO_STATE: TODO
{priority_line}:MODE:     CONTRACT
:ORIGIN:   {origin}
:CREATED_BY: {agent}
{caller_line}:END:
#+title: {task_id} — {title}
#+date: {datetime.now().strftime('%Y-%m-%d')}
#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED

* Context

{title}

* Scope and gate

Define allowed paths and acceptance evidence before implementation.

* TODO {title}

Refine this headline into a short, concrete outcome or unit of work before
dispatch. Put dependencies in Context and detailed steps and the stopping
condition in this task body.

Keep task notes under the relevant TODO heading. Add reports and pinned
=file-rev:= links here as work proceeds.
""")
    from org_edit import stamp
    stamp(path)
    update_links(notes_root(root) / lane_name, task_id, "next")
    return path


def expand_card_ids(values: list[str]) -> list[str]:
    result = set()
    for value in values:
        match = re.fullmatch(r"[Cc]?(\d+)-[Cc]?(\d+)", value)
        if match:
            first, last = map(int, match.groups())
            if last < first or last - first > 1000:
                raise ValueError("card range must ascend and contain at most 1001 cards")
            result.update(f"C{number}" for number in range(first, last + 1))
        else:
            result.add(normalize_card_id(value))
    return sorted(result, key=lambda value: int(value[1:]))


def compact_card_ids(task_ids: list[str]) -> str:
    numbers = sorted({int(value[1:]) for value in task_ids})
    runs = []
    for number in numbers:
        if runs and number == runs[-1][1] + 1:
            runs[-1] = runs[-1][0], number
        else:
            runs.append((number, number))
    return ",".join(f"C{first}" + (f"-{last}" if last != first else "")
                    for first, last in runs)


def clock_window_title(task_ids: list[str]) -> str | None:
    title = compact_card_ids(task_ids)
    if len(title) > 10:
        title = f"C{min(int(value[1:]) for value in task_ids)}+{len(set(task_ids)) - 1}"
    return title if len(title) <= 10 else None


def update_clock_window(root: Path, context) -> None:
    """Rename only the coordinator's eligible window; tmux is optional."""
    pane = os.environ.get("TMUX_PANE")
    if not context.coordinator or not pane or not os.environ.get("TMUX"):
        return
    def tmux(*args):
        return subprocess.run(["tmux", *args], text=True, capture_output=True, timeout=2)
    try:
        shown = tmux("display-message", "-t", pane, "-p", "#{window_name}")
        if shown.returncode:
            return
        name = shown.stdout.strip()
        if name not in ("claude", "codex") and not re.fullmatch(
                r"C\d+(?:-\d+|\+\d+)?(?:,C\d+(?:-\d+)?)*", name):
            return
        active = []
        for path in (notes_root(root)).glob("C*/index.org"):
            if meta_properties(path.read_text()).get("CLOCK_SESSION_ID") == context.session_id:
                active.append(path.parent.name)
        original = tmux("show-options", "-w", "-t", pane, "-v", "@c-clock-original-name")
        saved = original.stdout.strip() if original.returncode == 0 else ""
        if active:
            title = clock_window_title(active)
            if title is None:
                return
            if name in ("claude", "codex"):
                tmux("set-option", "-w", "-t", pane, "@c-clock-original-name", name)
            if title != name:
                tmux("rename-window", "-t", pane, title)
        elif saved in ("claude", "codex"):
            tmux("rename-window", "-t", pane, saved)
            tmux("set-option", "-wu", "-t", pane, "@c-clock-original-name")
    except (OSError, subprocess.TimeoutExpired):
        # A successful Org clock must not fail because tmux disappeared.
        return


def clock_many(root: Path, all_cards: dict, args: SimpleNamespace, context) -> None:
    task_ids = expand_card_ids(args.card_id)
    if args.note and ("\n" in args.note or "\r" in args.note):
        raise ValueError("--note must be one line")
    for task_id in task_ids:
        if task_id not in all_cards:
            raise ValueError(f"unknown card: {task_id}")
        if args.lane and all_cards[task_id]["lane"] != args.lane:
            raise ValueError(f"{task_id} belongs to {all_cards[task_id]['lane']}")
        if all_cards[task_id]["todo"] in TERMINAL_STATES:
            raise ValueError("cannot clock a closed card")
        if args.command == 'clock-in':
            from card_scheduling import ensure_start, enabled
            if enabled(root, all_cards[task_id]['lane']) or all_cards[task_id]['deps'] or all_cards[task_id]['groups']:
                ensure_start(all_cards, task_id)
        owner = meta_properties(Path(all_cards[task_id]["path"]).read_text()).get("CLOCK_SESSION_ID")
        if owner and owner != args.session_id:
            raise ValueError(f"{task_id} clock belongs to another session")
    lanes = sorted({all_cards[task_id]["lane"] for task_id in task_ids})
    for name in lanes:
        lane_name, lane = lane_from(root, name)
        with lane_lock(lane):
            for task_id in task_ids:
                if all_cards[task_id]["lane"] != name:
                    continue
                data = card(Path(all_cards[task_id]["path"]))
                if data["todo"] in TERMINAL_STATES:
                    raise ValueError("cannot clock a closed card")
                owner = meta_properties(Path(data["path"]).read_text()).get("CLOCK_SESSION_ID")
                if owner and owner != args.session_id:
                    raise ValueError(f"{task_id} clock belongs to another session")
                # Repeating the same clock command is harmless.
                if (args.command == "clock-in") == bool(owner):
                    continue
                edit_card(data, args.command, args)
            receipt = check(root, lane_name, lane, cards(root), links(lane), pending=False)
            if args.verbose:
                print("* Check :: " + receipt)
    update_clock_window(root, context)
    print(f"- {compact_card_ids(task_ids)} {args.command}")



def card_label(data: dict, pretty: bool = False) -> str:
    return f"[[file:{data['path']}][{data['id']}]]" if pretty else data["id"]


def sequence_view(root: Path, lane: Path, all_cards: dict, pretty: bool = False, limit: int | None = None, section_id: str | None = None) -> str:
    """Render the authored outline and context around the selected card rows."""
    from card_packet import LINK, plain_links
    from org_edit import headings
    path = lane / 'sequence.org'
    if not path.is_file():
        return ''
    from card_scheduling import enabled_lane
    lines, entries = sequence_document(lane, strict=not enabled_lane(lane))
    if not entries and not any(line.strip() and not re.match(r'^\*+ ', line) for line in lines):
        return ''
    skip = set()
    unparked = []
    for entry in entries:
        index, cid, _ = entry
        if cid in all_cards and is_parked(all_cards[cid]):
            skip.add(index)
            follow = index + 1
            while follow < len(lines) and lines[follow][:1] in (' ', '\t'):
                skip.add(follow)
                follow += 1
        else:
            unparked.append(entry)
    entries = unparked
    shown = entries[:limit]
    cutoff = len(lines)
    if len(shown) < len(entries):
        cutoff = entries[len(shown)][0]
        if shown:
            last_row = shown[-1][0]
            outline = headings(lines)
            parent = next((entry for entry in reversed(outline) if entry.start < last_row), None)
            if parent:
                # Keep child context of the last shown group, not an empty next group.
                cutoff = next((entry.start for entry in outline
                               if last_row < entry.start < cutoff and entry.level <= parent.level), cutoff)
    row_ids = {index: (position, cid) for position, (index, cid, _) in enumerate(shown, 1)}
    label = f'[[file:{path}][sequence.org]]'
    rows = [f'** sequenced {len(entries)} :: {label}']
    if section_id:
        rows.extend(section_properties(section_id))
    block = None
    continuation_indent = 0
    for index, line in enumerate(lines[:cutoff]):
        if index in skip:
            continue
        if block:
            rows.append(line)
            if re.match(r'^\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                block = None
            continue
        begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
        if begin:
            block = begin[1]
            rows.append(line)
            continue
        task_id = row_ids.get(index, (None, None))[1]
        def link(match):
            destination, title = match.groups()
            if not pretty:
                return plain_links(match.group())
            if task_id in all_cards and (title == task_id or (ID_RE.search(destination)
                                                and ID_RE.search(destination).group() == task_id)):
                return f"[[file:{all_cards[task_id]['path']}][{title or task_id}]]"
            if destination.startswith('file:'):
                filename, sep, jump = destination[5:].partition('::')
                if filename:
                    target = Path(filename).expanduser()
                    if not target.is_absolute():
                        target = path.parent / target
                    destination = 'file:' + str(target.resolve()) + sep + jump
                    return '[[' + destination + ']' + ('[' + title + ']' if title is not None else '') + ']'
            return match.group()
        line = LINK.sub(link, line)
        if index in row_ids:
            position, task_id = row_ids[index]
            body = line[2:]
            if pretty and task_id in all_cards:
                body = re.sub(r'^' + re.escape(task_id) + r'\b', card_label(all_cards[task_id], True), body, count=1)
            marker = f'{position}. '
            continuation_indent = len(marker) - 2
            line = marker + body
        elif re.match(r'^\*+ ', line):
            line = '**' + line
            continuation_indent = 0
        elif line.startswith((' ', '\t')) and continuation_indent:
            line = ' ' * continuation_indent + line
        elif line:
            continuation_indent = 0
        rows.append(line)
    if len(shown) < len(entries):
        rows = '\n'.join(rows).rstrip().splitlines()
        rows.append('...')
    return '\n'.join(rows).strip('\n')


PARKED_TAG = 'parked'


def is_parked(data: dict) -> bool:
    """Parked cards keep their TODO state; open ones are reported apart from eligible work."""
    return PARKED_TAG in data.get('tags', ()) and data['todo'] in ('TODO', 'NEXT', 'WAITING')


def card_groups(all_cards: dict, name: str, lane: Path, now: datetime) -> dict:
    """Shared activity/lifecycle views for list and status."""
    states = links(lane)
    data = {cid: card for cid, card in all_cards.items() if card['lane'] == name}
    recent = {cid: is_active(card, now) for cid, card in data.items()}
    by_id = lambda cid: int(cid[1:])
    from card_scheduling import enabled_lane, annotate
    scheduled = enabled_lane(lane)
    parked_ids = {cid for cid, item in data.items() if is_parked(item)}
    sequenced = [] if scheduled else [cid for cid in sequence(lane) if states.get(cid) == 'next' and cid not in parked_ids]
    pending = sequenced + sorted((cid for cid, state in states.items()
                               if state == 'next' and cid not in sequenced), key=by_id)
    parked = {cid for cid, card in data.items() if is_parked(card)}
    result = {
        'active': sorted((cid for cid in data if recent[cid]), key=by_id),
        'next': [cid for cid in pending if data[cid]['todo'] == 'NEXT' and cid not in parked],
        'started': sorted((cid for cid in data if data[cid]['todo'] == 'STARTED'), key=by_id),
        'stale': sorted((cid for cid in data if data[cid]['todo'] == 'STARTED' and not recent[cid]), key=by_id),
        'waiting': sorted((cid for cid in data if data[cid]['todo'] == 'WAITING' and cid not in parked), key=by_id),
        'todo': [cid for cid in pending if data[cid]['todo'] == 'TODO' and cid not in parked],
        'done': sorted((cid for cid in data if data[cid]['todo'] == 'DONE'), key=by_id),
        'cancelled': sorted((cid for cid in data if data[cid]['todo'] == 'CANCELLED'), key=by_id),
    }
    if parked:
        result['parked'] = sorted(parked, key=by_id)
    if scheduled:
        annotated = annotate(all_cards)
        order = lambda cid: (data[cid]['priority'], int(cid[1:]))
        derived = {label: sorted((cid for cid in data if annotated[cid][label]), key=order)
                   for label in ('selected', 'ready', 'blocked')}
        result = {'active': result.pop('active'), **derived, **result}
        for label in ('selected', 'ready', 'blocked'):
            result[label] = [cid for cid in result[label] if cid not in parked]
        for label in result:
            result[label].sort(key=order)
    return result


def section_ids(root: Path, name: str, view: str, groups: dict) -> dict[str, str]:
    base = notes_root(root).as_uri()
    return {label: 'org:' + str(uuid.uuid5(uuid.NAMESPACE_URL, f'{base}/{name}/{view}/{label}'))
            for label, cards in groups.items() if cards}


def section_properties(org_id: str) -> list[str]:
    return [':PROPERTIES:', ':ID: ' + org_id, ':END:']


def group_counts(groups: dict, ids=None, *, omit_empty=False) -> str:
    counts = []
    for label, cards in groups.items():
        if omit_empty and not cards:
            continue
        text = f'{label}:{len(cards)}'
        counts.append(f'[[id:{ids[label]}][{text}]]' if ids and label in ids else text)
    return ' '.join(counts)


def overview_groups(groups: dict) -> dict:
    """One pending next view; lifecycle/query sets remain available as filters."""
    started = set(groups.get('started', []))
    pending = [cid for cid in groups.get('selected', groups.get('next', [])) if cid not in started]
    pending_ids = set(pending)
    if 'next' not in groups:
        groups = {'next': [], **groups}
    return {label: pending if label == 'next' else [cid for cid in ids if cid not in pending_ids]
            for label, ids in groups.items() if label not in ('selected', 'ready', 'blocked', 'active', 'stale')}


def group_rows(groups: dict, all_cards: dict, name: str, pretty: bool, limit: int, routing=None, ids=None) -> list[str]:
    from card_coordination import branch_summary
    rows = []
    for label, task_ids in groups.items():
        if not task_ids:
            continue
        rows.append(f'** {label} {len(task_ids)}')
        if ids and label in ids:
            rows.extend(section_properties(ids[label]))
        if label == 'started':
            now = datetime.now()
            active = [cid for cid in task_ids if is_active(all_cards[cid], now)]
            active_ids = set(active)
            children = {'active': active, 'stale': [cid for cid in task_ids if cid not in active_ids]}
            child_ids = ({child: 'org:' + str(uuid.uuid5(uuid.NAMESPACE_URL, ids[label] + '/' + child))
                          for child, members in children.items() if members}
                         if ids and label in ids else None)
            nested = group_rows(children, all_cards, name, pretty, limit, routing, child_ids)
            rows.extend('*' + line if line.startswith('** ') else line for line in nested)
            continue
        shown = task_ids[:limit]
        shown_ids = set(shown)
        parents = {cid: next((group for group in all_cards[cid].get('selected_by', [])
                              if label in ('next', 'active', 'stale') and group in shown_ids), None) for cid in shown}
        ordered = [(cid, None) for cid in shown if parents[cid] is None]
        ordered = [(cid, parent) for root, _ in ordered
                   for cid, parent in [(root, None)] + [(child, root) for child in shown if parents[child] == root]]
        for cid, parent in ordered:
            indent = '  ' if parent else ''
            if cid not in all_cards or all_cards[cid]['lane'] != name:
                raise ValueError(f'status link has no lane card: {cid}')
            data = all_cards[cid]
            summary = ''
            if 'scheduling' in data:
                from card_scheduling import row_summary
                summary_data = data if parent is None else dict(data,
                    selected_by=[group for group in data.get('selected_by', []) if group != parent],
                    groups=[group for group in data.get('groups', []) if group != parent])
                summary = row_summary(summary_data, all_cards, pretty)
            rows.append(indent + f"- {card_label(data, pretty)} {data['title']}" + summary)
            if cid in (routing or {}):
                item = routing[cid]
                path = item['worktree']
                destination = f'[[file:{path}][{path}]]' if pretty else path
                pending = ' (awaiting integration)' if item.get('awaiting_integration') else ''
                metrics = ' (' + branch_summary(item['branch_metrics']) + ')' if 'branch_metrics' in item else ''
                rows.append(indent + f"  - Worktree :: {item['branch']}{metrics} at {destination}{pending}")
        if len(task_ids) > limit:
            rows.append(f'- ... ({len(task_ids) - limit} more; increase --limit)')
    return rows


def worktree_status(root: Path, all_cards: dict, owner: dict, selected_lane, pretty: bool, limit: int) -> str:
    from card_coordination import repository, route_lines, route_metrics
    cid, name = owner['card'], owner['lane']
    primary = repository(root)[1]
    if selected_lane and selected_lane != name:
        raise ValueError(f'{cid} belongs to {name}; return to {primary} for another lane')
    data = all_cards.get(cid)
    if owner['phase'] != 'assigned' or (data and data['todo'] in TERMINAL_STATES):
        label = 'cancelled' if data and data['todo'] == 'CANCELLED' else 'complete'
        return (f"* {name} :: {cid} {label}/{owner['phase']}\n"
                f'- Return to primary :: {primary}; no next dispatch here')
    if data is None:
        raise ValueError(f'assigned card {cid} is missing; return to {primary}')
    label = {'NEXT': 'next', 'STARTED': 'started', 'TODO': 'todo', 'WAITING': 'waiting'}[data['todo']]
    groups = {label: [cid]}
    for view in ('selected', 'ready', 'blocked'):
        if data.get(view):
            groups[view] = [cid]
    if label == 'started':
        groups['active' if is_active(data, datetime.now()) else 'stale'] = [cid]
    groups = overview_groups(groups)
    groups = {label: ids for label, ids in groups.items() if ids}
    routing = {cid: dict(owner, awaiting_integration=False,
                         branch_metrics=route_metrics(root, cid, owner))}
    ids = section_ids(root, name, 'status', groups) if pretty else None
    counts = ' ' + group_counts(groups, ids) if pretty else ''
    rows = [f'* {name} :: assigned:{cid}{counts}']
    rows.extend(group_rows(groups, all_cards, name, pretty, limit, routing, ids))
    rows.append('** Branch work\n- ' + cid + '\n' + '\n'.join(route_lines(root, routing[cid])))
    return '\n'.join(rows)


def status(root: Path, all_cards: dict, selected_lane: str | None = None, shortlist: bool = True, pretty: bool = False, limit: int | None = None) -> str:
    """Open work for agents; lanes uses the counts-only form."""
    output = []
    now = datetime.now()
    if limit is None:
        limit = 5
    from card_coordination import ownership
    if shortlist:
        owner = ownership(root)
        if owner:
            return worktree_status(root, all_cards, owner, selected_lane, pretty, limit)
    from card_coordination import routes, route_lines
    routing = routes(root, {cid: dict(data, active=is_active(data, now)) for cid, data in all_cards.items()})
    for name in ([selected_lane] if selected_lane else lane_names(root)):
        _, lane = lane_from(root, name)
        groups = card_groups(all_cards, name, lane, now)
        if shortlist:
            groups = overview_groups(groups)
        from card_scheduling import enabled
        scheduled = enabled(root, name)
        sequenced = 0 if scheduled else len(sequence(lane, all_cards))
        visible_groups = {label: cards for label, cards in groups.items() if label not in ('done', 'cancelled') or not shortlist}
        ids = section_ids(root, name, 'status', visible_groups) if pretty and shortlist else {}
        sequence_path = lane / 'sequence.org'
        if pretty and shortlist and sequence_path.is_file() and not scheduled:
            ids.update(section_ids(root, name, 'status', {'sequenced': [sequence_path]}))
        counts = group_counts(visible_groups, ids, omit_empty=shortlist)
        sequence_count = f'sequenced:{sequenced}'
        if 'sequenced' in ids:
            sequence_count = f"[[id:{ids['sequenced']}][{sequence_count}]]"
        rows = [f'* {name} ::' + (' ' + counts if counts else '') +
                (' ' + sequence_count if not scheduled and (sequenced or not shortlist) else '')]
        if shortlist:
            rows.extend(group_rows({'started': groups.get('started', [])}, all_cards, name, pretty, limit, routing, ids))
            path = lane / 'sequence.org'
            if path.is_file():
                label = f'[[file:{path}][sequence.org]]'
                rows.append(f'** Context :: {label} (preserved sequence)' if scheduled else f'** sequenced {sequenced} :: {label}')
                if 'sequenced' in ids:
                    rows.extend(section_properties(ids['sequenced']))
                view = sequence_view(root, lane, all_cards, pretty, limit=limit)
                rows.extend(view.splitlines()[1:])
            rows.extend(group_rows({key: ids for key, ids in groups.items() if key not in ('active', 'started', 'done', 'cancelled')},
                                   all_cards, name, pretty, limit, routing, ids))
        output.append('\n'.join(rows))
    visible = [(cid, item) for cid, item in routing.items()
               if not selected_lane or item.get('lane', all_cards.get(cid, {}).get('lane')) == selected_lane]
    if visible:
        output.append('** Branch work\n' + '\n'.join('- ' + cid + '\n' + '\n'.join(route_lines(root, item)) for cid, item in visible))
    return '\n\n'.join(output)


def is_active(data: dict, now: datetime) -> bool:
    from card_activity import card_activity
    return data['todo'] == 'STARTED' and card_activity(Path(data['path'])).active(now)


def lifecycle(data: dict, states: dict) -> str:
    from card_coordination import repository
    repo = repository(Path(data['path']).parent)
    if repo and repo[0] != repo[1]:
        return {'NEXT': 'next', 'STARTED': 'started', 'DONE': 'done', 'CANCELLED': 'cancelled', 'WAITING': 'waiting', 'TODO': 'todo'}[data['todo']]
    state = states.get(data['id'], data['todo'].lower() if data['todo'] in TERMINAL_STATES else 'unlinked')
    if state == 'next':
        return data['todo'].lower()
    return 'started' if state == 'active' else state


def stale_report(root: Path, all_cards: dict, selected_lane: str | None,
                 pretty: bool, limit: int, now: datetime | None = None,
                 counts: dict[str, int] | None = None) -> str:
    from card_activity import card_activity, inactivity_age, creation_date
    now = now or datetime.now()
    output = []
    for name in ([selected_lane] if selected_lane else lane_names(root)):
        lane_from(root, name)
        selected = []
        for data in all_cards.values():
            if data['lane'] != name or data['todo'] != 'STARTED':
                continue
            work = card_activity(Path(data['path']))
            if not work.active(now):
                selected.append((work.last_work, data))
        # Known ages sort oldest first; missing evidence is explicit and last.
        selected.sort(key=lambda item: (item[0] is None, item[0] or datetime.max,
                                        int(item[1]['id'][1:])))
        if counts is not None:
            counts[name] = len(selected)
        rows = [f'* {name} :: stale:{len(selected)}']
        for last_work, data in selected[:limit]:
            when = last_work.strftime('<%Y-%m-%d %a %H:%M>') if last_work else 'unknown'
            rows.append(f"- {card_label(data, pretty)} {data['title']}\n"
                        f"  - Last work :: {when}\n"
                        f"  - Created :: {creation_date(data.get('created'))}\n"
                        f"  - Inactive :: {inactivity_age(last_work, now)}")
        if len(selected) > limit:
            rows.append(f'** omitted\n- {len(selected) - limit} cards; increase --limit')
        output.append('\n'.join(rows))
    return '\n\n'.join(output)


def viewer_binary() -> str:
    binary = shutil.which("ov")
    if not binary:
        raise ValueError("ov unavailable; install org-view")
    return binary


@contextmanager
def viewer_source_context(documents):
    """Keep one live original's version-1 sidecar alive for the viewer process."""
    if len(documents) != 1:
        yield []
        return
    document, revision = next(iter(documents))
    if revision is not None:
        yield []
        return
    with tempfile.TemporaryDirectory(prefix='c-source-context-') as directory:
        sidecar = Path(directory) / 'context.json'
        sidecar.write_text(json.dumps({'version': 1, 'document': str(document.resolve())}))
        yield ['--source-context', str(sidecar)]


def print_pretty(command, text, *, check=False):
    """Capture static pretty output and remove only the empty banner padding."""
    options = {'stdout': subprocess.PIPE, 'text': True, 'check': check}
    if sys.stdout.isatty():
        options['env'] = dict(os.environ, CLICOLOR_FORCE='1')
    result = subprocess.run(command, input=display_text(text), **options)
    if isinstance(result.stdout, str):
        leading_empty = r'\A(?:(?:[ \t]|\x1b\[[0-?]*[ -/]*[@-~])*\r?\n)+'
        print(re.sub(leading_empty, '', result.stdout), end='')
    return result


def output_for(args: SimpleNamespace, action) -> None:
    """Send human Org output through ov; plain values and JSON stay direct."""
    org_commands = {"show-brief", "peek", "status", "list", "next", "stale",
                    'priority', 'deps', 'members', "related", "go"}
    if args.command not in org_commands or scheduling_mutation(args):
        args.pretty_output = False
        action()
        return
    args.pretty_output = (getattr(args, "pretty", False) or sys.stdout.isatty()) and not args.print
    if (args.command not in org_commands or getattr(args, "json", False)
            or args.print or not args.pretty_output):
        action()
        return
    binary = None if args.command in ("stale", "members") else viewer_binary()
    output = io.StringIO()
    args.source_documents = set()
    with redirect_stdout(output):
        action()
    if not output.getvalue():
        return
    if args.command == "members" and getattr(args, "members_count", 2) <= 1:
        args.pretty_output = False
        print(output.getvalue(), end="")
        return
    if args.command == "stale" and hasattr(args, "stale_counts") and not sum(args.stale_counts.values()):
        args.pretty_output = False
        print(output.getvalue(), end="")
        return
    binary = binary or viewer_binary()
    root = root_from((args.root or Path.cwd()).resolve())
    viewer_cwd = root
    if args.command == "show-brief":
        task_ids = expand_card_ids(args.card_id)
        if len(task_ids) == 1:
            viewer_cwd = notes_root(root) / task_ids[0]
    command = [binary, "-", "--cwd", str(viewer_cwd)]
    if getattr(args, "pretty", False) or (args.command == "members" and sys.stdout.isatty()):
        command.extend(["--name", "", "--pretty"])
    else:
        command.extend(["--name", f"*c {args.command}*"])
    with viewer_source_context(args.source_documents) as context:
        if "--pretty" in command:
            result = print_pretty(command + context, output.getvalue())
        else:
            result = subprocess.run(command + context, input=display_text(output.getvalue()), text=True)
    if result.returncode:
        raise SystemExit(result.returncode)


def main() -> None:
    argv = sys.argv[1:]
    first = 0
    while first < len(argv):
        if argv[first] in ("--root", "--lane", "--notes-dir"):
            first += 2
        elif argv[first] in ("--print", "--plain", "--pretty"):
            first += 1
        elif argv[first].startswith(("--root=", "--lane=", "--notes-dir=")):
            first += 1
        else:
            break
    if first == len(argv):
        argv.insert(first, "list")
    elif argv[first] in ("--state", "--limit") or argv[first].startswith(("--state=", "--limit=")):
        argv.insert(first, "list")
    elif CARD_RE.fullmatch(argv[first].upper()) or NUMBER_RE.fullmatch(argv[first]):
        if first + 1 < len(argv) and argv[first + 1] in ('priority', 'deps', 'groups', 'members'):
            argv[first:first + 2] = [argv[first + 1], argv[first]]
        else:
            argv.insert(first, "show-brief")
    from cards_cli import build_cli
    build_cli(run_command).main(args=argv, prog_name="c", standalone_mode=False)


def run_command(args: SimpleNamespace) -> None:
    from card_locations import using
    args.caller_directory = Path.cwd()
    if args.command == 'agent' or (args.command in ('stamp', 'todo') and args.root is None and not any((p / 'AGENTS.md').is_file() for p in (Path.cwd(), *Path.cwd().parents))):
        return run_resolved_command(args)
    root = discover(args.root or Path.cwd(), explicit=args.root is not None, notes_dir=getattr(args, 'notes_dir', None))
    location = project(root, getattr(args, 'notes_dir', None))
    args.explicit_root = args.root is not None
    args.root = root
    with using(location):
        from card_store import mutation_lock
        mutations = ('new', 'allocate', 'set', 'park', 'unpark', 'clock-in', 'clock-out', 'todo', 'stamp', 'repair')
        mutating = args.command in mutations or (args.command == 'worktree' and args.action != 'list') or scheduling_mutation(args)
        if mutating:
            location.mutation_ready()
        with mutation_lock(location, mutating):
            if mutating:
                location.verify_binding()
            return run_resolved_command(args)


def scheduling_mutation(args):
    return ((args.command == 'priority' and args.value is not None) or
            (args.command in ('deps', 'groups') and args.action is not None) or
            (args.command == 'migrate-scheduling' and (args.apply or args.recover)))


def dispatch_coherent(args):
    if args.command in ('agent', 'claude-hook') or args.root is None:
        return dispatch(args)
    from card_scheduling import lock, assert_clean
    with lock(args.root):
        if not (args.command == 'migrate-scheduling' and args.recover):
            assert_clean(args.root)
        if scheduling_mutation(args):
            from card_coordination import guard
            ids = [normalize_card_id(args.card_id)] if args.command != 'migrate-scheduling' else []
            args.worktree_owner = guard(args.root, ids, shared=args.command == 'migrate-scheduling')
        elif args.command in ('new', 'allocate', 'repair', 'set', 'park', 'unpark', 'clock-in', 'clock-out', 'todo', 'stamp'):
            from card_coordination import guard
            ids = expand_card_ids(args.card_id) if args.command in ('clock-in', 'clock-out') else [normalize_card_id(args.card_id)] if args.command in ('set', 'park', 'unpark') else []
            targets = args.files if args.command == 'stamp' else [args.file] if args.command == 'todo' else []
            targets = [args.root / path if args.explicit_root and not path.is_absolute() else path for path in targets]
            args.worktree_owner = guard(args.root, ids, targets, shared=args.command in ('new', 'allocate', 'repair'))
        return dispatch(args)


def run_resolved_command(args: SimpleNamespace) -> None:
    if args.command == 'fs':
        from card_fs import CardFilesystem
        backend = CardFilesystem(args.root)
        resources = args.resources
        if args.action == 'view':
            from card_fs_socket import launch_viewer
            raise SystemExit(launch_viewer(backend, resources, args.ov))
        if args.action == 'mount':
            if len(resources) != 1:
                raise ValueError('mount requires one existing mountpoint')
            from card_fs_fuse import mount
            return mount(backend, resources[0])
        if len(resources) != (2 if args.action == 'resolve' else 1):
            raise ValueError('read/list need one URI; resolve needs URI and target')
        result = (backend.read(resources[0], args.revision) if args.action == 'read' else
                  {'entries': backend.entries(resources[0])} if args.action == 'list' else
                  backend.resolve(*resources))
        print(json.dumps(result, ensure_ascii=False))
        return
    from card_coordination import guard
    if args.command in ('new', 'allocate', 'repair', 'worktree', 'set', 'clock-in', 'clock-out', 'todo', 'stamp'):
        if args.command != 'worktree' or args.action not in ('list', 'init'):
            root = (args.root or Path.cwd()).resolve()
            ids = expand_card_ids(args.card_id) if args.command in ('clock-in', 'clock-out') else [normalize_card_id(args.card_id)] if args.command == 'set' else []
            paths = []
            if args.command in ('todo', 'stamp'):
                paths = args.files if args.command == 'stamp' else [args.file]
                paths = [root / path if getattr(args, "explicit_root", args.root is not None) and not path.is_absolute() else path for path in paths]
            args.worktree_owner = guard(root, ids, paths, shared=args.command in ('new', 'allocate', 'repair', 'worktree'))
    if args.command == "check":
        try:
            output_for(args, lambda: dispatch_coherent(args))
        except (OSError, ValueError) as exc:
            report = f"* Check :: FAIL\n- {exc}\n"
            if isinstance(exc, FileNotFoundError):
                report += "- Restore the missing required file or directory at the path above.\n"
            report += "- Correct the reported issue and rerun c check; further issues may then be reported.\n"
            # Keep a failure receipt and exit status even if the viewer fails.
            print(report, file=sys.stderr, end="")
            if sys.stdout.isatty() and not args.print:
                try:
                    binary = viewer_binary()
                    viewer_root = (args.root or Path.cwd()).resolve()
                    result = subprocess.run([binary, "-", "--cwd", str(viewer_root),
                                             "--name", "*c check*"], input=display_text(report), text=True)
                    if result.returncode:
                        print(f"c: diagnostic viewer exited {result.returncode}; see failure above", file=sys.stderr)
                except (OSError, ValueError) as viewer_error:
                    print(f"c: diagnostic viewer unavailable: {viewer_error}", file=sys.stderr)
            raise SystemExit(1) from None
        return
    if args.command in ("list", "status", "stale", 'members') and args.limit is None:
        rich = (args.pretty or sys.stdout.isatty()) and not args.print
        args.limit = 5 if args.command == "status" else RICH_LIMIT if rich else 20
    output_for(args, lambda: dispatch_coherent(args))


def dispatch(args: SimpleNamespace) -> None:
    if args.command == "claude-hook":
        from agent_context import claude_hook
        result = claude_hook(json.load(sys.stdin))
        if result is not None:
            print(json.dumps(result))
        return
    if args.command in ("agent", "new", "set", "park", "unpark", "clock-in", "clock-out", "todo") or (scheduling_mutation(args) and not (args.command == 'migrate-scheduling' and args.recover)):
        from agent_context import apply
        context = apply(args)
        if args.command == "new" and args.origin is None:
            if context.user is None:
                raise click.UsageError("--origin is required for agent callers")
            args.origin = "User request"
        if args.command == "agent":
            print(json.dumps(context.json(), ensure_ascii=False, indent=2) if args.json else context.agent)
            return
    if args.command == 'worktree':
        from card_coordination import initialize, assign, reassign, receipt, snapshot
        root = root_from((args.root or Path.cwd()).resolve())
        if args.action == 'list':
            print(json.dumps(snapshot(root) or {'owners': {}}, indent=2))
        elif args.action == 'init':
            initialize(root)
            print('- Shared coordination initialized on _meta_c_state')
        else:
            if not args.card_id:
                raise ValueError('worktree operation requires a card ID')
            cid = normalize_card_id(args.card_id)
            if args.action in ('assign', 'reassign'):
                if not args.path:
                    raise ValueError('worktree registration requires --path')
                result = (reassign if args.action == 'reassign' else assign)(root, cid, args.path)
            else:
                result = receipt(root, cid, args.action, args.commit, getattr(args, "notes_only", False))
            print(f'- {cid}: {result["phase"]} on {result["branch"]} at {result["worktree"]}')
        return
    if args.command == 'go':
        from card_coordination import dispatch_target
        root = root_from((args.root or Path.cwd()).resolve())
        cid, message = dispatch_target(root, args.card_id, args.lane,
                                       caller=getattr(args, 'caller_directory', Path.cwd()))
        print('* Dispatch :: ' + message)
        if cid:
            from card_coordination import snapshot
            pointer = (snapshot(root) or {}).get('owners', {}).get(cid)
            packet_root = Path(pointer['worktree']) if pointer and pointer['phase'] != 'integrated' else root
            if not (notes_root(packet_root) / cid / 'index.org').is_file():
                print('- Task checkout unavailable; inspect its registered Git branch from primary')
                return
            dispatch(SimpleNamespace(command='show-brief', root=packet_root, lane=None,
                                     card_id=[cid], json=False, tokens=1500, no_links=False,
                                     pretty_output=getattr(args, 'pretty_output', False),
                                     source_documents=getattr(args, 'source_documents', None)))
        return
    if args.command == "stamp":
        from org_edit import stamp
        for file in args.files:
            path = args.root / file if getattr(args, "explicit_root", args.root is not None) and not file.is_absolute() else file
            print(f"- {path}: stamped {stamp(path, args.clock_id)} headings")
        return
    if args.command == "todo":
        from org_edit import edit_heading, normalize_id
        path = args.root / args.file if getattr(args, "explicit_root", args.root is not None) and not args.file.is_absolute() else args.file
        org_id = normalize_id(args.org_id)
        final = edit_heading(path, org_id, "set", args, args.state)
        print(f"- {org_id} {final}")
        return
    root = root_from((args.root or Path.cwd()).resolve())
    if args.command in ('priority', 'deps', 'groups', 'members', 'migrate-scheduling'):
        from card_scheduling import annotate, property_edit, member_view, migrate, enabled, detail
        if args.command == 'migrate-scheduling':
            if args.apply and args.recover:
                raise ValueError('--apply conflicts with --recover')
            name, _ = lane_from(root, args.lane)
            print(migrate(root, name, {} if args.recover else cards(root), args))
            return
        data = cards(root)
        cid = normalize_card_id(args.card_id)
        if cid not in data:
            raise ValueError(f'unknown card: {cid}')
        if args.lane and data[cid]['lane'] != args.lane:
            raise ValueError(f'{cid} belongs to {data[cid]["lane"]}')
        if args.command == 'priority' and args.value is not None:
            property_edit(root, data, cid, 'CARD_PRIORITY', args.value, args)
        elif args.command in ('deps', 'groups') and args.action is not None:
            if not args.references:
                raise ValueError('add/remove requires at least one card ID')
            targets = [normalize_card_id(value) for value in args.references]
            if len(set(targets)) != len(targets):
                raise ValueError('duplicate references in edit')
            for target in targets:
                if target not in data:
                    raise ValueError(f'unknown card: {target}')
            old = data[cid][args.command]
            values = sorted(set(old).union(targets) if args.action == 'add' else set(old).difference(targets), key=lambda value: int(value[1:]))
            property_edit(root, data, cid, 'DEPENDS_ON' if args.command == 'deps' else 'GROUPS', values, args)
        annotated = annotate(cards(root))
        item = annotated[cid]
        if args.json:
            print(json.dumps([annotated[key] for key in item['members']] if args.command == 'members' else item, indent=2))
        elif args.command == 'members':
            args.members_count = len(item['members'])
            if args.members_count <= 1:
                args.pretty_output = False
            print(member_view(annotated, cid, getattr(args, 'pretty_output', False), args.limit, args.table))
        else:
            print(f'* {cid} {args.command}\n' + detail(item, annotated))
        return
    if args.command == "peek":
        from card_packet import peek
        source = args.source.resolve() if args.source else Path.cwd() / ".c-peek"
        print(peek(root, args.targets, source, pretty=getattr(args, "pretty_output", False), tokens=getattr(args, "tokens", 1500), source_documents=getattr(args, 'source_documents', None)))
        return
    if args.command == "lanes":
        print(status(root, cards(root), shortlist=False))
        return
    if args.command == "show-full":
        binary = viewer_binary()
        task_ids = expand_card_ids(args.card_id)
        selected = []
        for task_id in task_ids:
            source = notes_root(root) / task_id / "index.org"
            if not source.is_file():
                raise ValueError(f"unknown card: {task_id}")
            data = card(source)
            if args.lane and data["lane"] != args.lane:
                raise ValueError(f"{task_id} belongs to {data['lane']}")
            selected.append(data)
        if args.pretty:
            from card_packet import pretty_full_card
            text = '\n\n'.join(pretty_full_card(data) for data in selected) + '\n'
            tty = sys.stdout.isatty()
            command = [binary, '-', '--cwd', str(root), '--name', '', '--pretty']
            documents = {(Path(data['path']).resolve(), None) for data in selected}
            with viewer_source_context(documents) as context:
                print_pretty(command + context, text, check=True)
            return
        plain = args.print or not sys.stdout.isatty()
        if not plain:
            subprocess.run([binary, *(str(data['path']) for data in selected)], check=True)
            return
        for data in selected:
            command = [binary, str(data['path']), "--plain"]
            from card_packet import plain_full_card
            result = subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True)
            print(plain_full_card(data, result.stdout, getattr(args, 'tokens', 5000)), end='\n\n')
        return
    if args.command == "show-brief":
        from card_packet import work_packet
        selected = []
        from card_scheduling import enabled, annotate, detail
        graph = None
        for task_id in expand_card_ids(args.card_id):
            source = notes_root(root) / task_id / "index.org"
            if not source.is_file():
                raise ValueError(f"unknown card: {task_id}")
            data = card(source)
            if enabled(root, data['lane']):
                if graph is None:
                    graph = annotate(cards(root))
                data = graph[task_id]
            if args.lane and data["lane"] != args.lane:
                raise ValueError(f"{task_id} belongs to {data['lane']}")
            _, lane = lane_from(root, data["lane"])
            state = lifecycle(data, links(lane))
            from card_coordination import routes
            packet_data = {**data, "state": state, "active": is_active(data, datetime.now())}
            packet_data['routing'] = routes(root, {task_id: packet_data}).get(task_id)
            if enabled(root, data['lane']):
                packet_data['scheduling'] = detail(data, graph)
            selected.append(packet_data)
        if args.json:
            print(json.dumps(selected[0] if len(selected) == 1 else selected, ensure_ascii=False, indent=2))
        else:
            print(work_packet(root, selected, expand=not args.no_links, pretty=getattr(args, "pretty_output", False), tokens=getattr(args, "tokens", 1500), source_documents=getattr(args, 'source_documents', None)))
        return
    from card_scheduling import enabled, annotate
    from card_coordination import ownership
    owner = ownership(root) if args.command in ('status', 'next') else None
    migrated = any(enabled(root, name) for name in lane_names(root))
    if owner and not migrated:
        # Legacy owned views must not parse unrelated branch-local cards.
        graph = ({owner['card']: card(notes_root(root) / owner['card'] / 'index.org')}
                 if owner['phase'] == 'assigned' else {})
    else:
        graph = cards(root)
    if migrated:
        graph = annotate(graph)
        for item in graph.values():
            if enabled(root, item['lane']):
                item['scheduling'] = True
    if args.command in ('status', 'next'):
        from card_coordination import ownership
        owner = ownership(root)
        if owner:
            all_cards = graph if owner['phase'] == 'assigned' else {}
        else:
            all_cards = graph
    else:
        all_cards = graph
    if args.command == 'stale':
        args.stale_counts = {}
        print(stale_report(root, all_cards, args.lane, getattr(args, 'pretty_output', False),
                           args.limit, counts=args.stale_counts))
        return
    if args.command in ("status", "next"):
        print(status(root, all_cards, args.lane, pretty=getattr(args, "pretty_output", False),
                     limit=getattr(args, "limit", None)))
        return
    if args.command in ("clock-in", "clock-out"):
        clock_many(root, all_cards, args, context)
        return
    if args.command == "related":
        from card_related import related
        task_id = normalize_card_id(args.card_id)
        if task_id not in all_cards:
            raise ValueError(f"unknown card: {task_id}")
        if args.lane and all_cards[task_id]["lane"] != args.lane:
            raise ValueError(f"{task_id} belongs to {all_cards[task_id]['lane']}")
        rows = related(root, task_id, args.kind)
        if args.json:
            print(json.dumps(rows, ensure_ascii=False, indent=2))
        else:
            print(f"* {task_id} :: {args.kind}:{len(rows)}")
            for row in rows:
                if args.kind == "sessions":
                    print(f"- {row['locator']} | {row['date']} | {row['project']} | {row['summary']}")
                elif args.kind == "commits":
                    print(f"- {row['sha'][:10]} | {row['date']} | {row['source']} | {row['subject']}" + (f" | {row['repository']}" if project(root).mode == 'shared' else ''))
                else:
                    from card_packet import file_target
                    target = file_target(Path(row.get('repository', str(root))) / row['path'], root)
                    label = f"[[{target}][{row['path']}]]" if target else row['path']
                    print(f"- {label} | {row['source']} | {row['via']}")
        return
    if args.command == 'route':
        cid = normalize_card_id(args.card_id)
        if cid not in all_cards:
            from card_coordination import routes, route_lines
            item = routes(root, {}).get(cid)
            if item:
                print(f'* {cid} | awaiting integration')
                print('\n'.join(route_lines(root, item)))
                return
    if args.command in ("path", "route", "set", "clock-in", "clock-out") and not args.lane:
        task_id = normalize_card_id(args.card_id)
        if task_id not in all_cards:
            raise SystemExit(f"unknown card: {task_id}")
        lane_name, lane = lane_from(root, all_cards[task_id]["lane"])
    else:
        lane_name, lane = lane_from(root, args.lane)
    states = links(lane)
    if args.command == "allocate":
        result = allocate(root, lane_name, args.count, args.purpose)
        print(f"- RESERVED C{result['first']}" + (f"-C{result['last']}" if args.count > 1 else "") + " (ledger committed)")
        return
    if args.command == "new":
        from card_scheduling import enabled
        if getattr(args, 'priority', None) is not None and not enabled(root, lane_name):
            raise ValueError('migrate scheduling before creating cards with --priority')
        result = allocate(root, lane_name, 1, args.purpose or args.title)
        task_id = f"C{result['first']}"
        path = create_card(root, lane_name, task_id, args.title, args.origin, args.agent, args.session_id,
                           getattr(args, 'priority', None), getattr(args, 'user', None))
        print(f"- {task_id} created")
        return
    if args.command == 'repair':
        from card_coordination import primary_only
        from card_store import recover
        primary_only(root)
        if project(root).mode != 'shared':
            raise ValueError('repair applies to shared notes lane journals')
        print('- Shared lane ' + ('restored' if recover(lane) else 'has no pending journal'))
        return
    if args.command == "check":
        print("* Check :: " + check(root, lane_name, lane, all_cards, states))
        return
    if args.command in ("path", "route", "set", "park", "unpark", "clock-in", "clock-out"):
        task_id = normalize_card_id(args.card_id)
        if task_id not in all_cards:
            raise SystemExit(f"unknown card: {task_id}")
        data = all_cards[task_id]
        if data["lane"] != lane_name:
            raise SystemExit(f"{task_id} belongs to {data['lane']}")
        if args.command == "path":
            print(data["path"])
            return
        if args.command == "route":
            recent = 'active' if is_active(data, datetime.now()) else 'inactive'
            print(f"* {task_id} | {lane_name} | {lifecycle(data, states)} | {recent}")
            from card_coordination import routes, route_lines
            routing = routes(root, {task_id: dict(data, active=recent == 'active')}).get(task_id)
            if routing:
                print('\n'.join(route_lines(root, routing)))
            return
        if args.command in ("set", "park", "unpark", "clock-in", "clock-out"):
            if args.note and ("\n" in args.note or "\r" in args.note):
                raise SystemExit("--note must be one line")
            from card_store import transaction
            with lane_lock(lane), transaction(project(root), lane, data['path']):
                data = card(Path(data["path"]))
                if args.command == "set":
                    reopen = getattr(args, "reopen", False)
                    if reopen:
                        from card_coordination import primary_only
                        primary_only(root)
                        if data["todo"] not in TERMINAL_STATES or args.state not in ("started", "active"):
                            raise ValueError("--reopen requires a DONE or CANCELLED card and started state")
                        if not args.note or not args.note.strip():
                            raise ValueError("--reopen requires --note with the reviewed reason")
                    if data["todo"] in TERMINAL_STATES and args.state.upper() != data["todo"] and not reopen:
                        raise ValueError("reopening a completed card requires --reopen and --note in the primary checkout")
                    if args.state in ("done", "cancelled") and not args.note:
                        raise SystemExit("closing a card requires --note with its result or cancellation reason")
                    if args.state in ("done", "cancelled") and re.search(r"^CLOCK: \[[^\n]+\]$", Path(data["path"]).read_text(), re.M):
                        raise SystemExit("close the open clock before completing the card")
                    todo = {"started": "STARTED", "active": "STARTED", "todo": "TODO", "next": "NEXT", "waiting": "WAITING", "done": "DONE", "cancelled": "CANCELLED"}[args.state]
                    if todo == 'WAITING' and enabled(root, lane_name) and (not args.note or not args.note.strip()):
                        raise ValueError('WAITING requires --note with the hold reason')
                    from card_scheduling import ensure_transition, validate_project
                    validate_project(root, all_cards)
                    # Legacy state transitions remain compatible unless graph
                    # properties explicitly introduce scheduling constraints.
                    if enabled(root, lane_name) or data['deps'] or data['groups'] or any(task_id in item['groups'] for item in all_cards.values()):
                        ensure_transition(all_cards, task_id, todo)
                    edit_card(data, "set", args, todo)
                    if getattr(args, 'worktree_owner', None) and project(root).mode != 'shared':
                        print(f'- {task_id} → {args.state}; card-only edit; commit branch work and return to primary for completion/integration receipt')
                        return
                    storage_state = {'started': 'active', 'todo': 'next', 'next': 'next', 'waiting': 'next'}.get(args.state, args.state)
                    update_links(lane, task_id, storage_state)
                    if args.state in ("started", "active", "done", "cancelled"):
                        remove_from_sequence(lane, task_id)
                    if args.state in ("done", "cancelled"):
                        append_archive(lane, task_id, ("CANCELLED: " if args.state == "cancelled" else "") + args.note)
                    print(f"- {task_id} → {args.state}")
                elif args.command in ("park", "unpark"):
                    from org_edit import card_tag
                    adding = args.command == "park"
                    if adding and data["todo"] in TERMINAL_STATES:
                        raise SystemExit("cannot park a closed card")
                    changed = card_tag(data["path"], data["org_id"], PARKED_TAG, adding, args)
                    print(f"- {task_id} {args.command}ed" if changed else f"- {task_id} already {'parked' if adding else 'not parked'}")
                else:
                    if data["todo"] in TERMINAL_STATES:
                        raise SystemExit("cannot clock a closed card")
                    edit_card(data, args.command, args)
                    print(f"- {task_id} {args.command}")
                receipt = check(root, lane_name, lane, cards(root), links(lane), pending=False)
                if args.verbose:
                    print("* Check :: " + receipt)
            return
        state = states.get(task_id, data["todo"].lower() if data["todo"] in TERMINAL_STATES else "unlinked")
        print(json.dumps({**data, "state": state}, ensure_ascii=False, indent=2))
        return
    from card_coordination import routes, route_lines
    routing = routes(root, {cid: dict(data, active=is_active(data, datetime.now())) for cid, data in all_cards.items()})
    groups = card_groups(all_cards, lane_name, lane, datetime.now())
    if args.state in ('selected', 'ready', 'blocked') and args.state not in groups:
        raise ValueError(f'{lane_name}: migrate scheduling before querying {args.state}')
    if args.state == 'sequenced' and enabled(root, lane_name):
        raise ValueError(f'{lane_name}: sequence is now authored context; use --state selected or ready')
    if args.state == 'sequenced':
        groups = {}
    elif args.state != 'all':
        groups = {args.state: groups.get(args.state, []) if args.state == 'parked' else groups[args.state]}
    else:
        groups = overview_groups(groups)
    selected = set(sequence(lane, all_cards)) if args.state == 'sequenced' else {cid for ids in groups.values() for cid in ids}
    pretty = getattr(args, 'pretty_output', False)
    ids = section_ids(root, lane_name, 'list', groups) if pretty else {}
    ids.update(section_ids(root, lane_name, 'list', {'sequenced': [lane]}) if pretty else {})
    rendered_sequence = sequence_view(root, lane, all_cards, pretty, section_id=ids.get('sequenced'))
    if enabled(root, lane_name) and rendered_sequence:
        rendered_sequence = rendered_sequence.split('\n', 1)
        rendered_sequence = '** Context :: [[file:' + str(lane / 'sequence.org') + '][sequence.org]] (preserved sequence)' + ('\n' + rendered_sequence[1] if len(rendered_sequence) > 1 else '')
    counts = group_counts(groups, ids, omit_empty=True) if pretty else ''
    if pretty and rendered_sequence and not enabled(root, lane_name) and sequence(lane, all_cards):
        counts += f" [[id:{ids['sequenced']}][sequenced:{len(sequence(lane, all_cards))}]]"
    print(f"* {lane_name} :: cards:{len(selected)}" + (' ' + counts if counts else ''))
    for label in ('started', 'active'):
        if groups.get(label):
            print('\n'.join(group_rows({label: groups[label]}, all_cards, lane_name, pretty, args.limit, routing, ids)))
    if rendered_sequence:
        print(rendered_sequence)
    remaining = {key: ids for key, ids in groups.items() if key not in ('active', 'started') and ids}
    if remaining:
        print('\n'.join(group_rows(remaining, all_cards, lane_name, pretty, args.limit, routing, ids)))

    visible = [(cid, item) for cid, item in routing.items()
               if item.get('lane', all_cards.get(cid, {}).get('lane')) == lane_name
               and (args.state == 'all' or cid in selected)]
    if visible:
        print('** Branch work\n' + '\n'.join('- ' + cid + '\n' + '\n'.join(route_lines(root, item)) for cid, item in visible))



def cli_entry():
    with display_streams():
        try:
            main()
        except click.ClickException as exc:
            exc.show()
            raise SystemExit(exc.exit_code) from None
        except subprocess.CalledProcessError as exc:
            detail = (exc.stderr or "").strip().splitlines()
            print(f"c: {detail[-1] if detail else exc}", file=sys.stderr)
            raise SystemExit(1) from None
        except (OSError, ValueError) as exc:
            print(f"c: {exc}", file=sys.stderr)
            raise SystemExit(1) from None
        except SystemExit as exc:
            if isinstance(exc.code, str):
                print(exc.code, file=sys.stderr)
                raise SystemExit(1) from None
            raise


if __name__ == "__main__":
    cli_entry()
