"""Behavior checks for the Click surface without mutating live cards."""
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards
from cards_cli import build_cli
from click.testing import CliRunner


class CommandSurfaceTests(unittest.TestCase):
    def test_help_is_instructive_and_does_not_dispatch(self):
        seen = []
        cli = build_cli(seen.append)
        runner = CliRunner()
        result = runner.invoke(cli, ['--help'])
        self.assertEqual(result.exit_code, 0, result.output)
        for text in ('Typical work loop:', 'Inspect work:', 'Record work:', 'c check'):
            self.assertIn(text, result.output)
        for name in cli.commands:
            result = runner.invoke(cli, [name, '--help'])
            self.assertEqual(result.exit_code, 0, result.output)
            self.assertIn('Example:', result.output)
        self.assertEqual(seen, [])

    def test_help_command_matches_help_flags(self):
        seen = []
        cli = build_cli(seen.append)
        runner = CliRunner()
        for name in (None, 'set', 'next', 'help'):
            with self.subTest(name=name):
                flags = [name, '--help'] if name else ['--help']
                command = ['help', name] if name else ['help']
                expected = runner.invoke(cli, flags)
                actual = runner.invoke(cli, command)
                self.assertEqual(actual.exit_code, 0, actual.output)
                self.assertEqual(actual.output, expected.output)
        invalid = runner.invoke(cli, ['help', 'unknown'])
        self.assertEqual(invalid.exit_code, 2)
        self.assertIn("No such command 'unknown'", invalid.output)
        self.assertEqual(seen, [])

    def test_provenance_overrides_remain_parseable(self):
        seen = []
        cli = build_cli(seen.append)
        result = CliRunner().invoke(cli, ['set', 'C125', 'done', '--note', 'result',
                                         '--session-id', 'observed', '--agent', 'caller',
                                         '--harness', 'codex', '--msg-idx', '3'])
        self.assertEqual(result.exit_code, 0, result.output)
        args = seen[0]
        self.assertEqual((args.session_id, args.agent, args.msg_idx), ('observed', 'caller', 3))
        help_result = CliRunner().invoke(cli, ['set', '--help'])
        self.assertNotIn('--session-id', help_result.output)
        self.assertIn('--note', help_result.output)

    def test_heading_mutation_in_temporary_file(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'task.org'
            path.write_text('* TODO Task\n:PROPERTIES:\n:ID: org:12345678-1234-1234-1234-123456789abc\n:END:\nEvidence stays here.\n')
            cli = build_cli(cards.run_command)
            result = CliRunner().invoke(cli, ['todo', str(path),
                'org:12345678-1234-1234-1234-123456789abc', 'DONE',
                '--session-id', 'test-session', '--agent', 'test-agent'])
            self.assertEqual(result.exit_code, 0, result.output)
            text = path.read_text()
            self.assertIn('* DONE Task', text)
            self.assertIn('Evidence stays here.', text)
            self.assertIn(':LOGBOOK:', text)

    def test_shortcuts_alias_and_global_output_options(self):
        for argv, command in (([], 'list'), (['--state', 'todo'], 'list'),
                              (['--root', '/tmp', '125', '--plain'], 'show-brief'),
                              (['--plain', 'next'], 'status')):
            with self.subTest(argv=argv), patch.object(sys, 'argv', ['c', *argv]), \
                    patch.object(cards, 'run_command') as output:
                cards.main()
                args = output.call_args.args[0]
                self.assertEqual(args.command, command)
                if '--plain' in argv:
                    self.assertTrue(args.print)

    def test_token_caps_and_defaults(self):
        seen = []
        cli = build_cli(seen.append)
        runner = CliRunner()
        for command in (['show-brief', '125'], ['peek', 'id:example'], ['show-full', '125']):
            for options in (['--tokens', '500'], []):
                result = runner.invoke(cli, command + options)
                self.assertEqual(result.exit_code, 0, result.output)
                if '--tokens' in options:
                    self.assertEqual(seen[-1].tokens, 500)
                else:
                    self.assertEqual(seen[-1].tokens, 5000 if command[0] == 'show-full' else 1500)
            for options in (['--tokens', '500', '--chars', '2000'],
                            ['--tokens', '249'], ['--tokens', '250001']):
                result = runner.invoke(cli, command + options)
                self.assertEqual(result.exit_code, 2, result.output)

    def test_invalid_inputs_and_conflicting_flags_do_not_dispatch(self):
        seen = []
        cli = build_cli(seen.append)
        for argv in (['new', 'Title'], ['set', 'C125', 'bogus'],
                     ['status', '--limit', 'words'], ['todo', 'file.org'],
                     ['--pretty', 'status', '--plain'], ['--plain', 'status', '--pretty']):
            with self.subTest(argv=argv):
                result = CliRunner().invoke(cli, argv)
                self.assertEqual(result.exit_code, 2, result.output)
        self.assertEqual(seen, [])
