"""Real Git worktree fixtures for shared allocation, ownership and handoff."""
import concurrent.futures
from datetime import datetime
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import card_coordination as coord
import cards
from org_edit import stamp


class CoordinationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / 'primary'
        self.root.mkdir()
        self.wt = Path(self.temp.name) / 'task'
        self.git('init', '-q')
        self.git('config', 'user.name', 'Test')
        self.git('config', 'user.email', 'test@example.invalid')
        self.git('config', 'commit.gpgsign', 'false')
        self.git('config', 'core.hooksPath', '/dev/null')
        (self.root / 'AGENTS.md').write_text('Guide\n')
        lane = self.root / 'notes/main'
        (lane / 'active').mkdir(parents=True)
        (lane / 'next').mkdir()
        for name in ('index.org', 'sequence.org', 'archive-log.org'):
            path = lane / name
            path.write_text('* Content\n* COMMENT meta\n')
            stamp(path)
        for name in ('active', 'next'):
            (lane / name / '.gitignore').write_text('# keep directory\n')
        for cid in ('C1', 'C2'):
            cards.create_card(self.root, 'main', cid, 'Task', 'origin', 'test', 'session')
        state = {'schema': 'codex-task-id-allocations-v1', 'next_id': 3, 'allocations': [dict(
            sequence=1, kind='legacy-bootstrap', first=1, last=2, count=2, lane='legacy', purpose='test')]}
        (self.root / 'notes/codex-task-id-allocations.json').write_text(json.dumps(state))
        scripts = self.root / 'notes/scripts'
        scripts.mkdir()
        shutil.copy(Path(cards.__file__).parents[1] / 'notes/scripts/allocate_codex_task_ids.py', scripts)
        shutil.copytree(Path(cards.__file__).parent, self.root / 'bin', ignore=shutil.ignore_patterns('__pycache__'))
        self.git('add', '.')
        self.git('commit', '-qm', 'Base')
        self.git('worktree', 'add', '-qb', 'task-C1', str(self.wt))
        coord.initialize(self.root)

    def git(self, *args):
        return coord.git(self.root, *args).stdout.strip()

    def run_cli(self, root, *args, cwd=None):
        executable = os.environ.get('C_TEST_CLI')
        command = [executable] if executable else [sys.executable, str(Path(cards.__file__))]
        return subprocess.run([*command, '--root', str(root),
                               '--plain', *args], cwd=cwd or self.root, capture_output=True, text=True)

    def test_numeric_card_arguments_across_commands(self):
        context = ('--session-id', 'numeric-session', '--agent', 'test')
        for argv in [('show-brief', '1'), ('show-brief', '1', '2'),
                     ('show-brief', '1-2'), ('path', '1'), ('route', '1'),
                     ('go', '1'), ('related', '1', 'commits', '--json'),
                     ('related', '1', 'files', '--json'),
                     ('related', '1', 'sessions', '--json'),
                     ('set', '1', 'started', *context),
                     ('clock-in', '1-2', *context),
                     ('clock-out', '1', '2', *context),
                     ('set', '1', 'done', '--note', 'verified', *context)]:
            with self.subTest(argv=argv):
                result = self.run_cli(self.root, *argv)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        with unittest.mock.patch.object(cards, 'viewer_binary', return_value=shutil.which('true')):
            from click.testing import CliRunner
            from cards_cli import build_cli
            result = CliRunner().invoke(build_cli(cards.run_command),
                ['--root', str(self.root), 'show-full', '1-2', '--plain'])
            self.assertEqual(result.exit_code, 0, f"{result.output} {result.exception!r}")
        result = self.run_cli(self.root, 'worktree', 'assign', '1', '--path', str(self.wt))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        result = self.run_cli(self.wt, 'set', '1', 'started', *context)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('C1', result.stdout)
        result = self.run_cli(self.wt, 'set', '1', 'done', '--note', 'verified', *context)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'Complete C1')
        result = self.run_cli(self.root, 'worktree', 'complete', '1')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.git('checkout', 'task-C1', '--', 'notes/C1/index.org')
        self.git('commit', '-qm', 'Integrate C1 result')
        result = self.run_cli(self.root, 'worktree', 'integrate', '1', '--commit', 'HEAD')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def assign(self):
        coord.assign(self.root, 'C1', self.wt)

    def test_reassign_preserves_old_checkout_and_retains_history(self):
        self.assign()
        old_owner = coord.snapshot(self.root)['owners']['C1']
        old_head = coord.git(self.wt, 'rev-parse', 'HEAD').stdout.strip()
        draft = self.wt / 'unfinished-draft.txt'
        draft.write_text('keep this draft\n')
        old_status = coord.git(self.wt, 'status', '--porcelain').stdout

        replacement = Path(self.temp.name) / 'task-C1-replay'
        self.git('worktree', 'add', '-qb', 'task-C1-replay', str(replacement))
        result = self.run_cli(self.root, 'worktree', 'reassign', '1', '--path', str(replacement))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        owner = coord.snapshot(self.root)['owners']['C1']
        self.assertEqual(owner['branch'], 'task-C1-replay')
        self.assertEqual(owner['worktree'], str(replacement.resolve()))
        self.assertEqual(owner['phase'], 'assigned')
        self.assertEqual(owner['history'], [{key: value for key, value in old_owner.items() if key != 'history'}])
        self.assertEqual(coord.git(self.wt, 'rev-parse', 'HEAD').stdout.strip(), old_head)
        self.assertEqual(coord.git(self.wt, 'status', '--porcelain').stdout, old_status)
        self.assertEqual(draft.read_text(), 'keep this draft\n')

    def test_reassign_rejects_missing_assignment(self):
        with self.assertRaisesRegex(ValueError, 'no existing assignment'):
            coord.reassign(self.root, 'C1', self.wt)

    def test_reassign_rejects_completed_assignment(self):
        self.assign()
        result = self.run_cli(self.wt, 'set', '1', 'done', '--note', 'Verified',
                              '--session-id', 'observed', '--agent', 'test')
        self.assertEqual(result.returncode, 0, result.stderr)
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'Complete C1')
        coord.receipt(self.root, 'C1', 'complete')
        replacement = Path(self.temp.name) / 'task-C1-replay'
        self.git('worktree', 'add', '-qb', 'task-C1-replay', str(replacement))
        with self.assertRaisesRegex(ValueError, 'only an assigned card'):
            coord.reassign(self.root, 'C1', replacement)

    def test_reassign_rejects_terminal_card_without_completion_receipt(self):
        self.assign()
        result = self.run_cli(self.wt, 'set', '1', 'done', '--note', 'Verified',
                              '--session-id', 'observed', '--agent', 'test')
        self.assertEqual(result.returncode, 0, result.stderr)
        replacement = Path(self.temp.name) / 'task-C1-replay'
        self.git('worktree', 'add', '-qb', 'task-C1-replay', str(replacement))
        with self.assertRaisesRegex(ValueError, 'terminal cards'):
            coord.reassign(self.root, 'C1', replacement)

    def test_branch_metrics_and_lane_output_use_real_divergence(self):
        self.git('update-ref', 'refs/heads/main', 'HEAD')
        context = ('--session-id', 'observed', '--agent', 'test')
        self.assertEqual(self.run_cli(self.root, 'set', 'C1', 'started', *context).returncode, 0)
        self.assign()
        oldest = 1700000000
        for timestamp in (oldest, oldest + 3600):
            env = {**os.environ, 'GIT_AUTHOR_DATE': f'{timestamp} +0000',
                   'GIT_COMMITTER_DATE': f'{timestamp} +0000'}
            subprocess.run(['git', '-C', str(self.wt), 'commit', '--allow-empty', '-qm', 'Branch work'],
                           env=env, check=True, capture_output=True)
        self.git('commit', '--allow-empty', '-qm', 'Main work')
        self.git('update-ref', 'refs/heads/main', 'HEAD')
        metrics = coord.branch_metrics(self.root, 'task-C1', now=oldest + 12 * 3600, started_at=oldest)
        self.assertEqual(metrics, dict(commits=2, behind=1, age_hours=12.0, since_start=2))
        self.assertEqual(coord.branch_metrics(self.wt, 'task-C1', now=oldest + 12 * 3600, started_at=oldest), metrics)
        before = self.git('rev-parse', coord.REF), self.git('status', '--porcelain')
        for command in ('list', 'status', 'next'):
            result = self.run_cli(self.root, command)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('task-C1 (2 commits ahead main, ', result.stdout)
            self.assertIn('1 behind main, 2 commits since start)', result.stdout)
            self.assertRegex(result.stdout, r'\d+\.\d+h since started')
            self.assertIn('Branch :: task-C1 (2 commits ahead main, ', result.stdout)
        result = self.run_cli(self.wt, 'next')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('task-C1 (2 commits ahead main, ', result.stdout)
        self.assertEqual((self.git('rev-parse', coord.REF), self.git('status', '--porcelain')), before)
        self.assertEqual(coord.branch_metrics(self.root, 'main'), dict(commits=0, behind=0, age_hours=None, since_start=None))
        self.assertEqual(coord.branch_metrics(self.root, 'missing'), dict(commits=None, behind=None, age_hours=None, since_start=None))
        self.git('update-ref', '-d', 'refs/heads/main')
        self.assertEqual(coord.branch_metrics(self.wt, 'task-C1'), dict(commits=None, behind=None, age_hours=None, since_start=2))

    def test_start_count_and_elapsed_hours_survive_rebase(self):
        from card_activity import card_start_time
        self.git('update-ref', 'refs/heads/main', 'HEAD')
        (self.wt / 'prepared').write_text('Card preparation')
        coord.git(self.wt, 'add', 'prepared')
        coord.git(self.wt, 'commit', '-qm', 'Preparation before assignment')
        self.assign()
        owner = coord.snapshot(self.root)['owners']['C1']
        self.assertEqual(owner['base'], coord.git(self.wt, 'rev-parse', 'HEAD').stdout.strip())
        self.assertEqual(owner['base_commits'], 1)
        result = self.run_cli(self.wt, 'set', '1', 'started', '--session-id', 'observed', '--agent', 'test')
        self.assertEqual(result.returncode, 0, result.stderr)
        started_at = card_start_time((self.wt / 'notes/C1/index.org').read_text())
        self.assertIsNotNone(started_at)
        # The clock starts before the first implementation commit exists.
        initial = coord.route_metrics(self.root, 'C1', owner, now=started_at + 12 * 3600)
        self.assertEqual(initial['since_start'], 0)
        self.assertEqual(initial['age_hours'], 12.0)
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'C1 implementation')
        before = coord.route_metrics(self.root, 'C1', owner, now=started_at + 12 * 3600)
        self.assertEqual(before['since_start'], 1)
        (self.root / 'main-progress').write_text('Other main work')
        self.git('add', 'main-progress')
        self.git('commit', '-qm', 'Advance main')
        self.git('update-ref', 'refs/heads/main', 'HEAD')
        coord.git(self.wt, 'rebase', 'refs/heads/main')
        after = coord.route_metrics(self.root, 'C1', owner, now=started_at + 12 * 3600)
        self.assertEqual(after['since_start'], 1)
        self.assertEqual(after['age_hours'], 12.0)
        self.assertEqual(after['commits'], 2)
        self.assertEqual(after['behind'], 0)
        result = self.run_cli(self.wt, 'next')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('1 commit since start', result.stdout)
        self.assertIn('h since started', result.stdout)
        # Legacy allocations still have a useful creation receipt when available.
        legacy = {key: value for key, value in owner.items() if key not in ('base', 'assigned_at', 'base_commits')}
        self.assertEqual(coord.route_metrics(self.root, 'C1', legacy)['since_start'], 2)
        self.assertEqual(coord.branch_metrics(self.root, 'task-C1', start='0' * 40)['since_start'], None)
        self.git('update-ref', 'refs/heads/main', coord.git(self.wt, 'rev-parse', 'HEAD').stdout.strip())
        merged = coord.route_metrics(self.root, 'C1', owner, now=started_at + 12 * 3600)
        self.assertEqual(merged['commits'], 0)
        self.assertEqual(merged['since_start'], 1)
        self.assertEqual(merged['age_hours'], 12.0)

    def test_next_is_distinct_open_state_before_started(self):
        from org_edit import Document
        context = ('--session-id', 'observed', '--agent', 'test')
        path = self.root / 'notes/C1/index.org'
        sequence = self.root / 'notes/main/sequence.org'
        sequence.write_text(sequence.read_text().replace('* COMMENT meta', '- C1 — Selected work.\n* COMMENT meta'))
        result = self.run_cli(self.root, 'set', '1', 'NEXT', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(cards.card(path)['todo'], 'NEXT')
        self.assertIn('C1', cards.sequence(self.root / 'notes/main'))
        self.assertTrue((self.root / 'notes/main/next/C1').is_symlink())
        self.assertNotIn('CLOCK:', path.read_text())
        self.assertFalse(cards.is_active(cards.card(path), datetime.now()))
        document = Document(path.read_text())
        task = next(entry for entry in document.entries() if entry.title.startswith('TODO '))
        result = self.run_cli(self.root, 'todo', str(path), document.properties(task)['ID'], 'NEXT', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('* NEXT Task', path.read_text())
        self.assertEqual(self.run_cli(self.root, 'set', '2', 'started', *context).returncode, 0)
        result = self.run_cli(self.root, 'status')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertLess(result.stdout.index('** started 1'), result.stdout.index('** sequenced '))
        self.assertLess(result.stdout.index('** sequenced '), result.stdout.index('** next 1'))
        self.assertIn('| next | inactive |', self.run_cli(self.root, '1').stdout)
        result = self.run_cli(self.root, 'list', '--state', 'next')
        self.assertIn('** next 1\n- C1 Task', result.stdout)
        self.assertNotIn('C2', result.stdout)
        self.assertEqual(self.run_cli(self.root, 'check').returncode, 0)
        self.assertEqual(self.run_cli(self.root, 'set', '1', 'started', *context).returncode, 0)
        self.assertNotIn('C1', cards.sequence(self.root / 'notes/main'))

    def test_cancelled_card_closure_queries_heading_state_and_reopen(self):
        from org_edit import Document
        context = ('--session-id', 'observed', '--agent', 'test')
        path = self.root / 'notes/C1/index.org'
        document = Document(path.read_text())
        task = next(entry for entry in document.entries() if entry.title.startswith('TODO '))
        task_id = document.properties(task)['ID']
        result = self.run_cli(self.root, 'todo', str(path), task_id, 'CANCELLED', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('* CANCELLED Task', path.read_text())
        before = path.read_bytes()
        self.assertNotEqual(self.run_cli(self.root, 'set', '1', 'cancelled', *context).returncode, 0)
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual(self.run_cli(self.root, 'clock-in', '1', *context).returncode, 0)
        before = path.read_bytes()
        self.assertNotEqual(self.run_cli(self.root, 'set', '1', 'cancelled', '--note', 'Abandoned', *context).returncode, 0)
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual(self.run_cli(self.root, 'clock-out', '1', *context).returncode, 0)
        sequence = self.root / 'notes/main/sequence.org'
        sequence.write_text(sequence.read_text().replace('* COMMENT meta', '- C1 — Cancel this.\n* COMMENT meta'))
        result = self.run_cli(self.root, 'set', '1', 'CANCELLED', '--note', 'Abandoned', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(cards.card(path)['todo'], 'CANCELLED')
        self.assertNotIn('C1', cards.sequence(self.root / 'notes/main'))
        self.assertFalse((self.root / 'notes/main/next/C1').exists())
        archive = (self.root / 'notes/main/archive-log.org').read_text()
        self.assertIn('CANCELLED: Abandoned', archive)
        self.assertEqual(self.run_cli(self.root, 'check').returncode, 0)
        result = self.run_cli(self.root, 'list', '--state', 'cancelled')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('** cancelled 1\n- C1 Task', result.stdout)
        for command in ('next', 'status'):
            self.assertNotIn('C1', self.run_cli(self.root, command).stdout)
        self.assertIn('| cancelled |', self.run_cli(self.root, 'C1').stdout)
        self.assertNotEqual(self.run_cli(self.root, 'clock-in', '1', *context).returncode, 0)
        self.assertNotEqual(self.run_cli(self.root, 'set', '1', 'started', *context).returncode, 0)
        result = self.run_cli(self.root, 'set', '1', 'started', '--reopen', '--note', 'New direction', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(cards.card(path)['todo'], 'STARTED')
        self.assertIn('CANCELLED → STARTED', path.read_text())
        self.assertEqual((self.root / 'notes/main/archive-log.org').read_text(), archive)

    def test_cancelled_task_worktree_stops_and_can_record_integration(self):
        self.assign()
        context = ('--session-id', 'observed', '--agent', 'test')
        result = self.run_cli(self.wt, 'set', '1', 'cancelled', '--note', 'Superseded', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.run_cli(self.wt, 'check').returncode, 0)
        result = self.run_cli(self.wt, 'next')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('cancelled/assigned', result.stdout)
        self.assertIn('no next dispatch', result.stdout)
        self.assertNotEqual(self.run_cli(self.wt, 'clock-in', '1', *context).returncode, 0)
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'C1 cancellation')
        self.assertTrue(coord.routes(self.root, {})['C1']['awaiting_integration'])
        coord.receipt(self.root, 'C1', 'complete')
        (self.wt / 'notes/C1/index.org').unlink()
        target, message = coord.dispatch_target(self.wt, 'C1')
        self.assertIsNone(target)
        self.assertIn('no next dispatch here', message)
        self.git('merge', '--ff-only', 'task-C1')
        coord.receipt(self.root, 'C1', 'integrate', self.git('rev-parse', 'HEAD'))
        self.assertNotIn('C1', coord.routes(self.root, {}))

    def test_reviewed_reopen_requires_explicit_flag_and_reason(self):
        context = ('--session-id', 'observed', '--agent', 'test')
        closed = self.run_cli(self.root, 'set', 'C1', 'done', '--note', 'earlier closeout', *context)
        self.assertEqual(closed.returncode, 0, closed.stderr)
        card = self.root / 'notes/C1/index.org'
        archive = self.root / 'notes/main/archive-log.org'
        before, history = card.read_bytes(), archive.read_bytes()
        for options in ((), ('--reopen',), ('--reopen', '--note', ' ')):
            result = self.run_cli(self.root, 'set', 'C1', 'started', *options, *context)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertEqual(card.read_bytes(), before)
            self.assertEqual(archive.read_bytes(), history)
        result = self.run_cli(self.root, 'set', 'C1', 'started', '--reopen',
                              '--note', 'integration review found blockers', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(cards.card(card)['todo'], 'STARTED')
        self.assertTrue((self.root / 'notes/main/active/C1').is_symlink())
        self.assertFalse((self.root / 'notes/main/next/C1').exists())
        self.assertEqual(archive.read_bytes(), history)
        self.assertIn('integration review found blockers', card.read_text())
        self.assertIn('DONE → STARTED', card.read_text())

    def test_reopen_does_not_override_worktree_ownership_or_current_state(self):
        context = ('--session-id', 'observed', '--agent', 'test')
        result = self.run_cli(self.root, 'set', 'C1', 'started', '--reopen', '--note', 'reason', *context)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(cards.card(self.root / 'notes/C1/index.org')['todo'], 'TODO')
        self.assign()
        result = self.run_cli(self.wt, 'set', 'C1', 'done', '--note', 'branch closeout', *context, cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        card = self.wt / 'notes/C1/index.org'
        before = card.read_bytes()
        state = coord.snapshot(self.root)
        result = self.run_cli(self.wt, 'set', 'C1', 'started', '--reopen', '--note', 'reason', *context, cwd=self.wt)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('primary checkout', result.stderr)
        self.assertEqual(card.read_bytes(), before)
        self.assertEqual(coord.snapshot(self.root), state)
        result = self.run_cli(self.wt, 'set', 'C2', 'started', '--reopen', '--note', 'reason', *context, cwd=self.wt)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('owns C1 only', result.stderr)

    def test_orphan_state_updates_do_not_touch_checkout_or_index(self):
        (self.root / 'unrelated').write_text('staged')
        self.git('add', 'unrelated')
        before = self.git('status', '--porcelain')
        head = self.git('rev-parse', 'HEAD')
        index = self.git('write-tree')
        coord.reserve(self.root, 1, 'main', 'next')
        self.assertEqual(self.git('rev-parse', 'HEAD'), head)
        self.assertEqual(self.git('write-tree'), index)
        self.assertEqual(self.git('status', '--porcelain'), before)
        first = self.git('rev-list', '--max-parents=0', coord.REF)
        self.assertEqual(self.git('rev-list', '--parents', '-n', '1', first), first)
        self.assertEqual(self.git('ls-tree', '--name-only', coord.REF), 'coordination.json')

    def test_serialized_reservations_ignore_stale_branch_ledger(self):
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            records = list(pool.map(lambda n: coord.reserve(self.root, 1, 'main', f'task {n}'), range(8)))
        self.assertEqual(sorted(item['first'] for item in records), list(range(3, 11)))
        self.assertEqual(coord.snapshot(self.wt)['allocator']['next_id'], 11)
        self.assertEqual(json.loads((self.wt / 'notes/codex-task-id-allocations.json').read_text())['next_id'], 3)
        run = subprocess.run([sys.executable, str(self.wt / 'notes/scripts/allocate_codex_task_ids.py'), 'peek'],
                             cwd=self.wt, capture_output=True, text=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout.strip(), 'C11')

    def test_unassigned_worktree_cannot_mutate_or_dispatch(self):
        for args in (('set', 'C1', 'started'), ('next',), ('new', 'Task', '--origin', 'test'),
                     ('stamp', 'notes/C1/index.org')):
            result = self.run_cli(self.wt, *args, cwd=self.wt)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('unassigned worktree', result.stderr)

    def test_assigned_card_writes_and_other_card_rejection(self):
        self.assign()
        result = self.run_cli(self.wt, 'set', 'C1', 'started', '--session-id', 'observed', '--agent', 'test', cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(cards.card(self.wt / 'notes/C1/index.org')['todo'], 'STARTED')
        self.assertEqual(cards.card(self.root / 'notes/C1/index.org')['todo'], 'TODO')
        # Branch-local shared lane snapshot is unchanged.
        self.assertTrue((self.wt / 'notes/main/next/C1').is_symlink())
        self.assertFalse((self.wt / 'notes/main/active/C1').exists())
        for command in ('set', 'clock-in', 'clock-out'):
            args = [command, 'C2'] + (['active'] if command == 'set' else [])
            result = self.run_cli(self.wt, *args, cwd=self.wt)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('owns C1 only', result.stderr)

    def test_batch_files_and_cross_root_bypasses_fail_before_writes(self):
        self.assign()
        own = self.wt / 'notes/C1/index.org'
        own.write_text(own.read_text() + '\n* Unstamped\n')
        before = own.read_bytes()
        for args in (('stamp', str(own), str(self.wt / 'notes/C2/index.org')),
                     ('stamp', str(self.root / 'notes/C1/index.org')),
                     ('clock-in', 'C1', 'C2'), ('allocate', '--purpose', 'test')):
            result = self.run_cli(self.wt, *args, cwd=self.wt)
            self.assertNotEqual(result.returncode, 0)
        self.assertEqual(own.read_bytes(), before)
        result = self.run_cli(self.root, 'set', 'C1', 'started', cwd=self.wt)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('cross-root', result.stderr)
        link = self.wt / 'notes/C1/escape.org'
        link.symlink_to(self.wt / 'notes/C2/index.org')
        result = self.run_cli(self.wt, 'stamp', str(link), cwd=self.wt)
        self.assertNotEqual(result.returncode, 0)

    def test_dispatch_stays_bound_through_completion_and_integration(self):
        self.assign()
        for requested in ('C1',):
            cid, message = coord.dispatch_target(self.wt, requested)
            self.assertEqual(cid, 'C1')
        with self.assertRaisesRegex(ValueError, 'owns C1'):
            coord.dispatch_target(self.wt, 'C2')
        result = self.run_cli(self.wt, 'set', 'C1', 'done', '--note', 'result',
                              '--session-id', 'observed', '--agent', 'test', cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        cid, message = coord.dispatch_target(self.wt, 'C1')
        self.assertIsNone(cid)
        self.assertIn('no next dispatch', message)
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'C1 result')
        routes = coord.routes(self.root, {})
        self.assertTrue(routes['C1']['awaiting_integration'])
        coord.receipt(self.root, 'C1', 'complete')
        self.assertEqual(coord.snapshot(self.wt)['owners']['C1']['phase'], 'completed')
        tip = coord.snapshot(self.root)['owners']['C1']['commit']
        self.git('cherry-pick', tip)
        coord.receipt(self.root, 'C1', 'integrate', self.git('rev-parse', 'HEAD'))
        self.assertIsNone(coord.dispatch_target(self.wt, 'C1')[0])
        self.assertNotIn('C1', coord.routes(self.root, {}))

    def test_main_dispatch_and_read_only_other_card_inspection(self):
        self.assign()
        self.assertEqual(coord.dispatch_target(self.root, 'C1')[0], 'C1')
        self.assertEqual(coord.dispatch_target(self.root, 'C2')[0], 'C2')
        run = self.run_cli(self.wt, 'C2', cwd=self.wt)
        self.assertEqual(run.returncode, 0, run.stderr)

    def test_cross_root_go_checks_caller_and_target_without_writing_or_viewing(self):
        # Unassigned callers cannot select primary to evade assignment.
        for target, cwd in ((self.root, self.wt), (self.wt, self.root)):
            result = self.run_cli(target, 'go', '1', cwd=cwd)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('unassigned worktree', result.stderr)
            self.assertIn(str(self.root), result.stderr)
        self.assign()
        subdir = self.wt / 'subdir'
        subdir.mkdir()
        alias = Path(self.temp.name) / 'task-alias'
        alias.symlink_to(self.wt, target_is_directory=True)
        sibling = Path(self.temp.name) / 'sibling'
        self.git('worktree', 'add', '-qb', 'sibling', str(sibling))
        for target, cwd in ((self.wt, subdir), (alias, alias), (self.wt, self.root)):
            result = self.run_cli(target, 'go', '1', cwd=cwd)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('Continue C1', result.stdout)
        before = self.dispatch_state(self.root, self.wt, sibling)
        for cwd in (self.wt, subdir, alias):
            for target in (self.root, sibling):
                for cid in ('1', 'C2'):
                    result = self.run_cli(target, 'go', cid, cwd=cwd)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn('cross-root dispatch', result.stderr)
                    self.assertIn('owns C1', result.stderr)
                    self.assertIn(str(self.root), result.stderr)
                    self.assertNotIn('Dispatch', result.stdout)
        for target in (self.wt, self.root):
            for arguments in (('2',), ('show-brief', 'C2'), ('show-full', '2')):
                result = self.run_cli(target, *arguments, cwd=subdir)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn('C2', result.stdout)
        # A pretty rejection must happen before ov launches or a packet appears.
        viewer_dir = Path(self.temp.name) / 'viewer'
        viewer_dir.mkdir()
        marker = viewer_dir / 'launched'
        viewer = viewer_dir / 'ov'
        viewer.write_text('#!/bin/sh\ntouch "' + str(marker) + '"\ncat\n')
        viewer.chmod(0o755)
        executable = os.environ.get('C_TEST_CLI')
        command = [executable] if executable else [sys.executable, str(Path(cards.__file__))]
        result = subprocess.run(command + ['--root', str(self.root), '--pretty', 'go', '2'],
                                cwd=subdir, capture_output=True, text=True,
                                env=dict(os.environ, PATH=str(viewer_dir) + os.pathsep + os.environ['PATH']))
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(marker.exists())
        self.assertNotIn('Dispatch', result.stdout)
        self.assertEqual(before, self.dispatch_state(self.root, self.wt, sibling))

    def dispatch_state(self, *roots):
        """Persistent user state; read-command lock files are not state."""
        result = []
        for root in roots:
            result.append([(str(path.relative_to(root)), path.read_bytes())
                           for path in sorted((root / 'notes').rglob('*.org')) if path.is_file()])
            result.append(coord.git(root, 'show-ref').stdout)
            index = Path(coord.git(root, 'rev-parse', '--git-path', 'index').stdout.strip())
            if not index.is_absolute():
                index = root / index
            result.append(index.read_bytes())
        return result

    def test_cross_root_go_stops_terminal_completed_and_integrated_callers(self):
        self.assign()
        done = self.run_cli(self.wt, 'set', '1', 'done', '--note', 'fixture result',
                            '--agent', 'test', '--session-id', 'test', cwd=self.wt)
        self.assertEqual(done.returncode, 0, done.stderr)
        def stopped():
            before = self.dispatch_state(self.root, self.wt)
            for target in (self.root, self.wt):
                result = self.run_cli(target, 'go', '1' if target == self.wt else '2', cwd=self.wt)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn('no next dispatch here', result.stdout)
                self.assertIn(str(self.root), result.stdout)
                self.assertNotIn('* C2', result.stdout)
            self.assertEqual(before, self.dispatch_state(self.root, self.wt))
        stopped()
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'C1 result')
        coord.receipt(self.root, 'C1', 'complete')
        (self.wt / 'notes/C1/index.org').unlink()
        stopped()
        tip = coord.snapshot(self.root)['owners']['C1']['commit']
        self.git('cherry-pick', tip)
        coord.receipt(self.root, 'C1', 'integrate', self.git('rev-parse', 'HEAD'))
        stopped()

    def test_cross_root_go_preserves_cancelled_caller_route(self):
        self.assign()
        result = self.run_cli(self.wt, 'set', '1', 'cancelled', '--note', 'fixture cancelled',
                              '--agent', 'test', '--session-id', 'test', cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli(self.root, 'go', '2', cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('C1 cancelled/awaiting integration', result.stdout)
        self.assertNotIn('* C2', result.stdout)

    def test_cross_project_go_allows_primary_and_outside_callers_only(self):
        self.assign()
        other = Path(self.temp.name) / 'other-project'
        shutil.copytree(self.root, other, symlinks=True,
                        ignore=shutil.ignore_patterns('.git', '__pycache__'))
        coord.git(other, 'init', '-q')
        coord.git(other, 'add', '.')
        coord.git(other, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
                  '-c', 'commit.gpgsign=false', 'commit', '-qm', 'Other project')
        for cwd in (self.root, Path(self.temp.name)):
            result = self.run_cli(other, 'go', '2', cwd=cwd)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('Selected C2', result.stdout)
        for target in (other, self.root):
            result = self.run_cli(target, 'go', '2', cwd=self.wt)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('cross-root dispatch', result.stderr)
        result = self.run_cli(other, 'show-full', '2', cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_assignment_and_receipts_are_primary_only(self):
        self.assign()
        for action in ('init', 'assign', 'complete', 'integrate'):
            run = self.run_cli(self.wt, 'worktree', action, 'C1', cwd=self.wt)
            self.assertNotEqual(run.returncode, 0)
        with self.assertRaisesRegex(ValueError, 'already allocated'):
            coord.assign(self.root, 'C2', self.wt)
        with self.assertRaisesRegex(ValueError, 'committed DONE'):
            coord.receipt(self.root, 'C1', 'complete')

    def test_migration_is_explicit_idempotent_and_legacy_reserve_is_guarded(self):
        before = self.git('rev-parse', coord.REF)
        coord.initialize(self.root)
        self.assertEqual(self.git('rev-parse', coord.REF), before)
        result = subprocess.run([sys.executable, str(self.wt / 'notes/scripts/allocate_codex_task_ids.py'),
                                 'reserve', '--count', '1', '--lane', 'main', '--purpose', 'escape'],
                                cwd=self.wt, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.git('rev-parse', coord.REF), before)

    def test_card_directory_alias_is_rejected(self):
        self.assign()
        folder = self.wt / 'notes/C1'
        shutil.rmtree(folder)
        folder.symlink_to(self.wt / 'notes/C2', target_is_directory=True)
        result = self.run_cli(self.wt, 'stamp', str(folder / 'index.org'), cwd=self.wt)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('must not alias', result.stderr)

    def test_routing_is_conditional_and_completion_remains_discoverable(self):
        self.assign()
        data = cards.cards(self.root)
        self.assertEqual(coord.routes(self.root, data), {})
        data['C1']['todo'] = 'STARTED'
        route = coord.routes(self.root, data)['C1']
        self.assertEqual(route['branch'], 'task-C1')
        data['C1']['todo'] = 'TODO'
        data['C1']['active'] = True
        self.assertIn('C1', coord.routes(self.root, data))


    def test_list_routes_are_beside_cards_and_in_status_style_section(self):
        self.assign()
        context = ('--session-id', 'observed', '--agent', 'test')
        result = self.run_cli(self.root, 'set', '1', 'started', *context)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_cli(self.root, 'list')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(result.stdout.startswith('* main ::'))
        metrics = coord.branch_summary(coord.route_metrics(self.root, 'C1', coord.snapshot(self.root)['owners']['C1']))
        self.assertIn(f'- C1 Task\n  - Worktree :: task-C1 ({metrics}) at {self.wt}', result.stdout)
        section = result.stdout.split('** Branch work\n', 1)[1]
        next_view = self.run_cli(self.root, 'next')
        self.assertEqual(section, next_view.stdout.split('** Branch work\n', 1)[1])
        self.assertIn(f'- C1 Task\n  - Worktree :: task-C1 ({metrics}) at {self.wt}', next_view.stdout)
        self.assertGreater(result.stdout.index('** Branch work'), result.stdout.index('** todo'))
        filtered = self.run_cli(self.root, 'list', '--state', 'todo')
        self.assertNotIn('task-C1', filtered.stdout)
        self.assertNotIn('Branch work', filtered.stdout)
        from click.testing import CliRunner
        from cards_cli import build_cli
        def render(args):
            args.pretty_output = True
            args.limit = 2000
            cards.dispatch(args)
        rich = CliRunner().invoke(build_cli(render), ['--root', str(self.root), 'list'])
        self.assertEqual(rich.exit_code, 0, str(rich.exception))
        self.assertIn(f'  - Worktree :: task-C1 ({metrics}) at [[file:{self.wt}][{self.wt}]]', rich.output)

    def test_sequenced_filter_restricts_pending_branch_routes(self):
        self.assign()
        result = self.run_cli(self.wt, 'set', '1', 'done', '--note', 'Branch result',
                              '--session-id', 'observed', '--agent', 'test')
        self.assertEqual(result.returncode, 0, result.stderr)
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'Completed branch card')
        path = self.root / 'notes/main/sequence.org'
        text = path.read_text()
        path.write_text(text.replace('* COMMENT meta', '- C1 — Pending integration.\n* COMMENT meta'))
        result = self.run_cli(self.root, 'list', '--state', 'sequenced')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('cards:1', result.stdout)
        self.assertIn('task-C1', result.stdout)
        self.assertNotIn('C2', result.stdout)
        path.write_text(text.replace('* COMMENT meta', '- C2 — Other sequence entry.\n* COMMENT meta'))
        result = self.run_cli(self.root, 'list', '--state', 'sequenced')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('C2', result.stdout)
        self.assertNotIn('task-C1', result.stdout)
        self.assertNotIn('Branch work', result.stdout)

    def test_list_keeps_branch_only_completion_under_branch_work(self):
        self.assign()
        result = self.run_cli(self.wt, 'set', '1', 'done', '--note', 'result',
                              '--session-id', 'observed', '--agent', 'test', cwd=self.wt)
        self.assertEqual(result.returncode, 0, result.stderr)
        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'C1 result')
        # A primary checkout can lack the branch card altogether.
        shutil.rmtree(self.root / 'notes/C1')
        (self.root / 'notes/main/next/C1').unlink()
        result = self.run_cli(self.root, 'list')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(result.stdout.startswith('* main ::'))
        self.assertIn('** Branch work\n- C1\n', result.stdout)
        self.assertIn('Integration :: awaiting integration', result.stdout)


    def test_next_replaces_bare_go_and_preserves_worktree_boundary(self):
        bare = self.run_cli(self.root, 'go')
        self.assertEqual(bare.returncode, 2)
        self.assertIn('CARD_ID', bare.stderr)
        self.assertNotIn('Dispatch', bare.stdout)
        primary = self.run_cli(self.root, 'next')
        self.assertEqual(primary.returncode, 0, primary.stderr)
        self.assertIn('- C1 Task', primary.stdout)
        self.assertIn('- C2 Task', primary.stdout)
        self.assertNotIn('Dispatch', primary.stdout)
        self.assign()
        assigned = self.run_cli(self.wt, 'next', cwd=self.wt)
        self.assertEqual(assigned.returncode, 0, assigned.stderr)
        self.assertIn('assigned:C1', assigned.stdout)
        self.assertIn('- C1 Task', assigned.stdout)
        self.assertNotIn('C2', assigned.stdout)
        self.assertNotIn('sequenced', assigned.stdout)
        # Unrelated branch-local card corruption must not block owned work.
        other = self.wt / 'notes/C2/index.org'
        original = other.read_text()
        other.write_text('malformed unrelated card\n')
        focused = self.run_cli(self.wt, 'next', cwd=self.wt)
        self.assertEqual(focused.returncode, 0, focused.stderr)
        self.assertIn('assigned:C1', focused.stdout)
        other.write_text(original)
        explicit = self.run_cli(self.wt, 'go', '2', cwd=self.wt)
        self.assertNotEqual(explicit.returncode, 0)
        self.assertIn('owns C1', explicit.stderr)
        closed = self.run_cli(self.wt, 'set', '1', 'done', '--note', 'result',
                              '--agent', 'test', '--session-id', 'test', cwd=self.wt)
        self.assertEqual(closed.returncode, 0, closed.stderr)
        stopped = self.run_cli(self.wt, 'next', cwd=self.wt)
        self.assertEqual(stopped.returncode, 0, stopped.stderr)
        self.assertIn('no next dispatch here', stopped.stdout)
        self.assertNotIn('C2', stopped.stdout)

        coord.git(self.wt, 'add', 'notes/C1/index.org')
        coord.git(self.wt, 'commit', '-qm', 'C1 done')
        coord.receipt(self.root, 'C1', 'complete')
        (self.wt / 'notes/C1/index.org').unlink()
        completed = self.run_cli(self.wt, 'next', cwd=self.wt)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertIn('no next dispatch here', completed.stdout)
        self.assertNotIn('C2', completed.stdout)


class LegacyLedgerGuardTests(unittest.TestCase):
    """C174: a stale, retired or superseded legacy ledger never issues IDs."""

    def setUp(self):
        import card_allocator
        self.allocator = card_allocator
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / 'primary'
        self.notes = self.root / 'notes'
        self.notes.mkdir(parents=True)
        (self.root / 'AGENTS.md').write_text('Guide\n')
        self.ledger = self.notes / 'codex-task-id-allocations.json'
        self.lock = Path(self.temp.name) / 'ledger.lock'
        for args in (('init', '-q'), ('config', 'commit.gpgsign', 'false'), ('config', 'tag.gpgsign', 'false'),
                     ('config', 'user.name', 'Test'), ('config', 'user.email', 'test@example.invalid')):
            coord.git(self.root, *args)
        self.write(3)

    def write(self, next_id, **extra):
        state = {'schema': self.allocator.SCHEMA, 'next_id': next_id, 'allocations': [dict(
            sequence=1, kind='legacy-bootstrap', first=1, last=next_id - 1, count=next_id - 1,
            lane='legacy', purpose='test')], **extra}
        self.ledger.write_text(json.dumps(state))

    def reserve(self):
        return self.allocator.reserve_block(self.ledger, self.lock, 1, 'main', 'test')

    def script(self, *args):
        return subprocess.run([sys.executable, str(Path(cards.__file__).parents[1] / 'bin/card_allocator.py'),
                               '--root', str(self.root), *args], cwd=self.root, text=True, capture_output=True)

    def test_existing_and_stale_card_directories_refuse_reservation(self):
        (self.notes / 'C3').mkdir()
        with self.assertRaisesRegex(ValueError, 'C3 already exists'):
            self.reserve()
        (self.notes / 'C3').rmdir()
        (self.notes / 'C9').mkdir()
        with self.assertRaisesRegex(ValueError, 'is stale: next ID C3 is not above existing card C9'):
            self.reserve()
        self.assertEqual(json.loads(self.ledger.read_text())['next_id'], 3)
        for command in ('check', 'peek'):
            result = self.script(command)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('is stale', result.stderr)

    def test_migrated_ledger_is_valid_but_refuses_allocation_and_check(self):
        self.write(3, migrated_to='_meta_c_state')
        self.allocator.read_state(self.ledger)
        with self.assertRaisesRegex(ValueError, 'fetch _meta_c_state or allocate from the primary checkout'):
            self.reserve()
        result = self.script('check')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(self.allocator.MIGRATED_MISSING, result.stderr)
        self.write(3, migrated_to='elsewhere')
        with self.assertRaisesRegex(ValueError, 'migrated_to must be _meta_c_state'):
            self.allocator.read_state(self.ledger)

    def test_reservation_rechecks_coordination_under_the_lock(self):
        coord.git(self.root, 'add', '.')
        coord.git(self.root, 'commit', '-qm', 'Base')
        coord.git(self.root, 'update-ref', coord.REF, 'HEAD')
        with self.assertRaisesRegex(ValueError, 'migrated to _meta_c_state while this reservation waited'):
            self.reserve()
        self.assertEqual(json.loads(self.ledger.read_text())['next_id'], 3)
