"""Validation exit status and conditional viewer behavior."""
import io
import os
import pty
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards
from org_edit import stamp


class CheckPresentationTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / 'AGENTS.md').write_text('Guide\n')
        self.lane = self.root / 'notes/main'
        for name in ('active', 'next'):
            (self.lane / name).mkdir(parents=True)
        for name in ('index.org', 'sequence.org', 'archive-log.org'):
            path = self.lane / name
            path.write_text('* Content\n')
            stamp(path)
        self.card = cards.create_card(self.root, 'main', 'C1', 'Task', 'origin', 'test', 'session')

    def args(self, command='check', plain=False, pretty=False, limit=20):
        return SimpleNamespace(command=command, root=self.root, lane=None,
                               print=plain, pretty=pretty, limit=limit)

    def test_check_process_pass_failure_and_repair_guidance(self):
        base = [sys.executable, str(Path(cards.__file__)), '--root', str(self.root), 'check']
        result = subprocess.run(base, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('PASS', result.stdout)
        link = self.lane / 'next/C1'
        link.unlink()
        result = subprocess.run(base, text=True, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertNotIn('PASS', result.stdout)
        for text in ('FAIL', 'C1', str(link), 'create', 'rerun c check'):
            self.assertIn(text, result.stderr)

    def test_check_pass_always_bypasses_viewer(self):
        for pretty in (False, True):
            out = io.StringIO()
            with patch.object(cards.sys, 'stdout', out), \
                 patch.object(out, 'isatty', return_value=True), \
                 patch.object(cards, 'viewer_binary') as viewer:
                cards.run_command(self.args(pretty=pretty))
            self.assertIn('PASS', out.getvalue())
            viewer.assert_not_called()

    def test_check_failure_tty_viewer_and_plain_override(self):
        (self.lane / 'next/C1').unlink()
        for tty, plain, launches in ((True, False, True), (True, True, False), (False, False, False)):
            with self.subTest(tty=tty, plain=plain), \
                 patch.object(cards.sys.stdout, 'isatty', return_value=tty), \
                 patch.object(cards.sys, 'stderr', io.StringIO()) as err, \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
                 patch.object(cards.subprocess, 'run', return_value=subprocess.CompletedProcess([], 7)) as run:
                with self.assertRaises(SystemExit) as raised:
                    cards.run_command(self.args(plain=plain))
                self.assertEqual(raised.exception.code, 1)
                self.assertIn('FAIL', err.getvalue())
                self.assertEqual(run.called, launches)
                if launches:
                    self.assertIn('create', run.call_args.kwargs['input'])
                    self.assertNotIn('--pretty', run.call_args.args[0])

    def test_failure_in_real_tty_exits_one_after_viewer_exits_zero(self):
        (self.lane / 'next/C1').unlink()
        bindir = self.root / 'bin'
        bindir.mkdir()
        capture = self.root / 'diagnostic.org'
        viewer = bindir / 'ov'
        viewer.write_text('#!' + sys.executable + '\nimport sys\nfrom pathlib import Path\n'
                          + 'Path(' + repr(str(capture)) + ').write_text(sys.stdin.read())\n')
        viewer.chmod(0o755)
        master, slave = pty.openpty()
        try:
            result = subprocess.run([sys.executable, str(Path(cards.__file__)),
                '--root', str(self.root), 'check'], stdout=slave, stderr=subprocess.PIPE,
                text=True, env={**os.environ, 'PATH': str(bindir) + os.pathsep + os.environ['PATH']})
        finally:
            os.close(master)
            os.close(slave)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn('FAIL', capture.read_text())
        self.assertIn('create', capture.read_text())

    def test_missing_viewer_preserves_failure_report_and_exit_code(self):
        (self.lane / 'next/C1').unlink()
        err = io.StringIO()
        with patch.object(cards.sys.stdout, 'isatty', return_value=True), \
             patch.object(cards.sys, 'stderr', err), \
             patch.object(cards, 'viewer_binary', side_effect=ValueError('ov unavailable')):
            with self.assertRaises(SystemExit) as raised:
                cards.run_command(self.args())
        self.assertEqual(raised.exception.code, 1)
        self.assertIn('FAIL', err.getvalue())
        self.assertIn('viewer unavailable', err.getvalue())

    def test_duplicate_heading_failure_names_id_and_both_paths(self):
        path = self.lane / 'sequence.org'
        org_id = cards.heading_ids(self.lane / 'index.org')[0]
        path.write_text(path.read_text().replace(cards.heading_ids(path)[0], org_id))
        err = io.StringIO()
        with patch.object(cards.sys, 'stderr', err):
            with self.assertRaises(SystemExit) as raised:
                cards.run_command(self.args(plain=True))
        self.assertEqual(raised.exception.code, 1)
        for text in (org_id, str(path), str(self.lane / 'index.org'), 'unique ID'):
            self.assertIn(text, err.getvalue())

    def test_missing_heading_properties_suggest_stamp(self):
        self.card.write_text(self.card.read_text().replace(':ADDED:', ':OLD_ADDED:', 1))
        result = subprocess.run([sys.executable, str(Path(cards.__file__)), '--root',
                                 str(self.root), 'check'], capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn('c stamp ' + str(self.card), result.stderr)

    def test_stale_zero_bypasses_viewer_and_nonzero_uses_it(self):
        for stale, plain, limit, launches in ((False, False, 20, False),
                                             (True, False, 20, True),
                                             (True, False, 0, True),
                                             (True, True, 20, False)):
            self.card.write_text(self.card.read_text().replace(':TODO_STATE: TODO', ':TODO_STATE: STARTED'))
            if not stale:
                self.card.write_text(self.card.read_text().replace(':TODO_STATE: STARTED', ':TODO_STATE: TODO'))
            out = io.StringIO()
            with self.subTest(stale=stale, plain=plain, limit=limit), \
                 patch.object(cards.sys, 'stdout', out), \
                 patch.object(out, 'isatty', return_value=True), \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov') as viewer, \
                 patch.object(cards.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)) as run:
                cards.run_command(self.args('stale', plain=plain, pretty=True, limit=limit))
                self.assertEqual(run.called, launches)
                if not launches:
                    viewer.assert_not_called()
                    self.assertIn('stale:' + str(int(stale)), out.getvalue())
