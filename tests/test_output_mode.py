"""TTY viewers and lean text defaults are chosen before capturing output."""
from pathlib import Path
import io
import json
import os
import re
import pty
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'bin'))
import cards
import card_packet

class OutputTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory();self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)
        (self.root/'notes/lane/active').mkdir(parents=True)
        (self.root/'notes/lane/next').mkdir()
        (self.root/'notes/lane/index.org').write_text('* Lane\n')
        (self.root/'notes/lane/sequence.org').write_text('* Sequence\n')
        (self.root/'AGENTS.md').write_text('Guide\n')
        self.args=SimpleNamespace(command='status',json=False,print=False,root=self.root)

    def test_viewer_uses_path_even_with_an_old_bundled_viewer(self):
        bundled = self.root / 'old-viewer'
        bundled.mkdir()
        old_ov = bundled / 'ov'
        old_ov.write_text('#!/bin/sh\nexit 1\n')
        old_ov.chmod(0o755)
        on_path = self.root / 'bin'
        on_path.mkdir()
        current_ov = on_path / 'ov'
        current_ov.write_text('#!/bin/sh\nexit 0\n')
        current_ov.chmod(0o755)
        with patch.dict(os.environ, {'PATH': str(on_path),
                'C_ORG_PREVIEW_RUST': str(bundled / 'c-org-preview')}):
            self.assertEqual(cards.viewer_binary(), str(current_ov))
        with patch.dict(os.environ, {'PATH': str(self.root / 'missing'),
                'C_ORG_PREVIEW_RUST': str(bundled / 'c-org-preview')}):
            with self.assertRaisesRegex(ValueError, 'ov unavailable'):
                cards.viewer_binary()

    def test_tty_org_goes_to_viewer(self):
        with patch.object(cards.sys.stdout,'isatty',return_value=True), \
             patch.dict(os.environ,{'C_ORG_PREVIEW_RUST':''}), \
             patch.object(cards.shutil,'which',return_value='/bin/ov'), \
             patch.object(cards.subprocess,'run',return_value=subprocess.CompletedProcess([],0)) as run:
            cards.output_for(self.args,lambda:print('* Lane'))
        run.assert_called_once_with(['/bin/ov','-','--cwd',str(self.root),'--name','*c status*'], input='* Lane\n',text=True)

    def test_members_tty_uses_pretty_and_print_bypasses_viewer(self):
        for tty, plain in ((True, False), (True, True), (False, False)):
            args = SimpleNamespace(command='members', json=False, print=plain,
                                   pretty=False, root=self.root)
            output = io.StringIO()
            with patch.object(cards.sys, 'stdout', output), \
                 patch.object(output, 'isatty', return_value=tty), \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
                 patch.object(cards.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)) as run:
                cards.output_for(args, lambda: print('* Members'))
            if tty and not plain:
                self.assertIn('--pretty', run.call_args.args[0])
                self.assertEqual(run.call_args.args[0][run.call_args.args[0].index('--name') + 1], '')
            else:
                run.assert_not_called()
                self.assertEqual(output.getvalue(), '* Members\n')

    def test_pretty_trims_empty_banner_padding_and_preserves_body_spacing(self):
        for tty in (False, True):
            args = SimpleNamespace(command='members', json=False, print=False,
                                   pretty=True, root=self.root)
            output = io.StringIO()
            rendered = '\x1b[2m\x1b[0m\n\n● Members\n\n  – C1\n'
            with patch.object(cards.sys, 'stdout', output), \
                 patch.object(output, 'isatty', return_value=tty), \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
                 patch.object(cards.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, stdout=rendered)) as run:
                cards.output_for(args, lambda: print('* Members'))
            self.assertEqual(output.getvalue(), '● Members\n\n  – C1\n')
            self.assertEqual(run.call_args.kwargs['stdout'], subprocess.PIPE)
            if tty:
                self.assertEqual(run.call_args.kwargs['env']['CLICOLOR_FORCE'], '1')

    def test_short_receipts_print_on_tty_without_resolving_viewer(self):
        commands = ('set', 'new', 'allocate', 'clock-in', 'clock-out', 'todo',
                    'stamp', 'worktree', 'repair', 'route', 'migrate-scheduling',
                    'priority', 'deps', 'groups')
        for command in commands:
            for pretty in (False, True):
                with self.subTest(command=command, pretty=pretty):
                    args = SimpleNamespace(command=command, print=False, pretty=pretty,
                                           value='A', action='add', apply=True, recover=False)
                    output = io.StringIO()
                    with patch.object(cards.sys, 'stdout', output), \
                         patch.object(output, 'isatty', return_value=True), \
                         patch.object(cards, 'viewer_binary', side_effect=AssertionError('viewer invoked')):
                        cards.output_for(args, lambda: print('- Receipt'))
                    self.assertEqual(output.getvalue(), '- Receipt\n')
                    self.assertFalse(args.pretty_output)

    def test_plain_json_and_scalar_bypass_viewer(self):
        for command,plain,json_output in [('status',True,False),('show-brief',False,True),('path',False,False),('agent',False,False),('groups',False,False)]:
            self.args.command=command;self.args.print=plain;self.args.json=json_output
            output=io.StringIO()
            with patch.object(cards.sys,'stdout',output),patch.object(output,'isatty',return_value=True),patch.object(cards.subprocess,'run') as run:
                cards.output_for(self.args,lambda:print('direct'))
                self.assertEqual(output.getvalue(),'direct\n')
                run.assert_not_called()

    def test_lanes_always_prints_even_on_tty_or_with_pretty(self):
        for tty in (False, True):
            for pretty in (False, True):
                with self.subTest(tty=tty, pretty=pretty):
                    self.args.command = 'lanes'
                    self.args.pretty = pretty
                    output = io.StringIO()
                    with patch.object(cards.sys, 'stdout', output), \
                         patch.object(output, 'isatty', return_value=tty), \
                         patch.object(cards, 'viewer_binary', side_effect=AssertionError('viewer invoked')):
                        cards.output_for(self.args, lambda: cards.dispatch(self.args))
                    self.assertEqual(output.getvalue(), '* lane :: active:0 next:0 started:0 stale:0 waiting:0 todo:0 done:0 cancelled:0 sequenced:0\n')
                    self.assertFalse(self.args.pretty_output)

    def test_pretty_listings_link_card_files_and_plain_listings_do_not(self):
        cards.create_card(self.root, 'lane', 'C1', 'Task', 'origin', 'test', 'session')
        (self.root/'notes/lane/sequence.org').write_text('* Sequence\n- [[id:metadata][C1]] — Task (after C9).\n')
        for command in ('status', 'list', 'next'):
            args = SimpleNamespace(command=command, json=False, print=False, pretty=True,
                                   root=self.root, lane=None, state='all', limit=2000)
            output = io.StringIO()
            with patch.object(cards.sys, 'stdout', output), \
                 patch.dict(os.environ, {'C_ORG_PREVIEW_RUST': ''}), \
                 patch.object(cards.shutil, 'which', return_value='/bin/ov'), \
                 patch.object(card_packet, 'file_revision', return_value='abc1234'), \
                 patch.object(cards.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)) as run:
                cards.output_for(args, lambda: cards.dispatch(args))
                self.assertIn('--pretty', run.call_args.args[0])
                command_line = run.call_args.args[0]
                self.assertEqual(command_line[command_line.index('--name') + 1], '')
                rendered = run.call_args.kwargs['input']
                self.assertIn(f'[[file:{self.root}/notes/C1/index.org][C1]]', rendered)
                self.assertNotIn('[[id:metadata][C1]]', rendered)
                targets = re.findall(r'\[\[id:([^]]+)\]\[(?:todo|sequenced):\d+\]\]', rendered)
                self.assertEqual(len(targets), 2)
                self.assertEqual(len(targets), len(set(targets)))
                for target in targets:
                    self.assertEqual(rendered.count(':ID: ' + target + '\n'), 1)
                self.assertNotIn('active:0', rendered.splitlines()[0])
                self.assertNotIn('** active 0', rendered)
                self.assertIn(f'[[file:{self.root}/notes/lane/sequence.org][sequence.org]]', rendered)
                self.assertNotIn('file-rev:abc1234:notes/lane/sequence.org', rendered)
                if command == 'status' or command == 'list' and args.state == 'all':
                    self.assertLess(rendered.index('** sequenced '), rendered.index('** todo '))
            args.pretty = False
            args.print = True
            output = io.StringIO()
            with patch.object(cards.sys, 'stdout', output):
                cards.output_for(args, lambda: cards.dispatch(args))
            self.assertIn('C1', output.getvalue())
            self.assertIn('[[id:metadata][C1]]', output.getvalue())
            self.assertNotIn(':PROPERTIES:', output.getvalue())
            self.assertIn('[[id:metadata][C1]]', output.getvalue())
            self.assertNotIn(f'[[file:{self.root}/notes/C1/index.org]', output.getvalue())
            if command in ('list', 'next'):
                self.assertIn('1. [[id:metadata][C1]] — Task (after C9).', output.getvalue())

    def test_sequence_list_preserves_notes_outside_card_limits_and_state_filter(self):
        cards.create_card(self.root, 'lane', 'C1', 'Task', 'origin', 'test', 'session')
        cards.create_card(self.root, 'lane', 'C2', 'Second', 'origin', 'test', 'session')
        path = self.root / 'notes/lane/sequence.org'
        path.write_text('* Sequence\n- C2 — First sequenced.\n- C1 — Authored title (after C9).\n')
        for command in ('list',):
            args = SimpleNamespace(command=command, root=self.root, lane=None,
                                   state='done', limit=0, pretty_output=False)
            output = io.StringIO()
            with patch.object(cards.sys, 'stdout', output):
                cards.dispatch(args)
        self.assertIn(f'** sequenced 2 :: [[file:{path}][sequence.org]]\n*** Sequence\n1. C2 — First sequenced.\n2. C1 — Authored title (after C9).', output.getvalue())
        with patch.object(card_packet, 'file_revision', return_value=None):
            view = cards.sequence_view(self.root, path.parent, cards.cards(self.root), True)
            self.assertIn(f'** sequenced 2 :: [[file:{path}][sequence.org]]', view)
            self.assertIn(f'[[file:{self.root}/notes/C1/index.org][C1]]', view)
        path.unlink()
        self.assertEqual(cards.sequence_view(self.root, path.parent, {}, True), '')

    def test_print_lane_views_preserve_non_card_sequence_links(self):
        cards.create_card(self.root, 'lane', 'C1', 'Task', 'origin', 'test', 'session')
        path = self.root / 'notes/lane/sequence.org'
        links = ('[[file:../C1/report.org::#anchor][Report evidence]]',
                 '[[file-rev:abc1234:../../docs/context.org][Pinned context]]',
                 '[[id:finding][Finding]]', '[[https://example.com][Reference]]')
        literal = '#+begin_example\n[[file:../C1/index.org][C1]]\n#+end_example'
        text = '* Sequence\n' + '\n'.join(links) + '\n- [[file:../C1/index.org][C1]] — Task.\n' + literal + '\n'
        path.write_text(text)
        for command in ('status', 'next', 'list'):
            args = SimpleNamespace(command=command, root=self.root, lane=None,
                                   state='all', limit=5, print=True, pretty=False, json=False)
            output = io.StringIO()
            with patch.object(cards.sys, 'stdout', output), \
                 patch.object(cards, 'viewer_binary', side_effect=AssertionError('viewer invoked')):
                cards.output_for(args, lambda: cards.dispatch(args))
            rendered = output.getvalue()
            for link in links:
                self.assertIn(link, rendered)
            self.assertIn(f'[[file:{path}][sequence.org]]', rendered)
            self.assertIn('1. C1 — Task.', rendered)
            self.assertIn(literal, rendered)
        self.assertEqual(path.read_text(), text)

    def test_list_sequenced_filter_keeps_complete_outline_and_excludes_other_cards(self):
        from click.testing import CliRunner
        from cards_cli import build_cli
        for cid in ('C1', 'C2', 'C3'):
            cards.create_card(self.root, 'lane', cid, cid + ' task', 'origin', 'test', 'session')
        path = self.root / 'notes/lane/sequence.org'
        text = '* Priority\nUseful context [[file:guide.org][Guide]].\n** Group\n- C2 — First.\n- C1 — Second.\n*** Detail\nAcceptance notes.\n'
        path.write_text(text)
        for pretty in (False, True):
            def render(args):
                args.pretty_output = pretty
                cards.dispatch(args)
            result = CliRunner().invoke(build_cli(render), ['--root', str(self.root), 'list', '--state', 'SEQUENCED', '--limit', '0'])
            self.assertEqual(result.exit_code, 0, str(result.exception))
            self.assertIn('cards:2', result.output)
            self.assertIn('** sequenced 2 ::', result.output)
            self.assertIn('*** Priority', result.output)
            self.assertIn('**** Group', result.output)
            self.assertIn('***** Detail\nAcceptance notes.', result.output)
            self.assertLess(result.output.index('C2'), result.output.index('C1'))
            self.assertNotIn('C3', result.output)
            for label in ('active', 'started', 'stale', 'waiting', 'todo', 'done'):
                self.assertNotIn('** ' + label + ' ', result.output)
            if pretty:
                self.assertIn('[sequenced:2]]', result.output)
                self.assertIn(':ID: ', result.output)
            else:
                self.assertIn('[[file:guide.org][Guide]]', result.output)
        self.assertEqual(path.read_text(), text)
        path.write_text('* Priority\nContext without cards.\n')
        result = CliRunner().invoke(build_cli(cards.run_command), ['--root', str(self.root), 'list', '--state', 'sequenced', '--print'])
        self.assertEqual(result.exit_code, 0, str(result.exception))
        self.assertIn('cards:0', result.output)
        self.assertIn('Context without cards.', result.output)

    def test_non_tty_bypasses_viewer(self):
        output=io.StringIO()
        with patch.object(cards.sys,'stdout',output),patch.object(cards.subprocess,'run') as run:
            cards.output_for(self.args,lambda:print('* Lane'))
            self.assertEqual(output.getvalue(),'* Lane\n');run.assert_not_called()

    def test_tty_defaults_and_plain_flag_positions(self):
        cli=Path(cards.__file__)
        # Capture dispatch options without creating thousands of stamped cards.
        code='''import sys,json
sys.path.insert(0,sys.argv.pop(1))
import cards
cards.dispatch=lambda args: print(json.dumps({'limit':getattr(args,'limit',None),'print':args.print}))
cards.main()
'''
        fake=self.root/'bin';fake.mkdir()
        viewer=fake/'ov'
        capture=self.root/'viewed.json'
        viewer.write_text('#!/usr/bin/env python3\nimport os,sys\nfrom pathlib import Path\nPath(os.environ["CAPTURE"]).write_text(sys.stdin.read())\n')
        viewer.chmod(0o755)
        env={**os.environ,'PATH':str(fake)+os.pathsep+os.environ['PATH'],'CAPTURE':str(capture),'C_ORG_PREVIEW_RUST':''}
        base=[sys.executable,'-c',code,str(cli.parent),'--root',str(self.root)]
        cases = []
        for command, plain_limit in (('list', 20), ('status', 5), ('next', 5), ('stale', 20)):
            rich_limit = 5 if command in ('status', 'next') else 2000
            cases.extend([([command], rich_limit), ([command, '--limit', '7'], 7),
                          ([command, '--pretty'], rich_limit), (['--pretty', command], rich_limit),
                          (['--plain', command], plain_limit), ([command, '--print'], plain_limit)])
        cases.extend([([], 2000), (['--limit', '7'], 7), (['--plain'], 20)])
        for flags,expected in cases:
            master,slave=pty.openpty()
            try:
                run=subprocess.run(base+flags,env=env,stdin=subprocess.DEVNULL,stdout=slave,stderr=subprocess.PIPE,text=True,timeout=10)
                self.assertEqual(run.returncode,0,run.stderr)
                if '--plain' not in flags and '--print' not in flags:
                    data=json.loads(capture.read_text())
                else:
                    data=json.loads(os.read(master,4096).decode())
                self.assertEqual(data['limit'],expected)
            finally:
                os.close(master);os.close(slave)
        run=subprocess.run(base+['list'],env=env,capture_output=True,text=True,check=True)
        self.assertEqual(json.loads(run.stdout)['limit'],20)
        for command, plain_limit in (('list', 20), ('status', 5), ('next', 5), ('stale', 20)):
            for flags, expected in (([command], plain_limit),
                                    ([command, '--pretty'], 5 if command in ('status', 'next') else 2000),
                                    ([command, '--limit', '7'], 7)):
                run=subprocess.run(base+flags,env=env,capture_output=True,text=True,check=True)
                data = json.loads(capture.read_text() if '--pretty' in flags else run.stdout)
                self.assertEqual(data['limit'], expected)

    def test_removed_commands_and_new_show_commands(self):
        cli = Path(cards.__file__)
        for command in ('org', 'find', 'f', 'show', 'brief'):
            run = subprocess.run([sys.executable, str(cli), command], capture_output=True, text=True)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn('No such command', run.stderr)
        for command in ('show-brief', 'show-full', 'stamp', 'todo'):
            run = subprocess.run([sys.executable, str(cli), command, '--help'], capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stderr)

    def test_full_cards_use_ov_with_original_file_path(self):
        path = cards.create_card(self.root, 'lane', 'C1', 'Task', 'origin', 'test', 'session')
        for tty, flags in ((True, []), (False, ['--plain']), (True, ['--plain'])):
            argv = ['c', '--root', str(self.root), 'show-full', 'C1']
            explicit = flags if tty or flags == ['--pretty'] else []
            with patch.object(cards.sys, 'argv', argv + explicit), \
                 patch.object(cards.sys.stdout, 'isatty', return_value=tty), \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
                 patch.object(cards.subprocess, 'run') as run:
                run.return_value.returncode = 0
                run.return_value.stdout = '[[file-rev:abcd:docs/input.org][Input]]\n'
                with patch.object(cards.sys, 'stdout', io.StringIO()) as output:
                    output.isatty = lambda: tty
                    cards.main()
                if flags == ['--plain']:
                    self.assertEqual(output.getvalue(), '* C1 - Task:\n\n[[file-rev:abcd:docs/input.org][Input]]\n\n')
            kwargs = dict(check=True, stdout=subprocess.PIPE, text=True) if flags == ['--plain'] else dict(check=True)
            run.assert_called_once_with(['/bin/ov', str(path), *flags], **kwargs)

    def test_tty_full_batch_opens_all_original_paths_in_one_viewer(self):
        paths = [cards.create_card(self.root, 'lane', cid, 'Task', 'origin', 'test', 'session')
                 for cid in ('C1', 'C2')]
        for ids in (['1', '2'], ['C1-C2'], ['2', 'C1', '1-2']):
            with self.subTest(ids=ids), \
                 patch.object(cards.sys, 'argv', ['c', '--root', str(self.root), 'show-full', *ids]), \
                 patch.object(cards.sys.stdout, 'isatty', return_value=True), \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
                 patch.object(cards.subprocess, 'run') as run:
                cards.main()
            run.assert_called_once_with(['/bin/ov', *(str(path) for path in paths)], check=True)

    def test_plain_full_batch_has_document_headings_and_per_card_caps(self):
        from card_tokens import count
        for cid in ('C1', 'C2'):
            cards.create_card(self.root, 'lane', cid, 'Task ' + cid, 'origin', 'test', 'session')
        def render(command, **kwargs):
            cid = Path(command[1]).parent.name
            text = f'{cid} — Task {cid}\nnotes/{cid}/index.org\n\n* Context\nBody.\n** Details\n'
            text += '#+begin_src python\n' + 'print("你好 🐈")\n' * 300 + '#+end_src\n'
            return subprocess.CompletedProcess(command, 0, stdout=text)
        argv = ['c', '--root', str(self.root), 'show-full', '1', 'C2', '--plain', '--tokens', '250']
        output = io.StringIO()
        with patch.object(cards.sys, 'argv', argv), patch.object(cards.sys, 'stdout', output), \
             patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
             patch.object(cards.subprocess, 'run', side_effect=render):
            cards.main()
        text = output.getvalue()
        self.assertTrue(text.startswith('* C1 - Task C1:\n\n* Context'))
        self.assertIn('\n\n* C2 - Task C2:\n\n* Context', text)
        self.assertNotIn('notes/C1/index.org', text)
        self.assertNotIn('** Context', text)
        self.assertIn('** Details', text)
        chunks = text.split('\n\n* C2')
        for chunk in (chunks[0], '* C2' + chunks[1]):
            self.assertLessEqual(count(chunk), 250)
            self.assertEqual(chunk.count('#+begin_src'), chunk.count('#+end_src'))
            self.assertIn('--tokens 500', chunk)

    def test_brief_viewer_cwd_tracks_single_card_and_preserves_batch_root(self):
        for task_id in ('C1', 'C2'):
            path = cards.create_card(self.root, 'lane', task_id, 'Task', 'origin', 'test', 'session')
            path.write_text(path.read_text() + '\n[[file:report.org][Report]]\n')
        for ids, base in ((['1'], self.root / 'notes/C1'),
                          (['C1', 'C2'], self.root),
                          (['C1-C2'], self.root)):
            with self.subTest(ids=ids), \
                 patch.object(cards.sys, 'argv', ['c', '--root', str(self.root), 'show-brief', *ids, '--pretty']), \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
                 patch.object(cards.subprocess, 'run') as run:
                run.return_value.returncode = 0
                cards.main()
            command = run.call_args.args[0]
            if len(ids) == 1 and ids[0] == '1':
                self.assertIn('--source-context', command)
                sidecar = Path(command[-1])
                self.assertFalse(sidecar.exists())
                command = command[:-2]
            self.assertEqual(command,
                             ['/bin/ov', '-', '--cwd', str(base), '--name', '', '--pretty'])
            self.assertIn('[[file:report.org][Report]]', run.call_args.kwargs['input'])

    def test_original_context_lifetime_and_viewer_failure_cleanup(self):
        path = cards.create_card(self.root, 'lane', 'C1', 'Task', 'origin', 'test', 'session')
        args = SimpleNamespace(command='show-brief', root=self.root, lane=None,
                               card_id=['1'], json=False, print=False, pretty=True,
                               no_links=True, tokens=1500)
        sidecars = []

        def viewer(command, **kwargs):
            sidecar = Path(command[command.index('--source-context') + 1])
            sidecars.append(sidecar)
            self.assertEqual(json.loads(sidecar.read_text()),
                             {'version': 1, 'document': str(path.resolve())})
            self.assertNotIn(':CARD_ID:', kwargs['input'])
            self.assertIn('** TODO Task', kwargs['input'])
            if len(sidecars) == 1:
                return subprocess.CompletedProcess(command, 7)
            raise OSError('viewer failed to launch')

        with patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
             patch.object(cards.subprocess, 'run', side_effect=viewer):
            with self.assertRaises(SystemExit) as failure:
                cards.output_for(args, lambda: cards.dispatch(args))
            self.assertEqual(failure.exception.code, 7)
            with self.assertRaisesRegex(OSError, 'failed to launch'):
                cards.output_for(args, lambda: cards.dispatch(args))
        for sidecar in sidecars:
            self.assertFalse(sidecar.parent.exists())

    def test_source_context_rejects_historical_or_mixed_construction(self):
        path = self.root / 'original.org'
        for documents in (set(), {(path, 'deadbeef')},
                          {(path, None), (self.root / 'other.org', None)}):
            with cards.viewer_source_context(documents) as arguments:
                self.assertEqual(arguments, [])

    def test_pretty_full_single_document_context_and_cleanup(self):
        path = cards.create_card(self.root, 'lane', 'C1', 'Task', 'origin', 'test', 'session')
        seen = []

        def viewer(command, **kwargs):
            sidecar = Path(command[command.index('--source-context') + 1])
            seen.append(sidecar)
            self.assertEqual(json.loads(sidecar.read_text())['document'], str(path))
            self.assertNotIn('* COMMENT meta', kwargs['input'])
            return subprocess.CompletedProcess(command, 0, stdout='Rendered\n')

        with patch.object(cards.sys, 'argv', ['c', '--root', str(self.root), 'show-full', '1', '--pretty']), \
             patch.object(cards.sys, 'stdout', io.StringIO()) as output, \
             patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
             patch.object(cards.subprocess, 'run', side_effect=viewer):
            cards.main()
            self.assertEqual(output.getvalue(), 'Rendered\n')
        self.assertFalse(seen[0].parent.exists())

    def test_pretty_full_batch_links_cards_and_preserves_heading_levels(self):
        paths = [cards.create_card(self.root, 'lane', task_id, 'Task', 'origin', 'test', 'session')
                 for task_id in ('C1', 'C2')]
        for tty in (False, True):
            with self.subTest(tty=tty), \
                 patch.object(cards.sys, 'argv', ['c', '--root', str(self.root), 'show-full', 'C1-C2', '--pretty']), \
                 patch.object(cards, 'viewer_binary', return_value='/bin/ov'), \
                 patch.object(cards.subprocess, 'run') as run, \
                 patch.object(cards.sys, 'stdout', io.StringIO()) as output:
                output.isatty = lambda: tty
                run.return_value.stdout = '\n\n● C1 - Task:\n'
                cards.main()
                self.assertEqual(run.call_count, 1)
                self.assertEqual(run.call_args.args[0],
                                 ['/bin/ov', '-', '--cwd', str(self.root), '--name', '', '--pretty'])
                text = run.call_args.kwargs['input']
                for path in paths:
                    cid = path.parent.name
                    self.assertIn(f'* [[file:{path}][{cid} - Task:]]\n\n* Context', text)
                self.assertNotIn('** Context', text)
                self.assertNotIn('* COMMENT meta', text)
                if not tty:
                    self.assertEqual(output.getvalue(), '● C1 - Task:\n')
                    self.assertEqual(run.call_args.kwargs['stdout'], subprocess.PIPE)

    def test_rich_section_links_are_unique_stable_and_read_only_across_lanes(self):
        cards.create_card(self.root, 'lane', 'C1', 'Task', 'origin', 'test', 'session')
        other = self.root / 'notes/other'
        (other / 'active').mkdir(parents=True)
        (other / 'next').mkdir()
        (other / 'index.org').write_text('* Other\n')
        (other / 'sequence.org').write_text('* Sequence\n')
        cards.create_card(self.root, 'other', 'C2', 'Other task', 'origin', 'test', 'session')
        files = {path: path.read_bytes() for path in (self.root / 'notes').rglob('*.org')}
        data = cards.cards(self.root)
        first = cards.status(self.root, data, pretty=True)
        targets = re.findall(r'\[\[id:([^]]+)\]\[(?:todo|sequenced):\d+\]\]', first)
        self.assertEqual(len(targets), 2)
        self.assertEqual(len(set(targets)), 2)
        for target in targets:
            self.assertEqual(first.count(':ID: ' + target + '\n'), 1)
        self.assertEqual(cards.status(self.root, data, pretty=True), first)
        (self.root / 'notes-alias').symlink_to(self.root / 'notes', target_is_directory=True)
        (self.root / '.c.toml').write_text('[notes]\npath="notes-alias"\n')
        self.assertEqual(cards.status(self.root, data, pretty=True), first)
        self.assertEqual({path: path.read_bytes() for path in files}, files)
        plain = cards.status(self.root, data)
        self.assertNotIn(':ID:', plain)
        self.assertNotIn('[[id:', plain)
