"""Shared Git coordination, independent of checkout branches and indexes."""
from contextlib import contextmanager
from pathlib import Path
import fcntl
import json
import types
import subprocess

REF = 'refs/heads/_meta_c_state'
FILE = 'coordination.json'
SCHEMA = 'c-coordination-v1'


def git(root, *args, input=None, check=True):
    return subprocess.run(['git', '-C', str(root), *args], input=input,
                          text=True, capture_output=True, check=check)


def repository(root):
    root = Path(root).resolve()
    if not any((parent / '.git').exists() for parent in (root, *root.parents)):
        return None
    run = git(root, 'rev-parse', '--show-toplevel', check=False)
    if run.returncode:
        return None
    top = Path(run.stdout.strip()).resolve()
    common = Path(git(top, 'rev-parse', '--git-common-dir').stdout.strip())
    common = common.resolve() if common.is_absolute() else (top / common).resolve()
    # Git lists the primary worktree first, regardless of its branch name.
    primary = Path(git(top, 'worktree', 'list', '--porcelain').stdout.splitlines()[0][9:]).resolve()
    return top, primary, common


@contextmanager
def lock(root, exclusive=True):
    repo = repository(root)
    if repo is None:
        raise ValueError('coordination requires a Git project')
    with (repo[2] / 'c-coordination.lock').open('a') as stream:
        fcntl.flock(stream, fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH)
        yield


def primary_only(root):
    repo = repository(root)
    caller = repository(Path.cwd())
    if repo is None or repo[0] != repo[1] or (caller and caller[0] != caller[1]):
        target = repo[1] if repo else root
        raise ValueError(f'shared coordination requires the primary checkout: cd {target}')
    return repo


def snapshot(root):
    """One Git blob is a consistent snapshot; no checkout or index writes."""
    if repository(root) is None:
        return None
    tip = git(root, 'rev-parse', '--verify', REF, check=False)
    if tip.returncode:
        return None
    data = json.loads(git(root, 'show', tip.stdout.strip() + ':' + FILE).stdout)
    if data.get('schema') != SCHEMA or not isinstance(data.get('owners'), dict):
        raise ValueError('invalid coordination schema')
    allocator_module(root).validate_state(data.get('allocator'))
    paths, branches = set(), set()
    for cid, item in data['owners'].items():
        import re
        if not re.fullmatch(r'C[0-9]+', cid) or not isinstance(item, dict):
            raise ValueError('invalid coordination owner')
        if (item.get('phase') not in ('assigned', 'completed', 'integrated')
                or not isinstance(item.get('branch'), str) or not item['branch']
                or not isinstance(item.get('worktree'), str) or not Path(item['worktree']).is_absolute()):
            raise ValueError(f'invalid ownership record: {cid}')
        if item['worktree'] in paths or item['branch'] in branches:
            raise ValueError('duplicate coordination branch/worktree allocation')
        paths.add(item['worktree'])
        branches.add(item['branch'])
    return data


def write(root, data, message):
    old = git(root, 'rev-parse', '--verify', REF, check=False)
    previous = old.stdout.strip() if old.returncode == 0 else None
    blob = git(root, 'hash-object', '-w', '--stdin', input=json.dumps(data, indent=2, sort_keys=True) + '\n').stdout.strip()
    tree = git(root, 'mktree', input=f'100644 blob {blob}\t{FILE}\n').stdout.strip()
    args = ['-c', 'commit.gpgsign=false', 'commit-tree', tree]
    if previous:
        args += ['-p', previous]
    commit = git(root, *args, input=message + '\n').stdout.strip()
    git(root, 'update-ref', REF, commit, previous or '0' * len(commit))


def allocator_module(root):
    # Compile without import caches: coordination must not write into checkout.
    script = repository(root)[1] / 'notes/scripts/allocate_codex_task_ids.py'
    module = types.ModuleType('c_allocator')
    module.__file__ = str(script)
    exec(compile(script.read_text(), str(script), 'exec'), module.__dict__)
    return module


def initial(root):
    repo = repository(root)
    ledger = repo[1] / 'notes/codex-task-id-allocations.json'
    return {'schema': SCHEMA, 'allocator': allocator_module(root).validate_state(json.loads(ledger.read_text())), 'owners': {}}


def update(root, message, change):
    primary_only(root)
    with lock(root):
        data = snapshot(root)
        if data is None:
            raise ValueError('coordination not migrated; upgrade all checkout tools, then run c worktree init in primary')
        result = change(data)
        write(root, data, message)
        return result


def initialize(root):
    repo = primary_only(root)
    # Serialize with both legacy allocation entry points during the switch.
    with (repo[2] / 'c-allocate-commit.lock').open('a') as cli_lock, \
         (repo[2] / 'codex-task-id-allocations.lock').open('a') as allocator_lock:
        fcntl.flock(cli_lock, fcntl.LOCK_EX)
        fcntl.flock(allocator_lock, fcntl.LOCK_EX)
        with lock(root):
            if snapshot(root) is not None:
                return
            status = git(root, 'status', '--porcelain', '--', 'notes/codex-task-id-allocations.json').stdout
            if status.strip():
                raise ValueError('commit the legacy allocation ledger before migration')
            write(root, initial(root), 'Initialize shared C coordination from legacy ledger')


def reserve(root, count, lane, purpose):
    allocator = allocator_module(root)
    purpose = ' '.join(purpose.split())
    if count <= 0 or not allocator.LANE.fullmatch(lane) or not 1 <= len(purpose) <= 240:
        raise ValueError('invalid count, lane or purpose for allocation')
    def change(data):
        state = allocator.validate_state(data['allocator'])
        first = state['next_id']
        record = dict(first=first, last=first + count - 1, count=count, kind='reservation',
                      lane=lane, purpose=purpose, sequence=len(state['allocations']) + 1)
        state['allocations'].append(record)
        state['next_id'] = record['last'] + 1
        allocator.validate_state(state)
        return record
    return update(root, f'Reserve {count} C IDs for {lane}', change)


def ownership(root):
    """Resolve by registered checkout AND branch, never by branch-name heuristics."""
    repo = repository(root)
    if repo is None or repo[0] == repo[1]:
        return None
    branch = git(root, 'symbolic-ref', '--quiet', '--short', 'HEAD', check=False).stdout.strip()
    owners = (snapshot(root) or {}).get('owners', {})
    matches = [dict(value, card=cid) for cid, value in owners.items()
               if Path(value['worktree']).resolve() == repo[0] and value['branch'] == branch]
    if len(matches) != 1:
        raise ValueError(f'unassigned worktree {repo[0]}; return to {repo[1]} and use c worktree assign CID PATH')
    return matches[0]


def guard(root, card_ids=(), files=(), shared=False):
    """Check every target before the first write, including caller/root escapes."""
    repo = repository(root)
    caller = repository(Path.cwd())
    if caller and caller[0] != caller[1] and (repo is None or repo[0] != caller[0]):
        raise ValueError(f'cross-root mutation from {caller[0]} is forbidden; return to {caller[1]}')
    owner = ownership(root)
    if owner is None:
        return None
    if shared:
        raise ValueError(f'{owner["card"]} worktree cannot write shared state; return to {repo[1]}')
    if owner['phase'] != 'assigned':
        raise ValueError(f'{owner["card"]} is {owner["phase"]}; return to {repo[1]} for integration')
    if any(cid != owner['card'] for cid in card_ids):
        raise ValueError(f'worktree owns {owner["card"]} only; return to {repo[1]} for another card')
    expected = repo[0] / 'notes' / owner['card']
    folder = expected.resolve()
    if folder != expected:
        raise ValueError('assigned card directory must not alias another path')
    for path in files:
        if not Path(path).resolve().is_relative_to(folder):
            raise ValueError(f'worktree owns {owner["card"]} only; cannot mutate {path}; return to {repo[1]}')
    return owner


def assign(root, cid, worktree):
    primary_only(root)
    target = Path(worktree).resolve()
    repo, other = repository(root), repository(target)
    if other is None or other[0] != target or other[2] != repo[2] or target == repo[1]:
        raise ValueError('assignment needs a linked worktree in this Git repository')
    branch = git(target, 'symbolic-ref', '--quiet', '--short', 'HEAD').stdout.strip()
    if not (target / 'notes' / cid / 'index.org').is_file():
        raise ValueError(f'{cid} contract must exist in the target checkout before assignment')
    def change(data):
        if cid in data['owners'] or any(item['branch'] == branch or Path(item['worktree']) == target
                                       for item in data['owners'].values()):
            raise ValueError('card, branch or worktree already allocated; use a fresh task branch/worktree')
        from cards import card
        data['owners'][cid] = dict(branch=branch, worktree=str(target), phase='assigned',
                                   lane=card(target / 'notes' / cid / 'index.org')['lane'])
        return data['owners'][cid]
    return update(root, f'Assign {cid} to {branch}', change)


def branch_card(root, cid, owner):
    source = git(root, 'show', owner['branch'] + f':notes/{cid}/index.org', check=False)
    if source.returncode:
        return None
    from cards import meta_properties
    return meta_properties(source.stdout).get('TODO_STATE')


def receipt(root, cid, action, commit=None):
    def change(data):
        if cid not in data['owners']:
            raise ValueError(f'no ownership registration for {cid}')
        item = data['owners'][cid]
        if action == 'complete':
            if item['phase'] != 'assigned' or branch_card(root, cid, item) != 'DONE':
                raise ValueError('completion requires assigned branch with committed DONE card')
            item.update(phase='completed', commit=git(root, 'rev-parse', item['branch']).stdout.strip())
        else:
            if item['phase'] != 'completed' or not commit:
                raise ValueError('integration requires completion receipt and --commit')
            sha = git(root, 'rev-parse', commit + '^{commit}').stdout.strip()
            if git(root, 'merge-base', '--is-ancestor', sha, 'HEAD', check=False).returncode:
                raise ValueError('integration commit must be reachable from primary HEAD')
            source = git(root, 'show', sha + f':notes/{cid}/index.org').stdout
            from cards import meta_properties
            if meta_properties(source).get('TODO_STATE') != 'DONE':
                raise ValueError('integration commit must contain the completed card')
            item.update(phase='integrated', integrated_commit=sha)
        return item
    return update(root, f'{action.capitalize()} {cid}', change)


def routes(root, cards):
    data = snapshot(root) or {'owners': {}}
    result = {}
    for cid, item in data['owners'].items():
        if item['phase'] == 'integrated':
            continue
        local = cards.get(cid)
        pending = item['phase'] == 'completed' or branch_card(root, cid, item) == 'DONE'
        if pending or (local and (local['todo'] == 'STARTED' or local.get('active'))):
            result[cid] = dict(item, awaiting_integration=pending)
    return result


def dispatch_target(root, requested=None, lane=None):
    from cards import cards, lane_from, links, sequence, normalize_card_id
    owner = ownership(root)
    if owner:
        if requested and normalize_card_id(requested) != owner['card']:
            raise ValueError(f'worktree owns {owner["card"]}; return to {repository(root)[1]} to dispatch another card')
        source = Path(root) / 'notes' / owner['card'] / 'index.org'
        from cards import card
        if owner['phase'] != 'assigned' or card(source)['todo'] == 'DONE':
            return None, f'{owner["card"]} complete/awaiting integration; return to {repository(root)[1]}; no next dispatch here'
        return owner['card'], f'Continue {owner["card"]} on {owner["branch"]} at {owner["worktree"]}'
    data = cards(Path(root))
    assignments = (snapshot(root) or {}).get('owners', {})
    def resolved(cid, message):
        item = assignments.get(cid)
        if item and item['phase'] != 'integrated':
            if item['phase'] == 'completed' or branch_card(root, cid, item) == 'DONE':
                return None, f'{cid} awaiting integration from {item["branch"]} at {item["worktree"]}'
            return cid, f'Continue {cid} on {item["branch"]} at {item["worktree"]}'
        return cid, message
    if requested:
        cid = normalize_card_id(requested)
        if cid not in data:
            if cid in assignments:
                return resolved(cid, f'Selected {cid}')
            raise ValueError(f'unknown card: {cid}')
        if data[cid]['todo'] == 'DONE':
            return None, f'{cid} is done; inspect its result rather than starting it'
        return resolved(cid, f'Selected {cid}; read its scope and gate before starting')
    name, path = lane_from(Path(root), lane)
    states = links(path)
    started = sorted((cid for cid, value in data.items() if value['lane'] == name and value['todo'] == 'STARTED'), key=lambda cid: int(cid[1:]))
    if started:
        for cid in started:
            result = resolved(cid, f'Resume {cid}')
            if result[0]:
                return result
    ordered = sequence(path) + sorted((cid for cid in states if cid not in sequence(path)), key=lambda cid: int(cid[1:]))
    for cid in ordered:
        if cid in data and data[cid]['todo'] == 'TODO':
            result = resolved(cid, f'Selected {cid}; inspect scope and gate before starting')
            if result[0]:
                return result
    return None, 'Queue is empty or waiting; no ready card to dispatch'


def route_lines(root, data):
    return [f"  - Branch :: {data['branch']}", f"  - Worktree :: {data['worktree']}",
            f"  - Integration :: {'awaiting integration' if data.get('awaiting_integration') else data['phase']}"]
