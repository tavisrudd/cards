"""Native Org workflow edits preserve source structure and provenance."""
from datetime import datetime
from pathlib import Path
import os
import json
import re
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import org_edit as oe
import cards


class EditTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name) / 'document.org'
        self.args = SimpleNamespace(session_id='observed-session', agent='test-agent',
                                    turn_id='turn-2', msg_idx=3, model='test-model',
                                    effort='medium', note=None)

    def write(self, text):
        self.path.write_text(text)

    def test_stamp_preserves_properties_planning_blocks_and_is_idempotent(self):
        original = ('#+title: Example\n* TODO Existing\nSCHEDULED: <2026-10-01 Thu>\n'
                    ':PROPERTIES:\n:ID: org:existing\n:ADDED: [2020-01-01 Wed]\n:CUSTOM_ID: public\n:END:\n'
                    '#+begin_src org\n* Literal heading\n:PROPERTIES:\n:ID: literal\n:END:\n#+end_src\n'
                    '** New\nBody\n* Partial\n:PROPERTIES:\n:ID:\n:ADDED:\n:OTHER: Keep\n:END:\n')
        self.write(original)
        self.assertEqual(oe.stamp(self.path, 'org:clock'), 2)
        text = self.path.read_text()
        self.assertTrue(text.startswith(original.split('** New')[0]))
        doc = oe.Document(text)
        for entry in doc.entries()[1:]:
            props = doc.properties(entry)
            self.assertEqual(uuid.UUID(props['ID'][4:]).version, 7)
            self.assertEqual(props['CLOCK-WHEN-ADDED'], 'org:clock')
            self.assertRegex(props['ADDED'], r'^\[\d{4}-\d{2}-\d{2} \w{3} \d{2}:\d{2}\]$')
        self.assertEqual(doc.properties(doc.entries()[2])['OTHER'], 'Keep')
        before = self.path.stat().st_mtime_ns
        self.assertEqual(oe.stamp(self.path), 0)
        self.assertEqual(self.path.read_text(), text)
        self.assertEqual(self.path.stat().st_mtime_ns, before)
        self.assertEqual(len(cards.heading_ids(self.path)), 3)

    def test_missing_added_does_not_change_existing_id(self):
        self.write('* Entry\n:PROPERTIES:\n:ID: org:kept\n:END:\n')
        oe.stamp(self.path)
        self.assertEqual(oe.Document(self.path.read_text()).properties(oe.Document(self.path.read_text()).entries()[0])['ID'], 'org:kept')

    def task(self):
        self.write('#+TODO: TODO(t) STARTED(s!) WAITING(w@/!) | DONE(d!) CANCELLED(c@)\n'
                   '* TODO [#B] Work :tag:\n:PROPERTIES:\n:ID: org:task\n:ADDED: [2020-01-01 Wed]\n:END:\n'
                   ':LOGBOOK:\n- Existing evidence\n:END:\nText.\n** Child\nChild body.\n')

    def test_transition_logs_context_and_preserves_surrounding_text(self):
        self.task()
        self.args.note = 'Fixed the issue'
        oe.edit_heading(self.path, 'org:task', 'set', self.args, 'DONE')
        text = self.path.read_text()
        self.assertIn('* DONE [#B] Work :tag:\n', text)
        self.assertIn(':LOGBOOK:\n- Existing evidence\n- State "DONE"', text)
        for value in ('Fixed the issue', 'Agent: test-agent', 'Session-ID: observed-session',
                      'Turn-ID: turn-2', 'Msg-Idx: 3'):
            self.assertIn('  ' + value, text)
        self.assertNotIn('Model:', text)
        self.assertNotIn('Effort:', text)
        self.assertTrue(text.endswith('Text.\n** Child\nChild body.\n'))
        before = self.path.stat().st_mtime_ns
        oe.edit_heading(self.path, 'org:task', 'set', self.args, 'DONE')
        self.assertEqual(self.path.read_text(), text)
        self.assertEqual(self.path.stat().st_mtime_ns, before)

    def test_bad_state_provenance_repeater_or_duplicate_id_does_not_write(self):
        self.task()
        original = self.path.read_bytes()
        with self.assertRaisesRegex(ValueError, 'unknown TODO'):
            oe.edit_heading(self.path, 'org:task', 'set', self.args, 'PAUSED')
        self.args.session_id = 'bad\ncontext'
        with self.assertRaisesRegex(ValueError, 'context field'):
            oe.edit_heading(self.path, 'org:task', 'set', self.args, 'DONE')
        self.assertEqual(self.path.read_bytes(), original)
        self.args.session_id = 'observed-session'
        self.write(original.decode().replace('Text.', 'SCHEDULED: <2026-10-01 Thu +1w>'))
        repeated = self.path.read_bytes()
        with self.assertRaisesRegex(ValueError, 'repeating'):
            oe.edit_heading(self.path, 'org:task', 'set', self.args, 'DONE')
        self.assertEqual(self.path.read_bytes(), repeated)
        self.write(original.decode() + '* Duplicate\n:PROPERTIES:\n:ID: org:task\n:END:\n')
        duplicate = self.path.read_bytes()
        with self.assertRaisesRegex(ValueError, '2 destinations'):
            oe.edit_heading(self.path, 'org:task', 'set', self.args, 'DONE')
        self.assertEqual(self.path.read_bytes(), duplicate)

    def test_clock_duration_and_session_ownership(self):
        self.task()
        class Start(datetime):
            @classmethod
            def now(cls): return cls(2026, 9, 30, 10, 0)
        class End(datetime):
            @classmethod
            def now(cls): return cls(2026, 9, 30, 11, 7)
        with patch.object(oe, 'datetime', Start):
            oe.edit_heading(self.path, 'org:task', 'clock-in', self.args)
        opened = self.path.read_bytes()
        self.args.session_id = 'other-session'
        with self.assertRaisesRegex(ValueError, 'another session'):
            oe.edit_heading(self.path, 'org:task', 'clock-out', self.args)
        self.assertEqual(self.path.read_bytes(), opened)
        self.args.session_id = 'observed-session'
        with patch.object(oe, 'datetime', End):
            oe.edit_heading(self.path, 'org:task', 'clock-out', self.args)
        text = self.path.read_text()
        self.assertIn('CLOCK: [2026-09-30 Wed 10:00]--[2026-09-30 Wed 11:07] => 1:07', text)
        self.assertNotIn(':CLOCK_SESSION_ID:', text)
        self.assertIn('- Clock-in', text)
        self.assertIn('- Clock-out', text)
        self.assertEqual(text.count('Agent: test-agent'), 2)
        self.assertEqual(text.count('Session-ID: observed-session'), 2)
        self.assertNotIn('Model:', text)
        self.assertNotIn('Effort:', text)
        doc = oe.Document(text)
        self.assertIsNotNone(doc.drawer(doc.find('org:task'), 'CLOCK'))
        self.assertIsNotNone(doc.drawer(doc.find('org:task'), 'LOGBOOK'))

    def test_card_state_omits_duplicate_fields_and_preserves_old_history_and_examples(self):
        old = ('- Card state TODO → WAITING [2020-01-01 Wed 00:00]\n'
               '  Agent: old-model-low\n  Session-ID: old-session\n'
               '  Model: old-model\n  Effort: low\n')
        literal = '#+begin_example\nModel: example-model\nEffort: high\n#+end_example\n'
        self.write('* COMMENT meta\n:PROPERTIES:\n:ID: org:meta\n'
                   ':TODO_STATE: WAITING\n:END:\n:LOGBOOK:\n' + old + ':END:\n'
                   '* Context\n' + literal)
        oe.modify(self.path, lambda document: oe.transition(document, 'org:meta', 'STARTED', self.args, card=True))
        text = self.path.read_text()
        self.assertIn(old, text)
        self.assertIn(literal, text)
        event = text.split('- Card state WAITING → STARTED', 1)[1].split(':END:', 1)[0]
        for value in ('Agent: test-agent', 'Session-ID: observed-session',
                      'Turn-ID: turn-2', 'Msg-Idx: 3'):
            self.assertIn(value, event)
        self.assertNotIn('Model:', event)
        self.assertNotIn('Effort:', event)
        self.assertEqual(self.args.model, 'test-model')
        self.assertEqual(self.args.effort, 'medium')

    def test_write_error_and_concurrent_edit_preserve_file(self):
        self.task()
        original = self.path.read_bytes()
        with patch.object(oe.os, 'replace', side_effect=OSError('write failure')):
            with self.assertRaisesRegex(OSError, 'write failure'):
                oe.edit_heading(self.path, 'org:task', 'set', self.args, 'DONE')
        self.assertEqual(self.path.read_bytes(), original)
        self.assertEqual(list(self.path.parent.glob('.document.org.*')), [])
        def change(document):
            self.path.write_text('External edit\n')
            document.lines.append('Our edit\n')
        with self.assertRaisesRegex(ValueError, 'file changed'):
            oe.modify(self.path, change)
        self.assertEqual(self.path.read_text(), 'External edit\n')

    def test_crlf_and_no_final_newline(self):
        self.path.write_bytes(b'* TODO Task\r\n:PROPERTIES:\r\n:ID: org:task\r\n:ADDED: old\r\n:END:')
        oe.edit_heading(self.path, 'org:task', 'set', self.args, 'DONE')
        raw = self.path.read_bytes()
        self.assertNotIn(b'\n', raw.replace(b'\r\n', b''))
        self.assertIn(b':LOGBOOK:\r\n', raw)

    def test_native_cli_works_outside_project_without_emacs(self):
        self.write('#+TODO: TODO STARTED | DONE\n* TODO Work\n')
        script = Path(cards.__file__)
        fake_bin = self.path.parent / 'bin'
        fake_bin.mkdir()
        forbidden = fake_bin / 'emacs'
        forbidden.write_text('#!/bin/sh\nexit 99\n')
        forbidden.chmod(0o755)
        env = {**os.environ, 'PATH': str(fake_bin) + os.pathsep + os.environ['PATH']}
        base = [sys.executable, str(script)]
        subprocess.run(base + ['stamp', str(self.path)], env=env, capture_output=True, text=True, check=True)
        org_id = oe.Document(self.path.read_text()).properties(oe.Document(self.path.read_text()).entries()[0])['ID']
        run = subprocess.run(base + ['todo', str(self.path), org_id[4:], 'DONE',
                                    '--session-id', 'observed-session', '--agent', 'test-agent'],
                             env=env, capture_output=True, text=True, check=True)
        self.assertIn(org_id + ' DONE', run.stdout)
        self.assertIn('Session-ID: observed-session', self.path.read_text())

    def test_uuidgen_contract(self):
        value = '01a0f527-19c5-74d2-917b-e4a6d0b628b6'
        with patch.object(oe.subprocess, 'check_output', return_value=value + '\n') as run:
            self.assertEqual(oe.new_id(), 'org:' + value)
            run.assert_called_once_with(['uuidgen', '--time-v7'], text=True)

    def test_native_receipts_match_emacs_generated_reference(self):
        fixture = json.loads((Path(__file__).parent / 'fixtures/org-edit-reference.json').read_text())
        args = SimpleNamespace(**fixture['context'])
        class Fixed(datetime):
            @classmethod
            def now(cls): return cls(2026, 9, 30, 10, 0)
        def normalize(text):
            text = re.sub(r'\[\d{4}-\d{2}-\d{2} \w{3} \d{2}:\d{2}\]', '[TIME]', text)
            return re.sub(r'[ \t]+', ' ', text)
        for case in fixture['cases']:
            self.write(case['source'])
            for action, expected in zip(case['actions'], case['expected']):
                with self.subTest(case=case['name'], action=action):
                    with patch.object(oe, 'datetime', Fixed):
                        oe.edit_heading(self.path, 'org:task', action, args,
                                        'DONE' if action == 'set' else '', card=case['name'] == 'card')
                    self.assertEqual(normalize(self.path.read_text()), expected)
