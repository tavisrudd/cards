"""Read-only, versioned cards namespace shared by socket and FUSE adapters."""
from collections import OrderedDict
from dataclasses import dataclass
from datetime import datetime
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import stat
import time
import subprocess
from urllib.parse import unquote

from card_locations import project

MAX_BYTES = 1024 * 1024
MAX_SNAPSHOTS = 128
MAX_RETAINED_BYTES = 16 * MAX_BYTES
MAX_ENTRIES = 4096
MAX_WATCHES = 128
VIEWS = ('active', 'waiting', 'started', 'todo', 'next', 'done', 'cancelled', 'stale')


@dataclass(frozen=True)
class Snapshot:
    uri: str
    revision: str
    text: str
    name: str
    mime: str | None = 'text/org'
    origin: dict | None = None
    mtime_ns: int = 0

    def result(self, uri=None):
        result = dict(uri=uri or self.uri, revision=self.revision, text=self.text,
                      canonical_uri=self.uri, name=self.name, mtime_ns=self.mtime_ns)
        if self.mime is not None:
            result['mime'] = self.mime
        if self.origin:
            result['origin'] = dict(self.origin)
        return result


class CardFilesystem:
    def __init__(self, root):
        self.location = project(root)
        self.retained = OrderedDict()
        self.watched = {}
        self.retained_bytes = 0

    def bounded_paths(self, paths):
        result = []
        for path in paths:
            if len(result) >= MAX_ENTRIES:
                raise ValueError('directory exceeds entry limit')
            result.append(path)
        return sorted(result)

    def tree_paths(self, directory):
        """One traversal for recursive listings and source-ID discovery."""
        pending = [Path(directory)]
        while pending:
            with os.scandir(pending.pop()) as entries:
                for entry in entries:
                    directory_entry = entry.is_dir(follow_symlinks=False)
                    if directory_entry and entry.name in ('.git', 'target', 'node_modules', '__pycache__'):
                        continue
                    path = Path(entry.path)
                    yield path
                    if directory_entry:
                        pending.append(path)

    def canonical(self, uri):
        if not isinstance(uri, str) or not uri.startswith('cards:'):
            raise ValueError('expected cards: URI')
        tail = unquote(uri[6:])
        if any(ord(c) < 32 for c in tail) or any(c in tail for c in ('\\', '?', '#')):
            raise ValueError('invalid resource path')
        parts = tail.rstrip('/').split('/') if tail else []
        if any(part in ('', '.', '..') for part in parts):
            raise ValueError('path traversal or empty component')
        if not parts:
            return 'cards:'
        if parts[0] in VIEWS and len(parts) == 1:
            return 'cards:' + parts[0] + '/'
        if parts[0] in ('files', 'notes'):
            card_parts = None
            if parts[0] == 'notes':
                card_parts = parts[1:]
            elif self.location.notes.is_relative_to(self.location.root):
                prefix = self.location.notes.relative_to(self.location.root).parts
                if tuple(parts[1:1 + len(prefix)]) == prefix:
                    card_parts = parts[1 + len(prefix):]
            if card_parts and re.fullmatch(r'C[1-9][0-9]*', card_parts[0]):
                return self.canonical('cards:' + '/'.join(card_parts) + ('/' if uri.endswith('/') else ''))
            return 'cards:' + '/'.join(parts) + ('/' if uri.endswith('/') else '')
        if not re.fullmatch(r'C[1-9][0-9]*', parts[0]):
            raise FileNotFoundError(uri)
        if uri.endswith('/'):
            return 'cards:' + '/'.join(parts) + '/'
        if len(parts) == 1:
            parts.append('index.org')
        return 'cards:' + '/'.join(parts)

    def source_bytes(self, canonical, metadata=False):
        """Open every component without following symlinks; never escape notes."""
        self.location.verify_binding()
        base, parts = self.source_path(canonical)
        descriptor = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
        try:
            for component in parts[:-1]:
                child = os.open(component, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                                dir_fd=descriptor)
                os.close(descriptor)
                descriptor = child
            child = os.open(parts[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                            dir_fd=descriptor)
            try:
                before = os.fstat(child)
                if not stat.S_ISREG(before.st_mode):
                    raise ValueError('resource is not a regular file')
                with os.fdopen(child, 'rb', closefd=False) as stream:
                    data = stream.read(MAX_BYTES + 1)
                if len(data) > MAX_BYTES:
                    raise ValueError('resource exceeds byte limit')
                observed = os.fstat(child)
                if (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (
                        observed.st_size, observed.st_mtime_ns, observed.st_ctime_ns):
                    raise ValueError('source changed during snapshot capture; retry read')
                return (data, observed.st_mtime_ns) if metadata else data
            finally:
                os.close(child)
        finally:
            os.close(descriptor)

    def origin(self, canonical):
        if canonical == 'cards:' or canonical.endswith('/'):
            return None
        base, parts = self.source_path(canonical)
        path = base.joinpath(*parts)
        repository = self.location.notes_repo if path.is_relative_to(self.location.notes) else self.location.code_repo
        result = dict(path=str(path), cwd=str(path.parent),
                      repository=str(repository[0]) if repository else None)
        if self.location.code_repo and (not repository or repository[0] != self.location.code_repo[0]):
            result['link_repository'] = str(self.location.code_repo[0])
        return result

    def source_path(self, canonical):
        if canonical.startswith('cards:files/'):
            return self.location.root, canonical[12:].rstrip('/').split('/')
        if canonical.startswith('cards:notes/'):
            tail = canonical[12:].rstrip('/')
            return self.location.notes, tail.split('/') if tail else []
        return self.location.notes, canonical[6:].rstrip('/').split('/')

    def uri_for_path(self, path, directory=False):
        path = Path(path)
        if path.is_relative_to(self.location.notes):
            relative = path.relative_to(self.location.notes).as_posix()
            uri = 'cards:' + (relative if re.match(r'C[1-9][0-9]*(?:/|$)', relative) else 'notes/' + relative)
        else:
            uri = 'cards:files/' + path.relative_to(self.location.root).as_posix()
        return uri + ('/' if directory else '')

    def relative_link_path(self, canonical, target):
        """Resource ancestry mirrors mounted notes; origin remains physical."""
        if Path(target).is_absolute():
            return Path(target).resolve()
        if canonical.startswith('cards:files/'):
            logical = PurePosixPath(canonical[12:])
        elif canonical.startswith('cards:notes/'):
            logical = PurePosixPath('notes') / canonical[12:]
        else:
            logical = PurePosixPath('notes') / canonical[6:]
        normalized = PurePosixPath(os.path.normpath(str(logical.parent / target)))
        if normalized.parts and normalized.parts[0] == '..':
            raise ValueError('link escapes project namespace')
        if normalized.parts and normalized.parts[0] == 'notes':
            return self.location.notes.joinpath(*normalized.parts[1:]).resolve()
        return self.location.root.joinpath(*normalized.parts).resolve()

    def revision_link(self, canonical, target, revision):
        """Configured working copies win; Git fallback stays repository scoped."""
        deadline = time.monotonic() + 5
        def git_query(arguments):
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ValueError('pinned repository lookup timed out')
            try:
                return subprocess.run(arguments, capture_output=True, text=True, timeout=remaining)
            except subprocess.TimeoutExpired:
                raise ValueError('pinned repository lookup timed out') from None
        allowed = tuple(dict.fromkeys((*self.location.context_roots, *self.location.related_roots)))
        origin = self.origin(canonical)
        source_repo = Path(origin['repository']) if origin and origin['repository'] else None
        link_repo = Path(origin['link_repository']) if origin and origin.get('link_repository') else source_repo
        bases = tuple(dict.fromkeys((self.location.root, *((link_repo,) if link_repo else ()), *self.location.related_roots,
                                     *self.location.context_roots, *((source_repo,) if source_repo else ()))))
        filename = Path(target).expanduser()
        for base in bases:
            candidate = filename.resolve() if filename.is_absolute() else (base / filename).resolve()
            if not any(candidate.is_relative_to(root) for root in allowed):
                continue
            if candidate.is_file():
                return self.resolve(canonical, 'file:' + str(candidate))
        captured = tuple(dict.fromkeys(repository[0] for repository in (self.location.code_repo, self.location.notes_repo) if repository))
        repositories = list(dict.fromkeys(root for root in (link_repo, source_repo) if root in captured))
        repositories.extend(root for root in captured if root not in repositories)
        for base in bases:
            if base in repositories or (any(base.is_relative_to(root) for root in repositories) and not (base / '.git').exists()):
                continue
            probe = git_query(['git', '-C', str(base), 'rev-parse', '--show-toplevel'])
            if probe.returncode == 0:
                root = Path(probe.stdout.strip()).resolve()
                if root not in repositories:
                    repositories.append(root)
        matches = []
        for repository in repositories:
            candidate = filename.resolve() if filename.is_absolute() else (repository / filename).resolve()
            if not candidate.is_relative_to(repository) or not any(candidate.is_relative_to(root) for root in allowed):
                continue
            relative = candidate.relative_to(repository).as_posix()
            probe = git_query(['git', '-C', str(repository), 'cat-file', '-e', revision + ':' + relative])
            if probe.returncode == 0:
                matches.append(candidate)
                if link_repo == repository:
                    return {'uri': 'file:' + str(candidate), 'revision': revision}
        if len(matches) != 1:
            raise ValueError('missing or ambiguous pinned reference in configured repositories')
        return {'uri': 'file:' + str(matches[0]), 'revision': revision}

    def catalog(self):
        import cards
        from card_locations import using
        with using(self.location):
            result = {}
            captured_bytes = 0
            captured_sources = 0
            for path in self.bounded_paths(self.location.notes.iterdir()):
                if len(result) >= MAX_ENTRIES:
                    raise ValueError('card catalog exceeds entry limit')
                if re.fullmatch(r'C[1-9][0-9]*', path.name) and not path.is_symlink():
                    index = path / 'index.org'
                    if index.is_file() and not index.is_symlink():
                        if captured_sources >= MAX_ENTRIES:
                            raise ValueError('catalog exceeds source limit')
                        data = self.source_bytes('cards:' + path.name + '/index.org')
                        captured_bytes += len(data)
                        captured_sources += 1
                        if captured_bytes > MAX_RETAINED_BYTES:
                            raise ValueError('catalog exceeds scan byte limit')
                        snapshots = [(index, data.decode())]
                        for report in self.bounded_paths(path.glob('report--*.org')):
                            if report.is_symlink():
                                continue
                            if captured_sources >= MAX_ENTRIES:
                                raise ValueError('catalog exceeds source limit')
                            report_data = self.source_bytes('cards:' + path.name + '/' + report.name)
                            captured_bytes += len(report_data)
                            captured_sources += 1
                            if captured_bytes > MAX_RETAINED_BYTES:
                                raise ValueError('catalog exceeds scan byte limit')
                            snapshots.append((report, report_data.decode()))
                        parsed = cards.card(index, snapshots[0][1])
                        from card_activity import card_activity
                        parsed['_activity'] = card_activity(index, snapshots)
                        parsed['_sources'] = snapshots
                        result[path.name] = parsed
            return result

    def members(self, view):
        catalog = self.catalog()
        now = datetime.now()
        def included(data):
            if view == 'active':
                return data['todo'] == 'STARTED' and data['_activity'].active(now)
            if view == 'stale':
                return data['todo'] == 'STARTED' and not data['_activity'].active(now)
            return data['todo'] == view.upper()
        return sorted((cid for cid, data in catalog.items() if included(data)), key=lambda cid: int(cid[1:]))

    def entries(self, uri, recursive=False):
        canonical = self.canonical(uri)
        if canonical.startswith(('cards:files/', 'cards:notes/')):
            base, parts = self.source_path(canonical)
            directory = base.joinpath(*parts)
            if any(base.joinpath(*parts[:n]).is_symlink() for n in range(1, len(parts) + 1)):
                raise ValueError('symlink directory is outside read-only namespace')
            return [self.uri_for_path(path, path.is_dir()) for path in self.bounded_paths(directory.iterdir())
                    if not path.is_symlink() and (path.is_file() or path.is_dir())]
        if canonical == 'cards:':
            return ['cards:' + name + '/' for name in VIEWS] + [
                'cards:' + cid + '/' for cid in sorted(self.catalog(), key=lambda cid: int(cid[1:]))]
        if canonical[6:].rstrip('/') in VIEWS:
            return ['cards:' + cid + '/index.org' for cid in self.members(canonical[6:-1])]
        tail = canonical[6:].rstrip('/')
        if not re.fullmatch(r'C[1-9][0-9]*(?:/[^/]+)*', tail):
            raise NotADirectoryError(uri)
        directory = self.location.notes / tail
        if any(self.location.notes.joinpath(*PurePosixPath(tail).parts[:n]).is_symlink()
               for n in range(1, len(PurePosixPath(tail).parts) + 1)) or not directory.is_dir():
            raise FileNotFoundError(uri)
        result = []
        for path in self.bounded_paths(self.tree_paths(directory) if recursive else directory.iterdir()):
            if len(result) >= MAX_ENTRIES:
                raise ValueError('directory exceeds entry limit')
            relative = path.relative_to(self.location.notes)
            if any((self.location.notes / PurePosixPath(*relative.parts[:n])).is_symlink()
                   for n in range(1, len(relative.parts) + 1)):
                continue
            if path.is_file():
                result.append('cards:' + relative.as_posix())
            elif path.is_dir() and not recursive:
                result.append('cards:' + relative.as_posix() + '/')
        return result

    def read(self, uri, revision=None, watch=True):
        canonical = self.canonical(uri)
        if watch and canonical not in self.watched and len(self.watched) >= MAX_WATCHES:
            raise ValueError('provider watch limit reached')
        if revision is not None:
            snapshot = self.retained.get((canonical, revision))
            if snapshot is None:
                current = self.read(uri, watch=watch)
                if current['revision'] == revision:
                    return current
                raise FileNotFoundError('snapshot revision is not retained')
            return snapshot.result(uri)
        if canonical == 'cards:' or canonical.endswith('/'):
            entries = self.entries(canonical)
            text = '#+title: ' + (canonical[6:] or 'Cards') + '\n\n' + ''.join(
                '- [[' + entry + '][' + entry[6:] + ']]\n' for entry in entries)
            data = text.encode()
            mtime_ns = time.time_ns()
            if len(data) > MAX_BYTES:
                raise ValueError('generated resource exceeds byte limit')
        else:
            data, mtime_ns = self.source_bytes(canonical, metadata=True)
            text = data.decode('utf-8')
        revision = 'sha256:' + hashlib.sha256(data).hexdigest()
        origin = self.origin(canonical)
        mime = 'text/org' if not origin or canonical.endswith('.org') else None
        snapshot = Snapshot(canonical, revision, text, canonical[6:] or 'Cards', mime=mime, origin=origin, mtime_ns=mtime_ns)
        key = (canonical, revision)
        if key not in self.retained:
            self.retained[key] = snapshot
            self.retained_bytes += len(data)
        else:
            snapshot = self.retained[key]
        self.retained.move_to_end(key)
        while len(self.retained) > MAX_SNAPSHOTS or self.retained_bytes > MAX_RETAINED_BYTES:
            _, expired = self.retained.popitem(last=False)
            self.retained_bytes -= len(expired.text.encode())
        if watch:
            self.watched[canonical] = revision
        return snapshot.result(uri)

    def changes(self):
        changed = []
        for uri, previous in list(self.watched.items()):
            try:
                current = self.read(uri)['revision']
            except (OSError, ValueError, UnicodeError):
                current = None
            if current != previous:
                changed.append(dict(uri=uri, **({'revision': current} if current else {})))
                self.watched[uri] = current
        return changed

    def resolve(self, uri, target):
        canonical = self.canonical(uri)
        if not isinstance(target, str) or not target or len(target) > 8192:
            raise ValueError('invalid link target')
        if target.startswith('*'):
            return {'uri': canonical, 'target': {'heading': target.lstrip('* ')}}
        if target.startswith('#'):
            return {'uri': canonical, 'target': {'anchor': target[1:]}}
        if target.startswith('<<') and target.endswith('>>'):
            return {'uri': canonical, 'target': {'anchor': target[2:-2]}}
        selector = None
        if target.startswith('id:'):
            needle = target[3:]
            matches = []
            scanned_bytes = 0
            sources = []
            for parsed in self.catalog().values():
                sources.extend((self.uri_for_path(path), text) for path, text in parsed['_sources'])
            captured_bytes = sum(len(text.encode()) for _, text in sources)
            for path in self.bounded_paths(self.tree_paths(self.location.root)):
                if path.suffix.lower() != '.org' or not path.is_file():
                    continue
                if path.is_relative_to(self.location.notes):
                    continue
                try:
                    data = self.source_bytes('cards:files/' + path.relative_to(self.location.root).as_posix())
                except OSError:
                    continue  # Symlink paths are outside the served namespace.
                captured_bytes += len(data)
                if captured_bytes > MAX_RETAINED_BYTES:
                    raise ValueError('ID resolution exceeds scan byte limit')
                sources.append(('file:' + str(path), data.decode()))
                if len(sources) > MAX_ENTRIES:
                    raise ValueError('ID resolution exceeds source limit')
            for source, text in sources:
                scanned_bytes += len(text.encode())
                if scanned_bytes > MAX_RETAINED_BYTES:
                    raise ValueError('ID resolution exceeds scan byte limit')
                from org_edit import Document
                document = Document(text)
                matches.extend(source for entry in document.entries()
                               if document.properties(entry).get('ID') == needle)
            if len(matches) != 1:
                raise ValueError('missing or ambiguous Org ID')
            return {'uri': matches[0], 'target': {'id': needle}}
        if '::' in target:
            target, search = target.split('::', 1)
            selector = ({'line': int(search)} if search.isdigit() and int(search) > 0 else
                        {'id': search[3:]} if search.startswith('id:') else
                        {'anchor': search[1:]} if search.startswith('#') else
                        {'heading': search.lstrip('* ')})
        if target.startswith('file:'):
            target = target[5:]
        if target.startswith('file-rev:'):
            _, revision, target = target.split(':', 2)
            if not re.fullmatch(r'[0-9a-fA-F]{7,40}', revision):
                raise ValueError('invalid Git revision')
            result = self.revision_link(canonical, target, revision)
            if selector:
                result['target'] = selector
            return result
        if target.startswith('cards:'):
            resolved = self.canonical(target)
        else:
            origin = self.origin(canonical)
            if origin:
                physical = self.relative_link_path(canonical, target)
                if physical.is_relative_to(self.location.notes):
                    resolved = self.canonical('cards:' + physical.relative_to(self.location.notes).as_posix())
                    self.read(resolved)
                    return {'uri': resolved, **({'target': selector} if selector else {})}
                if not any(physical.is_relative_to(base) for base in (*self.location.context_roots, *self.location.related_roots)):
                    raise ValueError('link destination is outside configured context')
                if not physical.is_file():
                    raise FileNotFoundError(target)
                return {'uri': 'file:' + str(physical), **({'target': selector} if selector else {})}
            # Relative card links are resolved lexically, permitting ../C123
            # while rejecting any destination outside the cards namespace.
            base = PurePosixPath(canonical[6:]).parent
            components = []
            for part in (base / target).parts:
                if part == '..':
                    if not components:
                        raise ValueError('link escapes cards namespace')
                    components.pop()
                elif part != '.':
                    components.append(part)
            resolved = self.canonical('cards:' + '/'.join(components))
        self.read(resolved)
        return {'uri': resolved, **({'target': selector} if selector else {})}
