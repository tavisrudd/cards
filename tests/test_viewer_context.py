"""Optional acceptance checks against the installed viewer's producer contract."""
import fcntl
import os
from pathlib import Path
import pty
import select
import shutil
import subprocess
import struct
import sys
import tempfile
import termios
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards


@unittest.skipUnless(os.environ.get('C_TEST_OV'), 'set C_TEST_OV=ov for real viewer checks')
class ViewerContextTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='c148-acceptance-')
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / 'AGENTS.md').write_text('Test project\n')
        lane = self.root / 'notes/main'
        (lane / 'active').mkdir(parents=True)
        (lane / 'next').mkdir()
        (lane / 'index.org').write_text('* Main\n')
        (lane / 'sequence.org').write_text('* Sequence\n')
        self.path = cards.create_card(self.root, 'main', 'C1', 'Original card', 'test', 'test', 'test')
        self.query = ('#+BEGIN: ov-query :scope file :entries files '
                      ':query "(= CARD_ID $CARD_ID)" :format table '
                      ':columns "@title,CARD_ID"\nstale rows\n#+END:\n')
        self.path.write_text(self.path.read_text() + self.query)
        self.viewer = shutil.which(os.environ['C_TEST_OV'])
        self.assertIsNotNone(self.viewer)
        self.env = dict(os.environ, PATH=str(Path(self.viewer).parent) + os.pathsep + os.environ['PATH'], TERM='xterm-256color')
        cli = os.environ.get('C_TEST_CLI')
        self.cli = [cli] if cli else [sys.executable, str(Path(cards.__file__))]
        self.cli += ['--root', str(self.root)]

    def run_cli(self, *arguments):
        return subprocess.run(self.cli + list(arguments), env=self.env,
                              capture_output=True, text=True, timeout=20)

    def test_rewritten_brief_and_full_query_hidden_metadata(self):
        before = self.path.read_bytes()
        for arguments in (('show-brief', '1', '--pretty', '--no-links'),
                          ('show-full', '1', '--pretty')):
            with self.subTest(arguments=arguments):
                result = self.run_cli(*arguments)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn('Original card', result.stdout)
                self.assertIn('C1', result.stdout)
                self.assertNotIn('stale rows', result.stdout)
                self.assertNotIn(':CARD_ID:', result.stdout)
        plain = self.run_cli('show-brief', '1', '--print')
        self.assertEqual(plain.returncode, 0, plain.stderr)
        self.assertIn('stale rows', plain.stdout)
        self.assertEqual(self.path.read_bytes(), before)

    def test_expanded_foreign_query_and_batch_refuse_ambiguous_context(self):
        report = self.path.parent / 'report--query.org'
        report.write_text('* Query\n' + self.query)
        self.path.write_text(self.path.read_text().replace('* Context\n',
                             '* Context\n[[file:report--query.org][Report]]\n') + '\n' * 60)
        result = self.run_cli('show-brief', '1', '--pretty', '--tokens', '5000')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('original-document context', result.stderr)
        result = self.run_cli('show-brief', '1', '--pretty', '--no-links')
        self.assertEqual(result.returncode, 0, result.stderr)
        cards.create_card(self.root, 'main', 'C2', 'Other card', 'test', 'test', 'test')
        result = self.run_cli('show-full', '1', '2', '--pretty')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('original-document context', result.stderr)

    def test_missing_original_is_rejected_and_sidecar_cleaned(self):
        sidecar = None
        with cards.viewer_source_context({(self.root / 'missing.org', None)}) as arguments:
            sidecar = Path(arguments[-1])
            result = subprocess.run([self.viewer, '-', '--print', '--plain', *arguments],
                                    input=self.query, capture_output=True, text=True, timeout=20)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('Source context', result.stderr)
        self.assertFalse(sidecar.parent.exists())

    def test_mixed_literal_query_examples_need_no_context(self):
        self.path.write_text(self.path.read_text().replace(self.query,
                             '#+begin_example\n' + self.query + '#+end_example\n'))
        cards.create_card(self.root, 'main', 'C2', 'Other card', 'test', 'test', 'test')
        result = self.run_cli('show-full', '1', '2', '--pretty')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('stale rows', result.stdout)

    def test_real_terminal_brief_query(self):
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 100, 0, 0))
        process = subprocess.Popen(self.cli + ['show-brief', '1', '--no-links'],
                                   stdin=slave, stdout=slave, stderr=slave, env=self.env,
                                   start_new_session=True,
                                   preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
        output = bytearray()
        try:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                if select.select([master], [], [], 0.1)[0]:
                    output.extend(os.read(master, 65536))
                if b'CARD_ID' in output and b'Original card' in output:
                    break
                if process.poll() is not None:
                    break
            self.assertIn(b'CARD_ID', output, output.decode(errors='replace'))
            self.assertNotIn(b'stale rows', output)
            self.assertNotIn(b'require an original-document context', output)
            os.write(master, b'q')
            self.assertEqual(process.wait(timeout=10), 0)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()

    def test_group_member_query_uses_original_card_context(self):
        subprocess.run(['git', '-C', str(self.root), 'init', '-q'], check=True)
        member = cards.create_card(self.root, 'main', 'C2', 'Member task', 'test', 'test', 'test')
        member.write_text(member.read_text().replace(':LANE:', ':GROUPS: C1\n:CARD_PRIORITY: A\n:LANE:', 1))
        query = ('#+BEGIN: ov-query :scope project :entries files '
                 ':query "(contains GROUPS $CARD_ID)" :format table '
                 ':columns "@title,CARD_ID,TODO_STATE"\nstale rows\n#+END:\n')
        self.path.write_text(self.path.read_text().replace(self.query, query))
        before = {path: path.read_bytes() for path in (self.path, member)}
        for arguments in (('show-brief', '1', '--pretty', '--no-links'), ('show-full', '1', '--pretty')):
            result = self.run_cli(*arguments)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('Member task', result.stdout)
            self.assertIn('C2', result.stdout)
            self.assertNotIn('stale rows', result.stdout)
        self.test_real_terminal_brief_query()
        self.assertEqual({path: path.read_bytes() for path in before}, before)
