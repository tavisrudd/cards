"""Project-scoped fzf browser for Org C cards and their related records."""

from __future__ import annotations

import base64
import binascii
from contextlib import contextmanager
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import secrets
import subprocess
import sys
import tempfile
import time

from cards import PROP_RE, card, cards, lane_names, links, normalize_card_id, sequence


COMMIT_LIMIT = 120
FILE_LIMIT = 300
SESSION_LIMIT = 100
SHA_RE = re.compile(r"[0-9a-f]{7,40}\Z")


class FinderExit(Exception):
    """The user requested to leave the finder from any picker depth."""


def git(root: Path, *args: str) -> str:
    result = subprocess.run(["git", *args], cwd=root, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode:
        raise ValueError(result.stderr.strip().splitlines()[-1] if result.stderr.strip() else "Git query failed")
    return result.stdout


def related_commits(root: Path, task_id: str) -> list[dict[str, str]]:
    """Union labeled commits and card-path history, bounded per source."""
    pattern = rf"(^|[^[:alnum:]]){task_id}([^[:digit:]]|$)"
    fmt = "%H%x09%ct%x09%ad%x09%s"
    commands = [
        ("message", ["log", "--all", "--extended-regexp", f"--grep={pattern}",
                     f"--max-count={COMMIT_LIMIT}", f"--format={fmt}", "--date=short"]),
        ("card-path", ["log", "--all", f"--max-count={COMMIT_LIMIT}",
                       f"--format={fmt}", "--date=short", "--", f"notes/{task_id}"]),
    ]
    result: dict[str, dict[str, str]] = {}
    for source, args in commands:
        for line in git(root, *args).splitlines():
            parts = line.split("\t", 3)
            if len(parts) != 4:
                continue
            sha, epoch, date, subject = parts
            if not SHA_RE.fullmatch(sha):
                continue
            if sha not in result:
                result[sha] = {"sha": sha, "epoch": epoch, "date": date,
                               "subject": subject, "source": source}
            elif source not in result[sha]["source"]:
                result[sha]["source"] += "," + source
    return sorted(result.values(), key=lambda row: (
        "message" not in row["source"].split(","), -int(row["epoch"])))


def related_files(root: Path, task_id: str,
                  commits: list[dict[str, str]] | None = None) -> list[dict[str, str]]:
    """Current card files and existing project files touched by labeled commits."""
    result: dict[str, dict[str, str]] = {}
    folder = root / "notes" / task_id
    if folder.is_dir():
        for path in folder.rglob("*"):
            if path.is_file() and not path.is_symlink():
                rel = path.relative_to(root).as_posix()
                result[rel] = {"path": rel, "source": "card", "via": ""}
        index = folder / "index.org"
        if index.is_file():
            for target in re.findall(r"\[\[file:([^]\n]+)", index.read_text()):
                linked = (folder / target.split("::", 1)[0]).resolve()
                if linked.is_file() and linked.is_relative_to(root.resolve()):
                    rel = linked.relative_to(root.resolve()).as_posix()
                    result.setdefault(rel, {"path": rel, "source": "card-link", "via": ""})
    labeled = [row for row in (commits if commits is not None else related_commits(root, task_id))
               if "message" in row["source"].split(",")]
    for start in range(0, min(len(labeled), COMMIT_LIMIT), 32):
        batch = labeled[start:start + 32]
        known_shas = {row["sha"] for row in batch}
        current_sha = ""
        for rel in git(root, "show", "--format=%x1f%H", "--name-only",
                       *(row["sha"] for row in batch)).splitlines():
            if rel.startswith("\x1f") and rel[1:] in known_shas:
                current_sha = rel[1:]
                continue
            if not current_sha or not rel or rel in result or rel.startswith("/") or ".." in Path(rel).parts:
                continue
            path = root / rel
            if path.is_file() and path.resolve().is_relative_to(root.resolve()):
                result[rel] = {"path": rel, "source": "commit", "via": current_sha[:10]}
            if len(result) >= FILE_LIMIT:
                break
        if len(result) >= FILE_LIMIT:
            break
    order = {"card": 0, "card-link": 1, "commit": 2}
    return sorted(result.values(), key=lambda row: (order[row["source"]], row["path"]))


def session_projects(root: Path, task_id: str) -> list[str]:
    """Current project plus projects named in the card's lane meta properties."""
    indexed: dict[str, str] = {}
    if shutil.which("asg"):
        run = subprocess.run(["asg", "+projects", "--json"], text=True,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if run.returncode:
            raise ValueError(run.stderr.strip().splitlines()[-1] if run.stderr.strip() else "asg projects query failed")
        for row in json.loads(run.stdout):
            if isinstance(row.get("path"), str) and isinstance(row.get("name"), str):
                indexed[row["path"]] = row["name"]
    projects = [indexed.get(str(root), str(root))]
    lane_name = card(root / "notes" / task_id / "index.org")["lane"]
    lane_file = root / "notes" / lane_name / "index.org"
    text = lane_file.read_text()
    if "\n* meta\n" not in text:
        raise ValueError(f"missing * meta: {lane_file}")
    meta = text.split("\n* meta\n", 1)[1].split(":END:", 1)[0]
    value = dict(PROP_RE.findall(meta)).get("ASG_IMPORTED_PROJECTS", "")
    for source in (part.strip() for part in value.split(",")):
        if not source:
            continue
        path = str(Path(source).expanduser().resolve()) if source.startswith(("~", "/")) else source
        projects.append(indexed.get(path, path))
    return list(dict.fromkeys(projects))


def related_sessions(root: Path, task_id: str) -> list[dict[str, str]]:
    """Exact C-ID mentions from asg's indexed sessions in allowed projects."""
    if not shutil.which("asg"):
        return []
    query = rf"/\b{task_id}\b/"
    result: dict[tuple[str, str], dict[str, str]] = {}
    for project in session_projects(root, task_id):
        run = subprocess.run(["asg", "+search", "--project", project,
                              "--limit", str(SESSION_LIMIT), "--max-per-session", "1",
                              "--json", query], text=True, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE)
        if run.returncode:
            raise ValueError(run.stderr.strip().splitlines()[-1] if run.stderr.strip() else "asg search failed")
        for match in json.loads(run.stdout).get("matches", []):
            if match.get("project") != project:
                continue
            short_id = match.get("short_id", "")
            ordinal = match.get("ordinal")
            if not re.fullmatch(r"[A-Za-z0-9:_-]+", short_id) or not isinstance(ordinal, int):
                continue
            locator = f"{short_id}:{ordinal}"
            key = (match.get("project", project), short_id)
            if key in result:
                continue
            timestamp = int(match.get("msg_timestamp") or match.get("session_started_at") or 0)
            result[key] = {
                "locator": locator,
                "project": str(key[0]),
                "agent": str(match.get("agent", "")),
                "date": datetime.fromtimestamp(timestamp).strftime("%Y-%m-%d %H:%M") if timestamp else "",
                "summary": " ".join(str(match.get("snippet") or match.get("display_name") or "").split())[:200],
                "timestamp": str(timestamp),
            }
    return sorted(result.values(), key=lambda row: int(row["timestamp"]), reverse=True)


def related(root: Path, task_id: str, kind: str) -> list[dict[str, str]]:
    if kind == "commits":
        return related_commits(root, task_id)
    if kind == "files":
        commits = related_commits(root, task_id)
        return related_files(root, task_id, commits)
    if kind == "sessions":
        return related_sessions(root, task_id)
    raise ValueError(f"unknown relation kind: {kind}")


def _preview_command(root: Path, action: str, *fixed: str) -> str:
    prefix = shlex.join([sys.executable, str(Path(__file__).resolve()),
                         "--root", str(root), action, *fixed])
    return prefix + " {1}"


def _full_preview_command(preview: str) -> str:
    lesskey = Path(__file__).with_name("c-lesskey")
    return ("C_FULL_PREVIEW=1 " + preview + " | less -Rc~ --lesskey-src=" +
            shlex.quote(str(lesskey)))


def _pick(rows: list[str], prompt: str, header: str, preview: str,
          query: str = "", keys: str = "alt-enter",
          fields: str = "1,2,3,4") -> tuple[str, str, str] | None:
    if not rows:
        return None
    if not shutil.which("fzf"):
        raise ValueError("fzf is required for c find")
    preview_layout = "bottom:50%:wrap" if shutil.get_terminal_size().columns < 110 else "right:60%:wrap"
    run = subprocess.run([
        "fzf", "--ansi", "--border", "--layout=reverse", "--height=100%",
        "--no-multi", "--delimiter=\t", f"--with-nth={fields}",
        "--prompt", prompt, "--header", header, "--preview", preview,
        f"--preview-window={preview_layout}", "--bind=alt-p:toggle-preview",
        "--bind=alt-/:execute(" + _full_preview_command(preview) + ")",
        "--bind=ctrl-p:change-preview-window(bottom:50%|right:60%)",
        "--bind=ctrl-a:beginning-of-line", "--bind=ctrl-f:forward-char",
        "--bind=ctrl-k:kill-line",
        f"--expect=ctrl-g,{keys}",
        "--print-query", "--query", query,
    ], input="\n".join(rows) + "\n", text=True,
       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    lines = run.stdout.splitlines()
    if len(lines) >= 2 and lines[1] == "ctrl-g":
        raise FinderExit
    if run.returncode in (1, 130):
        return None
    if run.returncode:
        raise ValueError(run.stderr.strip().splitlines()[-1] if run.stderr.strip() else "fzf failed")
    if len(lines) < 3:
        return None
    return lines[0], lines[1], lines[2].split("\t", 1)[0]


def _card_rows(root: Path, lane_filter: str | None,
               state_filter: str) -> list[str]:
    all_cards = cards(root)
    states: dict[str, str] = {}
    ranking: dict[str, int] = {}
    for lane_name in lane_names(root):
        if lane_filter and lane_name != lane_filter:
            continue
        lane = root / "notes" / lane_name
        states.update(links(lane))
        ranking.update({task_id: rank for rank, task_id in enumerate(sequence(lane))})
    selected = []
    for task_id, data in all_cards.items():
        if lane_filter and data["lane"] != lane_filter:
            continue
        state = states.get(task_id, "done" if data["todo"] == "DONE" else "unlinked")
        if state_filter != "all" and state != state_filter:
            continue
        rank = {"active": 0, "next": 1, "done": 2, "unlinked": 3}[state]
        next_rank = ranking.get(task_id, 100000 + int(task_id[1:]))
        number = int(task_id[1:]) if state != "done" else -int(task_id[1:])
        summary = " ".join(data["summary"].split())[:140]
        row = "\t".join((task_id, state.upper(), data["title"].replace("\t", " "), summary))
        selected.append(((rank, next_rank if state == "next" else number), row))
    return [row for _, row in sorted(selected)]


def _editor(path: Path) -> None:
    editor = shlex.split(os.environ.get("EDITOR", "vi"))
    if not editor:
        raise ValueError("EDITOR is empty")
    subprocess.run([*editor, str(path)], check=True)


def _bat_env() -> dict[str, str]:
    env = os.environ.copy()
    if cache_home := env.get("C_BAT_CACHE_HOME"):
        env["XDG_CACHE_HOME"] = cache_home
    return env


def _pick_related(root: Path, task_id: str, kind: str) -> bool:
    rows = related(root, task_id, kind)
    if not rows:
        suffix = ""
        if kind == "sessions":
            suffix = (" (asg is not available on PATH)" if not shutil.which("asg") else
                      " (asg has no matching indexed sessions in this project's configured scope)")
        print(f"No related {kind} for {task_id}{suffix}", file=sys.stderr)
        return False
    if kind == "sessions":
        items = ["\t".join((row["locator"], row["date"], row["project"], row["summary"])) for row in rows]
        preview = _preview_command(root, "preview-session", task_id)
        keys = "alt-enter,alt-a"
    elif kind == "commits":
        items = [f'{row["sha"]}\t{row["date"]} - {row["subject"]}' for row in rows]
        preview = _preview_command(root, "preview-commit")
        keys = "alt-enter"
    else:
        items = ["\t".join((row["path"], row["source"], row["via"], "")) for row in rows]
        preview = _preview_command(root, "preview-file")
        keys = "alt-enter"
    picked = _pick(items, f"{kind} {task_id}> ",
                   "ENTER output · Alt-Enter open · Esc cards · Ctrl-G exit" +
                   (" · Alt-A asg search" if kind == "sessions" else ""),
                   preview, keys=keys, fields="2" if kind == "commits" else "1,2,3,4")
    if picked is None:
        return False
    _, key, value = picked
    if key == "alt-enter":
        if kind == "files":
            _editor(root / value)
        elif kind == "commits":
            if shutil.which("git-forgit"):
                subprocess.run(["git-forgit", "show", value], cwd=root, check=True)
            else:
                subprocess.run(["git", "show", "--color=always", value], cwd=root, check=True)
        else:
            subprocess.run(["asg", "+show", value], cwd=root, check=True)
        return False
    if key == "alt-a" and kind == "sessions":
        project = next(row["project"] for row in rows if row["locator"] == value)
        run = subprocess.run(["asg", "+tui", "--project", project, task_id],
                             cwd=root, text=True, stdout=subprocess.PIPE)
        if run.returncode == 0 and run.stdout.strip():
            print(run.stdout.strip())
            return True
        return False
    if kind == "files":
        print(root / value)
    else:
        print(value)
    return True


def _asg_live(root: Path, task_id: str) -> bool:
    if not shutil.which("asg"):
        print("asg is not available on PATH", file=sys.stderr)
        return False
    projects = session_projects(root, task_id)
    project = projects[0]
    if len(projects) > 1:
        rows = [f"{name}\t{'current' if index == 0 else 'imported'}\t\t"
                for index, name in enumerate(projects)]
        picked = _pick(rows, "asg project> ",
                       "Select one configured session project · Esc cards",
                       "printf 'Session scope: {1}\\n'")
        if picked is None:
            return False
        project = picked[2]
        if project not in projects:
            raise ValueError("selected session project is outside this card's configured scope")
    run = subprocess.run(["asg", "+tui", "--project", project, task_id],
                         cwd=root, text=True, stdout=subprocess.PIPE)
    if run.returncode == 0 and run.stdout.strip():
        print(run.stdout.strip())
        return True
    return False


@contextmanager
def _preview_daemon():
    """Keep one private Emacs daemon alive for this finder session."""
    previous = os.environ.pop("C_ORG_PREVIEW_SERVER", None)
    emacs = shutil.which(os.environ.get("C_EMACS_BIN", "emacs"))
    client = shutil.which(os.environ.get("C_EMACSCLIENT_BIN", "emacsclient"))
    script = Path(os.environ.get(
        "C_ORG_PREVIEW_EL", Path(__file__).resolve().parent.parent / "emacs" / "org-preview.el"))
    server = f"c-preview-{os.getpid()}-{secrets.token_hex(8)}"
    process = None
    try:
        if emacs and client and script.is_file():
            try:
                process = subprocess.Popen([emacs, "-Q", f"--fg-daemon={server}",
                                           "-l", str(script)],
                                           stdin=subprocess.DEVNULL,
                                           stdout=subprocess.DEVNULL,
                                           stderr=subprocess.DEVNULL)
                deadline = time.monotonic() + 3
                while process.poll() is None and time.monotonic() < deadline:
                    try:
                        probe = subprocess.run([client, "-s", server, "--eval", "t"],
                                               stdout=subprocess.DEVNULL,
                                               stderr=subprocess.DEVNULL, timeout=1)
                        if probe.returncode == 0:
                            os.environ["C_ORG_PREVIEW_SERVER"] = server
                            break
                    except (OSError, subprocess.TimeoutExpired):
                        pass
                    time.sleep(0.05)
            except OSError:
                pass
        yield
    finally:
        if process is not None and process.poll() is None:
            try:
                subprocess.run([client, "-s", server, "--eval", "(kill-emacs)"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               timeout=2, check=False)
            except (OSError, subprocess.TimeoutExpired):
                pass
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                try:
                    process.terminate()
                except ProcessLookupError:
                    pass
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    try:
                        process.kill()
                    except ProcessLookupError:
                        pass
                    process.wait()
        os.environ.pop("C_ORG_PREVIEW_SERVER", None)
        if previous is not None:
            os.environ["C_ORG_PREVIEW_SERVER"] = previous


def browse(root: Path, lane_filter: str | None = None,
           state_filter: str = "all", query: str = "") -> None:
    """Browse this project's cards; open related views only on demand."""
    try:
        terminal = os.open("/dev/tty", os.O_RDWR)
        os.close(terminal)
    except OSError as exc:
        raise ValueError("c find needs a terminal; use c list or c related in scripts") from exc
    if lane_filter and lane_filter not in lane_names(root):
        raise ValueError(f"unknown lane: {lane_filter}")
    rows = _card_rows(root, lane_filter, state_filter)
    if not rows:
        print("No cards in this scope", file=sys.stderr)
        return
    with _preview_daemon():
        while True:
            picked = _pick(rows, "cards> ",
                           "ENTER card path · Ctrl-S sessions · Alt-G commits · Alt-F files · Alt-A asg · Ctrl-G exit · Alt-/ full preview",
                           _preview_command(root, "preview-card"), query,
                           keys="ctrl-s,alt-g,alt-f,alt-a,alt-enter")
            if picked is None:
                return
            query, key, task_id = picked
            task_id = normalize_card_id(task_id)
            if key == "alt-a":
                if _asg_live(root, task_id):
                    return
                continue
            if key in ("ctrl-s", "alt-g", "alt-f"):
                kind = {"ctrl-s": "sessions", "alt-g": "commits", "alt-f": "files"}[key]
                if _pick_related(root, task_id, kind):
                    return
                continue
            path = root / "notes" / task_id / "index.org"
            if key == "alt-enter":
                _editor(path)
                return
            print(path)
            return


def _org_preview_width() -> int:
    try:
        columns = int(os.environ.get("FZF_PREVIEW_COLUMNS", "80"))
    except ValueError:
        columns = 80
    return max(40, min(120, columns - 4))


def _org_preview_from_daemon(path: Path, width: int) -> str | None:
    server = os.environ.get("C_ORG_PREVIEW_SERVER")
    client = shutil.which(os.environ.get("C_EMACSCLIENT_BIN", "emacsclient"))
    if not server or not client:
        return None
    encoded = base64.b64encode(str(path).encode("utf-8")).decode("ascii")
    expression = f'(c/org-preview-encoded "{encoded}" {width})'
    try:
        run = subprocess.run([client, "-s", server, "--eval", expression],
                             text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                             timeout=5)
        if run.returncode == 0:
            return base64.b64decode(json.loads(run.stdout), validate=True).decode("utf-8")
    except (OSError, ValueError, TypeError, UnicodeError, binascii.Error,
            subprocess.TimeoutExpired):
        pass
    return None


def _org_preview_text(path: Path, width: int) -> str:
    emacs = shutil.which(os.environ.get("C_EMACS_BIN", "emacs"))
    script = Path(os.environ.get(
        "C_ORG_PREVIEW_EL", Path(__file__).resolve().parent.parent / "emacs" / "org-preview.el"))
    if not emacs or not script.is_file():
        raise ValueError("batch Emacs Org preview is unavailable")
    source = path.read_bytes()
    fingerprint = hashlib.sha256(source + script.read_bytes() + str(Path(emacs).resolve()).encode()).hexdigest()
    key = hashlib.sha256(f"{path.resolve()}\0{width}".encode()).hexdigest()
    cache_home = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")).expanduser()
    if not cache_home.is_absolute():
        cache_home = Path.home() / ".cache"
    cache_dir = cache_home / "c" / "org-preview"
    cache_path = cache_dir / key
    try:
        cached = json.loads(cache_path.read_text())
        if cached.get("fingerprint") == fingerprint and isinstance(cached.get("text"), str):
            return cached["text"]
    except (OSError, ValueError, TypeError):
        pass
    rendered = _org_preview_from_daemon(path, width)
    if rendered is None:
        env = os.environ.copy()
        env.update(C_ORG_FILE=str(path), C_ORG_WIDTH=str(width))
        try:
            run = subprocess.run([emacs, "-Q", "--batch", "-l", str(script),
                                  "--eval", "(c/org-preview-cli)"], env=env, text=True,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)
        except subprocess.TimeoutExpired as exc:
            raise ValueError("Org export timed out") from exc
        if run.returncode:
            raise ValueError(run.stderr.strip().splitlines()[-1] if run.stderr.strip() else "Org export failed")
        rendered = run.stdout
    if not rendered.strip():
        raise ValueError("Org export was empty")
    try:
        cache_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=cache_dir,
                                         prefix=".preview-", delete=False) as temp:
            json.dump({"fingerprint": fingerprint, "text": rendered}, temp)
            temp_path = Path(temp.name)
        os.replace(temp_path, cache_path)
    except OSError:
        if "temp_path" in locals():
            temp_path.unlink(missing_ok=True)
    return rendered


def _color_org_ascii(rendered: str) -> list[str]:
    lines = rendered.splitlines()
    colored = []
    index = 0
    while index < len(lines):
        line = lines[index]
        next_line = lines[index + 1].strip() if index + 1 < len(lines) else ""
        if line.strip() and re.fullmatch(r"[=~\-]{3,}", next_line):
            style = "1;36" if next_line.startswith("=") else "1;34"
            state = re.match(r"(TODO|STARTED|WAITING|DONE)\b", line)
            if state:
                state_style = {"TODO": "33", "STARTED": "36", "WAITING": "33", "DONE": "32"}[state.group(1)]
                line = f"\x1b[{state_style}m{state.group(1)}\x1b[{style}m" + line[state.end():]
            colored.append(f"\x1b[{style}m{line}\x1b[0m")
            index += 2
            continue
        if re.match(r"^\s*- \[[ X-]\]", line):
            style = "32" if "[X]" in line else "33"
            colored.append(f"\x1b[{style}m{line}\x1b[0m")
        elif line.lstrip().startswith("(<file:") or line.lstrip().startswith("(<file-rev:"):
            colored.append(f"\x1b[2m{line}\x1b[0m")
        else:
            colored.append(re.sub(r"\[[^\]\n]+\]",
                                  lambda match: f"\x1b[36m{match.group()}\x1b[0m", line))
        index += 1
    return colored


def _plain_org_fallback(path: Path) -> str:
    output = []
    drawer = False
    meta = False
    for line in path.read_text().splitlines():
        if line == "* meta":
            meta = True
            continue
        if meta and line.startswith("* "):
            meta = False
        if meta or line.startswith("#+"):
            continue
        if line in (":PROPERTIES:", ":LOGBOOK:", ":CLOCK:"):
            drawer = True
            continue
        if drawer and line == ":END:":
            drawer = False
            continue
        if not drawer:
            output.append(line)
    return "\n".join(output)


def preview_card(root: Path, task_id: str) -> None:
    path = root / "notes" / task_id / "index.org"
    try:
        lines = _color_org_ascii(_org_preview_text(path, _org_preview_width()))
    except (OSError, ValueError) as exc:
        print(f"\x1b[33mOrg export unavailable: {exc}\x1b[0m")
        lines = _plain_org_fallback(path).splitlines()
    if os.environ.get("C_FULL_PREVIEW") != "1":
        lines = lines[:100]
    for line in lines:
        print(line)


def preview_commit(root: Path, sha: str) -> None:
    if not SHA_RE.fullmatch(sha):
        raise ValueError("invalid commit")
    context = os.environ.get("FORGIT_PREVIEW_CONTEXT", "3")
    if not context.isdigit() or int(context) > 100:
        context = "3"
    command = ["git", "show", "--color=always", f"-U{context}",
               "--format=fuller", sha]
    if os.environ.get("FORGIT_SHOW_PAGER") == "delta-preview" and shutil.which("delta-preview"):
        with subprocess.Popen(command, cwd=root, stdout=subprocess.PIPE) as shown:
            assert shown.stdout is not None
            subprocess.run(["delta-preview"], stdin=shown.stdout, cwd=root,
                           env=_bat_env(), check=False)
            shown.stdout.close()
            shown.wait()
    else:
        subprocess.run(command, cwd=root, check=False)


def preview_file(root: Path, relative: str) -> None:
    path = (root / relative).resolve()
    if not path.is_file() or not path.is_relative_to(root.resolve()):
        raise ValueError("file is outside this project or missing")
    print(f"\x1b[1;36m{path}\x1b[0m", flush=True)
    full = os.environ.get("C_FULL_PREVIEW") == "1"
    if path.suffix == ".ipynb" and shutil.which("fzf-preview"):
        subprocess.run(["fzf-preview", str(path)], check=False)
    elif shutil.which("bat"):
        command = ["bat", "--style=plain", "--color=always", "--paging=never"]
        if not full:
            command.append("--line-range=1:120")
        subprocess.run([*command, "--", str(path)], env=_bat_env(), check=False)
    elif shutil.which("fzf-preview"):
        subprocess.run(["fzf-preview", str(path)], check=False)
    else:
        print("\n".join(path.read_text(errors="replace").splitlines()[:120]))


def preview_session(root: Path, task_id: str, locator: str) -> None:
    if not re.fullmatch(r"[A-Za-z0-9:_-]+", locator):
        raise ValueError("invalid session locator")
    session, _, ordinal = locator.rpartition(":")
    if not ordinal.isdigit():
        raise ValueError("session locator lacks an ordinal")
    if os.environ.get("C_FULL_PREVIEW") == "1":
        subprocess.run(["asg", "+show", locator, "--search", task_id,
                        "--search-selected-msg-only", "--color", "always"],
                       cwd=root, env=_bat_env(), check=False)
        return
    run = subprocess.run(["asg", "+show", f"{session}:{ordinal}-{ordinal}",
                          "--search", task_id], cwd=root, text=True,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if run.returncode:
        raise ValueError(run.stderr.strip().splitlines()[-1] if run.stderr.strip() else "asg preview failed")
    print(f"\x1b[1;36m{task_id}  {locator}\x1b[0m", flush=True)
    excerpt = "\n".join(run.stdout.splitlines()[:120]) + "\n"
    if "\x1b[" in excerpt:
        print(excerpt, end="")
    elif shutil.which("bat"):
        subprocess.run(["bat", "--style=plain", "--color=always", "--paging=never",
                        "--language=markdown", "--"], input=excerpt, text=True,
                       env=_bat_env(), check=False)
    else:
        print(excerpt, end="")


def main() -> None:
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, required=True)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("preview-card", "preview-commit", "preview-file"):
        child = sub.add_parser(name)
        child.add_argument("value")
    session = sub.add_parser("preview-session")
    session.add_argument("task_id")
    session.add_argument("value")
    args = parser.parse_args()
    root = args.root.resolve()
    if args.command == "preview-card":
        preview_card(root, normalize_card_id(args.value))
    elif args.command == "preview-commit":
        preview_commit(root, args.value)
    elif args.command == "preview-file":
        preview_file(root, args.value)
    else:
        preview_session(root, normalize_card_id(args.task_id), args.value)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as exc:
        raise SystemExit(f"c preview: {exc}") from None
