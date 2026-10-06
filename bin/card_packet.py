"""Bounded, deterministic card working context using the shared Org renderer."""
from __future__ import annotations

from dataclasses import dataclass
import os
from pathlib import Path
import re
import subprocess

LINK = re.compile(r'\[\[([^]\n]+)\](?:\[([^]\n]*)\])?\]')
FILE_SETTINGS = re.compile(
    r'^\s*#\+(?!(?:name|caption|results|header|headers|call|include|plot|tblfm|'
    r'attr_\w+)\s*:)[\w-]+\s*:', re.I)


@dataclass
class Section:
    level: int
    title: str
    line: int
    body: list[str]
    org_id: str | None = None
    revision: str | None = None
    custom_id: str | None = None

    @property
    def state(self):
        word = self.title.split()[0] if self.title else ''
        return word if word in ('TODO', 'NEXT', 'STARTED', 'WAITING', 'DONE', 'CANCELLED') else None


def sections(text: str, pretty: bool = False) -> list[Section]:
    """Select Org sections without mistaking literal block text for headings."""
    result = [Section(0, '', 1, [])]
    block = None
    drawer = None
    for line_no, line in enumerate(text.splitlines(), 1):
        if block:
            result[-1].body.append(line)
            if re.match(r'^\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                block = None
            continue
        begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
        if begin:
            block = begin[1]
            result[-1].body.append(line)
            continue
        if drawer:
            if drawer == 'PROPERTIES':
                prop = re.match(r'^\s*:ID:\s*(\S+)\s*$', line)
                if prop:
                    result[-1].org_id = prop[1]
                custom = re.match(r'^\s*:CUSTOM_ID:\s*(\S+)\s*$', line, re.I)
                if custom:
                    result[-1].custom_id = custom[1]
            if line.strip() == ':END:':
                drawer = None
            continue
        if re.fullmatch(r'\s*:(?:PROPERTIES|LOGBOOK|CLOCK):\s*', line):
            drawer = line.strip().strip(':')
            continue
        heading = re.match(r'^(\*+) (.+)$', line)
        if heading:
            result.append(Section(len(heading[1]), heading[2], line_no, []))
        elif (not re.match(r'^\s*#\+(?:title|startup|property):', line, re.I)
              and (pretty or not FILE_SETTINGS.match(line))):
            result[-1].body.append(line)
    return result


def file_revision(path: Path, root: Path) -> str | None:
    from card_locations import path_owner
    repo = path_owner(path, root)
    run = subprocess.run(['git', 'log', '-1', '--format=%h', '--', str(path)],
                         cwd=repo[0] if repo else root, capture_output=True, text=True, timeout=5)
    value = run.stdout.strip()
    return value if run.returncode == 0 and re.fullmatch(r'[0-9a-f]{4,64}', value) else None


def file_target(path: Path, root: Path, revision: str | None = None) -> str | None:
    from card_locations import project, path_owner
    location = project(root)
    path = path.resolve()
    if revision is None and path.parent.parent == location.notes and re.fullmatch(r'C[0-9]+', path.parent.name) and path.name == 'index.org':
        target = path.relative_to(root).as_posix() if path.is_relative_to(root) else str(path)
        return 'file:' + target
    repo = path_owner(path, root)
    target = path.relative_to(repo[0] if repo else root).as_posix() if path.is_relative_to(root) else str(path)
    revision = revision or file_revision(path, root)
    return f'file-rev:{revision}:{target}' if revision else None


def file_header(path: Path, root: Path, revision: str | None = None, level: int = 2) -> str:
    from card_locations import notes_root
    try:
        relative = path.relative_to(root)
        parts = relative.parts
        if len(parts) >= 3 and parts[0] == 'notes' and re.fullmatch(r'C[0-9]+', parts[1]):
            tail = '/'.join(parts[2:])
            display = parts[1] + ('' if tail == 'index.org' else '/' + tail)
        else:
            display = relative.as_posix()
    except ValueError:
        display = path.relative_to(notes_root(root)).as_posix() if path.is_relative_to(notes_root(root)) else str(path)
    target = file_target(path, root, revision)
    label = f'[[{target}][{display}]]' if target else display
    return '*' * level + ' ' + label


def locator(path: Path, section: Section, root: Path) -> str:
    label = f'L:{section.line}'
    return f'[[id:{section.org_id}][{label}]]' if section.org_id else f'[{label}]'


def heading(path: Path, section: Section, root: Path, level: int | None = None, locators: bool = True) -> str:
    depth = max(1, section.level) if level is None else level
    title = '*' * depth + ' ' + section.title if section.title else ''
    return (title + ' ' if title else '') + locator(path, section, root) if locators else title


def plain_links(text: str) -> str:
    """Simplify only card entry links, preserving other links and literal blocks."""
    def simplify(match):
        target = match[1]
        path = None
        if target.startswith('file-rev:'):
            parts = target.split(':', 2)
            if len(parts) == 3 and parts[1] and parts[2]:
                path = parts[2]
        elif target.startswith('file:') and target[5:]:
            path = target[5:]
        elif not re.match(r'^[A-Za-z][A-Za-z0-9+.-]*:', target):
            path = target
        entry = re.search(r'(?:^|/)(C[0-9]+)/index\.org$', path.split('::', 1)[0]) if path is not None else None
        if entry:
            return entry[1]
        return match[0]
    rows = []
    block = None
    for line in text.splitlines(keepends=True):
        if block:
            rows.append(line)
            if re.match(r'^\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                block = None
        else:
            begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
            if begin:
                block = begin[1]
                rows.append(line)
            else:
                rows.append(LINK.sub(simplify, line))
    return ''.join(rows)


def render(text: str) -> str:
    """Keep selected bodies as Org, so a viewer can render them exactly once."""
    return text.strip('\n')


def bounded(text: str, limit: int, hint: str, suffix: str | None = None) -> str:
    if len(text) + len(suffix or "") <= limit:
        return text + (suffix or "")
    suffix = suffix if suffix is not None else f'\n\n** omitted\n- More context; {hint}'
    available = max(0, limit - len(suffix))
    while True:
        prefix = text[:available]
        if '\n' in prefix:
            prefix = prefix.rsplit('\n', 1)[0]
        block = None
        for line in prefix.splitlines():
            if block:
                if re.match(r'^\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                    block = None
            else:
                begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
                if begin:
                    block = begin[1]
        closing = '\n#+end_' + block if block else ''
        result = prefix + closing + suffix[:limit]
        if len(result) <= limit:
            return result
        available = max(0, available - (len(result) - limit))


def token_bounded(text: str, limit: int, hint: str, suffix: str | None = None) -> str:
    from card_tokens import count
    if count(text + (suffix or "")) <= limit:
        return text + (suffix or "")
    # Reuse Org-aware character truncation; search for a fitting complete render,
    # counting its closure and omission note as part of the token budget.
    low, high = 0, len(text) - 1
    best = ''
    while low <= high:
        middle = (low + high) // 2
        candidate = bounded(text, middle, hint, suffix=suffix)
        if count(candidate) <= limit:
            best = candidate
            low = middle + 1
        else:
            high = middle - 1
    return best



def plain_full_card(data: dict, rendered: str, tokens: int = 5000) -> str:
    if not 250 <= tokens <= 250000:
        raise ValueError('--tokens must be between 250 and 250000')
    rows = rendered.splitlines()
    cid = data['id']
    # ov's plain file preamble is a title and source path; replace only that
    # recognized preamble, preserving all source heading levels and bodies.
    if rows and re.fullmatch(re.escape(cid) + r'\s*[—-]\s*.+', rows[0]):
        rows.pop(0)
        if rows and (rows[0] == str(data['path']) or rows[0].endswith(f'notes/{cid}/index.org')):
            rows.pop(0)
    body = '\n'.join(rows).strip('\n')
    title = plain_links(data['title'])
    text = f'* {cid} - {title}:' + ('\n\n' + plain_links(body) if body else '')
    return token_bounded(text, tokens - 2,
                         f'c show-full {cid[1:]} --tokens {tokens * 2}')


def pretty_full_card(data: dict) -> str:
    path = Path(data['path'])
    chunks = [f'* [[file:{path}][{data["id"]} - {data["title"]}:]]']
    hidden_level = None
    for section in sections(path.read_text(), pretty=True):
        if hidden_level is not None and section.level > hidden_level:
            continue
        hidden_level = section.level if section.title == 'meta' or section.title.startswith('COMMENT ') else None
        if hidden_level is not None:
            continue
        body = '\n'.join(section.body).strip('\n')
        text = heading(path, section, path.parent, locators=False) if section.title else ''
        text += ('\n\n' if text and body else '') + body
        # Combined cards retain their source bases without reparenting headings.
        def absolute_file(match):
            target = match[1]
            if not target.startswith('file:'):
                return match[0]
            filename, sep, jump = target[5:].partition('::')
            if not filename:
                return match[0]
            destination = Path(filename).expanduser()
            if not destination.is_absolute():
                destination = path.parent / destination
            target = 'file:' + str(destination.resolve()) + sep + jump
            return '[[' + target + ']' + ('[' + match[2] + ']' if match[2] is not None else '') + ']'
        # Rewrite real file links; examples inside literal blocks remain exact.
        output = []
        block = None
        for line in text.splitlines():
            if block:
                output.append(line)
                if re.match(r'^\s*#\+end_' + re.escape(block) + r'\s*$', line, re.I):
                    block = None
            else:
                begin = re.match(r'^\s*#\+begin_(\w+)\b', line, re.I)
                if begin:
                    block = begin[1]
                    output.append(line)
                else:
                    output.append(LINK.sub(absolute_file, line))
        if output:
            chunks.append('\n'.join(output))
    return '\n\n'.join(chunks)


class Packet:
    def __init__(self, root: Path, budget: int, expand: bool, include_lane: bool = False, pretty: bool = False):
        self.root = root
        from card_locations import project
        location = project(root)
        self.rebased = pretty and (location.mode != 'checkout-local' or location.notes != root / 'notes')
        self.budget = budget
        self.expand = expand
        self.include_lane = include_lane
        self.pretty = pretty
        self.heading_locators = True
        self.token_budget = False
        self.seen = set()
        self.cache = {}
        # Conservative construction provenance: even a truncated linked fragment
        # makes this a mixed-document packet. Revisions cannot name live context.
        self.source_documents = set()

    def bounded(self, text, limit, hint, suffix=None):
        if not self.pretty:
            text = plain_links(text)
            suffix = plain_links(suffix) if suffix is not None else None
        if self.token_budget:
            return token_bounded(text, limit, hint, suffix=suffix)
        return bounded(text, limit, hint, suffix=suffix)

    def fragment(self, text, limit, hint):
        text = text if self.pretty else plain_links(text)
        output = self.bounded(text, limit, hint, suffix='')
        if output != text:
            self.truncated = True
        return output.rstrip('\n')

    def finish_card(self, text, limit, hint, notes):
        from card_tokens import count
        size = count if self.token_budget else len
        text = text if self.pretty else plain_links(text)
        footer = '\n\n** omitted\n' + '\n'.join(notes) if notes else ''
        if self.truncated or size(text + footer) > limit:
            notes = [*notes, f'- More context; {hint}']
            footer = '\n\n** omitted\n' + '\n'.join(notes)
        return self.bounded(text, limit, hint, suffix=footer)

    def read(self, path):
        path = path.resolve()
        if path not in self.cache:
            from card_locations import absolute_links
            text = path.read_text()
            self.cache[path] = sections(absolute_links(text, path) if self.rebased else text, pretty=self.pretty)
        return self.cache[path]

    def resolve(self, target: str, source: Path):
        from org_edit import normalize_id
        normalized = normalize_id(target)
        if target.startswith(('id:', 'org:')) or normalized.startswith('org:'):
            target = 'id:' + normalized
        custom = target.startswith(('custom-id:', '#')) or ':' not in target
        if target.startswith('id:') or custom:
            org_id = target.removeprefix('custom-id:').removeprefix('#') if custom else target[3:]
            if not org_id:
                raise ValueError('empty Org ID or CUSTOM_ID')
            field = 'custom_id' if custom else 'org_id'
            from card_locations import project, git_repository
            roots = project(self.root).context_roots
            run = subprocess.run(['rg', '--no-config', '--hidden', '--no-ignore',
                '-l', '-0', '-F', '-g', '*.org', '-e', org_id, *(str(root) for root in roots)],
                capture_output=True, timeout=5)
            if run.returncode not in (0, 1):
                raise ValueError('Org ID lookup failed')
            matches = []
            physical = set()
            for name in run.stdout.split(b'\0'):
                if name:
                    path = Path(os.fsdecode(name)).resolve()
                    if path in physical:
                        continue
                    physical.add(path)
                    for section in self.read(path):
                        if getattr(section, field) == org_id:
                            matches.append((path, section))
            if len(matches) > 1:
                # Include new project files while excluding generated/ignored copies.
                preferred = []
                for path, section in matches:
                    repo = git_repository(path.parent)
                    if not repo:
                        continue
                    tracked = subprocess.run(['git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z'], cwd=repo[0], capture_output=True, timeout=5)
                    if tracked.returncode == 0:
                        names = {(repo[0] / os.fsdecode(name)).resolve() for name in tracked.stdout.split(b'\0') if name}
                        if path in names:
                            preferred.append((path, section))
                if len(preferred) == 1:
                    matches = preferred
            if len(matches) != 1:
                label = 'CUSTOM_ID' if custom else 'ID'
                raise ValueError(f'{label} has {len(matches)} destinations')
            return matches[0]
        if target.startswith(('file:', 'file-rev:')):
            revision = None
            if target.startswith('file-rev:'):
                revision, sep, filename = target[9:].partition(':')
                if not sep or not re.fullmatch(r'[0-9a-fA-F]{4,64}', revision):
                    raise ValueError('invalid pinned revision link')
                filename, _, jump = filename.partition('::')
            else:
                filename, _, jump = target[5:].partition('::')
            path = Path(filename).expanduser()
            base = self.root if revision else source.parent
            path = (base / path).resolve() if not path.is_absolute() else path.resolve()
            if path.suffix.lower() != '.org':
                raise ValueError('non-Org reference; read its source locator')
            if revision:
                from card_locations import pinned_source, absolute_links
                path, text = pinned_source(self.root, source, filename, revision)
                key = (path, revision)
                if key not in self.cache:
                    self.cache[key] = sections(absolute_links(text, path) if self.rebased else text, pretty=self.pretty)
                    for section in self.cache[key]:
                        section.revision = revision
                candidates = self.cache[key]
            else:
                candidates = self.read(path)
            if not jump:
                return path, candidates[0]
            if jump.isdecimal():
                line = int(jump)
                candidates = [s for s in candidates if s.line <= line]
                return path, candidates[-1]
            query = jump.removeprefix('*').strip()
            matches = ([s for s in candidates if s.custom_id == jump[1:]] if jump.startswith('#')
                       else [s for s in candidates if s.title == query])
            if len(matches) != 1:
                raise ValueError('heading destination missing or ambiguous')
            return path, matches[0]
        raise ValueError('reference is not a local Org ID or file link')

    def excerpt(self, path, section, level: int | None = None):
        if section.title in ('meta', 'COMMENT meta'):
            return '** omitted\n- Metadata.'
        rows = self.cache[(path, section.revision)] if section.revision else self.read(path)
        index = rows.index(section)
        body = '\n'.join(section.body)
        children = []
        metadata_level = None
        for child in rows[index + 1:]:
            if section.level and child.level <= section.level:
                break
            if metadata_level is not None and child.level > metadata_level:
                continue
            metadata_level = child.level if child.title in ('meta', 'COMMENT meta') else None
            if metadata_level is not None:
                continue
            children.append(heading(path, child, self.root,
                                    None if level is None else level + child.level - section.level - (1 if section.level == 0 else 0), locators=self.heading_locators))
        output = (heading(path, section, self.root, level, locators=self.heading_locators) + '\n\n' if section.title else '')
        output += render(body) if body.strip() else ''
        if children:
            output += ('\n\n' if output else '') + '\n'.join(children)
        return output.strip()

    def parents(self, path, section):
        rows = self.cache[(path, section.revision)] if section.revision else self.read(path)
        parents = []
        for candidate in rows[:rows.index(section)]:
            if not candidate.level:
                continue
            while parents and parents[-1].level >= candidate.level:
                parents.pop()
            parents.append(candidate)
        return [parent for parent in parents if parent.level < section.level
                and parent.title not in ('meta', 'COMMENT meta')]

    def card(self, data: dict, limit: int) -> str:
        self.truncated = False
        hint_budget = limit + 2 if self.token_budget else limit
        path = Path(data['path'])
        self.source_documents.add((path.resolve(), None))
        rows = self.read(path)
        if len(path.read_text().splitlines()) < 50:
            lane = f" | {data['lane']}" if self.include_lane else ""
            recent = (' | active' if data['active'] else ' | inactive') if 'active' in data else ''
            chunks = [f"* {data['id']}{lane} | {data.get('state', data['todo'])}{''.join(' | ' + tag for tag in data.get('tags', ()))}{recent} | {data['title']}"]
            if data.get('routing'):
                from card_coordination import route_lines
                chunks.append('** Branch routing\n' + '\n'.join(route_lines(self.root, data['routing'])))
            if data.get('scheduling'):
                chunks.append('** Scheduling\n' + data['scheduling'])
            hidden_level = None
            for section in rows:
                if hidden_level is not None and section.level > hidden_level:
                    continue
                hidden_level = (section.level if section.title.startswith('COMMENT ')
                                or section.title == 'meta' else None)
                if hidden_level is None:
                    body = '\n'.join(section.body)
                    if section.level:
                        chunks.append(heading(path, section, self.root, section.level + 1, locators=self.heading_locators)
                                      + ('\n\n' + render(body) if body.strip() else ''))
                    elif body.strip():
                        chunks.append(render(body))
            return self.finish_card('\n\n'.join(chunks), limit, f'c {data["id"][1:]} --tokens {hint_budget * 2}', [])
        tasks = []
        hidden_level = None
        for section in rows:
            if hidden_level is not None and section.level > hidden_level:
                continue
            hidden_level = (section.level if section.state in ('DONE', 'CANCELLED')
                            or section.title.startswith('COMMENT ') or section.title == 'meta' else None)
            if hidden_level is None and section.state:
                tasks.append(section)
        current = next((s for s in tasks if s.state == 'STARTED'), tasks[0] if tasks else None)
        selected = [s for s in rows if s.title.lower() in ('context', 'scope and gate')]
        if current:
            selected.append(current)
            # Include its non-completed nested task notes, stopping at a sibling.
            start = rows.index(current) + 1
            hidden_level = None
            for child in rows[start:]:
                if child.level <= current.level:
                    break
                if hidden_level and child.level > hidden_level:
                    continue
                hidden_level = child.level if child.state in ('DONE', 'CANCELLED') else None
                if hidden_level is None:
                    selected.append(child)
        lane = f" | {data['lane']}" if self.include_lane else ""
        recent = (' | active' if data['active'] else ' | inactive') if 'active' in data else ''
        chunks = [f"* {data['id']}{lane} | {data.get('state', data['todo'])}{''.join(' | ' + tag for tag in data.get('tags', ()))}{recent} | {data['title']}"]
        if data.get('routing'):
            from card_coordination import route_lines
            chunks.append('** Branch routing\n' + '\n'.join(route_lines(self.root, data['routing'])))
        if data.get('scheduling'):
            chunks.append('** Scheduling\n' + data['scheduling'])
        for section in selected:
            body = '\n'.join(section.body)
            chunks.append(heading(path, section, self.root, section.level + 1, locators=self.heading_locators) + '\n\n' + (render(body) if body.strip() else ''))
        others = [s for s in tasks if s not in selected]
        if others:
            chunks.append('** Open tasks:\n' + '\n'.join(
                heading(path, s, self.root, 3, locators=self.heading_locators) for s in others))
        completed = sum(s.state in ('DONE', 'CANCELLED') for s in rows)
        omissions = [f'- {completed} completed task' + ('.' if completed == 1 else 's.')] if completed else []
        references = []
        for section in selected:
            for match in LINK.finditer('\n'.join(section.body)):
                target, label = match.groups()
                if target not in [t for t, _ in references]:
                    references.append((target, label or target))
        if references:
            rows = []
            for target, label in references:
                linked_target = target
                if self.pretty and target.startswith('file:'):
                    filename, sep, jump = target[5:].partition('::')
                    destination = Path(filename).expanduser()
                    if not destination.is_absolute():
                        destination = path.parent / destination
                    linked_target = file_target(destination.resolve(), self.root)
                    if linked_target:
                        linked_target += sep + jump if sep else ''
                if not self.pretty and target.startswith(('file:', 'file-rev:')):
                    rows.append('- ' + plain_links(f'[[{target}][{label}]]'))
                else:
                    rows.append(f'- [[{linked_target}][{label}]]' if self.pretty and linked_target else f'- {label}: {target}')
            chunks.append('** References:\n' + '\n'.join(rows))
        main = self.fragment('\n\n'.join(chunks), limit if not self.expand or not references else limit * 2 // 3,
                       f'c {data["id"][1:]} --tokens {hint_budget * 2}')
        expansions = []
        omitted_links = []
        expanded = []
        shown_file = (path.resolve(), None)
        if self.expand:
            for target, label in references[:8]:
                if not target.startswith(('id:', 'file:', 'file-rev:')):
                    continue
                try:
                    linked_path, section = self.resolve(target, path)
                    key = (linked_path, section.revision, section.line)
                    if key in self.seen:
                        omitted_links.append(f'- {label}: already included above.')
                        continue
                    next_file = (linked_path, section.revision)
                    header = (file_header(linked_path, self.root, section.revision) + '\n'
                              if next_file != shown_file else '')
                    shown_file = next_file
                    if not self.pretty:
                        header = plain_links(header)
                    expansions.append(header +
                                      self.fragment(self.excerpt(linked_path, section, 3), 2000, f'c peek {target!r} --tokens 4000'))
                    self.source_documents.add((linked_path.resolve(), section.revision))
                    expanded.append((key, expansions[-1]))
                except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
                    omitted_links.append(f'- {label}: {exc}')
            if len(references) > 8:
                omitted_links.append(f'- {len(references)-8} links; limit 8.')
        output = self.finish_card(main + ('\n\n' + '\n\n'.join(expansions) if expansions else ''),
                                  limit, f'c {data["id"][1:]} --tokens {hint_budget * 2}',
                                  omissions + omitted_links)
        for key, text in expanded:
            if text in output:
                self.seen.add(key)
        return output


def work_packet(root: Path, data: list[dict], budget: int = 12000, expand: bool = True, pretty: bool = False, tokens: int | None = None, source_documents: set | None = None) -> str:
    if tokens is not None:
        if not 250 <= tokens <= 250000:
            raise ValueError("--tokens must be between 250 and 250000")
        budget = tokens
    if tokens is None and (budget < 1000 or budget > 1000000):
        raise ValueError('internal character budget must be between 1000 and 1000000')
    from cards import lane_names
    packet = Packet(root, budget, expand, include_lane=len(lane_names(root)) > 1, pretty=pretty)
    packet.heading_locators = pretty
    packet.token_budget = tokens is not None
    separator = '\n\n'
    from card_tokens import count
    size = count if tokens is not None else len
    per_card = tokens if tokens is not None else (budget - size(separator) * (len(data) - 1)) // len(data)
    if per_card < (125 if tokens is not None else 500):
        raise ValueError("too many cards for budget; increase --tokens")
    chunks = []
    for card in data:
        output = packet.card(card, per_card - 2 if tokens is not None else per_card)
        if tokens is not None:
            output = token_bounded(output + '\n', tokens,
                                   f'c {card["id"][1:]} --tokens {tokens * 2}').rstrip('\n')
        chunks.append(output)
    if source_documents is not None:
        source_documents.update(packet.source_documents)
    return separator.join(chunks)


def peek(root: Path, targets: list[str], source: Path, budget: int = 6000, pretty: bool = False, tokens: int | None = None, source_documents: set | None = None) -> str:
    if tokens is not None:
        if not 250 <= tokens <= 250000:
            raise ValueError("--tokens must be between 250 and 250000")
        budget = tokens
    if tokens is None and not 1000 <= budget <= 1000000:
        raise ValueError('internal character budget must be between 1000 and 1000000')
    packet = Packet(root, budget, False, pretty=pretty)
    packet.token_budget = tokens is not None
    chunks = []
    per_target = (budget - 7 * (len(targets) - 1)) // len(targets)
    if per_target < (125 if tokens is not None else 500):
        raise ValueError("too many links for budget; increase --tokens")
    shown_file = None
    for raw in targets:
        match = LINK.fullmatch(raw)
        target = match[1] if match else raw
        path, section = packet.resolve(target, source)
        key = (path, section.revision, section.line)
        if key in packet.seen:
            continue
        packet.seen.add(key)
        next_file = (path, section.revision)
        header = file_header(path, root, section.revision, level=1) + '\n' if next_file != shown_file else ''
        shown_file = next_file
        if source_documents is not None:
            source_documents.add((path.resolve(), section.revision))
        ancestry = ''.join(heading(path, parent, root, parent.level + 1) + '\n'
                           for parent in packet.parents(path, section))
        chunks.append(packet.bounded(header + ancestry + packet.excerpt(path, section, max(2, section.level + 1)),
                              per_target, f'c peek {target!r} --tokens {budget * 2}'))
    output = '\n\n'.join(chunks)
    return token_bounded(output + '\n', budget, f'c peek {targets[0]!r} --tokens {budget * 2}').rstrip('\n') if tokens is not None else output
