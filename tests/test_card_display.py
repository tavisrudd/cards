"""Home paths are formatted only at c's stdout/stderr/viewer boundary."""
import io
import json
from pathlib import Path
import sys
import unittest
from contextlib import redirect_stdout, redirect_stderr
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards
from card_display import display_text, display_streams
import card_coordination as coord


class DisplayTests(unittest.TestCase):
    def setUp(self):
        from test_coordination import CoordinationTests
        self.fixture = CoordinationTests('runTest')
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.root = self.fixture.root
        self.home = self.root.parent

    def run_entry(self, *args):
        output, errors = io.StringIO(), io.StringIO()
        with patch.object(sys, 'argv', ['c', '--root', str(self.root), '--plain', *args]), \
             patch('card_display.Path.home', return_value=self.home), \
             redirect_stdout(output), redirect_stderr(errors):
            try:
                cards.cli_entry()
            except SystemExit as exc:
                return exc.code, output.getvalue(), errors.getvalue()
        return 0, output.getvalue(), errors.getvalue()

    def test_path_json_routing_and_errors_use_tilde_without_changing_storage(self):
        self.fixture.assign()
        before = coord.snapshot(self.root)
        code, output, errors = self.run_entry('path', '1')
        self.assertEqual(code, 0, errors)
        self.assertEqual(output.strip(), '~/primary/notes/C1/index.org')
        code, output, errors = self.run_entry('show-brief', '1', '--json')
        self.assertEqual(code, 0, errors)
        self.assertEqual(json.loads(output)['path'], '~/primary/notes/C1/index.org')
        code, output, errors = self.run_entry('worktree', 'list')
        self.assertEqual(code, 0, errors)
        self.assertEqual(json.loads(output)['owners']['C1']['worktree'], '~/task')
        code, output, errors = self.run_entry('go', '1')
        self.assertEqual(code, 0, errors)
        self.assertIn('at ~/task', output)
        self.assertNotIn(str(self.home), output)
        code, _, errors = self.run_entry('stamp', str(self.root / 'notes/C1/missing.org'))
        self.assertEqual(code, 1)
        self.assertIn('~/primary/notes/C1/missing.org', errors)
        self.assertNotIn(str(self.home), errors)
        self.assertEqual(coord.snapshot(self.root), before)
        self.assertEqual(cards.card(self.root / 'notes/C1/index.org')['path'],
                         str(self.root / 'notes/C1/index.org'))

    def test_rich_view_input_shortens_links_and_keeps_operational_cwd(self):
        from types import SimpleNamespace
        args = SimpleNamespace(command='list', pretty=True, print=False, root=self.root, json=False)
        observed = {}
        def viewer(command, **kwargs):
            observed.update(command=command, **kwargs)
            return SimpleNamespace(returncode=0, stdout='')
        from card_locations import project, using
        with using(project(self.root)), patch('card_display.Path.home', return_value=self.home), \
             patch.object(cards, 'viewer_binary', return_value='ov'), \
             patch.object(cards.subprocess, 'run', side_effect=viewer):
            cards.output_for(args, lambda: print(f'[[file:{self.root}/notes/C1/index.org][C1]]'))
        self.assertIn('[[file:~/primary/notes/C1/index.org][C1]]', observed['input'])
        self.assertEqual(observed['command'][observed['command'].index('--cwd') + 1], str(self.root))

    def test_path_boundaries_and_literal_blocks_across_stream_writes(self):
        with patch('card_display.Path.home', return_value=Path('/home/test')):
            text = '/home/test /home/test/a [[file:/home/test/b]] "file-rev:abc:/home/test/c"\n'
            self.assertEqual(display_text(text), '~ ~/a [[file:~/b]] "file-rev:abc:~/c"\n')
            other = '/home/tester/a /prefix/home/test/a https://host/home/test/a\n'
            self.assertEqual(display_text(other), other)
            stream = io.StringIO()
            with redirect_stdout(stream), display_streams():
                print('#+begin_src sh')
                print('/home/test/literal')
                print('#+end_src')
                print('/home/test/visible')
            self.assertEqual(stream.getvalue(), '#+begin_src sh\n/home/test/literal\n#+end_src\n~/visible\n')
