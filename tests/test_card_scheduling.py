"""Observable rolling selection, graph guards, migration and ownership contracts."""
import concurrent.futures
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards
import card_scheduling as scheduling
import org_edit


class SchedulingTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.git('init', '-q')
        self.git('config', 'user.name', 'Test')
        self.git('config', 'user.email', 'test@example.invalid')
        self.git('config', 'commit.gpgsign', 'false')
        self.git('config', 'core.hooksPath', '/dev/null')
        (self.root / 'AGENTS.md').write_text('Fixture\n')
        self.notes = self.root / 'notes'
        self.lane = self.notes / 'main'
        (self.lane / 'active').mkdir(parents=True)
        (self.lane / 'next').mkdir()
        for name in ('index.org', 'sequence.org', 'archive-log.org'):
            path = self.lane / name
            path.write_text('* Context\nUseful preamble.\n* COMMENT meta\n')
            org_edit.stamp(path)
        (self.lane / 'active/.gitignore').write_text('# keep directory\n')
        for number in range(1, 7):
            cards.create_card(self.root, 'main', f'C{number}', f'Task {number}', 'fixture', 'test', 'fixture')
        self.context = ['--session-id', 'fixture', '--agent', 'model-medium', '--model', 'model', '--effort', 'medium']

    def git(self, *arguments):
        return subprocess.run(['git', '-C', str(self.root), *arguments], capture_output=True, text=True, check=True).stdout.strip()

    def cli(self, *arguments, ok=True, root=None, cwd=None):
        executable = os.environ.get('C_TEST_CLI')
        base = [executable] if executable else [sys.executable, str(Path(cards.__file__))]
        result = subprocess.run(base + ['--root', str(root or self.root), '--plain', *arguments],
                                cwd=cwd or root or self.root, capture_output=True, text=True, timeout=20)
        if ok:
            self.assertEqual(result.returncode, 0, result.stderr)
        elif ok is False:
            self.assertNotEqual(result.returncode, 0, result.stdout)
        return result

    def activate(self):
        return self.cli('--lane', 'main', 'migrate-scheduling', '--apply', *self.context)

    def state(self, cid, state, ok=True, **options):
        extras = ['--note', 'Fixture gate/reason'] if state in ('done', 'cancelled', 'waiting') else []
        if options.get('reopen'):
            extras += ['--reopen', '--note', 'Explicit fixture reopen']
        return self.cli('set', cid, state, *extras, *self.context, ok=ok)

    def test_selection_priority_dependencies_and_manual_holds(self):
        self.activate()
        self.cli('1', 'groups', 'add', '3', *self.context)
        self.cli('1', 'deps', 'add', '2', *self.context)
        self.cli('1', 'priority', 'A', *self.context)
        self.state('3', 'next')
        graph = scheduling.annotate(cards.cards(self.root))
        self.assertEqual(graph['C1']['todo'], 'TODO')
        self.assertEqual(graph['C1']['selected_by'], ['C3'])
        self.assertTrue(graph['C1']['blocked'])
        self.assertFalse(graph['C1']['ready'])
        self.assertFalse(graph['C6']['selected'])
        blocked = self.cli('list', '--state', 'blocked').stdout
        self.assertIn('C2 (TODO)', blocked)
        self.assertNotIn('- C6 Task', blocked)
        before = (self.notes / 'C1/index.org').read_bytes()
        self.state('1', 'started', ok=False)
        self.cli('clock-in', '1', *self.context, ok=False)
        self.assertEqual((self.notes / 'C1/index.org').read_bytes(), before)
        self.state('2', 'cancelled')
        self.assertIn('C2 (CANCELLED)', self.state('1', 'started', ok=False).stderr)
        self.cli('1', 'deps', 'remove', '2', *self.context)
        self.state('1', 'waiting')
        self.state('1', 'started', ok=False)
        self.state('1', 'todo')
        ready = self.cli('list', '--state', 'ready').stdout
        self.assertLess(ready.index('- C1 Task'), ready.index('- C3 Task'))
        next_cards = self.cli('list', '--state', 'next').stdout
        self.assertNotIn('- C1 Task', next_cards)
        self.assertIn('C3', self.cli('1', '--no-links').stdout)
        self.state('1', 'started')
        self.assertEqual(cards.card(self.notes / 'C4/index.org')['todo'], 'TODO')
        self.cli('--lane', 'main', 'check')

    def test_done_unlocks_and_reopened_prerequisite_blocks_new_clock(self):
        self.activate()
        self.cli('1', 'deps', 'add', '2', *self.context)
        self.state('1', 'next')
        self.state('2', 'done')
        self.assertIn('- C1 Task', self.cli('list', '--state', 'ready').stdout)
        self.state('1', 'started')
        self.cli('clock-in', '1', *self.context)
        self.state('2', 'started', reopen=True)
        self.assertEqual(cards.card(self.notes / 'C1/index.org')['todo'], 'STARTED')
        self.assertIn('C2 (STARTED)', self.cli('list', '--state', 'blocked').stdout)
        self.cli('clock-in', '1', *self.context, ok=False)
        self.cli('clock-out', '1', *self.context)
        self.cli('1', 'deps', 'remove', '2', *self.context)
        self.cli('clock-in', '1', *self.context)
        self.cli('clock-out', '1', *self.context)

    def test_multiple_groups_container_closure_cancel_and_reopen(self):
        self.activate()
        self.cli('1', 'groups', 'add', '3', '4', *self.context)
        self.state('3', 'next')
        self.state('4', 'next')
        self.state('3', 'done', ok=False)
        self.state('3', 'cancelled')
        self.assertEqual(cards.card(self.notes / 'C1/index.org')['todo'], 'TODO')
        self.assertEqual(scheduling.annotate(cards.cards(self.root))['C1']['selected_by'], ['C4'])
        self.cli('1', 'groups', 'remove', '4', *self.context)
        self.assertFalse(scheduling.annotate(cards.cards(self.root))['C1']['selected'])
        self.state('1', 'done')
        self.state('1', 'started', reopen=True, ok=False)
        self.cli('1', 'groups', 'remove', '3', *self.context)
        self.state('1', 'started', reopen=True)
        self.cli('1', 'groups', 'add', '3', *self.context, ok=False)
        self.assertIn('No members', self.cli('5', 'members').stdout)
        self.cli('--lane', 'main', 'check')

    def test_graph_preflight_cycles_nesting_and_noop_provenance(self):
        self.activate()
        self.cli('1', 'deps', 'add', '2', *self.context)
        path = self.notes / 'C2/index.org'
        before = path.read_bytes()
        for arguments in (('2', 'deps', 'add', '1'), ('2', 'deps', 'add', '99'),
                          ('2', 'deps', 'add', '2'), ('2', 'deps', 'add', '1', '1')):
            self.cli(*arguments, *self.context, ok=False)
            self.assertEqual(path.read_bytes(), before)
        self.cli('1', 'groups', 'add', '3', *self.context)
        self.cli('3', 'groups', 'add', '4', *self.context, ok=False)
        self.cli('1', 'deps', 'add', '3', *self.context, ok=False)
        before = (self.notes / 'C1/index.org').read_bytes()
        self.cli('1', 'deps', 'add', '2', *self.context)
        self.cli('1', 'groups', 'add', '3', *self.context)
        self.assertEqual((self.notes / 'C1/index.org').read_bytes(), before)
        text = before.decode()
        self.assertIn('Agent: model-medium', text)
        self.assertNotIn('Model:', text)
        self.assertNotIn('Effort:', text)
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            results = list(pool.map(lambda pair: self.cli(pair[0], 'deps', 'add', pair[1], *self.context, ok=None), [('5', '6'), ('6', '5')]))
        self.assertEqual(sum(result.returncode == 0 for result in results), 1)
        self.cli('--lane', 'main', 'check')

    def test_migration_preserves_all_context_and_custom_keywords_and_is_idempotent(self):
        sequence = self.lane / 'sequence.org'
        sequence.write_text(sequence.read_text() + '\n* Group context\nUseful grouping paragraph.\n- [[file:../C1/index.org][C1]] after C2 (prose only)\n** Child\nKeep subtree.\n- [[file:../C2/index.org][C2]] waiting item\n')
        org_edit.stamp(sequence)
        self.state('2', 'waiting')
        path = self.notes / 'C1/index.org'
        path.write_text(path.read_text().replace('TODO NEXT STARTED WAITING | DONE CANCELLED', 'TODO NEXT STARTED WAITING PAUSED | DONE CANCELLED'))
        before = sequence.read_bytes(), path.read_bytes(), (self.lane / 'index.org').read_bytes()
        preview = self.cli('migrate-scheduling').stdout
        self.assertIn('Select as NEXT: C1', preview)
        self.assertIn('Preserve WAITING holds: C2', preview)
        self.assertEqual(before, (sequence.read_bytes(), path.read_bytes(), (self.lane / 'index.org').read_bytes()))
        self.activate()
        self.assertEqual(sequence.read_bytes(), before[0])
        self.assertEqual(cards.card(path)['todo'], 'NEXT')
        self.assertEqual(cards.card(self.notes / 'C2/index.org')['todo'], 'WAITING')
        self.assertEqual(cards.card(self.notes / 'C6/index.org')['todo'], 'TODO')
        self.assertIn('WAITING PAUSED | DONE', path.read_text())
        self.assertEqual(cards.card(path)['deps'], [])
        output = self.cli('next').stdout
        self.assertIn('Useful grouping paragraph.', output)
        self.assertIn('Keep subtree.', output)
        self.assertIn('Context ::', output)
        self.cli('list', '--state', 'sequenced', ok=False)
        self.state('1', 'started')
        self.assertEqual(sequence.read_bytes(), before[0])
        snapshot = (path.read_bytes(), (self.lane / 'index.org').read_bytes())
        self.assertIn('already applied', self.activate().stdout)
        self.assertEqual(snapshot, (path.read_bytes(), (self.lane / 'index.org').read_bytes()))
        self.cli('--lane', 'main', 'check')

    def test_migration_rolls_back_and_crash_receipt_requires_recovery(self):
        sequence = self.lane / 'sequence.org'
        sequence.write_text(sequence.read_text() + '\n* Queue\n- C1 First\n')
        org_edit.stamp(sequence)
        args = SimpleNamespace(apply=True, recover=False, session_id='fixture', agent='test', note=None)
        before = {path: path.read_bytes() for path in (self.notes / 'C1/index.org', self.lane / 'index.org')}
        original = scheduling.modify if hasattr(scheduling, 'modify') else org_edit.modify
        count = 0
        def failing(path, edit):
            nonlocal count
            count += 1
            if count == 2:
                raise OSError('injected lane write failure')
            return original(path, edit)
        with scheduling.lock(self.root), patch.object(org_edit, 'modify', side_effect=failing):
            with self.assertRaisesRegex(OSError, 'injected'):
                scheduling.migrate(self.root, 'main', cards.cards(self.root), args)
        self.assertEqual(before, {path: path.read_bytes() for path in before})
        self.assertFalse(scheduling.paths(self.root, 'main').exists())
        journal = scheduling.paths(self.root, 'main')
        receipt = dict(lane=str(self.lane.resolve()), cards=['C1'], files={str(path): value.decode() for path, value in before.items()})
        journal.write_text(json.dumps(receipt))
        self.cli('next', ok=False)
        self.cli('check', ok=False)
        self.cli('migrate-scheduling', '--recover')
        self.assertFalse(journal.exists())
        self.cli('--lane', 'main', 'check')

    def test_legacy_behavior_is_explicit_and_no_implicit_activation(self):
        self.cli('next')
        self.cli('list', '--state', 'sequenced')
        self.cli('list', '--state', 'ready', ok=False)
        self.cli('1', 'priority', 'A', *self.context, ok=False)
        self.assertFalse(scheduling.enabled(self.root, 'main'))
        self.state('1', 'next')
        self.state('1', 'started')
        self.assertFalse(scheduling.enabled(self.root, 'main'))

    def test_large_chain_uses_bounded_iterative_graph_validation(self):
        data = {f'C{i}': dict(todo='TODO', deps=[f'C{i+1}'] if i < 2000 else [], groups=[]) for i in range(1, 2001)}
        scheduling.validate(data)
        data['C2000']['deps'] = ['C1']
        with self.assertRaisesRegex(ValueError, 'cycle'):
            scheduling.validate(data)

    def test_relocated_notes_and_closed_member_completion(self):
        relocated = self.root / 'work-notes'
        self.notes.rename(relocated)
        self.notes = relocated
        self.lane = relocated / 'main'
        (self.root / '.c.toml').write_text('[notes]\npath = "work-notes"\n')
        self.activate()
        self.cli('1', 'groups', 'add', '3', *self.context)
        self.state('1', 'cancelled')
        self.state('3', 'done')
        self.assertIn('CANCELLED', self.cli('3', 'members', '--table').stdout)
        self.state('3', 'started', reopen=True)
        self.state('1', 'started', reopen=True)
        (self.lane / 'sequence.org').unlink()
        self.cli('--lane', 'main', 'check')
        self.cli('next')

    def test_graph_snapshots_retry_outside_editor_changes(self):
        path = self.notes / 'C1/index.org'
        calls = 0
        def changing(root):
            nonlocal calls
            calls += 1
            data = cards._cards(root)
            if calls == 1:
                path.write_text(path.read_text().replace('Task 1', 'Changed title'))
            return data
        data = scheduling.read_graph(self.root, changing)
        self.assertEqual(calls, 2)
        self.assertEqual(data['C1']['title'], 'Changed title')
        def churn(root):
            data = cards._cards(root)
            path.write_text(path.read_text() + '\n')
            return data
        with self.assertRaisesRegex(ValueError, 'changed while reading'):
            scheduling.read_graph(self.root, churn)

    def test_task_worktree_graph_mutations_stay_on_assigned_card(self):
        import card_coordination as coord
        self.activate()
        self.cli('1', 'deps', 'add', '2', *self.context)
        state = {'schema': 'codex-task-id-allocations-v1', 'next_id': 7,
                 'allocations': [dict(sequence=1, kind='legacy-bootstrap', first=1, last=6,
                                     count=6, lane='legacy', purpose='fixture')]}
        (self.notes / 'codex-task-id-allocations.json').write_text(json.dumps(state))
        self.git('add', '.')
        self.git('commit', '-qm', 'Base')
        wt = self.root.parent / (self.root.name + '-task')
        self.addCleanup(lambda: subprocess.run(['git', '-C', str(self.root), 'worktree', 'remove', '--force', str(wt)], capture_output=True))
        self.git('worktree', 'add', '-qb', 'task-C1', str(wt))
        coord.initialize(self.root)
        coord.assign(self.root, 'C1', wt)
        self.cli('1', 'priority', 'A', *self.context, root=wt, cwd=wt)
        self.cli('2', 'priority', 'A', *self.context, root=wt, cwd=wt, ok=False)
        self.cli('1', 'priority', 'A', *self.context, cwd=wt, ok=False)
        self.cli('migrate-scheduling', '--apply', *self.context, root=wt, cwd=wt, ok=False)
        self.state('2', 'done')
        self.cli('set', '1', 'started', *self.context, root=wt, cwd=wt, ok=False)
        result = self.cli('1', 'deps', root=wt, cwd=wt).stdout
        self.assertIn('C2 (TODO)', result)
        self.cli('1', 'deps', 'remove', '2', *self.context, root=wt, cwd=wt)
        self.cli('set', '1', 'started', *self.context, root=wt, cwd=wt)
        self.assertEqual(cards.card(self.notes / 'C1/index.org')['todo'], 'TODO')
        self.cli('check', root=wt, cwd=wt)

    def test_cross_lane_graph_and_literal_metadata_boundaries(self):
        other = self.notes / 'other'
        (other / 'active').mkdir(parents=True)
        (other / 'next').mkdir()
        for name in ('index.org', 'sequence.org', 'archive-log.org'):
            path = other / name
            path.write_text('* Context\n* COMMENT meta\n')
            org_edit.stamp(path)
        cards.create_card(self.root, 'other', 'C7', 'Cross lane', 'fixture', 'test', 'fixture')
        self.activate()
        self.cli('--lane', 'other', 'migrate-scheduling', '--apply', *self.context)
        self.cli('1', 'deps', 'add', '7', *self.context)
        self.cli('1', 'groups', 'add', '7', *self.context, ok=False)  # own container prerequisite cycle
        self.cli('1', 'deps', 'remove', '7', *self.context)
        self.cli('1', 'groups', 'add', '7', *self.context)
        self.cli('--lane', 'other', 'set', '7', 'next', *self.context)
        path = self.notes / 'C1/index.org'
        path.write_text(path.read_text() + '\n* Example\n#+begin_example\n* COMMENT meta\n:PROPERTIES:\n:CARD_PRIORITY: A\n:DEPENDS_ON: C999\n:END:\n#+end_example\n')
        org_edit.stamp(path)
        self.assertEqual(cards.card(path)['priority'], 'B')
        self.assertEqual(cards.card(path)['deps'], [])
        ready = self.cli('--lane', 'main', 'list', '--state', 'ready').stdout
        self.assertIn('via C7', ready)
        self.cli('--lane', 'main', 'check')

    def test_preserved_context_accepts_repeated_and_historical_card_references(self):
        self.activate()
        path = self.lane / 'sequence.org'
        path.write_text(path.read_text() + '\n* History\n- [[../C999/index.org][C999]] Prior discussion\n- C1 First mention\n- C1 Second mention\n')
        org_edit.stamp(path)
        graph = cards.cards(self.root)
        for pretty in (False, True):
            result = cards.sequence_view(self.root, self.lane, graph, pretty=pretty)
            self.assertIn('Prior discussion', result)
            self.assertIn('Second mention', result)
        self.cli('--lane', 'main', 'check')
        self.cli('next')

    def test_exact_group_ids_limits_new_priority_and_resource_metadata(self):
        from card_fs import CardFilesystem
        self.activate()
        for cid in ('C14', 'C140'):
            cards.create_card(self.root, 'main', cid, 'Group ' + cid, 'fixture', 'test', 'fixture')
        self.cli('1', 'groups', 'add', '14', *self.context)
        self.cli('3', 'groups', 'add', '14', *self.context)
        self.cli('2', 'groups', 'add', '140', *self.context)
        result = self.cli('14', 'members', '--json')
        self.assertEqual([item['id'] for item in json.loads(result.stdout)], ['C1', 'C3'])
        limited = self.cli('14', 'members', '--limit', '1').stdout
        self.assertIn('members :: 2', limited)
        self.assertIn('1 more', limited)
        self.assertNotIn('Task 2', limited)
        before = (self.notes / 'C1/index.org').read_bytes()
        resource = CardFilesystem(self.root).read('cards:C1')
        self.assertIn(':GROUPS: C14', resource['text'])
        self.assertEqual(before, (self.notes / 'C1/index.org').read_bytes())
        ledger = {'schema': 'codex-task-id-allocations-v1', 'next_id': 141,
                  'allocations': [dict(sequence=1, kind='legacy-bootstrap', first=1, last=140,
                                      count=140, lane='legacy', purpose='fixture')]}
        (self.notes / 'codex-task-id-allocations.json').write_text(json.dumps(ledger))
        self.git('add', 'notes/codex-task-id-allocations.json')
        self.git('commit', '-qm', 'Fixture reservations')
        created = self.cli('new', 'Urgent fix', '--origin', 'fixture', '--priority', 'A', *self.context)
        self.assertIn('C141 created', created.stdout)
        self.assertEqual(cards.card(self.notes / 'C141/index.org')['priority'], 'A')
        self.assertFalse(scheduling.annotate(cards.cards(self.root))['C141']['selected'])

    def test_overviews_nest_group_members_once_within_activity_subsections(self):
        self.activate()
        self.cli('1', 'groups', 'add', '3', '4', *self.context)
        self.state('3', 'started')
        self.state('4', 'started')
        self.state('1', 'started')
        for command in ('list', 'next', 'status'):
            text = self.cli(command).stdout
            self.assertIn('- C3 Task 3\n  - C1 Task 1 (via C4)\n- C4 Task 4', text)
            self.assertEqual(text.count('- C1 Task 1'), 1)
            self.assertNotIn('(via C3', text)
            self.assertIn('*** active 3', text)
        graph = scheduling.annotate(cards.cards(self.root))
        for item in graph.values():
            item['scheduling'] = True
        nested = '\n'.join(cards.group_rows({'active': ['C1', 'C3', 'C4']}, graph,
            'main', False, 20, {'C1': {'worktree': '/tmp/member', 'branch': 'member'}}))
        self.assertIn('  - C1 Task 1 (via C4)\n    - Worktree :: member at /tmp/member', nested)
        limited = self.cli('list', '--limit', '1').stdout
        self.assertIn('- C1 Task 1 (via C3, C4)', limited)
        self.assertNotIn('  - C1', limited)
        path = self.notes / 'C1/index.org'
        # Keep lifecycle STARTED and age only its recorded activity.
        path.write_text(re.sub(r'\[\d{4}-\d\d-\d\d [^]\n]+\]',
                               '[2020-01-01 Wed 12:00]', path.read_text()))
        text = self.cli('next').stdout
        self.assertIn('*** stale 1\n- C1 Task 1 (via C3, C4)', text)
        self.assertIn('*** active 2\n- C3 Task 3\n- C4 Task 4', text)

    def test_rich_via_suffix_links_groups_across_subsections_and_limits(self):
        self.activate()
        self.cli('1', 'groups', 'add', '3', '4', *self.context)
        self.state('3', 'next')
        self.state('4', 'started')
        graph = scheduling.annotate(cards.cards(self.root))
        for item in graph.values():
            item['scheduling'] = True
        link = lambda cid: f"[[file:{graph[cid]['path']}][{cid}]]"
        for limit in (20, 1):
            text = '\n'.join(cards.group_rows({'next': ['C1', 'C3']}, graph,
                                             'main', True, limit))
            sources = link('C4') if limit == 20 else link('C3') + ', ' + link('C4')
            indent = '  ' if limit == 20 else ''
            self.assertIn(f"{indent}- {link('C1')} Task 1 (via {sources})", text)
            self.assertEqual(text.count(' Task 1 '), 1)
        text = '\n'.join(cards.group_rows({'next': ['C1']}, graph, 'main', True, 20))
        self.assertIn(f"(via {link('C3')}, {link('C4')})", text)
        plain = '\n'.join(cards.group_rows({'next': ['C1']}, graph, 'main', False, 20))
        self.assertIn('(via C3, C4)', plain)

    def test_member_lists_omit_default_priority(self):
        self.activate()
        self.cli('1', 'groups', 'add', '3', *self.context)
        self.cli('2', 'groups', 'add', '3', *self.context)
        self.cli('1', 'priority', 'C', *self.context)
        text = self.cli('3', 'members').stdout
        self.assertIn('- C1 Task 1 :: TODO [#C]', text)
        self.assertIn('- C2 Task 2 :: TODO\n', text)
        self.assertNotIn('[B]', text)
        self.assertNotIn('[#B]', text)

    def test_property_commands_omit_defaults_and_duplicate_selection(self):
        self.activate()
        self.state('3', 'started')
        edit = self.cli('1', 'groups', 'add', '3', *self.context).stdout
        self.assertEqual(edit, '* C1 groups\n- Groups :: C3\n')
        self.assertEqual(self.cli('1', 'groups').stdout, edit)
        self.assertNotIn('Selected', self.cli('1').stdout)
        removed = self.cli('1', 'groups', 'remove', '3', *self.context).stdout
        self.assertEqual(removed.strip(), '* C1 groups')
        priority = self.cli('1', 'priority', 'C', *self.context).stdout
        self.assertEqual(priority, '* C1 priority\n- Priority :: [#C]\n')
        defaults = self.cli('1', 'priority', 'B', *self.context).stdout
        self.assertEqual(defaults.strip(), '* C1 priority')
        self.assertEqual(json.loads(self.cli('1', 'groups', '--json').stdout)['priority'], 'B')
        deps = self.cli('1', 'deps', 'add', '2', *self.context).stdout
        self.assertIn('- Prerequisites :: C2', deps)
        self.assertIn('- Blocked by :: C2 (TODO)', deps)
        for noise in ('Priority :: B', 'Selected ::', ' :: none', ' :: no'):
            self.assertNotIn(noise, deps)

    def test_brief_omits_default_scheduling_fields(self):
        self.activate()
        self.assertNotIn('** Scheduling', self.cli('show-brief', '1').stdout)
        self.cli('1', 'groups', 'add', '3', *self.context)
        text = self.cli('show-brief', '1').stdout
        self.assertIn('** Scheduling\n- Groups :: C3', text)
        for default in ('Priority :: B', 'Selected :: no', 'Prerequisites :: none', 'Blocked by :: none'):
            self.assertNotIn(default, text)
        self.cli('1', 'priority', 'A', *self.context)
        self.assertIn('Priority :: [#A]', self.cli('show-brief', '1').stdout)
        for report in (self.cli('show-brief', '1').stdout, self.cli('1', 'groups').stdout):
            for line in report.splitlines():
                if ' :: ' in line and any(field in line for field in ('Priority', 'Selected', 'Prerequisites', 'Groups', 'Blocked by')):
                    self.assertTrue(line.startswith('- '), line)

    def test_listings_keep_defaults_one_line_and_scheduling_differences_inline(self):
        self.activate()
        self.state('4', 'next')
        self.state('5', 'started')
        self.state('6', 'done')
        for command in ('list', 'status', 'next'):
            text = self.cli(command).stdout
            self.assertNotIn('Priority ::', text)
            self.assertNotIn('Selected ::', text)
            self.assertNotIn('Prerequisites ::', text)
            rows = [line for line in text.splitlines() if line.startswith('- C')]
            self.assertTrue(rows)
            self.assertTrue(all(line == '- ' + line.split()[1] + ' Task ' + line.split()[1][1:] for line in rows), rows)
        graph = scheduling.annotate(cards.cards(self.root))
        for item in graph.values():
            item['scheduling'] = True
        for pretty in (False, True):
            rows = cards.group_rows({'todo': ['C1']}, graph, 'main', pretty, 20)
            self.assertEqual(len([line for line in rows if not line.startswith('**')]), 1)
            self.assertTrue(rows[-1].endswith('Task 1'))
        self.cli('1', 'priority', 'A', *self.context)
        self.cli('1', 'groups', 'add', '4', *self.context)
        self.cli('1', 'deps', 'add', '2', *self.context)
        self.cli('3', 'priority', 'C', *self.context)
        for command in ('list', 'status', 'next'):
            text = self.cli(command).stdout
            row = next(line for line in text.splitlines() if line.lstrip().startswith('- C1 '))
            self.assertEqual(row, '  - C1 Task 1 [#A] (blocked: C2 (TODO))')
            self.assertIn('- C3 Task 3 [#C]', text)
            self.assertNotIn('[#B]', text)
        self.state('1', 'waiting')
        self.assertIn('waiting: Fixture gate/reason', self.cli('next').stdout)
        self.state('1', 'todo')
        self.state('2', 'done')
        self.assertIn('deps: C2', self.cli('next').stdout)
        self.assertIn('Priority :: [#A]', self.cli('1', 'priority').stdout)
        self.state('1', 'done')
        row = next(line for line in self.cli('list').stdout.splitlines() if line.startswith('- C1 '))
        self.assertIn('groups: C4', row)
        self.assertNotIn('via C4', row)

    def test_next_overview_consolidates_group_selection_and_omits_zero_counts(self):
        self.activate()
        self.cli('1', 'groups', 'add', '3', *self.context)
        self.cli('1', 'deps', 'add', '2', *self.context)
        self.state('3', 'next')
        for command in ('list', 'status', 'next'):
            text = self.cli(command).stdout
            self.assertEqual(text.count('- C1 Task 1'), 1)
            self.assertEqual(text.count('- C3 Task 3'), 1)
            self.assertIn('** next 2', text)
            self.assertIn('blocked: C2 (TODO)', text)
            self.assertNotIn('** selected', text)
            self.assertNotIn('** ready', text)
            self.assertNotIn('** blocked', text)
            self.assertNotIn('selected:', text.splitlines()[0])
            self.assertNotIn('ready:', text.splitlines()[0])
            self.assertNotIn('blocked:', text.splitlines()[0])
            self.assertNotRegex(text.splitlines()[0], r'\b[a-z]+:0\b')
        actual = self.cli('list', '--state', 'next').stdout
        self.assertNotIn('- C1 Task 1', actual)
        self.assertIn('- C3 Task 3', actual)
        blocked = self.cli('list', '--state', 'blocked').stdout
        self.assertIn('- C1 Task 1', blocked)
        self.state('1', 'waiting')
        text = self.cli('next').stdout
        self.assertEqual(text.count('- C1 Task 1'), 1)
        self.assertIn('waiting: Fixture gate/reason', text)
        self.state('1', 'todo')
        self.state('2', 'done')
        self.state('1', 'started')
        text = self.cli('next').stdout
        next_section = text.split('** next 1', 1)[1].split('**', 1)[0]
        self.assertNotIn('C1', next_section)
        self.assertIn('** started 1', text)
        self.assertEqual(text.count('- C1 Task 1'), 1)
        self.assertIn('*** active 1', text)
        self.assertNotIn('*** stale', text)
