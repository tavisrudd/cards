"""Project-scoped fzf browser for Org C cards and their related records."""

from __future__ import annotations

from datetime import datetime
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys

from cards import card, cards, lane_names, links, meta_properties, normalize_card_id, sequence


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
            text = index.read_text()
            targets = [folder / target.split("::", 1)[0]
                       for target in re.findall(r"\[\[file:([^]\n]+)", text)]
            # file-rev:SHA:PATH is repository-relative unless absolute or ~/.
            try:
                top = git(root, "rev-parse", "--show-toplevel").strip() or str(root)
            except ValueError:
                top = str(root)
            for target in re.findall(r"\[\[file-rev:[0-9a-fA-F]+:([^]\n]+)", text):
                path = Path(target.split("::", 1)[0]).expanduser()
                targets.append(path if path.is_absolute() else Path(top) / path)
            for target in targets:
                linked = target.resolve()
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
    value = meta_properties(lane_file.read_text()).get("ASG_IMPORTED_PROJECTS", "")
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


def _pretty_args(binary: str) -> list[str]:
    """`--pretty` when org-view knows it, else nothing.

    org-view without a terminal prints plain text for agents; fzf previews are
    for a person and want the decorated, coloured render. Older org-view builds
    reject the flag, so the binary's `--help` decides."""
    try:
        run = subprocess.run([binary, "--help"], stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             text=True, timeout=3)
    except (OSError, subprocess.TimeoutExpired):
        return []
    return ["--pretty"] if "--pretty" in run.stdout else []


def _pretty_flag(binary: str) -> str:
    return "".join(" " + flag for flag in _pretty_args(binary))


def _color_env(binary: str) -> str:
    """fzf previews run with a pipe on stdout; pretty output is coloured there
    only when CLICOLOR_FORCE says so."""
    return "CLICOLOR_FORCE=1 " if _pretty_args(binary) else ""


def _preview_command(root: Path, action: str, *fixed: str) -> str:
    prefix = shlex.join([sys.executable, str(Path(__file__).resolve()),
                         "--root", str(root), action, *fixed])
    native = _rust_preview_bin()
    if action == "preview-card":
        if native is None:
            raise ValueError("native Org preview is unavailable; install org-view")
        return (_color_env(native) + shlex.quote(native) + _pretty_flag(native) + " "
                + shlex.quote(str(root / "notes")) + "/{1}/index.org")
    if action == "preview-file" and native:
        org = (_color_env(native) + shlex.quote(native) + _pretty_flag(native) + " "
               + shlex.quote(str(root)) + "/{1}")
        return f"case {{1}} in *.org) {org} ;; *) {prefix} {{1}} ;; esac"
    return prefix + " {1}"


def _full_preview_command(preview: str, org_root: Path | None = None,
                          org_card: bool = False) -> str:
    lesskey = Path(__file__).with_name("c-lesskey")
    pager = ("( export C_FULL_PREVIEW=1; " + preview + " ) | less -Rc~ --lesskey-src=" +
             shlex.quote(str(lesskey)))
    if org_root is None:
        return pager
    native = _rust_preview_bin()
    if native is None:
        raise ValueError("native Org preview is unavailable; install org-view")
    if org_card:
        return shlex.quote(native) + " --tui " + shlex.quote(str(org_root / "notes")) + "/{1}/index.org"
    explorer = shlex.quote(native) + " --tui " + shlex.quote(str(org_root)) + "/{1}"
    return f"case {{1}} in *.org) {explorer} ;; *) {pager} ;; esac"


def _pick(rows: list[str], prompt: str, header: str, preview: str,
          query: str = "", keys: str = "alt-enter",
          fields: str = "1,2,3,4", org_root: Path | None = None,
          org_card: bool = False) -> tuple[str, str, str] | None:
    if not rows:
        return None
    if not shutil.which("fzf"):
        raise ValueError("fzf is required for c find")
    terminal = shutil.get_terminal_size()
    list_rows = min(10, len(rows))
    # fzf uses seven rows for its border, prompt, header, info, and preview border.
    preview_rows = max(5, terminal.lines - list_rows - 7)
    preview_layout = f"bottom:{preview_rows}:wrap"
    preview_cycle = f"bottom:{preview_rows}|right:60%"
    run = subprocess.run([
        "fzf", "--ansi", "--border", "--layout=reverse", "--height=100%",
        "--no-multi", "--delimiter=\t", f"--with-nth={fields}",
        "--prompt", prompt, "--header", header, "--preview", preview,
        f"--preview-window={preview_layout}", "--bind=alt-p:toggle-preview",
        "--bind=alt-/:execute(" + _full_preview_command(preview, org_root, org_card) + ")",
        f"--bind=ctrl-p:change-preview-window({preview_cycle})",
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
        keys = "alt-enter,alt-v"
    query = ""
    while True:
        picked = _pick(items, f"{kind} {task_id}> ",
                       "ENTER output · Alt-Enter edit · Esc cards · Ctrl-G exit" +
                       (" · Alt-V/M-/ Org explorer" if kind == "files" else "") +
                       (" · Alt-A asg search" if kind == "sessions" else ""),
                       preview, query=query, keys=keys,
                       fields="2" if kind == "commits" else "1,2,3,4",
                       org_root=root if kind == "files" else None)
        if picked is None:
            return False
        query, key, value = picked
        if key == "alt-v" and kind == "files":
            try:
                open_org_explorer(root, root / value)
            except ValueError as exc:
                print(f"c find: {exc}", file=sys.stderr)
            continue
        if key == "alt-enter":
            if kind == "files":
                _editor(root / value)
                continue
            if kind == "commits":
                if shutil.which("git-forgit"):
                    subprocess.run(["git-forgit", "show", value[:10]], cwd=root,
                                   env=_bat_env(), check=True)
                else:
                    subprocess.run(["git", "show", "--color=always", "--abbrev-commit",
                                    value[:10]], cwd=root, check=True)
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
        elif kind == "commits":
            print(value[:10])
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
    if _rust_preview_bin() is None:
        raise ValueError("native Org preview is unavailable; install org-view")
    while True:
        picked = _pick(rows, "cards> ",
                       "ENTER card path · Ctrl-S sessions · Alt-G commits · Alt-F files · Alt-V/M-/ Org explorer · Alt-A asg · Ctrl-G exit",
                       _preview_command(root, "preview-card"), query,
                       keys="ctrl-s,alt-g,alt-f,alt-v,alt-a,alt-enter",
                       org_root=root, org_card=True)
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
        if key == "alt-v":
            open_org_explorer(root, path)
            continue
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
    return max(12, columns - 4)


def _rust_preview_bin() -> str | None:
    configured = os.environ.get("C_ORG_PREVIEW_RUST")
    if configured is not None:
        return configured if Path(configured).is_file() and os.access(configured, os.X_OK) else None
    return shutil.which("org-view") or shutil.which("c-org-preview")


def open_org_explorer(root: Path, path: Path) -> None:
    """Open a project-local Org file in the native read-only explorer."""
    target = path.resolve()
    if not target.is_file() or not target.is_relative_to(root.resolve()):
        raise ValueError("Org file is outside this project or missing")
    if target.suffix.lower() != ".org":
        raise ValueError(f"Org explorer requires an .org file: {target}")
    binary = _rust_preview_bin()
    if binary is None:
        raise ValueError("native Org preview is unavailable; install org-view")
    subprocess.run([binary, "--tui", str(target)], check=True)


def _rust_preview_text(path: Path, width: int) -> str:
    binary = _rust_preview_bin()
    if not binary:
        raise ValueError("native Org preview is unavailable; install org-view")
    try:
        env = dict(os.environ)
        pretty = _pretty_args(binary)
        if pretty:
            env["CLICOLOR_FORCE"] = "1"
        run = subprocess.run([binary, *pretty, str(path), "--width", str(width)],
                             env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                             timeout=3)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ValueError(f"native Org preview failed: {exc}") from exc
    if run.returncode or not run.stdout.strip():
        raise ValueError(run.stderr.strip() or "native Org preview returned empty output")
    return run.stdout


def _formatted_org_lines(path: Path) -> list[str]:
    return _rust_preview_text(path, _org_preview_width()).splitlines()


def preview_card(root: Path, task_id: str) -> None:
    path = root / "notes" / task_id / "index.org"
    lines = _formatted_org_lines(path)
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
    command = ["git", "show", "--color=always", "--abbrev-commit", f"-U{context}",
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
    full = os.environ.get("C_FULL_PREVIEW") == "1"
    if path.suffix == ".org":
        lines = _formatted_org_lines(path)
        print("\n".join(lines if full else lines[:120]))
        return
    print(f"\x1b[1;36m{path}\x1b[0m", flush=True)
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
