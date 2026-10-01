"""Project-scoped related commits, files and sessions for Org C cards."""

from __future__ import annotations

from datetime import datetime
import json
from pathlib import Path
import re
import shutil
import subprocess

from cards import card, meta_properties


COMMIT_LIMIT = 120
FILE_LIMIT = 300
SESSION_LIMIT = 100
SHA_RE = re.compile(r"[0-9a-f]{7,40}\Z")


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


