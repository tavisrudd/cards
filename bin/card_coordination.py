"""Shared Git coordination, independent of checkout branches and indexes."""
from contextlib import contextmanager
from pathlib import Path
import fcntl
import json
import uuid
import time
from org_edit import TERMINAL_STATES

from card_locations import project, notes_root, git_repository
import subprocess

REF = 'refs/heads/_meta_c_state'
FILE = 'coordination.json'
SCHEMA = 'c-coordination-v1'


def git(root, *args, input=None, check=True):
    return subprocess.run(['git', '-C', str(root), *args], input=input,
                          text=True, capture_output=True, check=check)


def repository(root):
    return git_repository(root)


def backend(root):
    return project(root).backend


@contextmanager
def lock(root, exclusive=True):
    repo = repository(backend(root))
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
    location = project(root)
    if repository(location.backend) is None:
        return None
    tip = git(location.backend, 'rev-parse', '--verify', REF, check=False)
    if tip.returncode:
        return None
    data = json.loads(git(location.backend, 'show', tip.stdout.strip() + ':' + FILE).stdout)
    if data.get('schema') not in (SCHEMA, 'c-coordination-v2') or not isinstance(data.get('owners'), dict):
        raise ValueError('invalid coordination schema')
    if data.get('schema') == 'c-coordination-v2':
        if location.mode not in ('shared', 'unconfigured-shared') or data.get('notes_prefix') != location.prefix:
            raise ValueError('coordination store mismatch; one notes store per Git repository is supported')
        if location.project_id in data.get('projects', {}):
            if data['projects'][location.project_id] != str(location.code_repo[2]):
                raise ValueError('project identity is already bound to another application Git repository')
        binding = location.code_repo[2] / 'c-notes-binding.json' if location.code_repo else None
        if binding and binding.is_file() and json.loads(binding.read_text()).get('store') != data.get('store_id'):
            raise ValueError('registered notes store identity mismatch')
    elif location.mode == 'shared':
        raise ValueError('shared notes need explicit coordination initialization; existing checkout-local coordination cannot be reused')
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
        if item['worktree'] in paths or (item.get('project'), item['branch']) in branches:
            raise ValueError('duplicate coordination branch/worktree allocation')
        paths.add(item['worktree'])
        branches.add((item.get('project'), item['branch']))
    return data


def write(root, data, message):
    root = backend(root)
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
    import card_allocator
    return card_allocator


def initial(root):
    repo = repository(root)
    ledger = notes_root(root) / 'codex-task-id-allocations.json'
    result = {'schema': SCHEMA, 'allocator': allocator_module(root).validate_state(json.loads(ledger.read_text())), 'owners': {}}
    location = project(root)
    if location.mode == 'shared':
        result.update(schema='c-coordination-v2', store_id=str(uuid.uuid4()), notes_prefix=location.prefix,
                      projects={location.project_id: str(repo[2])})
    return result


def update(root, message, change):
    primary_only(root)
    project(root).mutation_ready()
    with lock(root):
        data = snapshot(root)
        if data is None:
            raise ValueError('coordination not migrated; upgrade all checkout tools, then run c worktree init in primary')
        result = change(data)
        write(root, data, message)
        return result


def initialize(root):
    code = primary_only(root)
    location = project(root)
    location.mutation_ready()
    repo = repository(location.backend)
    with (repo[2] / 'c-allocate-commit.lock').open('a') as cli_lock, \
         (repo[2] / 'codex-task-id-allocations.lock').open('a') as allocator_lock:
        fcntl.flock(cli_lock, fcntl.LOCK_EX)
        fcntl.flock(allocator_lock, fcntl.LOCK_EX)
        with lock(root):
            data = snapshot(root)
            if data is None:
                ledger = notes_root(root) / 'codex-task-id-allocations.json'
                relative = ledger.relative_to(repo[0]).as_posix()
                if git(repo[0], 'status', '--porcelain', '--', relative).stdout.strip():
                    raise ValueError('commit the legacy allocation ledger before migration')
                committed = git(repo[0], 'show', 'HEAD:' + relative, check=False)
                if committed.returncode or not ledger.is_file() or committed.stdout != ledger.read_text():
                    raise ValueError('allocation ledger must be tracked and committed in the notes repository')
                data = initial(root)
                write(root, data, 'Initialize shared C coordination from legacy ledger')
            elif location.mode == 'shared' and location.project_id not in data['projects']:
                data['projects'][location.project_id] = str(code[2])
                write(root, data, 'Attach application project to notes store')
            if location.mode == 'shared':
                from card_store import atomic_text
                atomic_text(code[2] / 'c-notes-binding.json', json.dumps({
                    'project': location.project_id, 'store': data['store_id'],
                    'location': [str(location.notes_repo[2]), location.prefix]}))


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
               if Path(value['worktree']).resolve() == repo[0] and value['branch'] == branch
               and (project(root).mode != 'shared' or value.get('project') == project(root).project_id)]
    if len(matches) != 1:
        raise ValueError(f'unassigned worktree {repo[0]}; return to {repo[1]} and use c worktree assign CID PATH')
    return matches[0]


def guard(root, card_ids=(), files=(), shared=False):
    """Check every target before the first write, including caller/root escapes."""
    repo = repository(root)
    caller = repository(Path.cwd())
    if files and not (Path(root) / 'notes').exists() and not (Path(root) / '.c.toml').exists():
        if caller and caller[0] != caller[1]:
            raise ValueError('cross-root mutation from a task worktree is forbidden')
        return None
    location = project(root)
    location.mutation_ready()
    if location.mode == 'shared':
        state = snapshot(root)
        binding = repo[2] / 'c-notes-binding.json'
        if state is None or not binding.is_file() or location.project_id not in state.get('projects', {}):
            raise ValueError('shared store not attached; run c worktree init from the primary application checkout')
    if caller and caller[0] != caller[1] and (repo is None or repo[0] != caller[0]):
        raise ValueError(f'cross-root mutation from {caller[0]} is forbidden; return to {caller[1]}')
    owner = ownership(root)
    if owner is None:
        if location.mode == 'shared':
            assignments = snapshot(root)['owners']
            for cid, item in assignments.items():
                if (cid in card_ids or any(Path(path).resolve().is_relative_to(location.notes / cid) for path in files)) and item['phase'] != 'integrated':
                    raise ValueError(f"{cid} belongs to {item['branch']} at {item['worktree']}; mutate it from its assigned checkout")
        return None
    if shared:
        raise ValueError(f'{owner["card"]} worktree cannot write shared state; return to {repo[1]}')
    if owner['phase'] != 'assigned':
        raise ValueError(f'{owner["card"]} is {owner["phase"]}; return to {repo[1]} for integration')
    if any(cid != owner['card'] for cid in card_ids):
        raise ValueError(f'worktree owns {owner["card"]} only; return to {repo[1]} for another card')
    expected = notes_root(root) / owner['card']
    folder = expected.resolve()
    if folder != expected or not folder.is_relative_to(notes_root(root)):
        raise ValueError('assigned card directory must not alias another path')
    for path in files:
        if not Path(path).resolve().is_relative_to(folder):
            raise ValueError(f'worktree owns {owner["card"]} only; cannot mutate {path}; return to {repo[1]}')
    return owner


def assign(root, cid, worktree, reassign=False):
    primary_only(root)
    target = Path(worktree).resolve()
    repo, other = repository(root), repository(target)
    if other is None or other[0] != target or other[2] != repo[2] or target == repo[1]:
        raise ValueError('assignment needs a linked worktree in this Git repository')
    branch = git(target, 'symbolic-ref', '--quiet', '--short', 'HEAD').stdout.strip()
    location, target_location = project(root), project(target)
    if location.mode == 'shared':
        target_location.mutation_ready()
        if target_location.mode != 'shared' or target_location.notes != location.notes or target_location.project_id != location.project_id:
            raise ValueError('target worktree must attach the registered shared notes store and project')
    if not (notes_root(target) / cid / 'index.org').is_file():
        raise ValueError(f'{cid} contract must exist in the target checkout before assignment')
    def change(data):
        from cards import card
        previous = data['owners'].get(cid)
        if previous:
            if not reassign:
                raise ValueError('card, branch or worktree already allocated; use a fresh task branch/worktree')
            if previous['phase'] != 'assigned':
                raise ValueError('only an assigned card can be reassigned')
            if location.mode == 'shared' and previous.get('project') != location.project_id:
                raise ValueError('card ownership belongs to another application project')
            primary_card = notes_root(root) / cid / 'index.org'
            if location.mode == 'shared':
                prior_card = primary_card
            else:
                notes_relative = primary_card.parent.parent.relative_to(Path(root).resolve())
                prior_card = Path(previous['worktree']) / notes_relative / cid / 'index.org'
            target_card = notes_root(target) / cid / 'index.org'
            live_card = next((path for path in (prior_card, primary_card, target_card) if path.is_file()), target_card)
            if live_card.is_file() and card(live_card).get('todo') in ('DONE', 'CANCELLED'):
                raise ValueError('terminal cards cannot be reassigned')
            if previous['branch'] == branch or Path(previous['worktree']) == target:
                raise ValueError('reassignment requires a fresh branch and linked worktree')
        elif reassign:
            raise ValueError(f'no existing assignment for {cid}')
        records = (record for item in data['owners'].values()
                   for record in (item, *item.get('history', [])))
        if any((item['branch'] == branch and item.get('project') == location.project_id)
               or Path(item['worktree']) == target for item in records):
            raise ValueError('card, branch or worktree already allocated; use a fresh task branch/worktree')
        from card_activity import card_start_time
        start_card = notes_root(target) / cid / 'index.org'
        started_at = card_start_time(start_card.read_text())
        primary_card = notes_root(root) / cid / 'index.org'
        if started_at is None and primary_card.is_file():
            started_at = card_start_time(primary_card.read_text())
        owner = dict(branch=branch, worktree=str(target), phase='assigned',
                     lane=card(notes_root(target) / cid / 'index.org')['lane'],
                     base=git(root, 'rev-parse', f'refs/heads/{branch}').stdout.strip(),
                     assigned_at=time.time(), started_at=started_at)
        if previous:
            owner['history'] = [*previous.get('history', []),
                                {key: value for key, value in previous.items() if key != 'history'}]
        data['owners'][cid] = owner
        ahead = git(root, 'rev-list', '--count', f'refs/heads/main..refs/heads/{branch}', check=False)
        data['owners'][cid]['base_commits'] = int(ahead.stdout.strip()) if not ahead.returncode else None
        if location.mode == 'shared':
            if (location.notes / cid).is_symlink():
                raise ValueError('assigned card directory must not alias another path')
            data['owners'][cid].update(project=location.project_id, code_common=str(repo[2]))
        return data['owners'][cid]
    verb = 'Reassign' if reassign else 'Assign'
    return update(root, f'{verb} {cid} to {branch}', change)


def reassign(root, cid, worktree):
    """Move an unfinished assignment to a fresh linked checkout, retaining its receipt."""
    return assign(root, cid, worktree, reassign=True)


def branch_card(root, cid, owner):
    location = project(root)
    if location.mode == 'shared':
        relative = (location.notes / cid / 'index.org').relative_to(location.notes_repo[0]).as_posix()
        source = git(location.notes_repo[0], 'show', 'HEAD:' + relative, check=False)
    else:
        relative = (location.notes / cid / 'index.org').relative_to(location.root).as_posix()
        source = git(root, 'show', owner['branch'] + ':' + relative, check=False)
    if source.returncode:
        return None
    from cards import meta_properties
    return meta_properties(source.stdout).get('TODO_STATE')


def receipt(root, cid, action, commit=None, notes_only=False):
    def change(data):
        if cid not in data['owners']:
            raise ValueError(f'no ownership registration for {cid}')
        item = data['owners'][cid]
        location = project(root)
        if location.mode == 'shared' and item.get('project') != location.project_id:
            raise ValueError('card ownership belongs to another application project')
        if location.mode == 'shared':
            return shared_receipt(root, cid, item, action, commit, notes_only)
        if notes_only:
            raise ValueError('--notes-only applies only to shared-notes completion')
        if action == 'complete':
            if item['phase'] != 'assigned' or branch_card(root, cid, item) not in TERMINAL_STATES:
                raise ValueError('completion requires assigned branch with committed DONE or CANCELLED card')
            item.update(phase='completed', commit=git(root, 'rev-parse', item['branch']).stdout.strip())
        else:
            if item['phase'] != 'completed' or not commit:
                raise ValueError('integration requires completion receipt and --commit')
            sha = git(root, 'rev-parse', commit + '^{commit}').stdout.strip()
            if git(root, 'merge-base', '--is-ancestor', sha, 'HEAD', check=False).returncode:
                raise ValueError('integration commit must be reachable from primary HEAD')
            source = git(root, 'show', sha + ':' + (notes_root(root) / cid / 'index.org').relative_to(Path(root)).as_posix()).stdout
            from cards import meta_properties
            if meta_properties(source).get('TODO_STATE') not in TERMINAL_STATES:
                raise ValueError('integration commit must contain the completed card')
            item.update(phase='integrated', integrated_commit=sha)
        return item
    return update(root, f'{action.capitalize()} {cid}', change)


def routes(root, cards):
    data = snapshot(root) or {'owners': {}}
    result = {}
    for cid, item in data['owners'].items():
        if project(root).mode in ('shared', 'unconfigured-shared') and item.get('project') != project(root).project_id:
            continue
        if item['phase'] == 'integrated':
            continue
        local = cards.get(cid)
        pending = item['phase'] == 'completed' or branch_card(root, cid, item) in TERMINAL_STATES
        if pending or (local and (local['todo'] == 'STARTED' or local.get('active'))):
            result[cid] = dict(item, awaiting_integration=pending,
                               branch_metrics=route_metrics(root, cid, item))
    return result


def stopped_dispatch(root, owner, worktree_card):
    label = 'cancelled' if worktree_card and worktree_card['todo'] == 'CANCELLED' else 'complete'
    return None, f'{owner["card"]} {label}/awaiting integration; return to {repository(root)[1]}; no next dispatch here'


def dispatch_caller(root, caller_directory):
    """Keep a task caller bound even when --root selects another checkout."""
    caller = repository(caller_directory)
    target = repository(root)
    if caller is None or caller[0] == caller[1] or (target and target[0] == caller[0]):
        return None
    # Use the caller's attachment rather than the active target's notes store.
    from card_locations import discover
    from cards import card
    try:
        caller_root = discover(caller_directory)
    except ValueError as error:
        raise ValueError(f'cannot resolve task caller {caller[0]}; return to {caller[1]}: {error}') from error
    owner = ownership(caller_root)
    worktree_card = card(notes_root(caller_root) / owner['card'] / 'index.org') if owner['phase'] == 'assigned' else None
    if owner['phase'] != 'assigned' or worktree_card['todo'] in TERMINAL_STATES:
        return stopped_dispatch(caller_root, owner, worktree_card)
    raise ValueError(f'cross-root dispatch from {caller[0]} is forbidden; worktree owns {owner["card"]}; return to {caller[1]}')


def dispatch_target(root, requested, lane=None, *, caller=None):
    from cards import cards, normalize_card_id
    if not requested:
        raise ValueError("c go requires a card ID; use c next to inspect work")
    requested = normalize_card_id(requested)
    stopped = dispatch_caller(root, caller if caller is not None else Path.cwd())
    if stopped is not None:
        return stopped
    owner = ownership(root)
    if owner:
        if requested and normalize_card_id(requested) != owner['card']:
            raise ValueError(f'worktree owns {owner["card"]}; return to {repository(root)[1]} to dispatch another card')
        source = notes_root(root) / owner['card'] / 'index.org'
        from cards import card
        worktree_card = card(source) if owner['phase'] == 'assigned' else None
        if owner['phase'] != 'assigned' or worktree_card['todo'] in TERMINAL_STATES:
            return stopped_dispatch(root, owner, worktree_card)
        return owner['card'], f'Continue {owner["card"]} on {owner["branch"]} at {owner["worktree"]}'
    data = cards(Path(root))
    assignments = (snapshot(root) or {}).get('owners', {})
    def resolved(cid, message):
        item = assignments.get(cid)
        if item and item['phase'] != 'integrated':
            if project(root).mode == 'shared' and item.get('project') != project(root).project_id:
                return None, f'{cid} belongs to application {item.get("project")}; select that application explicitly'
            if item['phase'] == 'completed' or branch_card(root, cid, item) in TERMINAL_STATES:
                return None, f'{cid} awaiting integration from {item["branch"]} at {item["worktree"]}'
            return cid, f'Continue {cid} on {item["branch"]} at {item["worktree"]}'
        return cid, message
    if requested:
        cid = normalize_card_id(requested)
        if cid not in data:
            if cid in assignments:
                return resolved(cid, f'Selected {cid}')
            raise ValueError(f'unknown card: {cid}')
        if data[cid]['todo'] in TERMINAL_STATES:
            return None, f'{cid} is {data[cid]["todo"].lower()}; inspect its result rather than starting it'
        return resolved(cid, f'Selected {cid}; read its scope and gate before starting')


def branch_metrics(root, branch, now=None, start=None, started_at=None, assigned_at=None, base_commits=None):
    """Read branch history; elapsed time comes from the card's STARTED event."""
    result = dict(commits=None, behind=None, age_hours=None, since_start=None)
    main = git(root, 'rev-parse', '--verify', 'refs/heads/main^{commit}', check=False)
    tip = git(root, 'rev-parse', '--verify', f'refs/heads/{branch}^{{commit}}', check=False)
    if tip.returncode:
        return result
    head = tip.stdout.strip()
    import re
    reflog = git(root, 'reflog', 'show', '--date=unix', '--format=%H%x09%gD%x09%gs', f'refs/heads/{branch}', check=False)
    records = [row.split('\t', 2) for row in reflog.stdout.splitlines()]
    if start is None:
        # Older allocations lack a baseline; use a retained branch creation receipt.
        for sha, selector, message in (row for row in records if len(row) == 3):
            when = re.search(r'@\{(\d+)\}$', selector)
            if when and message.startswith('branch: Created from '):
                start, assigned_at, base_commits = sha, int(when[1]), 0
    offset = 0
    if assigned_at is not None:
        for sha, selector, message in (row for row in records if len(row) == 3):
            when = re.search(r'@\{(\d+)\}$', selector)
            onto = re.search(r'^rebase \(finish\): .* onto ([0-9a-f]+)$', message)
            if when and onto and int(when[1]) >= int(assigned_at):
                if start and not git(root, 'merge-base', '--is-ancestor', sha, start, check=False).returncode:
                    continue
                start, offset = (onto[1], base_commits) if base_commits is not None else (None, 0)
                break
    if start and not git(root, 'merge-base', '--is-ancestor', start, head, check=False).returncode:
        count = git(root, 'rev-list', '--count', f'{start}..{head}', check=False)
        if not count.returncode:
            result['since_start'] = max(0, int(count.stdout.strip()) - offset)
    if started_at is not None:
        result['age_hours'] = max(0, ((time.time() if now is None else now) - started_at) / 3600)
    if main.returncode:
        return result
    base = main.stdout.strip()
    counts = git(root, 'rev-list', '--left-right', '--count', f'{base}...{head}', check=False)
    if not counts.returncode:
        behind, commits = map(int, counts.stdout.split())
        result.update(commits=commits, behind=behind)
    return result


def route_metrics(root, cid, owner, now=None):
    from card_activity import card_start_time
    location = project(root)
    started_at = owner.get('started_at')
    if started_at is None:
        relative = (location.notes / cid / 'index.org').relative_to(location.root) if location.mode != 'shared' else None
        sources = ([Path(owner['worktree']) / relative] if relative is not None else []) + [location.notes / cid / 'index.org']
        for path in sources:
            if path.is_file():
                started_at = card_start_time(path.read_text())
                if started_at is not None:
                    break
        if started_at is None and relative is not None:
            source = git(root, 'show', f"refs/heads/{owner['branch']}:{relative.as_posix()}", check=False)
            if not source.returncode:
                started_at = card_start_time(source.stdout)
    return branch_metrics(root, owner['branch'], now=now, start=owner.get('base'),
                          started_at=started_at, assigned_at=owner.get('assigned_at'),
                          base_commits=owner.get('base_commits'))


def branch_summary(metrics):
    commits = metrics['commits'] if metrics['commits'] is not None else 'unknown'
    behind = metrics['behind'] if metrics['behind'] is not None else 'unknown'
    age = f"{metrics['age_hours']:.1f}h since started" if metrics['age_hours'] is not None else 'start time unknown'
    unit = 'commit' if commits == 1 else 'commits'
    since = metrics['since_start'] if metrics['since_start'] is not None else 'unknown'
    since_unit = 'commit' if since == 1 else 'commits'
    return f'{commits} {unit} ahead main, {age}, {behind} behind main, {since} {since_unit} since start'


def route_lines(root, data):
    metrics = data.get('branch_metrics') or branch_metrics(root, data['branch'], start=data.get('base'),
                    started_at=data.get('started_at'), assigned_at=data.get('assigned_at'), base_commits=data.get('base_commits'))
    return [f"  - Branch :: {data['branch']} ({branch_summary(metrics)})", f"  - Worktree :: {data['worktree']}",
            f"  - Integration :: {'awaiting integration' if data.get('awaiting_integration') else data['phase']}"]


def shared_receipt(root, cid, item, action, commit, notes_only):
    from cards import meta_properties
    location = project(root)
    notes_git = location.notes_repo[0]
    relative = (location.notes / cid / 'index.org').relative_to(notes_git).as_posix()
    if action == 'complete':
        if item['phase'] != 'assigned':
            raise ValueError('completion requires assigned work')
        source = git(notes_git, 'show', 'HEAD:' + relative, check=False)
        if source.returncode or meta_properties(source.stdout).get('TODO_STATE') not in TERMINAL_STATES:
            raise ValueError('completion requires a committed DONE or CANCELLED card in notes Git')
        if git(notes_git, 'status', '--porcelain', '--', str(location.notes / cid)).stdout.strip():
            raise ValueError('commit all completion evidence in the notes card directory')
        sha = git(root, 'rev-parse', item['branch'] + '^{commit}').stdout.strip()
        if not notes_only and sha == item['base']:
            raise ValueError('completion requires an implementation commit or explicit --notes-only')
        item.update(phase='completed', notes_commit=git(notes_git, 'rev-parse', 'HEAD').stdout.strip(),
                    notes_path=relative, notes_repository=str(notes_git), notes_only=notes_only)
        if not notes_only:
            item['commit'] = sha
    else:
        if item['phase'] != 'completed':
            raise ValueError('integration requires completion receipt')
        evidence = git(notes_git, 'show', item['notes_commit'] + ':' + item['notes_path'], check=False)
        if evidence.returncode or meta_properties(evidence.stdout).get('TODO_STATE') not in TERMINAL_STATES:
            raise ValueError('pinned notes completion evidence is unavailable')
        if item.get('notes_only'):
            if commit:
                raise ValueError('notes-only integration does not take a code commit')
            item.update(phase='integrated', integrated_notes_commit=item['notes_commit'])
        else:
            if not commit:
                raise ValueError('integration requires --commit')
            sha = git(root, 'rev-parse', commit + '^{commit}').stdout.strip()
            if git(root, 'merge-base', '--is-ancestor', sha, 'HEAD', check=False).returncode:
                raise ValueError('integration commit must be reachable from primary HEAD')
            if git(root, 'merge-base', '--is-ancestor', item['commit'], sha, check=False).returncode:
                raise ValueError('integration commit must include the completed implementation commit')
            item.update(phase='integrated', integrated_commit=sha)
    return item
