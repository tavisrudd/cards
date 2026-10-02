"""Resolve application identity separately from its canonical notes store."""
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import subprocess
import tomllib

_active = ContextVar('c_project_location', default=None)


def git_repository(path):
    path = Path(path).resolve()
    if not any((parent / '.git').exists() for parent in (path, *path.parents)):
        return None
    def query(*args):
        return subprocess.run(['git', '-C', str(path), *args], capture_output=True, text=True, check=True).stdout.strip()
    probe = subprocess.run(['git', '-C', str(path), 'rev-parse', '--show-toplevel'], capture_output=True, text=True)
    if probe.returncode or not isinstance(probe.stdout, str) or not probe.stdout.strip():
        return None
    top = Path(probe.stdout.strip()).resolve()
    common = Path(query('rev-parse', '--git-common-dir'))
    common = common.resolve() if common.is_absolute() else (path / common).resolve()
    primary = Path(query('worktree', 'list', '--porcelain').splitlines()[0][9:]).resolve()
    return top, primary, common


@dataclass(frozen=True)
class Project:
    root: Path
    notes_path: Path
    notes: Path
    code_repo: tuple | None
    notes_repo: tuple | None
    mode: str
    project_id: str
    context_roots: tuple
    related_roots: tuple

    @property
    def prefix(self):
        value = self.notes.relative_to(self.notes_repo[0]).as_posix() if self.notes_repo else ''
        return '' if value == '.' else value

    @property
    def backend(self):
        return self.notes_repo[0] if self.mode in ('shared', 'unconfigured-shared') else self.root

    def mutation_ready(self):
        if self.mode == 'unconfigured-shared':
            raise ValueError('notes belong to a separate Git repository; declare [notes] mode = "shared" and [project] id in .c.toml before mutations')
        if self.mode == 'shared':
            if self.notes_repo is None or self.code_repo is None:
                raise ValueError('shared notes require Git-backed notes and application repositories')
            if self.notes_repo[0] != self.notes_repo[1]:
                raise ValueError('shared notes must attach the primary notes checkout')
            if not self.project_id:
                raise ValueError('shared notes require a stable [project] id in .c.toml')
        self.verify_binding()

    def verify_binding(self):
        if self.notes_path.resolve() != self.notes or not self.notes.is_dir():
            raise ValueError("notes attachment changed during command; restore configured notes store")
        if not self.code_repo:
            return
        binding = self.code_repo[2] / 'c-notes-binding.json'
        if binding.is_file():
            data = json.loads(binding.read_text())
            expected = [str(self.notes_repo[2]) if self.notes_repo else '', self.prefix]
            if data.get('project') != self.project_id or data.get('location') != expected:
                raise ValueError('notes store differs from the registered project binding; restore the configured notes attachment')


def read_config(root):
    config = {}
    for name in ('.c.toml', '.c.local.toml'):
        path = root / name
        if path.is_file():
            for key, value in tomllib.loads(path.read_text()).items():
                if not isinstance(value, dict):
                    raise ValueError(f'{name}: {key} must be a table')
                config.setdefault(key, {}).update(value)
    return config


def project(root, notes_dir=None):
    root = Path(root).resolve()
    active = _active.get()
    if active and active.root == root and notes_dir is None:
        return active
    config = read_config(root)
    notes_config = config.get('notes', {})
    raw = notes_dir if notes_dir is not None else notes_config.get('path', 'notes')
    logical = Path(raw).expanduser()
    if not logical.is_absolute():
        logical = (Path.cwd() if notes_dir is not None else root) / logical
    notes = logical.resolve()
    if not notes.is_dir():
        raise ValueError(f'notes directory missing or dangling: {logical}; restore attachment or configure [notes] path')
    code_repo, notes_repo = git_repository(root), git_repository(notes)
    independent = notes_repo is not None and (code_repo is None or notes_repo[2] != code_repo[2])
    mode = notes_config.get('mode', 'unconfigured-shared' if independent else 'checkout-local')
    if mode not in ('checkout-local', 'shared', 'unconfigured-shared'):
        raise ValueError('notes mode must be shared or checkout-local')
    if independent and mode == 'checkout-local':
        raise ValueError('independent notes Git repository requires shared mode')
    if mode == 'checkout-local' and not notes.is_relative_to(root):
        raise ValueError('external notes require shared mode')
    identity = config.get('project', {}).get('id', '')
    if not isinstance(identity, str):
        raise ValueError('project id must be text')
    def roots(table, key):
        values = config.get(table, {}).get(key, [])
        if not isinstance(values, list) or not all(isinstance(item, str) for item in values):
            raise ValueError(f'{table}.{key} must be an array of paths')
        return tuple(dict.fromkeys((root / Path(item).expanduser()).resolve() for item in values))
    result = Project(root, logical, notes, code_repo, notes_repo, mode, identity,
                     tuple(dict.fromkeys((root, notes, *roots('context', 'roots')))), roots('related', 'repositories'))
    result.verify_binding()
    return result


def discover(path, explicit=False, notes_dir=None):
    path = Path(path).resolve()
    for candidate in ((path,) if explicit else (path, *path.parents)):
        if (candidate / 'AGENTS.md').is_file() and ((candidate / '.c.toml').is_file() or (candidate / 'notes').is_dir() or notes_dir is not None):
            project(candidate, notes_dir)
            return candidate
    raise ValueError('no project root with AGENTS.md and notes/configuration; pass --root for external notes')


@contextmanager
def using(location):
    token = _active.set(location)
    try:
        yield
    finally:
        _active.reset(token)


def notes_root(root):
    return project(root).notes


def path_owner(path, root):
    """Only explicit project/notes/context/related repositories are candidates."""
    location = project(root)
    path = Path(path).resolve()
    if not any(path.is_relative_to(base) for base in (*location.context_roots, *location.related_roots)):
        raise ValueError(f'link destination is outside configured context: {path}')
    return git_repository(path if path.exists() and path.is_dir() else path.parent)


def stable_key(path):
    return hashlib.sha256(str(Path(path).resolve()).encode()).hexdigest()


def pinned_source(root, source, filename, revision):
    """Pinned packets stay pinned; only declared repositories are searched."""
    location = project(root)
    filename = Path(filename).expanduser()
    allowed = (*location.context_roots, *location.related_roots)
    source_repo = path_owner(source, root)
    candidates = []
    repos = []
    for base in (Path(source).parent, *allowed):
        repo = git_repository(base)
        if repo and not any(existing[2] == repo[2] for existing in repos):
            repos.append(repo)
    for repo in repos:
        path = filename.resolve() if filename.is_absolute() else (repo[0] / filename).resolve()
        if not path.is_relative_to(repo[0]) or not any(path.is_relative_to(base) for base in allowed):
            continue
        relative = path.relative_to(repo[0]).as_posix()
        run = subprocess.run(['git', '-C', str(repo[0]), 'show', revision + ':' + relative], capture_output=True, text=True)
        if run.returncode == 0:
            candidates.append((path, run.stdout, repo))
    own = [item for item in candidates if source_repo and item[2][2] == source_repo[2]]
    if len(own) == 1:
        return own[0][:2]
    if len(candidates) != 1:
        raise ValueError('pinned revision or path not found' if not candidates else 'pinned reference matches multiple configured repositories')
    return candidates[0][:2]


def absolute_links(text, source):
    """Make source-relative file links unambiguous in combined stdin views."""
    import re
    from card_packet import LINK
    def replace(match):
        target = match[1]
        if not target.startswith('file:'):
            return match.group()
        filename, sep, jump = target[5:].partition('::')
        if not filename:
            return match.group()
        path = Path(filename).expanduser()
        if not path.is_absolute():
            path = Path(source).parent / path
        target = 'file:' + str(path.resolve()) + sep + jump
        return '[[' + target + ']' + ('[' + match[2] + ']' if match[2] is not None else '') + ']'
    rows, block = [], None
    for line in text.splitlines(keepends=True):
        if block:
            rows.append(line)
            if re.match(r'^\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                block = None
            continue
        begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
        if begin:
            block = begin[1]
            rows.append(line)
        else:
            rows.append(LINK.sub(replace, line))
    return ''.join(rows)
