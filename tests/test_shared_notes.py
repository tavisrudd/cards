"""Separate notes Git, real worktrees and compatible location resolution."""
import concurrent.futures
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards
import card_coordination as coord
from card_locations import project, discover, using
from card_packet import Packet, file_target
from org_edit import stamp


class SharedNotesTests(unittest.TestCase):
    def test_shared_scheduling_uses_notes_store_and_assigned_members(self):
        from card_scheduling import paths
        coord.initialize(self.root)
        context = ('--session-id', 'fixture', '--agent', 'test')
        result = self.run_cli('migrate-scheduling', '--apply', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(paths(self.root).is_relative_to(self.store / '.git'))
        self.assertEqual(coord.reserve(self.root, 1, 'main', 'fixture')['first'], 2)
        cards.create_card(self.root, 'main', 'C2', 'Group', 'fixture', 'test', 'fixture')
        result = self.run_cli('1', 'groups', 'add', '2', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli('set', '2', 'next', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli('list', '--state', 'ready')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('via C2', result.stdout)
        self.assertEqual(cards.card(self.store / 'C1/index.org')['todo'], 'TODO')
        self.assign()
        result = self.run_cli('1', 'priority', 'A', *context, root=self.wt, cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli('2', 'groups', 'add', '1', *context, ok=False, root=self.wt, cwd=self.wt)
        self.assertNotEqual(result.returncode, 0)
        result = self.run_cli('1', 'groups', 'remove', '2', *context, root=self.wt, cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli('set', '1', 'started', *context, root=self.wt, cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli('set', '1', 'done', '--note', 'Completed assigned member', *context, root=self.wt, cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli('check')
        self.assertEqual(result.returncode, 0, result.stderr)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.root = self.base / 'application'
        self.store = self.base / 'notes store'
        self.wt = self.base / 'task checkout'
        for path in (self.root, self.store):
            path.mkdir()
            self.git(path, 'init', '-q')
            self.git(path, 'config', 'user.name', 'Test')
            self.git(path, 'config', 'user.email', 'test@example.invalid')
            self.git(path, 'config', 'commit.gpgsign', 'false')
            self.git(path, 'config', 'core.hooksPath', '/dev/null')
        (self.root / 'AGENTS.md').write_text('Fixture\n')
        (self.root / 'notes').symlink_to(self.store, target_is_directory=True)
        (self.root / '.c.toml').write_text('[project]\nid = "fixture"\n[notes]\npath = "notes"\nmode = "shared"\n')
        lane = self.store / 'main'
        (lane / 'active').mkdir(parents=True)
        (lane / 'next').mkdir()
        for name in ('index.org', 'sequence.org', 'archive-log.org'):
            path = lane / name
            path.write_text('* Content\n* COMMENT meta\n')
            stamp(path)
        for name in ('active', 'next'):
            (lane / name / '.gitignore').write_text('# keep directory\n')
        cards.create_card(self.root, 'main', 'C1', 'Shared task', 'fixture', 'test', 'fixture')
        state = {'schema': 'codex-task-id-allocations-v1', 'next_id': 2,
                 'allocations': [dict(sequence=1, kind='legacy-bootstrap', first=1,
                     last=1, count=1, lane='legacy', purpose='existing C1')]}
        (self.store / 'codex-task-id-allocations.json').write_text(json.dumps(state))
        self.git(self.store, 'add', '.')
        self.git(self.store, 'commit', '-qm', 'Notes baseline')
        self.git(self.root, 'add', '.')
        self.git(self.root, 'commit', '-qm', 'Application baseline')

    def git(self, root, *args):
        return coord.git(root, *args).stdout.strip()

    def run_cli(self, *args, root=None, cwd=None, ok=True, env=None):
        root = root or self.root
        executable = os.environ.get('C_TEST_CLI')
        command = [executable] if executable else [sys.executable, str(Path(cards.__file__))]
        result = subprocess.run([*command, '--root', str(root),
            '--plain', *args], cwd=cwd or root, capture_output=True, text=True, env=env)
        if ok:
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def init(self):
        self.run_cli('worktree', 'init')

    def assign(self):
        self.init()
        self.git(self.root, 'worktree', 'add', '-qb', 'task-C1', str(self.wt))
        self.run_cli('worktree', 'assign', '1', '--path', str(self.wt))

    def context(self):
        return ('--agent', 'test', '--session-id', 'fixture')

    def test_branch_listing_metrics_use_application_git(self):
        self.git(self.root, 'update-ref', 'refs/heads/main', 'HEAD')
        self.assign()
        self.run_cli('set', '1', 'started', *self.context(), root=self.wt)
        self.git(self.wt, 'commit', '--allow-empty', '-qm', 'Implementation progress')
        self.git(self.root, 'commit', '--allow-empty', '-qm', 'Application main progress')
        self.git(self.root, 'update-ref', 'refs/heads/main', 'HEAD')
        self.git(self.store, 'update-ref', 'refs/heads/main', 'HEAD')
        self.git(self.store, 'branch', 'task-C1')
        self.assertEqual(coord.branch_metrics(self.store, 'task-C1')['commits'], 0)
        for command in ('list', 'next', 'status'):
            result = self.run_cli(command)
            self.assertIn('task-C1 (1 commit ahead main, ', result.stdout)
            self.assertIn('1 behind main, 1 commit since start)', result.stdout)
        result = self.run_cli('next', root=self.wt)
        self.assertIn('task-C1 (1 commit ahead main, ', result.stdout)

    def test_shared_cancelled_notes_only_completion(self):
        self.assign()
        self.run_cli('set', '1', 'next', *self.context(), root=self.wt)
        self.assertEqual(cards.card(self.store / 'C1/index.org')['todo'], 'NEXT')
        self.assertIn('** next 1', self.run_cli('next', root=self.wt).stdout)
        self.run_cli('set', '1', 'cancelled', '--note', 'No longer needed', *self.context(), root=self.wt)
        path = self.store / 'C1/index.org'
        self.assertEqual(cards.card(path)['todo'], 'CANCELLED')
        self.assertFalse((self.store / 'main/next/C1').exists())
        self.git(self.store, 'add', 'C1/index.org', 'main')
        self.git(self.store, 'commit', '-qm', 'Cancelled notes evidence')
        self.run_cli('worktree', 'complete', '1', '--notes-only')
        self.run_cli('worktree', 'integrate', '1')
        self.assertEqual(coord.snapshot(self.root)['owners']['C1']['phase'], 'integrated')
        self.run_cli('check')

    def test_allocation_is_notes_owned_and_preserves_both_indexes(self):
        for root in (self.root, self.store):
            (root / 'unrelated').write_text('staged user work')
            self.git(root, 'add', 'unrelated')
        indexes = {root: self.git(root, 'diff', '--cached') for root in (self.root, self.store)}
        self.init()
        self.run_cli('new', 'Fresh task', '--origin', 'fixture', *self.context())
        self.assertTrue((self.store / 'C2/index.org').is_file())
        state = coord.snapshot(self.root)
        self.assertEqual(state['allocator']['next_id'], 3)
        self.assertTrue(self.git(self.store, 'rev-parse', '--verify', coord.REF))
        self.assertNotEqual(coord.git(self.root, 'rev-parse', '--verify', coord.REF, check=False).returncode, 0)
        self.assertEqual({root: self.git(root, 'diff', '--cached') for root in indexes}, indexes)
        self.assertIn('C3', self.run_cli('allocator', 'peek').stdout)
        self.assertIn('PASS', self.run_cli('allocator', 'check').stdout)
        self.assertEqual(coord.snapshot(self.root)['allocator']['allocations'][0]['last'], 1)

    def test_default_separate_store_is_readable_but_requires_adoption_for_mutations(self):
        (self.root / '.c.toml').unlink()
        self.assertEqual(project(self.root).mode, 'unconfigured-shared')
        self.assertIn('C1', self.run_cli('list').stdout)
        before = (self.store / 'C1/index.org').read_bytes()
        result = self.run_cli('set', '1', 'started', *self.context(), ok=False)
        self.assertIn('declare', result.stderr)
        self.assertEqual((self.store / 'C1/index.org').read_bytes(), before)
        self.run_cli('new', 'Rejected', '--origin', 'fixture', *self.context(), ok=False)

    def test_shared_worktree_transitions_update_lane_and_reject_other_targets(self):
        self.assign()
        self.run_cli('new', 'Other card', '--origin', 'fixture', *self.context())
        lane = self.store / 'main'
        sequence = lane / 'sequence.org'
        # A real queue entry belongs in visible authored content. References
        # under COMMENT meta are hidden context and must survive closeout.
        visible, metadata = sequence.read_text().split('* COMMENT meta', 1)
        sequence.write_text(visible + '\n- C1 Shared task\n* COMMENT meta' + metadata)
        self.run_cli('set', '1', 'started', *self.context(), root=self.wt)
        self.assertTrue((lane / 'active/C1').is_symlink())
        self.assertFalse((lane / 'next/C1').exists())
        self.assertNotIn('- C1', sequence.read_text())
        self.run_cli('check', root=self.wt)
        before = (self.store / 'C2/index.org').read_bytes()
        self.run_cli('set', '2', 'started', *self.context(), root=self.wt, ok=False)
        self.run_cli('set', '1', 'waiting', *self.context(), root=self.root, ok=False)
        self.run_cli('stamp', str(self.store / 'C2/index.org'), root=self.wt, ok=False)
        self.run_cli('stamp', str(lane / 'index.org'), root=self.wt, ok=False)
        self.run_cli('set', '1', 'waiting', *self.context(), root=self.root, cwd=self.wt, ok=False)
        self.assertEqual((self.store / 'C2/index.org').read_bytes(), before)
        self.run_cli('set', '1', 'waiting', *self.context(), root=self.wt)
        self.assertTrue((lane / 'next/C1').is_symlink())
        self.assertFalse((lane / 'active/C1').exists())
        self.run_cli('check', root=self.wt)

    def test_wrong_store_override_and_card_alias_fail_before_writes(self):
        self.assign()
        other = self.base / 'other'
        other.mkdir()
        result = self.run_cli('--notes-dir', str(other), 'set', '1', 'started', *self.context(), root=self.wt, ok=False)
        self.assertIn('registered', result.stderr)
        original = self.store / 'C1'
        original.rename(self.store / 'real-card')
        original.symlink_to(self.store / 'real-card')
        self.run_cli('set', '1', 'started', *self.context(), root=self.wt, ok=False)
        self.assertEqual(cards.meta_properties((self.store / 'real-card/index.org').read_text())['TODO_STATE'], 'TODO')

    def test_custom_path_override_discovery_and_explicit_root(self):
        (self.root / 'notes').unlink()
        (self.root / '.c.toml').write_text('[project]\nid="fixture"\n[notes]\npath="../notes store"\nmode="shared"\n')
        self.assertEqual(discover(self.root), self.root)
        self.assertEqual(self.run_cli('path', '1').stdout.strip(), str(self.store / 'C1/index.org'))
        self.run_cli('--notes-dir', '../notes store', 'list')
        subdir = self.root / 'subdir'
        subdir.mkdir()
        self.run_cli('list', root=subdir, ok=False)
        self.init()

    def test_cross_root_go_keeps_shared_application_and_caller_ownership(self):
        self.assign()
        self.assertEqual(coord.reserve(self.root, 1, 'main', 'other task')['first'], 2)
        cards.create_card(self.root, 'main', 'C2', 'Other application task', 'fixture', 'test', 'fixture')
        self.git(self.store, 'add', '.')
        self.git(self.store, 'commit', '-qm', 'Other task')
        other = self.base / 'other application'
        other.mkdir()
        self.git(other, 'init', '-q')
        self.git(other, 'config', 'user.name', 'Test')
        self.git(other, 'config', 'user.email', 'test@example.invalid')
        self.git(other, 'config', 'commit.gpgsign', 'false')
        (other / 'AGENTS.md').write_text('Fixture\n')
        (other / '.c.toml').write_text(
            '[project]\nid="other"\n[notes]\npath="' + str(self.store) + '"\nmode="shared"\n')
        self.git(other, 'add', '.')
        self.git(other, 'commit', '-qm', 'Other application')
        coord.initialize(other)
        other_task = self.base / 'other task'
        self.git(other, 'worktree', 'add', '-qb', 'other-task', str(other_task))
        coord.assign(other, 'C2', other_task)
        subdir = self.wt / 'subdir'
        subdir.mkdir()
        before = (coord.snapshot(self.root), [(p, p.read_bytes()) for p in sorted(self.store.rglob('*.org'))])
        for target, cid in ((self.root, '1'), (self.root, '2'), (other, 'C2'), (other_task, '2')):
            result = self.run_cli('go', cid, root=target, cwd=subdir, ok=False)
            self.assertIn('cross-root dispatch', result.stderr)
            self.assertIn(str(self.root), result.stderr)
            self.assertNotIn('Dispatch', result.stdout)
        self.assertEqual(before, (coord.snapshot(self.root), [(p, p.read_bytes()) for p in sorted(self.store.rglob('*.org'))]))
        self.assertIn('Continue C1', self.run_cli('go', '1', root=self.wt, cwd=subdir).stdout)
        self.assertIn('Continue C2', self.run_cli('go', '2', root=other, cwd=self.root).stdout)
        self.assertIn('C2', self.run_cli('show-full', '2', root=other, cwd=subdir).stdout)
        self.run_cli('set', '1', 'done', '--note', 'Shared result', *self.context(), root=self.wt, cwd=self.wt)
        for phase in ('terminal', 'completed', 'integrated'):
            result = self.run_cli('go', '2', root=other, cwd=subdir)
            self.assertIn('no next dispatch here', result.stdout)
            self.assertNotIn('* C2', result.stdout)
            if phase == 'terminal':
                self.git(self.store, 'add', '.')
                self.git(self.store, 'commit', '-qm', 'C1 shared result')
                coord.receipt(self.root, 'C1', 'complete', notes_only=True)
            elif phase == 'completed':
                coord.receipt(self.root, 'C1', 'integrate', notes_only=True)

    def test_unassigned_shared_caller_cannot_select_primary(self):
        coord.initialize(self.root)
        self.git(self.root, 'worktree', 'add', '-qb', 'unassigned', str(self.wt))
        result = self.run_cli('go', '1', root=self.root, cwd=self.wt, ok=False)
        self.assertIn('unassigned worktree', result.stderr)
        self.assertIn(str(self.root), result.stderr)

    def test_pinned_notes_links_external_ids_and_alias_deduplication(self):
        report = self.store / 'report.org'
        report.write_text('* Original\n:PROPERTIES:\n:ID: org:external\n:END:\nPinned body.\n')
        self.git(self.store, 'add', 'report.org')
        self.git(self.store, 'commit', '-qm', 'C1 notes evidence')
        sha = self.git(self.store, 'rev-parse', 'HEAD')
        report.write_text(report.read_text().replace('Pinned body.', 'Current body.'))
        source = self.store / 'C1/index.org'
        packet = Packet(self.root, 8000, True)
        path, section = packet.resolve('id:org:external', source)
        self.assertEqual(path, report)
        pinned, section = packet.resolve(f'file-rev:{sha}:report.org::*Original', source)
        self.assertEqual(pinned, report)
        self.assertIn('Pinned body.', packet.excerpt(pinned, section))
        self.assertNotIn('Current body.', packet.excerpt(pinned, section))
        target = file_target(report, self.root)
        self.assertEqual(target, f'file-rev:{sha[:len(target.split(":")[1])]}:{report}')
        source.write_text(source.read_text() + '\n[[file:../report.org][Report]]\n')
        result = self.run_cli('peek', f'file:{report}::*Original').stdout
        self.assertIn('Current body.', result)
        duplicate = self.store / 'duplicate.org'
        duplicate.write_text(report.read_text())
        self.git(self.store, 'add', 'duplicate.org')
        self.git(self.store, 'commit', '-qm', 'duplicate fixture')
        with self.assertRaisesRegex(ValueError, '2 destinations'):
            Packet(self.root, 8000, True).resolve('id:org:external', source)

    def test_completion_pins_notes_and_code_and_requires_real_integration(self):
        self.assign()
        self.run_cli('set', '1', 'started', *self.context(), root=self.wt)
        (self.wt / 'implementation').write_text('change')
        self.git(self.wt, 'add', 'implementation')
        self.git(self.wt, 'commit', '-qm', 'C1 implementation')
        implementation = self.git(self.wt, 'rev-parse', 'HEAD')
        self.run_cli('set', '1', 'done', '--note', 'implemented', *self.context(), root=self.wt)
        self.run_cli('worktree', 'complete', '1', ok=False)
        self.git(self.store, 'add', 'C1/index.org', 'main')
        self.git(self.store, 'commit', '-qm', 'C1 done evidence')
        notes_commit = self.git(self.store, 'rev-parse', 'HEAD')
        self.run_cli('worktree', 'complete', '1')
        item = coord.snapshot(self.root)['owners']['C1']
        self.assertEqual(item['notes_commit'], notes_commit)
        self.assertEqual(item['commit'], implementation)
        self.assertEqual(item['notes_path'], 'C1/index.org')
        self.assertIn('no next dispatch', self.run_cli('next', root=self.wt).stdout)
        self.run_cli('worktree', 'integrate', '1', '--commit', 'HEAD', ok=False)
        self.git(self.root, 'merge', '--ff-only', 'task-C1')
        self.run_cli('worktree', 'integrate', '1', '--commit', 'HEAD')
        self.assertEqual(coord.snapshot(self.root)['owners']['C1']['phase'], 'integrated')
        self.assertIn('no next dispatch', self.run_cli('next', root=self.wt).stdout)
        rows = json.loads(self.run_cli('related', '1', 'commits', '--json').stdout)
        self.assertIn(str(self.root), {row['repository'] for row in rows})
        self.assertIn(str(self.store), {row['repository'] for row in rows})
        files = json.loads(self.run_cli('related', '1', 'files', '--json').stdout)
        self.assertIn((str(self.store), 'C1/index.org'), {(row['repository'], row['path']) for row in files})
        self.assertIn((str(self.root), 'implementation'), {(row['repository'], row['path']) for row in files})

    def test_notes_only_outcome_has_no_fabricated_code_commit(self):
        self.assign()
        self.run_cli('set', '1', 'done', '--note', 'notes review', *self.context(), root=self.wt)
        self.git(self.store, 'add', 'C1/index.org', 'main')
        self.git(self.store, 'commit', '-qm', 'C1 notes review done')
        self.run_cli('worktree', 'complete', '1', ok=False)
        self.run_cli('worktree', 'complete', '1', '--notes-only')
        item = coord.snapshot(self.root)['owners']['C1']
        self.assertNotIn('commit', item)
        self.assertTrue(item['notes_only'])
        self.run_cli('worktree', 'integrate', '1')
        self.assertEqual(coord.snapshot(self.root)['owners']['C1']['phase'], 'integrated')

    def test_interrupted_lane_update_is_detected_and_repairable(self):
        self.init()
        card_path = self.store / 'C1/index.org'
        before = card_path.read_bytes()
        source = '''import os,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from card_locations import project
from card_store import transaction
from cards import lane_lock
root=Path(sys.argv[2]); loc=project(root); lane=loc.notes/'main'
with lane_lock(lane), transaction(loc,lane,loc.notes/'C1/index.org'):
    p=loc.notes/'C1/index.org'
    p.write_text(p.read_text().replace(':TODO_STATE: TODO', ':TODO_STATE: STARTED'))
    os._exit(9)
'''
        result = subprocess.run([sys.executable, '-c', source, str(Path(cards.__file__).parent), str(self.root)])
        self.assertEqual(result.returncode, 9)
        self.assertRegex(self.run_cli('check', ok=False).stderr, r'interrupted (shared )?lane update')
        self.run_cli('set', '1', 'started', *self.context(), ok=False)
        self.run_cli('repair')
        self.assertEqual(card_path.read_bytes(), before)
        self.run_cli('check')

    def test_concurrent_shared_reservations_use_one_notes_sequence(self):
        self.init()
        def reserve(index):
            return self.run_cli('new', f'Task {index}', '--origin', 'fixture', *self.context()).stdout
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as executor:
            results = list(executor.map(reserve, range(4)))
        self.assertEqual(len(set(results)), 4)
        self.assertEqual(coord.snapshot(self.root)['allocator']['next_id'], 6)
        self.assertTrue(all((self.store / f'C{cid}/index.org').is_file() for cid in range(2, 6)))


    def test_nested_store_prefix_and_project_namespace_collision(self):
        import shutil
        nested = self.store / 'research'
        nested.mkdir()
        for name in ('main', 'C1', 'codex-task-id-allocations.json'):
            shutil.move(str(self.store / name), nested / name)
        (self.root / 'notes').unlink()
        (self.root / 'notes').symlink_to(nested, target_is_directory=True)
        self.git(self.store, 'add', '.')
        self.git(self.store, 'commit', '-qm', 'Nested notes store')
        self.init()
        self.assertEqual(coord.snapshot(self.root)['notes_prefix'], 'research')
        self.git(self.root, 'add', 'notes')
        self.git(self.root, 'commit', '-qm', 'Attach nested store')
        self.run_cli('new', 'Nested task', '--origin', 'fixture', *self.context())
        self.assertTrue((nested / 'C2/index.org').is_file())
        other = self.base / 'other application'
        self.git(self.root, 'clone', '-q', str(self.root), str(other))
        self.run_cli('worktree', 'init', root=other, ok=False)
        (other / '.c.toml').write_text('[project]\nid="other"\n[notes]\npath="notes"\nmode="shared"\n')
        self.run_cli('worktree', 'init', root=other)
        self.run_cli('new', 'Other project', '--origin', 'fixture', *self.context(), root=other)
        self.assertTrue((nested / 'C3/index.org').is_file())

    def test_custom_checkout_local_worktree_retains_card_only_transitions(self):
        import shutil
        (self.root / 'notes').unlink()
        shutil.copytree(self.store, self.root / 'research', symlinks=True, ignore=shutil.ignore_patterns('.git'))
        (self.root / '.c.toml').write_text('[notes]\npath="research"\n')
        self.git(self.root, 'add', '.')
        self.git(self.root, 'commit', '-qm', 'Local custom notes')
        self.assign()
        self.run_cli('set', '1', 'started', *self.context(), root=self.wt)
        self.assertEqual(cards.card(self.wt / 'research/C1/index.org')['todo'], 'STARTED')
        self.assertTrue((self.wt / 'research/main/next/C1').is_symlink())
        self.assertFalse((self.wt / 'research/main/active/C1').is_symlink())
        self.assertEqual(cards.card(self.root / 'research/C1/index.org')['todo'], 'TODO')
        self.run_cli('check', root=self.wt)

    def test_concurrent_lane_transitions_across_cache_directories(self):
        self.init()
        self.run_cli('new', 'Second task', '--origin', 'fixture', *self.context())
        self.git(self.store, 'add', '.')
        self.git(self.store, 'commit', '-qm', 'C2 contract')
        workers = []
        for cid in (1, 2):
            checkout = self.base / f'worker-{cid}'
            self.git(self.root, 'worktree', 'add', '-qb', f'worker-{cid}', str(checkout))
            self.run_cli('worktree', 'assign', str(cid), '--path', str(checkout))
            workers.append((cid, checkout))
        def start(worker):
            cid, checkout = worker
            env = dict(os.environ, XDG_CACHE_HOME=str(self.base / f'cache-{cid}'))
            return self.run_cli('set', str(cid), 'started', *self.context(), root=checkout, env=env)
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(start, workers))
        self.run_cli('check')
        for cid, _ in workers:
            self.assertEqual(cards.card(self.store / f'C{cid}/index.org')['todo'], 'STARTED')
            self.assertTrue((self.store / f'main/active/C{cid}').is_symlink())
        before = (self.store / 'C1/index.org').read_bytes()
        self.run_cli('set', '1', 'done', *self.context(), root=workers[0][1], ok=False)
        self.assertEqual((self.store / 'C1/index.org').read_bytes(), before)
        self.run_cli('check')


if __name__ == '__main__':
    unittest.main()
