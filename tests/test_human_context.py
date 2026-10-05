"""Ordinary shell mutations, user provenance and stable clock ownership."""
import json
import os
import pty
import select
from pathlib import Path
import subprocess
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards
import org_edit
import test_card_scheduling as fixtures


class HumanCliTests(unittest.TestCase):
    def setUp(self):
        self.fixture = fixtures.SchedulingTests()
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.root = self.fixture.root
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(('C_', 'CODEX_', 'CLAUDE_')) and key != 'CLAUDECODE'}
        self.env['USER'] = 'operator-a'
        self.env['LOGNAME'] = 'different-login-name'
        executable = os.environ.get('C_TEST_CLI')
        self.command = [executable] if executable else [sys.executable, str(Path(cards.__file__))]

    def cli(self, *args, user='operator-a', ok=True, env=None):
        result = subprocess.run([*self.command, '--root', str(self.root), '--print', *args],
            env=dict(self.env, USER=user, **(env or {})), cwd=self.root,
            capture_output=True, text=True, timeout=20)
        self.assertEqual(result.returncode == 0, ok, result.stdout + result.stderr)
        return result

    def test_human_card_heading_graph_and_clock_commands(self):
        self.cli('set', '1', 'next')  # Exact human command, no agent flags.
        self.cli('migrate-scheduling', '--apply')
        self.cli('1', 'priority', 'A')
        self.cli('1', 'deps', 'add', '2')
        self.cli('1', 'groups', 'add', '3')
        self.cli('set', '3', 'next')
        self.cli('set', '1', 'started', ok=False)
        self.cli('set', '2', 'done', '--note', 'Human-reviewed gate met')
        self.cli('set', '1', 'started')
        path = self.fixture.notes / 'C1/index.org'
        self.cli('clock-in', '1')
        self.assertEqual(cards.meta_properties(path.read_text())['CLOCK_SESSION_ID'], 'human:operator-a')
        before = path.read_bytes()
        self.cli('clock-out', '1', user='operator-b', ok=False)
        self.cli('clock-out', '1', '--session-id', 'agent-session', '--agent', 'agent', ok=False)
        self.assertEqual(path.read_bytes(), before)
        self.cli('clock-out', '1')  # Another process, same user.
        document = org_edit.Document(path.read_text())
        task = next(entry for entry in document.entries() if entry.title.startswith('TODO '))
        self.cli('todo', str(path), document.properties(task)['ID'], 'DONE')
        text = path.read_text()
        self.assertIn('User: operator-a', text)
        self.assertNotIn('Agent: human:', text)
        self.assertNotIn('Session-ID: human:', text)
        self.cli('set', '1', 'waiting', '--note', 'Human decision needed')
        self.cli('set', '1', 'todo')
        self.cli('check')

    def test_human_creation_and_incomplete_agent_context(self):
        ledger = {'schema': 'codex-task-id-allocations-v1', 'next_id': 7,
                  'allocations': [dict(sequence=1, kind='legacy-bootstrap', first=1, last=6,
                                      count=6, lane='legacy', purpose='fixture')]}
        (self.fixture.notes / 'codex-task-id-allocations.json').write_text(json.dumps(ledger))
        self.fixture.git('add', '.')
        self.fixture.git('commit', '-qm', 'Fixture baseline')
        self.cli('new', 'Human task')
        props = cards.meta_properties((self.fixture.notes / 'C7/index.org').read_text())
        self.assertEqual(props['ORIGIN'], 'User request')
        self.assertEqual(props['USER'], 'operator-a')
        self.assertEqual(props['CREATED_BY'], 'human:operator-a')
        self.assertNotIn('SESSION_ID', props)
        self.cli('new', 'Explicit human origin', '--origin', 'Direct shell request')
        self.assertEqual(cards.meta_properties((self.fixture.notes / 'C8/index.org').read_text())['ORIGIN'],
                         'Direct shell request')
        for signals in ({'C_AGENT': 'test-agent', 'C_SESSION_ID': 'test-session'},
                        {'C_HARNESS': 'codex'}, {'CLAUDECODE': '1'},
                        {'CODEX_THREAD_ID': 'test-session', 'C_AGENT': 'test-agent'}):
            ledger = self.fixture.notes / 'codex-task-id-allocations.json'
            before = ledger.read_bytes()
            result = self.cli('new', 'Agent missing origin', env=signals, ok=False)
            self.assertFalse((self.fixture.notes / 'C9').exists())
            self.assertEqual(ledger.read_bytes(), before)
            if signals.get('C_AGENT'):
                self.assertIn('--origin is required for agent callers', result.stderr)
        self.cli('new', 'Agent with origin', '--origin', 'Agent discovery',
                 env={'C_AGENT': 'test-agent', 'C_SESSION_ID': 'test-session'})
        self.assertEqual(cards.meta_properties((self.fixture.notes / 'C9/index.org').read_text())['ORIGIN'],
                         'Agent discovery')
        observed = json.loads(self.cli('agent', '--json').stdout)
        self.assertEqual(observed['user'], 'operator-a')
        self.assertIsNone(observed['session_id'])
        path = self.fixture.notes / 'C1/index.org'
        before = path.read_bytes()
        self.cli('set', '1', 'next', env={'C_HARNESS': 'codex'}, ok=False)
        self.cli('set', '1', 'next', env={'C_AGENT': 'explicit-agent'}, ok=False)
        self.assertEqual(path.read_bytes(), before)

    def test_tty_mutation_receipt_bypasses_viewer_and_list_still_uses_it(self):
        fake_bin = self.root / 'fake-bin'
        fake_bin.mkdir()
        marker = self.root / 'viewer-invoked'
        viewer = fake_bin / 'ov'
        viewer.write_text('#!/usr/bin/env python3\nfrom pathlib import Path\n'
                          + 'import sys\nPath(' + repr(str(marker)) + ').write_text(repr(sys.argv))\n'
                          + 'raise SystemExit(98)\n')
        viewer.chmod(0o755)
        env = dict(self.env, PATH=str(fake_bin) + os.pathsep + self.env['PATH'])
        master, slave = pty.openpty()
        try:
            result = subprocess.run([*self.command, '--root', str(self.root), 'set', '1', 'next'],
                cwd=self.root, env=env, stdin=subprocess.DEVNULL, stdout=slave,
                stderr=subprocess.PIPE, text=True, timeout=20)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(marker.exists())
            self.assertEqual(cards.card(self.fixture.notes / 'C1/index.org')['todo'], 'NEXT')
            self.assertTrue(select.select([master], [], [], 1)[0])
            self.assertIn('- C1 → next', os.read(master, 65536).decode())
            self.cli('migrate-scheduling', '--apply')
            groups = subprocess.run([*self.command, '--root', str(self.root), '1', 'groups'],
                cwd=self.root, env=env, stdin=subprocess.DEVNULL, stdout=slave,
                stderr=subprocess.PIPE, text=True, timeout=20)
            self.assertEqual(groups.returncode, 0, groups.stderr)
            self.assertFalse(marker.exists())
            for cid in ('1', '3'):
                if cid == '3':
                    self.cli('1', 'groups', 'add', '3')
                members = subprocess.run([*self.command, '--root', str(self.root), cid, 'members'],
                    cwd=self.root, env=env, stdin=subprocess.DEVNULL, stdout=slave,
                    stderr=subprocess.PIPE, text=True, timeout=20)
                self.assertEqual(members.returncode, 0, members.stderr)
                self.assertFalse(marker.exists())
            self.cli('2', 'groups', 'add', '3')
            members = subprocess.run([*self.command, '--root', str(self.root), '3', 'members'],
                cwd=self.root, env=env, stdin=subprocess.DEVNULL, stdout=slave,
                stderr=subprocess.PIPE, text=True, timeout=20)
            self.assertEqual(members.returncode, 98, members.stderr)
            self.assertIn('--pretty', marker.read_text())
            self.assertNotIn('*c members*', marker.read_text())
            marker.unlink()
            viewed = subprocess.run([*self.command, '--root', str(self.root), 'list'],
                cwd=self.root, env=env, stdin=subprocess.DEVNULL, stdout=slave,
                stderr=subprocess.PIPE, text=True, timeout=20)
            self.assertEqual(viewed.returncode, 98, viewed.stderr)
            self.assertTrue(marker.exists())
        finally:
            os.close(master)
            os.close(slave)
