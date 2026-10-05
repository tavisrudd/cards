"""Card-owned rolling selection, dependency guards and explicit lane migration."""
from contextlib import contextmanager
from pathlib import Path
import fcntl
import json

from org_edit import TERMINAL_STATES as TERMINAL
from card_locations import notes_root, project, stable_key
from card_store import atomic_text, finish


def enabled(root, lane):
    return enabled_lane(notes_root(root) / lane)


def enabled_lane(lane):
    from org_edit import Document
    document = Document((Path(lane) / 'index.org').read_text())
    metadata = [entry for entry in document.entries() if entry.level == 1 and entry.title in ('meta', 'COMMENT meta')]
    if not metadata:
        return False
    if len(metadata) != 1:
        raise ValueError(f'{lane}: ambiguous lane metadata')
    value = document.properties(metadata[0]).get('SCHEDULING_SCHEMA')
    if value not in (None, '1'):
        raise ValueError(f'{lane}: unsupported SCHEDULING_SCHEMA {value}')
    return value == '1'


def paths(root, lane=None):
    location = project(root)
    base = location.notes_repo[2] / 'c-scheduling' if location.notes_repo else location.notes / '.c-scheduling'
    base.mkdir(exist_ok=True)
    return base / (stable_key(location.notes if lane is None else location.notes / lane) + ('.lock' if lane is None else '.json'))


@contextmanager
def lock(root):
    # Shared store mutation lock precedes this lock, then coordination/lane/file.
    with paths(root).open('a') as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        yield


def assert_clean(root):
    from cards import lane_names
    for lane in lane_names(root):
        if paths(root, lane).exists():
            raise ValueError(f'{lane}: interrupted scheduling migration; run c --lane {lane} migrate-scheduling --recover from primary')


def read_graph(root, reader):
    """Detect outside-editor generation changes, even though c owns its locks."""
    def stamps():
        result = {}
        for folder in notes_root(root).iterdir():
            path = folder / 'index.org'
            if folder.is_dir() and path.is_file():
                stat = path.stat()
                result[str(path)] = (stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns)
        return result
    for attempt in range(3):
        before = stamps()
        try:
            data = reader(root)
        except (ValueError, OSError):
            if before == stamps():
                raise
        else:
            if before == stamps():
                return data
    raise ValueError('card graph changed while reading; retry after concurrent edits settle')


def tokens(value, owner, key):
    import re
    words = value.split()
    if len(words) != len(set(words)) or any(not re.fullmatch(r'C[1-9][0-9]*', cid) for cid in words):
        raise ValueError(f'{owner}: {key} requires unique canonical C IDs')
    return words


def waiting_reason(text, org_id):
    from org_edit import Document
    import re
    document = Document(text)
    entry = document.find(org_id)
    drawer = document.drawer(entry, 'LOGBOOK')
    reason = None
    waiting = False
    if drawer:
        for line in document.lines[drawer[0] + 1:drawer[1]]:
            if line.startswith('- '):
                waiting = bool(re.match(r'- Card state \S+ → WAITING ', line))
                if waiting:
                    reason = None
            elif waiting and line.strip().startswith('Note: '):
                reason = line.strip()[6:]
    return reason


def members(data, group):
    return sorted((cid for cid, item in data.items() if group in item.get('groups', [])),
                  key=lambda cid: (data[cid].get('priority', 'B'), int(cid[1:])))


def membership_index(data):
    result = {cid: [] for cid in data}
    for cid, item in data.items():
        for group in item.get('groups', []):
            if group in result:
                result[group].append(cid)
    for values in result.values():
        values.sort(key=lambda cid: (data[cid].get('priority', 'B'), int(cid[1:])))
    return result


def validate(data):
    for cid, item in data.items():
        if item.get('priority', 'B') not in ('A', 'B', 'C'):
            raise ValueError(f'{cid}: CARD_PRIORITY must be A, B or C')
        for key in ('deps', 'groups'):
            values = item.get(key, [])
            if len(values) != len(set(values)):
                raise ValueError(f'{cid}: duplicate {key} references')
            for target in values:
                if target not in data:
                    raise ValueError(f'{cid}: missing {key} card {target}; correct or remove the reference')
                if cid == target:
                    raise ValueError(f'{cid}: cannot reference itself in {key}')
        for group in item.get('groups', []):
            if data[group].get('groups'):
                raise ValueError(f'{cid}: nested containers are not supported ({group})')
            if item['todo'] not in TERMINAL and data[group]['todo'] == 'DONE':
                raise ValueError(f'{cid}: open member of closed container {group}; reopen the container or remove membership')
    # Containers require closed members before DONE. Include those implicit
    # completion edges to reject deadlocks spanning dependency and membership.
    contents = membership_index(data)
    edges = {cid: list(item.get('deps', [])) + contents[cid] for cid, item in data.items()}
    done = set()
    for cid in data:
        if cid in done:
            continue
        stack = [(cid, iter(edges[cid]))]
        positions = {cid: 0}
        while stack:
            current, children = stack[-1]
            target = next(children, None)
            if target is None:
                done.add(current)
                positions.pop(current)
                stack.pop()
            elif target in positions:
                cycle = [item[0] for item in stack[positions[target]:]] + [target]
                raise ValueError('completion dependency cycle: ' + ' -> '.join(cycle))
            elif target not in done:
                positions[target] = len(stack)
                stack.append((target, iter(edges[target])))


def annotate(data):
    validate(data)
    contents = membership_index(data)
    result = {}
    for cid, item in data.items():
        sources = [group for group in item.get('groups', []) if data[group]['todo'] in ('NEXT', 'STARTED')]
        unmet = [dep for dep in item.get('deps', []) if data[dep]['todo'] != 'DONE']
        selected = item['todo'] not in TERMINAL and (item['todo'] in ('NEXT', 'STARTED') or bool(sources))
        result[cid] = dict(item, selected=selected, selected_by=sources, unmet=unmet,
                           ready=selected and item['todo'] in ('TODO', 'NEXT') and not unmet,
                           blocked=selected and (bool(unmet) or item['todo'] == 'WAITING'),
                           members=contents[cid])
    return result


def ensure_start(data, cid):
    validate(data)
    item = data[cid]
    if item['todo'] == 'WAITING':
        raise ValueError(f'{cid} is WAITING; release its hold with c set {cid} next or todo first')
    unmet = [dep + ' (' + data[dep]['todo'] + ')' for dep in item.get('deps', []) if data[dep]['todo'] != 'DONE']
    if unmet:
        raise ValueError(f'{cid} is blocked by ' + ', '.join(unmet) + '; prerequisites must be DONE')


def ensure_transition(data, cid, state):
    if data[cid]['todo'] in TERMINAL and state not in TERMINAL:
        for group in data[cid].get('groups', []):
            if data[group]['todo'] in TERMINAL:
                raise ValueError(f'{cid}: reopen container {group} or remove membership before reopening this member')
    if state == 'STARTED':
        ensure_start(data, cid)
    if state == 'DONE':
        unfinished = [member for member in members(data, cid) if data[member]['todo'] not in TERMINAL]
        if unfinished:
            raise ValueError(f'{cid} has unfinished members: ' + ', '.join(unfinished))
    updated = dict(data, **{cid: dict(data[cid], todo=state)})
    # CANCELLED containers may leave members open. They no longer select those
    # members; the closeout is not invalid merely because membership is retained.
    validate(updated)


def validate_project(root, data):
    validate(data)
    if project(root).mode == 'shared':
        from card_coordination import snapshot
        owners = (snapshot(root) or {}).get('owners', {})
        for cid, item in data.items():
            source = owners.get(cid, {}).get('project', project(root).project_id)
            for target in item.get('deps', []) + item.get('groups', []):
                destination = owners.get(target, {}).get('project', source)
                if source != destination:
                    raise ValueError(f'{cid}: cross-application reference to {target} is not supported')


def property_edit(root, data, cid, key, values, args):
    from org_edit import modify, log, context_text
    from card_coordination import guard
    guard(root, [cid])
    item = data[cid]
    path = Path(item['path'])
    if path.resolve() != path or path.is_symlink():
        raise ValueError('scheduling mutations cannot write aliased card paths')
    if not enabled(root, item['lane']):
        raise ValueError(f'{item["lane"]}: migrate scheduling before editing graph properties')
    field = {'CARD_PRIORITY': 'priority', 'DEPENDS_ON': 'deps', 'GROUPS': 'groups'}[key]
    updated = dict(data, **{cid: dict(item, **{field: values})})
    validate_project(root, updated)
    if field == 'deps' and item['todo'] in TERMINAL:
        raise ValueError('cannot change prerequisites on a closed card')
    if field == 'deps' and item['todo'] == 'STARTED':
        ensure_start(updated, cid)
    if field == 'groups':
        for group in set(values) - set(item.get('groups', [])):
            if not enabled(root, data[group]['lane']):
                raise ValueError(f'{group}: migrate its lane before selecting through this group')
            if data[group]['todo'] in TERMINAL and item['todo'] not in TERMINAL:
                raise ValueError(f'cannot add open {cid} to closed container {group}')
    value = values if isinstance(values, str) else ' '.join(values)
    def edit(document):
        old = document.properties(document.find(item['org_id'])).get(key)
        new = value or None
        if old != new:
            context_text(args)
            document.put(item['org_id'], key, new)
            log(document, item['org_id'], f'- {key} {old or "(none)"} → {new or "(none)"}', args)
    modify(item['path'], edit)


def row_summary(item, data):
    """Only meaningful scheduling differences belong in a listing row."""
    fields = []
    priority = ' [#' + item['priority'] + ']' if item.get('priority', 'B') != 'B' else ''
    sources = item.get('selected_by', []) if item.get('selected') else []
    if sources:
        fields.append('via ' + ', '.join(sources))
    other_groups = [group for group in item.get('groups', []) if group not in sources]
    if other_groups:
        fields.append('groups: ' + ', '.join(other_groups))
    unmet = item.get('unmet', [])
    if unmet and item['todo'] not in TERMINAL:
        fields.append('blocked: ' + ', '.join(dep + ' (' + data[dep]['todo'] + ')' for dep in unmet))
    elif item.get('deps'):
        fields.append('deps: ' + ', '.join(item['deps']))
    if item['todo'] == 'WAITING':
        reason = item.get('waiting_reason') or 'reason not recorded'
        fields.append('waiting: ' + ' '.join(reason.splitlines()))
    return priority + (' [' + '; '.join(fields) + ']' if fields else '')


def detail(item, data, *, compact=False):
    sources = (['individual ' + item['todo']] if item.get('selected') and item['todo'] in ('NEXT', 'STARTED') else []) + item.get('selected_by', [])
    blockers = [dep + ' (' + data[dep]['todo'] + ')' for dep in item.get('unmet', [])]
    if item['todo'] == 'WAITING':
        blockers.append('manual hold: ' + (item.get('waiting_reason') or 'reason not recorded'))
    if compact:
        fields = []
        if item.get('priority', 'B') != 'B':
            fields.append('Priority :: [#' + item['priority'] + ']')
        if item.get('selected_by'):
            fields.append('Selected by :: ' + ', '.join(item['selected_by']))
        if item.get('deps'):
            fields.append('Prerequisites :: ' + ', '.join(item['deps']))
        if item.get('groups'):
            fields.append('Groups :: ' + ', '.join(item['groups']))
        if blockers:
            fields.append('Blocked by :: ' + ', '.join(blockers))
        return '\n'.join('- ' + field for field in fields)
    return (f"- Priority :: {item.get('priority', 'B')}\n"
            f"- Selected :: {', '.join(sources) or 'no'}\n"
            f"- Prerequisites :: {', '.join(item.get('deps', [])) or 'none'}\n"
            f"- Groups :: {', '.join(item.get('groups', [])) or 'none'}\n"
            f"- Blocked by :: {', '.join(blockers) or 'none'}")


def member_view(data, cid, pretty=False, limit=20, table=False):
    rows = members(data, cid)
    annotated = annotate(data)
    label = lambda key: f"[[file:{data[key]['path']}][{key}]]" if pretty else key
    output = [f'* {cid} members :: {len(rows)}']
    if not rows:
        output.append('- No members')
    if table:
        output += ['| Card | State | Priority | Title | Blocked by |', '|------+-------+----------+-------+------------|']
    for key in rows[:limit]:
        item = annotated[key]
        blockers = ', '.join(dep + ' (' + data[dep]['todo'] + ')' for dep in item['unmet'])
        if item['todo'] == 'WAITING':
            blockers += (', ' if blockers else '') + 'manual hold: ' + (item.get('waiting_reason') or 'reason not recorded')
        if table:
            title = item['title'].replace('|', r'\vert{}').replace('\n', ' ')
            output.append(f"| {label(key)} | {item['todo']} | {item.get('priority', 'B')} | {title} | {blockers} |")
        else:
            output.append(f"- {label(key)} {item['title']} :: {item['todo']} [{item.get('priority', 'B')}]" + (f' blocked by {blockers}' if blockers else ''))
    if len(rows) > limit:
        output.append(f'- ... ({len(rows) - limit} more; increase --limit)')
    return '\n'.join(output)


def recover(root, lane):
    journal = paths(root, lane)
    if not journal.exists():
        return '- No interrupted scheduling migration'
    receipt = json.loads(journal.read_text())
    lane_path = notes_root(root) / lane
    if receipt['lane'] != str(lane_path.resolve()):
        raise ValueError('scheduling recovery lane binding mismatch')
    for name, text in receipt['files'].items():
        path = Path(name)
        allowed = path == lane_path / 'index.org' or (path.parent.parent == notes_root(root) and path.name == 'index.org' and path.parent.name in receipt['cards'])
        if not allowed or path.is_symlink() or path.resolve() != path:
            raise ValueError('invalid scheduling recovery destination')
    for name, text in receipt['files'].items():
        atomic_text(Path(name), text)
    finish(journal, dict(receipt, links={}))
    return '- Restored pre-migration scheduling state; rerun the preview'


def migrate(root, lane, data, args):
    from cards import sequence_entries, meta_properties, check, lane_from, links
    from org_edit import Document, transition, log, modify, context_text
    from card_coordination import primary_only
    primary_only(root)
    if getattr(args, 'recover', False):
        return recover(root, lane)
    assert_clean(root)
    path = notes_root(root) / lane / 'index.org'
    if enabled(root, lane):
        return f'* Migration :: {lane}\n- Scheduling schema 1 already applied; no changes'
    validate_project(root, data)
    check(root, lane, path.parent, data, links(path.parent))
    entries = sequence_entries(path.parent)
    chosen = [cid for cid, _ in entries if data[cid]['todo'] == 'TODO']
    held = [cid for cid, _ in entries if data[cid]['todo'] == 'WAITING']
    report = (f'* Migration :: {lane}\n- Select as NEXT: ' + (', '.join(chosen) or 'none') +
              '\n- Preserve WAITING holds: ' + (', '.join(held) or 'none') +
              '\n- Other TODO cards remain backlog; default priority B\n'
              '- Preserve the complete sequence.org as authored context; infer no dependencies\n')
    if not args.apply:
        return report + '- Preview only; use --apply to convert this lane'
    context_text(args)
    staged = {}
    for cid in chosen:
        item = data[cid]
        document = Document(Path(item['path']).read_text())
        transition(document, item['org_id'], 'NEXT', args, card=True)
        staged[item['path']] = ''.join(document.lines)
    document = Document(path.read_text())
    props = meta_properties(path.read_text())
    document.put(props['ID'], 'SCHEDULING_SCHEMA', '1')
    log(document, props['ID'], '- Scheduling schema → 1; sequence retained as context', args)
    staged[str(path)] = ''.join(document.lines)
    for name in staged:
        if Path(name).is_symlink() or Path(name).resolve() != Path(name):
            raise ValueError('migration cannot write aliased card/lane paths')
    journal = paths(root, lane)
    before = {name: Path(name).read_text() for name in staged}
    receipt = {'lane': str(path.parent.resolve()), 'cards': chosen, 'files': before}
    atomic_text(journal, json.dumps(receipt))
    try:
        for name, text in staged.items():
            # Publish lane activation last; journal remains until validation.
            def replace(document, text=text, name=name):
                if ''.join(document.lines) != before[name]:
                    raise ValueError(f'{name}: changed after migration preview')
                document.lines[:] = text.splitlines(keepends=True)
            modify(name, replace)
        check(root, lane, path.parent, __import__('cards').cards(root), links(path.parent), pending=False)
    except BaseException:
        recover(root, lane)
        raise
    finish(journal, dict(receipt, links={}))
    return report + '- Applied scheduling schema 1'
