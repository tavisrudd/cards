"""Project-scoped related commits, files and sessions for Org C cards."""

from __future__ import annotations

from datetime import datetime
import json
from pathlib import Path
import re
import shutil
import subprocess

from cards import card, meta_properties
from card_locations import project, notes_root, git_repository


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
    location = project(root)
    repositories = []
    for base in (root, location.notes, *location.related_roots):
        repo = git_repository(base)
        if repo and not any(existing[2] == repo[2] for existing in repositories):
            repositories.append(repo)
    result = {}
    for repo in repositories:
        commands = [('message', ['log', '--all', '--extended-regexp', f'--grep={pattern}',
                                  f'--max-count={COMMIT_LIMIT}', f'--format={fmt}', '--date=short'])]
        if location.notes_repo and repo[2] == location.notes_repo[2]:
            card_path = (location.notes / task_id).relative_to(repo[0]).as_posix()
            commands.append(('card-path', ['log', '--all', f'--max-count={COMMIT_LIMIT}', f'--format={fmt}', '--date=short', '--', card_path]))
        for source, args in commands:
            for line in git(repo[0], *args).splitlines():
                parts = line.split('\t', 3)
                if len(parts) != 4:
                    continue
                sha, epoch, date, subject = parts
                if not SHA_RE.fullmatch(sha):
                    continue
                key = (str(repo[0]), sha)
                if key not in result:
                    result[key] = dict(sha=sha, epoch=epoch, date=date, subject=subject,
                                       source=source, repository=str(repo[0]))
                elif source not in result[key]['source']:
                    result[key]['source'] += ',' + source
    return sorted(result.values(), key=lambda row: ('message' not in row['source'].split(','), -int(row['epoch'])))


def related_files(root: Path, task_id: str,
                  commits: list[dict[str, str]] | None = None) -> list[dict[str, str]]:
    """Current card files and existing project files touched by labeled commits."""
    location = project(root)
    result = {}
    def add(path, source, via=''):
        path = path.resolve()
        if not path.is_file() or not any(path.is_relative_to(base) for base in (*location.context_roots, *location.related_roots)):
            return
        repo = git_repository(path.parent)
        base = repo[0] if repo else root
        relative = path.relative_to(base).as_posix() if path.is_relative_to(base) else str(path)
        key = (str(base), relative)
        result.setdefault(key, dict(path=relative, source=source, via=via, repository=str(base)))
    folder = location.notes / task_id
    if folder.is_dir():
        for path in folder.rglob('*'):
            if not path.is_symlink():
                add(path, 'card')
        index = folder / 'index.org'
        if index.is_file():
            text = index.read_text()
            for target in re.findall(r'\[\[file:([^]\n]+)', text):
                add(folder / Path(target.split('::', 1)[0]).expanduser(), 'card-link')
            for revision, target in re.findall(r'\[\[file-rev:([0-9a-fA-F]+):([^]\n]+)', text):
                from card_locations import pinned_source
                try:
                    path, _ = pinned_source(root, index, target.split('::', 1)[0], revision)
                    add(path, 'card-link')
                except ValueError:
                    # Existing checkout-local related reports include current
                    # files even when the historical revision is unavailable.
                    if location.mode == 'checkout-local':
                        add(root / target.split('::', 1)[0], 'card-link')
    labeled = [row for row in (commits if commits is not None else related_commits(root, task_id)) if 'message' in row['source'].split(',')]
    for row in labeled[:COMMIT_LIMIT]:
        repository = Path(row.get('repository', str(root)))
        for relative in git(repository, 'show', '--format=', '--name-only', row['sha']).splitlines():
            if relative and not Path(relative).is_absolute() and '..' not in Path(relative).parts:
                add(repository / relative, 'commit', row['sha'][:10])
            if len(result) >= FILE_LIMIT:
                break
        if len(result) >= FILE_LIMIT:
            break
    order = {'card': 0, 'card-link': 1, 'commit': 2}
    return sorted(result.values(), key=lambda row: (order[row['source']], row['repository'], row['path']))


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
    lane_name = card(notes_root(root) / task_id / "index.org")["lane"]
    lane_file = notes_root(root) / lane_name / "index.org"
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
