"""Lifecycle-independent activity and aged stale reports."""
from datetime import datetime, timedelta
import io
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
from card_activity import activity, card_activity, creation_date, card_start_time


class ActivityTests(unittest.TestCase):
    def test_card_start_time_ignores_task_events_and_preserves_resume_origin(self):
        text = ('* COMMENT meta\n:LOGBOOK:\n'
                '- Card state TODO → STARTED [2026-10-01 Thu 09:00]\n'
                '- Card state STARTED → WAITING [2026-10-01 Thu 10:00]\n'
                '- Card state WAITING → STARTED [2026-10-01 Thu 11:00]\n:END:\n'
                '* TODO Task\n:LOGBOOK:\n- State "STARTED" from "TODO" [2026-09-01 Tue 01:00]\n:END:\n'
                '#+begin_example\n- Card state TODO → STARTED [2026-09-01 Tue 01:00]\n#+end_example\n')
        first = datetime(2026, 10, 1, 9, 0).timestamp()
        self.assertEqual(card_start_time(text), first)
        closed = text.replace(':END:\n* TODO Task', '- Card state STARTED → DONE [2026-10-01 Thu 12:00]\n:END:\n* TODO Task')
        self.assertEqual(card_start_time(closed), first)
        reopened = closed.replace(':END:\n* TODO Task', '- Card state DONE → STARTED [2026-10-02 Fri 09:00]\n:END:\n* TODO Task')
        self.assertEqual(card_start_time(reopened), datetime(2026, 10, 2, 9, 0).timestamp())
        self.assertIsNone(card_start_time('* COMMENT meta\n:LOGBOOK:\n- Card state TODO → STARTED [bad]\n:END:\n'))

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / 'AGENTS.md').write_text('Guide\n')
        self.lane('main')
        self.now = datetime(2026, 10, 1, 12, 0)

    def lane(self, name):
        lane = self.root / 'notes' / name
        (lane / 'active').mkdir(parents=True)
        (lane / 'next').mkdir()
        (lane / 'index.org').write_text('* Lane\n')
        (lane / 'sequence.org').write_text('* Next\n')
        (lane / 'archive-log.org').write_text('* Completions\n* COMMENT meta\n')
        from org_edit import stamp
        for name in ('index.org', 'sequence.org', 'archive-log.org'):
            stamp(lane / name)
        return lane

    def make(self, cid, state='STARTED', evidence='', lane='main'):
        path = cards.create_card(self.root, lane, cid, 'Work', 'test', 'test', 'session')
        text = path.read_text().replace(':TODO_STATE: TODO', f':TODO_STATE: {state}')
        # Attach evidence to a real task heading, not its metadata.
        text += evidence
        path.write_text(text)
        cards.update_links(self.root / 'notes' / lane, cid,
                           {'STARTED': 'active', 'TODO': 'next', 'WAITING': 'next', 'DONE': 'done'}[state])
        return path

    def log(self, when):
        return f'\n:LOGBOOK:\n- State "STARTED" from "TODO" {when:[%Y-%m-%d %a %H:%M]}\n:END:\n'

    def test_window_boundary_and_open_clock(self):
        path = self.make('C1', evidence=self.log(self.now - timedelta(days=1)))
        work = activity(path)
        self.assertTrue(work.active(self.now))
        self.assertFalse(work.active(self.now + timedelta(seconds=1)))
        path.write_text(path.read_text() + '\n:CLOCK:\nCLOCK: [2026-01-01 Thu 12:00]\n:END:\n')
        self.assertTrue(activity(path).active(self.now))

    def test_clock_end_and_legacy_logbook_clocks(self):
        for drawer in ('CLOCK', 'LOGBOOK'):
            with self.subTest(drawer=drawer):
                path = self.root / 'sample.org'
                path.write_text(f'* Work\n:{drawer}:\nCLOCK: [2026-01-01 Thu 12:00]--[2026-10-01 Thu 11:00] => 1:00\n:END:\n')
                work = activity(path)
                self.assertEqual(work.last_work, self.now - timedelta(hours=1))
                self.assertFalse(work.clocked_in)
                self.assertTrue(work.active(self.now))

    def test_examples_dates_and_mtime_are_not_work(self):
        path = self.make('C1', evidence='''
#+begin_example
* Example
:CLOCK:
CLOCK: [2026-10-01 Thu 12:00]
:END:
#+end_example
[2026-10-01 Thu 12:00]
:LOGBOOK:
- Unrelated note [2026-10-01 Thu 12:00]
:END:
''')
        work = activity(path)
        self.assertIsNone(work.last_work)
        self.assertFalse(work.active(self.now))

    def test_native_card_and_clock_events_are_work(self):
        for event in ('Card state TODO → STARTED', 'Clock-in', 'Clock-out'):
            path = self.root / 'sample.org'
            path.write_text(f'* Work\n:LOGBOOK:\n- {event} [2026-10-01 Thu 11:00]\n:END:\n')
            self.assertTrue(activity(path).active(self.now))

    def test_report_findings_record_work_and_literal_report_clocks_do_not(self):
        path = self.make('C1', evidence=self.log(self.now - timedelta(days=4)))
        report = path.parent / 'report--review.org'
        report.write_text('* Finding\n' + self.log(self.now - timedelta(hours=1)))
        self.assertTrue(card_activity(path).active(self.now))
        self.assertNotIn('C1', cards.stale_report(self.root, cards.cards(self.root), None, False, 20, self.now))
        report.write_text('* Example\n#+begin_example\n:CLOCK:\nCLOCK: [2026-10-01 Thu 12:00]\n:END:\n#+end_example\n')
        self.assertFalse(card_activity(path).active(self.now))

    def test_future_and_invalid_event_dates_do_not_create_recent_activity(self):
        path = self.root / 'sample.org'
        path.write_text('* Work\n' + self.log(self.now + timedelta(hours=1)))
        self.assertFalse(activity(path).active(self.now))
        path.write_text('* Work\n:LOGBOOK:\n- Clock-out [2026-99-99 Thu 12:00]\n:END:\n')
        self.assertIsNone(activity(path).last_work)

    def test_stale_shows_creation_and_last_work_as_independent_dates(self):
        path = self.make('C1', evidence=self.log(self.now - timedelta(days=2)))
        text = path.read_text()
        import re
        text = re.sub(r'(:ADDED:\s*)\[[^\n]+\]', r'\g<1>[2026-09-01 Tue 09:30]', text, count=1)
        path.write_text(text)
        for pretty in (False, True):
            report = cards.stale_report(self.root, cards.cards(self.root), None, pretty, 20, self.now)
            self.assertIn('  - Last work :: <2026-09-29 Tue 12:00>\n  - Created :: <2026-09-01 Tue 09:30>', report)
            self.assertNotIn('|', report)
        self.assertEqual(creation_date('[2026-09-01 Tue]'), '<2026-09-01 Tue>')
        self.assertEqual(creation_date('[2026-99-99 Tue]'), 'unknown')
        self.assertEqual(creation_date(None), 'unknown')

    def test_stale_membership_age_order_unknowns_and_done_exclusion(self):
        self.make('C1', evidence=self.log(self.now - timedelta(days=2)))
        self.make('C2', evidence=self.log(self.now - timedelta(days=5, hours=1)))
        self.make('C3', evidence=self.log(self.now - timedelta(hours=1)))
        self.make('C4', evidence='\n:CLOCK:\nCLOCK: [2026-01-01 Thu 12:00]\n:END:\n')
        self.make('C5')
        self.make('C6', state='DONE', evidence=self.log(self.now))
        self.make('C7', state='WAITING', evidence=self.log(self.now - timedelta(days=3)))
        data = cards.cards(self.root)
        report = cards.stale_report(self.root, data, None, False, 20, self.now)
        self.assertIn('stale:3', report)
        self.assertLess(report.index('C2'), report.index('C1'))
        self.assertLess(report.index('C1'), report.index('C5'))
        self.assertIn('  - Inactive :: 5d 1h 0m', report)
        self.assertIn('  - Last work :: <2026-09-26 Sat 11:00>', report)
        self.assertIn('  - Last work :: unknown', report)
        for cid in ('C3', 'C4', 'C6', 'C7'):
            self.assertNotIn(cid, report)
        limited = cards.stale_report(self.root, data, None, True, 1, self.now)
        self.assertIn('[[file:', limited)
        self.assertIn('2 cards; increase --limit', limited)
        with patch.object(cards, 'datetime') as clock:
            clock.now.return_value = self.now
            status = cards.status(self.root, data)
            self.assertIn('started:5 waiting:1', status)
            self.assertIn('*** active 2\n- C3 Work\n- C4 Work', status)
            self.assertIn('*** stale 3\n- C1 Work\n- C2 Work\n- C5 Work', status)
            self.assertEqual(status.count('- C3 Work'), 1)
            self.assertIn('** started 5\n*** active 2', status)
            self.assertIn('** waiting 1\n- C7 Work', status)
            self.assertNotIn('** todo 0', status)

    def test_started_subsections_hide_empty_groups_and_have_scoped_links(self):
        self.make('C1', state='TODO')
        for pretty in (False, True):
            report = cards.status(self.root, cards.cards(self.root), pretty=pretty)
            for heading in ('started', 'active', 'stale'):
                self.assertNotRegex(report, rf'(?m)^\*+ {heading} ')
        self.make('C2')
        for pretty in (False, True):
            report = cards.status(self.root, cards.cards(self.root), pretty=pretty)
            self.assertIn('** started 1', report)
            self.assertIn('*** stale 1', report)
            self.assertNotIn('*** active ', report)
            if pretty:
                ids = re.findall(r'^:ID: (.+)$', report, re.MULTILINE)
                self.assertEqual(len(ids), len(set(ids)))
                self.assertRegex(report, r'\*\*\* stale 1\n:PROPERTIES:\n:ID: org:')
        path = self.root / 'notes/C2/index.org'
        path.write_text(path.read_text() + self.log(datetime.now()))
        report = cards.status(self.root, cards.cards(self.root))
        self.assertIn('*** active 1', report)
        self.assertNotIn('*** stale ', report)

    def test_waiting_has_its_own_section_despite_recent_work_or_open_clock(self):
        now = datetime.now()
        recent = self.make('C1', state='WAITING', evidence=self.log(now - timedelta(hours=1)))
        self.make('C2', state='WAITING', evidence=self.log(now - timedelta(days=3)))
        self.make('C3', state='WAITING', evidence='\n:CLOCK:\nCLOCK: [2026-01-01 Thu 12:00]\n:END:\n')
        self.make('C4', state='TODO')
        self.make('C5', evidence=self.log(now - timedelta(hours=1)))
        lane = self.root / 'notes/main'
        sequence = lane / 'sequence.org'
        sequence.write_text(sequence.read_text() + '\n1. C2 Waiting prerequisite\n2. C4 Ready\n')
        data = cards.cards(self.root)
        self.assertTrue(card_activity(recent).active(now))
        self.assertFalse(cards.is_active(data['C1'], now))
        self.assertFalse(cards.is_active(data['C3'], now))
        self.assertEqual(cards.card_groups(data, 'main', lane, now), {
            'active': ['C5'], 'next': [], 'started': ['C5'], 'stale': [],
            'waiting': ['C1', 'C2', 'C3'], 'todo': ['C4'], 'done': [], 'cancelled': [],
        })
        before = recent.read_bytes(), sequence.read_bytes()
        for pretty in (False, True):
            report = cards.status(self.root, data, pretty=pretty, limit=1)
            self.assertIn('started:1 waiting:3 todo:1',
                          re.sub(r'\[\[id:[^]]+\]\[([^]]+)\]\]', r'\1', report))
            waiting = report.split('** waiting 3\n')[1].split('** todo')[0]
            self.assertIn('C1', waiting)
            self.assertNotIn('C2', waiting)
            self.assertIn('2 more; increase --limit', waiting)
            if pretty:
                self.assertIn(f'[[file:{recent}][C1]]', waiting)
        cli = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root)]
        def run(*args):
            return subprocess.run(cli + list(args), capture_output=True, text=True, check=True).stdout
        listing = run('list')
        self.assertIn('** waiting 3\n- C1 Work\n- C2 Work\n- C3 Work', listing)
        for state in ('active', 'started', 'stale', 'todo'):
            filtered = run('list', '--state', state)
            if state == 'stale':
                self.assertNotIn('** stale ', filtered)
                continue
            report = filtered.split(f'** {state} ')[1].split('\n** ', 1)[0]
            for cid in ('C1', 'C2', 'C3'):
                self.assertNotIn(cid, report)
        report = run('list', '--state', 'waiting', '--limit', '1')
        self.assertIn('cards:3', report)
        self.assertIn('** waiting 3\n- C1 Work\n- ... (2 more; increase --limit)', report)
        self.assertEqual((recent.read_bytes(), sequence.read_bytes()), before)

    def test_empty_report_lane_selection_and_read_only_queries(self):
        self.make('C1', evidence=self.log(self.now))
        self.lane('other')
        path = self.make('C2', lane='other')
        before = path.read_bytes()
        data = cards.cards(self.root)
        self.assertEqual(cards.stale_report(self.root, data, 'main', False, 20, self.now), '* main :: stale:0')
        self.assertIn('* other :: stale:1', cards.stale_report(self.root, data, None, False, 20, self.now))
        self.assertEqual(path.read_bytes(), before)

    def test_status_shares_list_sections_omits_done_and_links_empty_sequence(self):
        self.make('C1', evidence=self.log(datetime.now() - timedelta(days=3)))
        self.make('C2', evidence=self.log(datetime.now()))
        self.make('C3', state='TODO')
        self.make('C4', state='DONE')
        cli = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root)]
        def run(command):
            return subprocess.run(cli + [command], capture_output=True, text=True, check=True).stdout
        listing, status = run('list'), run('status')
        self.assertIn('** done 1\n- C4 Work', listing)
        self.assertNotIn('done', status)
        self.assertNotIn('C4', status)
        started = '** started 2\n*** active 1\n- C2 Work\n*** stale 1\n- C1 Work'
        for report in (listing, status):
            self.assertIn(started, report)
            self.assertIn('** todo 1\n- C3 Work', report)
            self.assertNotIn('** waiting ', report)
            for cid in ('C1', 'C2', 'C3'):
                self.assertEqual(report.count(f'- {cid} Work'), 1)
        sequence = self.root / 'notes/main/sequence.org'
        self.assertIn(f'** sequenced 0 :: [[file:{sequence}][sequence.org]]', status)
        self.assertNotIn('/C1/index.org', status)
        sequence.unlink()
        self.assertNotIn('** sequenced ', run('status'))

    def test_started_precedes_sequence_context_in_lane_views(self):
        self.make('C1', evidence=self.log(datetime.now()))
        self.make('C2', state='TODO')
        lane = self.root / 'notes/main'
        sequence = lane / 'sequence.org'
        sequence.write_text(sequence.read_text() + '\nUseful planning context.\n')
        cli = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root)]
        for scheduled in (False, True):
            if scheduled:
                entry = lane / 'index.org'
                entry.write_text('* COMMENT meta\n:PROPERTIES:\n:SCHEDULING_SCHEMA: 1\n:END:\n' + entry.read_text())
            for command in ('list', 'next', 'status'):
                report = subprocess.run(cli + [command, '--print'], capture_output=True,
                                        text=True, check=True).stdout
                context = '** Context ::' if scheduled else '** sequenced '
                self.assertLess(report.index('** started 1'), report.index(context))
                self.assertLess(report.index('*** active 1'), report.index(context))
                self.assertLess(report.index(context), report.index('** todo 1'))
                self.assertEqual(report.count('- C1 Work'), 1)
            for pretty in (False, True):
                report = cards.status(self.root, cards.cards(self.root), pretty=pretty)
                self.assertLess(report.index('*** active 1'), report.index(context))

    def test_active_requires_started_even_with_recent_work_or_open_clock(self):
        import json
        now = datetime.now()
        recent = self.log(now - timedelta(hours=1))
        clock = '\n:CLOCK:\nCLOCK: [2026-01-01 Thu 12:00]\n:END:\n'
        self.make('C1', state='TODO', evidence=recent)
        self.make('C2', state='TODO', evidence=clock)
        self.make('C3', evidence=recent)
        self.make('C4', evidence=clock)
        self.make('C5', evidence=self.log(now - timedelta(days=3)))
        self.make('C6', state='WAITING', evidence=recent)
        self.make('C7', state='DONE', evidence=recent)
        data = cards.cards(self.root)
        self.assertTrue(card_activity(Path(data['C1']['path'])).active(now))
        self.assertTrue(card_activity(Path(data['C2']['path'])).active(now))
        groups = cards.card_groups(data, 'main', self.root / 'notes/main', now)
        self.assertEqual(groups['active'], ['C3', 'C4'])
        self.assertEqual(groups['started'], ['C3', 'C4', 'C5'])
        self.assertEqual(groups['stale'], ['C5'])
        self.assertEqual(groups['todo'], ['C1', 'C2'])
        cli = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root)]
        def run(*args):
            return subprocess.run(cli + list(args), capture_output=True, text=True, check=True).stdout
        for command in ('status', 'next', 'list'):
            report = run(command)
            self.assertIn('** started 3\n*** active 2\n- C3 Work\n- C4 Work\n*** stale 1\n- C5 Work', report)
            for cid in ('C3', 'C4', 'C5'):
                self.assertEqual(report.count(f'- {cid} Work'), 1)
        for pretty in (False, True):
            report = cards.status(self.root, data, pretty=pretty)
            self.assertIn('started:3 waiting:1 todo:2',
                          re.sub(r'\[\[id:[^]]+\]\[([^]]+)\]\]', r'\1', report))
        filtered = run('list', '--state', 'active')
        self.assertIn('cards:2', filtered)
        for cid in ('C1', 'C2', 'C5', 'C6', 'C7'):
            self.assertNotIn(cid, filtered)
        for cid in ('C1', 'C2', 'C5', 'C6', 'C7'):
            self.assertFalse(json.loads(run('show-brief', cid, '--json'))['active'])
            self.assertIn('| inactive', run('route', cid))
        for cid in ('C3', 'C4'):
            self.assertTrue(json.loads(run('show-brief', cid, '--json'))['active'])

    def test_todo_ui_and_mutations_keep_legacy_storage_and_next_alias(self):
        import json
        path = self.make('C1', state='STARTED')
        self.make('C2', state='WAITING')
        cli = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root)]
        def run(*args):
            return subprocess.run(cli + list(args), capture_output=True, text=True, check=True).stdout
        for state in ('todo', 'TODO'):
            run('set', '1', 'started', '--session-id', 'fixture', '--agent', 'test')
            result = run('set', '1', state, '--session-id', 'fixture', '--agent', 'test')
            self.assertIn('C1 → todo', result)
            self.assertEqual(cards.card(path)['todo'], 'TODO')
            self.assertTrue((self.root / 'notes/main/next/C1').is_symlink())
            self.assertFalse((self.root / 'notes/main/active/C1').exists())
            self.assertFalse((self.root / 'notes/main/todo').exists())
            self.assertIn('** todo 1\n- C1 Work', run('list', '--state', state))
        for command in ('status', 'next', 'list'):
            report = run(command)
            self.assertIn('** todo 1\n- C1 Work', report)
            self.assertNotIn('** next', report)
            if command != 'list':
                self.assertNotIn(' next:0', report)
        self.assertEqual(run('status'), run('next'))
        self.assertIn('| todo |', run('route', '1'))
        self.assertIn('| waiting |', run('route', '2'))
        self.assertIn('| todo |', run('show-brief', '1'))
        self.assertEqual(json.loads(run('show-brief', '1', '--json'))['state'], 'todo')
        self.assertIn('1 todo, 1 waiting', run('check'))
        result = run('set', '1', 'NEXT', '--session-id', 'fixture', '--agent', 'test')
        self.assertIn('C1 → next', result)
        self.assertEqual(cards.card(path)['todo'], 'NEXT')
        self.assertIn('** next 1\n- C1 Work', run('list', '--state', 'next'))
        self.assertIn('| next |', run('show-brief', '1'))
        self.assertEqual(json.loads(run('show-brief', '1', '--json'))['state'], 'next')
        self.assertNotIn('** todo ', run('list', '--state', 'todo'))

    def test_cli_filters_and_started_command(self):
        old = datetime.now() - timedelta(days=3)
        self.make('C1', evidence=self.log(old))
        self.make('C2', evidence=self.log(datetime.now()))
        self.make('C3', state='TODO')
        cli = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root)]
        def run(*args):
            return subprocess.run(cli + list(args), capture_output=True, text=True, check=True).stdout
        self.assertIn('C1', run('stale'))
        self.assertNotIn('C2', run('stale'))
        self.assertIn('C1', run('list', '--state', 'started'))
        self.assertNotIn('C1', run('list', '--state', 'active'))
        self.assertIn('C2', run('list', '--state', 'active'))
        listing = run('list')
        self.assertIn('** started 2\n*** active 1\n- C2 Work\n*** stale 1\n- C1 Work', listing)
        self.assertIn('** started 2\n*** active 1\n- C2 Work\n*** stale 1\n- C1 Work', run('list', '--state', 'started'))
        self.assertIn('** stale 1\n- C1 Work', run('list', '--state', 'stale'))
        self.assertNotIn('C2', run('list', '--state', 'stale'))
        self.assertIn('** stale 1\n- C1 Work', run('list', '--state', 'stale', '--limit', '1'))
        self.make('C4', evidence=self.log(old))
        limited = run('list', '--state', 'stale', '--limit', '1')
        self.assertIn('** stale 2\n- C1 Work', limited)
        self.assertIn('1 more; increase --limit', limited)
        self.assertNotIn('C4', limited)
        self.assertIn('| started | inactive', run('route', '1'))
        # Run the actual transition through native editing with fixture provenance.
        data = cards.cards(self.root)
        args = SimpleNamespace(command='set', root=self.root, lane='main', card_id='C3',
                               state='started', agent='test', session_id='test', note=None,
                               verbose=False)
        with patch('agent_context.apply'), patch.object(cards.sys, 'stdout', io.StringIO()):
            cards.dispatch(args)
        self.assertEqual(cards.card(self.root / 'notes/C3/index.org')['todo'], 'STARTED')
        self.assertEqual(cards.links(self.root / 'notes/main')['C3'], 'active')

    def test_next_is_status_alias_for_plain_rich_limits_and_multiple_lanes(self):
        self.make('C1', evidence=self.log(datetime.now()))
        for number in range(2, 9):
            self.make(f'C{number}', state='TODO')
        sequence = self.root / 'notes/main/sequence.org'
        sequence.write_text(sequence.read_text() + ''.join(f'\n- C{number} — Work' for number in range(2, 9)) + '\n')
        self.lane('other')
        self.make('C20', lane='other')
        viewer = self.root / 'bin/ov'
        viewer.parent.mkdir()
        viewer.write_text('#!/usr/bin/env python3\nimport json,sys\nprint(json.dumps([sys.argv[1:],sys.stdin.read()]))\n')
        viewer.chmod(0o755)
        env = {**os.environ, 'PATH': str(viewer.parent) + os.pathsep + os.environ['PATH']}
        cli = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root)]
        for global_flags in ([], ['--lane', 'main']):
            for flags in ([], ['--plain'], ['--limit', '2'], ['--pretty'], ['--pretty', '--limit', '2']):
                with self.subTest(lane=global_flags, flags=flags):
                    outputs = [subprocess.run(cli + global_flags + [command] + flags, env=env,
                                              capture_output=True, text=True, check=True).stdout
                               for command in ('status', 'next')]
                    self.assertEqual(*outputs)
                    if not flags:
                        section = outputs[0].split('** sequenced 7 ::', 1)[1].split('** started', 1)[0]
                        self.assertIn('5. C6', section)
                        self.assertNotIn('6. C7', section)
