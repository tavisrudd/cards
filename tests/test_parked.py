"""Parked cards: the parked file tag, grouping in next/status/list, park/unpark and check."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import cards
import org_edit
import test_card_scheduling as base


class ParkedTests(unittest.TestCase):
    setUp = base.SchedulingTests.setUp
    git = base.SchedulingTests.git
    cli = base.SchedulingTests.cli
    activate = base.SchedulingTests.activate

    def path(self, number):
        return self.notes / f'C{number}/index.org'

    def tag(self, number, line):
        path = self.path(number)
        text = path.read_text()
        path.write_text(text.replace('\n* Context', f'\n{line}\n* Context', 1))

    def sequence(self, *numbers):
        (self.lane / 'sequence.org').write_text(
            '* Context\nOrder.\n* COMMENT meta\n* Rows\n' +
            ''.join(f'- C{n} Task {n}\n  continuation of {n}\n' for n in numbers))
        org_edit.stamp(self.lane / 'sequence.org')

    def test_filetags_are_parsed_with_other_tags(self):
        self.assertEqual(cards.card(self.path(1))['tags'], [])
        self.tag(1, '#+filetags: :foo:parked:')
        self.assertEqual(cards.card(self.path(1))['tags'], ['foo', 'parked'])
        self.assertTrue(cards.is_parked(cards.card(self.path(1))))

    def test_malformed_filetags_are_rejected_by_check(self):
        self.tag(2, '#+filetags: parked')
        result = self.cli('--lane', 'main', 'check', ok=False)
        self.assertIn('malformed #+filetags', result.stderr)
        self.assertIn('C2', result.stderr)

    def test_tagged_cards_pass_check(self):
        self.tag(2, '#+filetags: :parked:')
        self.assertIn('PASS', self.cli('--lane', 'main', 'check').stdout)

    def test_parked_group_in_list_status_next_and_sequence(self):
        self.sequence(1, 2, 3)
        self.cli('--lane', 'main', 'check')
        self.cli('park', '2', *self.context)
        for command in (['list'], ['status'], ['next']):
            out = self.cli(*command).stdout
            self.assertIn('parked 1', out, command)
            self.assertNotIn('C2 Task 2\n  continuation', out)
        status = self.cli('status').stdout
        self.assertIn('parked:1', status)
        self.assertEqual(status.count('- C2 Task 2'), 1, status)
        self.assertIn('sequenced:2', status)
        self.assertNotIn('continuation of 2', status)
        self.assertIn('continuation of 1', status)
        todo = status.split('** todo')[1].split('** parked')[0] if '** todo' in status else ''
        self.assertNotIn('C2', todo)
        self.assertEqual(cards.card(self.path(2))['todo'], 'TODO')

    def test_parked_never_ready_after_scheduling_migration(self):
        self.activate()
        self.cli('set', '1', 'next', *self.context)
        self.cli('set', '2', 'next', *self.context)
        self.cli('park', '2', *self.context)
        ready = self.cli('list', '--state', 'ready').stdout
        self.assertIn('C1', ready)
        self.assertNotIn('C2', ready)
        self.assertIn('C2', self.cli('list').stdout.split('parked')[1])

    def test_show_brief_header_lists_tags(self):
        self.cli('park', '3', *self.context)
        self.assertIn('| todo | parked |', self.cli('3').stdout)

    def test_park_and_unpark_log_and_keep_state(self):
        self.cli('set', '4', 'waiting', '--note', 'hold', *self.context)
        out = self.cli('park', '4', '--note', 'Resume on measured need', *self.context).stdout
        self.assertIn('parked', out)
        text = self.path(4).read_text()
        self.assertIn('#+filetags: :parked:', text)
        self.assertIn('- Card tag +parked', text)
        self.assertIn('Note: Resume on measured need', text)
        self.assertIn('Agent: model-medium', text)
        self.assertEqual(cards.card(self.path(4))['todo'], 'WAITING')
        self.assertIn('already parked', self.cli('park', '4', *self.context).stdout)
        self.cli('unpark', '4', '--note', 'measured', *self.context)
        text = self.path(4).read_text()
        self.assertNotIn('#+filetags', text)
        self.assertIn('- Card tag -parked', text)
        self.assertEqual(cards.card(self.path(4))['todo'], 'WAITING')
        self.assertIn('not parked', self.cli('unpark', '4', *self.context).stdout)
        self.cli('--lane', 'main', 'check')

    def test_park_extends_and_unpark_preserves_other_tags(self):
        self.tag(5, '#+filetags: :foo:')
        self.cli('park', '5', *self.context)
        self.assertIn('#+filetags: :foo:parked:', self.path(5).read_text())
        self.cli('unpark', '5', *self.context)
        self.assertIn('#+filetags: :foo:\n', self.path(5).read_text())
        self.assertEqual(cards.card(self.path(5))['tags'], ['foo'])

    def test_closed_card_cannot_be_parked(self):
        self.cli('set', '6', 'cancelled', '--note', 'gone', *self.context)
        self.cli('park', '6', *self.context, ok=False)


if __name__ == '__main__':
    unittest.main()
