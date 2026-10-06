"""Serialized native Org edits for the card workflow."""
from contextlib import contextmanager
from dataclasses import dataclass
from datetime import datetime
import fcntl
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import uuid

TERMINAL_STATES = frozenset(('DONE', 'CANCELLED'))


@dataclass
class Heading:
    start: int
    end: int
    level: int
    title: str


def headings(lines):
    """Recognize headings outside literal blocks and drawers."""
    result = []
    block = None
    drawer = None
    for index, line in enumerate(lines):
        text = line.rstrip('\r\n')
        if block:
            if re.fullmatch(r'\s*#\+end_' + re.escape(block) + r'\s*', text, re.I):
                block = None
            continue
        begin = re.match(r'\s*#\+begin_(\w+)\b', text, re.I)
        if begin:
            block = begin[1]
            continue
        if drawer:
            if text.strip().upper() == ':END:':
                drawer = None
            continue
        if re.fullmatch(r'\s*:[\w-]+:\s*', text) and text.strip().upper() != ':END:':
            drawer = text.strip()
            continue
        match = re.match(r'^(\*+) (.*)$', text)
        if match:
            if result:
                result[-1].end = index
            result.append(Heading(index, len(lines), len(match[1]), match[2]))
    if drawer or block:
        raise ValueError('unclosed Org drawer or block')
    return result


class Document:
    def __init__(self, text):
        self.lines = text.splitlines(keepends=True)
        self.eol = '\r\n' if '\r\n' in text else '\n'

    def text(self):
        return ''.join(self.lines)

    def entries(self):
        return headings(self.lines)

    def drawer(self, entry, name):
        block = None
        index = entry.start + 1
        while index < entry.end:
            line = self.lines[index].strip()
            if block:
                if re.fullmatch(r'#\+end_' + re.escape(block), line, re.I):
                    block = None
                index += 1
                continue
            begin = re.match(r'#\+begin_(\w+)\b', line, re.I)
            if begin:
                block = begin[1]
                index += 1
                continue
            if re.fullmatch(r':[\w-]+:', line) and line.upper() != ':END:':
                end = index + 1
                while end < entry.end and self.lines[end].strip().upper() != ':END:':
                    end += 1
                if end == entry.end:
                    raise ValueError('unclosed Org drawer')
                if line.upper() == f':{name}:':
                    return index, end
                index = end + 1
            else:
                index += 1
        return None

    def properties(self, entry):
        drawer = self.drawer(entry, 'PROPERTIES')
        if drawer is None:
            return {}
        result = {}
        for line in self.lines[drawer[0] + 1:drawer[1]]:
            match = re.match(r'\s*:([\w-]+):\s*(.*?)\s*$', line)
            if match:
                key = match[1].upper()
                if key in result:
                    raise ValueError(f'duplicate Org property: {key}')
                result[key] = match[2]
        return result

    def find(self, org_id):
        matches = [entry for entry in self.entries() if self.properties(entry).get('ID') == org_id]
        if len(matches) != 1:
            raise ValueError(f'ID {org_id} has {len(matches)} destinations in the file')
        return matches[0]

    def insert(self, index, text):
        if index > 0 and not self.lines[index - 1].endswith('\n'):
            self.lines[index - 1] += self.eol
        self.lines[index:index] = [line + self.eol for line in text.splitlines()]

    def put(self, org_id, key, value):
        entry = self.find(org_id)
        drawer = self.drawer(entry, 'PROPERTIES')
        if drawer is None:
            raise ValueError('heading ID requires a properties drawer')
        for index in range(drawer[0] + 1, drawer[1]):
            if re.match(r'\s*:' + re.escape(key) + r':', self.lines[index], re.I):
                if value is None:
                    del self.lines[index]
                else:
                    self.lines[index] = f':{key}: {value}{self.eol}'
                return
        if value is not None:
            self.insert(drawer[1], f':{key}: {value}')

    def append_drawer(self, org_id, name, text):
        entry = self.find(org_id)
        drawer = self.drawer(entry, name)
        if drawer:
            self.insert(drawer[1], text)
        else:
            props = self.drawer(entry, 'PROPERTIES')
            self.insert(props[1] + 1 if props else entry.start + 1,
                        f':{name}:\n{text}\n:END:')

    def keywords(self):
        declarations = []
        block = None
        for line in self.lines:
            if block:
                if re.match(r'\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                    block = None
                continue
            begin = re.match(r'\s*#\+begin_(\w+)\b', line, re.I)
            if begin:
                block = begin[1]
                continue
            match = re.match(r'\s*#\+(?:todo|seq_todo|typ_todo):\s*(.*)', line, re.I)
            if match:
                declarations.append(match[1])
        states = set()
        done = set()
        for declaration in declarations or ['TODO | DONE']:
            words = [re.sub(r'\(.*\)$', '', word) for word in declaration.split()]
            if not words or words[-1] == '|':
                raise ValueError('invalid Org TODO declaration')
            states.update(word for word in words if word != '|')
            last_separator = max((i for i, word in enumerate(words) if word == '|'), default=len(words) - 2)
            done.update(word for word in words[last_separator + 1:] if word != '|')
        return states, done


@contextmanager
def file_lock(path):
    # Stable lock inode: replacing the document must not invalidate the lock.
    from card_locations import git_repository
    repo = git_repository(Path(path).parent)
    directory = repo[2] / 'c-org-locks' if repo else Path(os.environ.get('XDG_CACHE_HOME', Path.home() / '.cache')) / 'c' / 'locks'
    directory.mkdir(parents=True, exist_ok=True)
    key = hashlib.sha256(os.fsencode(path.resolve())).hexdigest()
    with (directory / key).open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def modify(path, edit):
    path = Path(path).expanduser().resolve(strict=True)
    with file_lock(path):
        original = path.read_bytes()
        document = Document(original.decode('utf-8'))
        result = edit(document)
        updated = document.text().encode('utf-8')
        if updated != original:
            descriptor, temporary = tempfile.mkstemp(prefix=f'.{path.name}.', dir=path.parent)
            try:
                with os.fdopen(descriptor, 'wb') as output:
                    output.write(updated)
                    output.flush()
                    os.fsync(output.fileno())
                os.chmod(temporary, path.stat().st_mode & 0o777)
                if path.read_bytes() != original:
                    raise ValueError(f'file changed during Org edit: {path}')
                os.replace(temporary, path)
            finally:
                if os.path.exists(temporary):
                    os.unlink(temporary)
        return result


def new_id():
    value = subprocess.check_output(['uuidgen', '--time-v7'], text=True).strip()
    parsed = uuid.UUID(value)
    if parsed.version != 7:
        raise ValueError('uuidgen --time-v7 did not return a UUIDv7')
    return 'org:' + str(parsed)


def normalize_id(value):
    value = value.removeprefix('id:')
    candidate = value.removeprefix('org:')
    try:
        parsed = uuid.UUID(candidate)
    except ValueError:
        return value
    return 'org:' + str(parsed)


def stamp(path, clock_id=None):
    if clock_id is not None and (not clock_id or re.search(r'\s', clock_id)):
        raise ValueError('--clock-id must be one Org ID')
    def edit(document):
        entries = document.entries()
        existing = [document.properties(entry).get('ID') for entry in entries]
        ids = [value for value in existing if value]
        if len(ids) != len(set(ids)):
            raise ValueError('duplicate Org heading ID')
        changed = 0
        for entry in reversed(entries):
            props = document.properties(entry)
            additions = []
            if not props.get('ID'):
                additions.append(f':ID: {new_id()}')
            if not props.get('ADDED'):
                additions.append(f':ADDED: {datetime.now():[%Y-%m-%d %a %H:%M]}')
                if clock_id and not props.get('CLOCK-WHEN-ADDED'):
                    additions.append(f':CLOCK-WHEN-ADDED: {clock_id}')
            if additions:
                drawer = document.drawer(entry, 'PROPERTIES')
                if drawer:
                    missing = []
                    for addition in additions:
                        key = addition.split(':')[1]
                        existing_index = next((i for i in range(drawer[0] + 1, drawer[1])
                                               if re.match(r'\s*:' + re.escape(key) + r':', document.lines[i], re.I)), None)
                        if existing_index is None:
                            missing.append(addition)
                        else:
                            document.lines[existing_index] = addition + document.eol
                    additions = missing
                index = entry.start + 1
                while index < entry.end and re.match(r'\s*(?:SCHEDULED|DEADLINE|CLOSED):', document.lines[index]):
                    index += 1
                if additions:
                    document.insert(drawer[1] if drawer else index,
                                    '\n'.join(additions) if drawer else ':PROPERTIES:\n' + '\n'.join(additions) + '\n:END:')
                changed += 1
        return changed
    return modify(path, edit)


def context_text(args):
    human = getattr(args, 'user', None) is not None
    fields = [('user', 'User')] if human else [('agent', 'Agent'), ('session_id', 'Session-ID'),
                                              ('turn_id', 'Turn-ID'), ('msg_idx', 'Msg-Idx')]
    if not human and not getattr(args, 'session_id', None):
        raise ValueError('agent context requires a nonempty session ID')
    rows = []
    for field, label in fields:
        value = getattr(args, field, None)
        if value is None:
            continue
        if field == 'msg_idx':
            if type(value) is not int or value < 0:
                raise ValueError('message index must be a nonnegative integer')
        elif not isinstance(value, str) or not value or any(ord(char) < 32 or ord(char) == 127 for char in value):
            raise ValueError(f'invalid single-line context field: {field}')
        rows.append(f'{label}: {value}')
    note = getattr(args, 'note', None)
    if note is not None and (not isinstance(note, str) or '\n' in note or '\r' in note):
        raise ValueError('--note must be one line')
    return rows


def log(document, org_id, event, args, state=False):
    rows = [event + f' {datetime.now():[%Y-%m-%d %a %H:%M]}' + (' \\\\' if state else '')]
    if getattr(args, 'note', None):
        rows.append('  ' + ('' if state else 'Note: ') + args.note)
    rows.extend('  ' + line for line in context_text(args))
    document.append_drawer(org_id, 'LOGBOOK', '\n'.join(rows))


def transition(document, org_id, todo, args, card=False):
    context_text(args)
    entry = document.find(org_id)
    props = document.properties(entry)
    if card and 'TODO_STATE' in props:
        if entry.title != 'COMMENT meta' or entry.level != 1:
            raise ValueError('card state belongs on * COMMENT meta')
        if todo not in ('TODO', 'NEXT', 'STARTED', 'WAITING', 'DONE', 'CANCELLED'):
            raise ValueError(f'invalid card state: {todo}')
        old = props['TODO_STATE']
        if old != todo:
            document.put(org_id, 'TODO_STATE', todo)
            log(document, org_id, f'- Card state {old} → {todo}', args)
        return todo
    if 'TODO_STATE' in props or entry.title in ('meta', 'COMMENT meta'):
        raise ValueError('use c set to change card metadata state')
    states, done = document.keywords()
    if todo not in states:
        raise ValueError(f'unknown TODO state: {todo}')
    first, _, rest = entry.title.partition(' ')
    old = first if first in states else ''
    if old == todo:
        return old
    body = ''.join(document.lines[entry.start + 1:entry.end])
    if todo in done and re.search(r'[<\[]\d{4}-\d{2}-\d{2}[^>\]\n]* (?:\+\+?|\.\+)\d+[hdwmy]', body):
        raise ValueError('repeating Org tasks require a recurrence-aware transition')
    document.lines[entry.start] = '*' * entry.level + ' ' + todo + ' ' + (rest if old else entry.title) + document.eol
    log(document, org_id, f'- State "{todo}"       from "{old}"', args, state=True)
    return todo


def clock(document, org_id, action, args):
    context_text(args)
    entry = document.find(org_id)
    props = document.properties(entry)
    drawer = document.drawer(entry, 'CLOCK')
    opened = []
    if drawer:
        for index in range(drawer[0] + 1, drawer[1]):
            match = re.fullmatch(r'CLOCK: (\[[^]\n]+\])\s*', document.lines[index])
            if match:
                opened.append((index, match[1]))
    if len(opened) > 1:
        raise ValueError('multiple open clocks for heading')
    if props.get('CLOCK_SESSION_ID') and props['CLOCK_SESSION_ID'] != args.session_id:
        raise ValueError('clock belongs to another session')
    now = datetime.now()
    if action == 'clock-in':
        if opened:
            raise ValueError('clock already open for heading')
        document.append_drawer(org_id, 'CLOCK', f'CLOCK: {now:[%Y-%m-%d %a %H:%M]}')
        document.put(org_id, 'CLOCK_SESSION_ID', args.session_id)
        log(document, org_id, '- Clock-in', args)
    else:
        if not opened:
            raise ValueError('no open clock for heading')
        if props.get('CLOCK_SESSION_ID') != args.session_id:
            raise ValueError('clock belongs to another session')
        index, started = opened[0]
        start = datetime.strptime(started, '[%Y-%m-%d %a %H:%M]')
        minutes = max(0, int((now - start).total_seconds() // 60))
        document.lines[index] = f'CLOCK: {started}--{now:[%Y-%m-%d %a %H:%M]} => {minutes // 60}:{minutes % 60:02}{document.eol}'
        document.put(org_id, 'CLOCK_SESSION_ID', None)
        log(document, org_id, '- Clock-out', args)


FILETAGS_LINE = re.compile(r'#\+filetags:', re.I)
FILETAGS_OK = re.compile(r'#\+filetags:[ \t]*((?::[\w@#%]+)+:)[ \t]*', re.I)


def filetag_lines(lines):
    """Locate #+filetags: lines in the card header, before its first body heading."""
    found = []
    for index, line in enumerate(lines):
        stripped = line.rstrip('\r\n')
        if re.match(r'\* (?:COMMENT )?meta[ \t]*$', stripped):
            continue
        if stripped.startswith('* '):
            break
        if FILETAGS_LINE.match(stripped):
            match = FILETAGS_OK.fullmatch(stripped)
            if match is None:
                raise ValueError(f'malformed #+filetags line {index + 1}: {stripped!r}; '
                                 'use #+filetags: :tag1:tag2: (colon-delimited tags of letters, digits, _ @ # %)')
            found.append((index, match[1].strip(':').split(':')))
    return found


def read_filetags(text):
    tags = []
    for _, line_tags in filetag_lines(text.splitlines(keepends=True)):
        tags.extend(tag for tag in line_tags if tag not in tags)
    return tags


def card_tag(path, org_id, tag, add, args):
    """Add or remove one file tag and log it in the meta LOGBOOK; TODO_STATE is untouched."""
    def edit(document):
        context_text(args)
        lines = filetag_lines(document.lines)
        present = any(tag in line_tags for _, line_tags in lines)
        if present == add:
            return False
        eol = document.eol
        if add:
            if lines:
                index, line_tags = lines[0]
                document.lines[index] = '#+filetags: :' + ':'.join(line_tags + [tag]) + ':' + eol
            else:
                at = next((i + 1 for i, line in enumerate(document.lines) if re.match(r'#\+title:', line, re.I)), None)
                if at is None:
                    at = document.find(org_id).end
                document.insert(at, f'#+filetags: :{tag}:')
        else:
            for index, line_tags in reversed(lines):
                kept = [t for t in line_tags if t != tag]
                if len(kept) == len(line_tags):
                    continue
                if kept:
                    document.lines[index] = '#+filetags: :' + ':'.join(kept) + ':' + eol
                else:
                    del document.lines[index]
        log(document, org_id, f'- Card tag {"+" if add else "-"}{tag}', args)
        return True
    return modify(path, edit)


def edit_heading(path, org_id, action, args, todo='', card=False):
    def edit(document):
        if action == 'set':
            return transition(document, org_id, todo, args, card=card)
        if action in ('clock-in', 'clock-out'):
            return clock(document, org_id, action, args)
        raise ValueError(f'unknown Org action: {action}')
    return modify(path, edit)
