"""Stable shared-store locks and recoverable card/lane transactions."""
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import tempfile

from card_locations import git_repository, stable_key


def atomic_text(path, text):
    path = Path(path)
    descriptor, name = tempfile.mkstemp(prefix='.' + path.name, dir=path.parent)
    try:
        with os.fdopen(descriptor, 'w') as stream:
            stream.write(text)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(name, path)
        directory = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    finally:
        Path(name).unlink(missing_ok=True)


def finish(journal, data):
    # Persist directory-entry updates before removing the recovery marker.
    directories = {Path(name).parent for name in (*data["files"], *data["links"])}
    directories.add(journal.parent)
    for path in directories:
        descriptor = os.open(path, os.O_RDONLY)
        try:
            os.fsync(descriptor)
        finally:
            os.close(descriptor)
    journal.unlink()
    descriptor = os.open(journal.parent, os.O_RDONLY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def lane_paths(lane):
    repo = git_repository(lane)
    base = repo[2] / 'c-lanes' if repo else Path(lane) / '.c-locks'
    base.mkdir(exist_ok=True)
    key = stable_key(lane)
    return base / (key + '.lock'), base / (key + '.json')


@contextmanager
def mutation_lock(location, mutating):
    if not mutating or location.mode != 'shared':
        yield
        return
    with (location.notes_repo[2] / 'c-store-mutation.lock').open('a') as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        yield


def assert_clean(lane):
    _, journal = lane_paths(lane)
    if journal.is_file():
        raise ValueError(f'interrupted shared lane update: {journal}; run c repair --lane {Path(lane).name} from the primary application checkout')


def recover(lane):
    lockfile, journal = lane_paths(lane)
    with lockfile.open('a') as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        if not journal.is_file():
            return False
        data = json.loads(journal.read_text())
        restore(lane, data)
        finish(journal, data)
        return True


def restore(lane, data):
    if data.get('lane') != str(Path(lane).resolve()):
        raise ValueError('journal lane binding mismatch')
    notes = Path(lane).parent.resolve()
    for filename, value in data['files'].items():
        path = Path(filename)
        allowed_lane = path in (Path(lane) / 'sequence.org', Path(lane) / 'archive-log.org')
        allowed_card = path.parent.parent == notes and path.parent.name.startswith('C') and path.name == 'index.org'
        if not (allowed_lane or allowed_card) or path.is_symlink():
            raise ValueError('invalid journal file destination')
        atomic_text(path, value)
    for filename, value in data['links'].items():
        path = Path(filename)
        if path.parent not in (Path(lane) / 'active', Path(lane) / 'next'):
            raise ValueError('invalid journal link destination')
        if path.is_symlink():
            path.unlink()
        elif path.exists():
            raise ValueError('journal recovery cannot replace user file')
        if value is not None:
            path.symlink_to(value, target_is_directory=True)


@contextmanager
def transaction(location, lane, card_path):
    if location.mode != 'shared':
        yield
        return
    assert_clean(lane)
    _, journal = lane_paths(lane)
    files = [Path(card_path), *(Path(lane) / name for name in ('sequence.org', 'archive-log.org') if (Path(lane) / name).exists())]
    links = [Path(lane) / name / Path(card_path).parent.name for name in ('active', 'next')]
    data = {'lane': str(Path(lane).resolve()),
            'files': {str(path.resolve()): path.read_text() for path in files},
            'links': {str(path): os.readlink(path) if path.is_symlink() else None for path in links}}
    atomic_text(journal, json.dumps(data))
    # Ordinary failures roll back under the held locks. Process crashes leave
    # the durable before-image for explicit repair before further mutations.
    try:
        yield
    except BaseException:
        restore(lane, data)
        finish(journal, data)
        raise
    else:
        finish(journal, data)
