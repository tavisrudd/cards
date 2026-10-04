"""Contract tests for project-scoped C-card relations."""

from pathlib import Path
import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bin"))
import card_related  # noqa: E402
import cards  # noqa: E402


class RelatedTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "project"
        self.root.mkdir()
        lane = self.root / "notes" / "lane"
        card = self.root / "notes" / "C12"
        (lane / "active").mkdir(parents=True)
        (lane / "next").mkdir()
        card.mkdir()
        (self.root / "src").mkdir()
        (self.root / "AGENTS.md").write_text("Project guide\n")
        (lane / "index.org").write_text("* Lane\n* meta\n:PROPERTIES:\n:ASG_IMPORTED_PROJECTS: " +
                                               str(Path(self.temp.name) / "old-project") + "\n:END:\n")
        (lane / "sequence.org").write_text("* Sequence\n")
        (card / "index.org").write_text(
            "* TODO C12 — scoped lookup\n:PROPERTIES:\n:ID: org:card\n:ADDED: [2026-09-25 Fri]\n:END:\n"
            "[[file:../../src/linked.py][linked]]\n[[file:../../../outside.txt][outside]]\n"
            "[[file-rev:abc1234:src/revlinked.py::12][revlinked]]\n"
            "* meta\n:PROPERTIES:\n:CARD_ID: C12\n:LANE: lane\n:ID: org:meta\n:ADDED: [2026-09-25 Fri]\n:END:\n")
        (self.root / "src" / "shared.py").write_text("shared\n")
        (self.root / "src" / "linked.py").write_text("linked\n")
        (self.root / "src" / "revlinked.py").write_text("revlinked\n")
        (Path(self.temp.name) / "outside.txt").write_text("outside\n")
        self.git("init", "-q")
        self.git("add", "AGENTS.md", "notes", "src")
        self.commit("Base files")

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.root, check=True,
                              text=True, capture_output=True).stdout

    def commit(self, message):
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false",
                 "commit", "-qm", message)

    def test_new_card_has_no_startup_line(self):
        path = cards.create_card(self.root, "lane", "C99", "fresh", "test", "agent", "sess")
        self.assertNotIn("#+startup", path.read_text().lower())

    def test_markdown_examples_do_not_enter_live_org_queue(self):
        example = self.root / "notes" / "C123"
        example.mkdir()
        (example / "index--demo.md").write_text("# Synthetic card\n")
        self.assertEqual(set(cards.cards(self.root)), {"C12"})
        source = self.root / "notes" / "C12" / "index.org"
        (example / "index.org").write_text(source.read_text().replace("C12", "C123"))
        self.assertEqual(set(cards.cards(self.root)), {"C12", "C123"})

    def test_missing_org_card_without_markdown_example_is_an_error(self):
        (self.root / "notes" / "C99").mkdir()
        with self.assertRaisesRegex(ValueError, "missing card"):
            cards.cards(self.root)

    def test_empty_lane_can_keep_directories_in_git(self):
        lane = self.root / "notes" / "lane"
        for state in ("active", "next"):
            (lane / state / ".gitignore").write_text("# Keep the empty queue directory.\n")
        self.assertEqual(cards.links(lane), {})
        (lane / "next" / "unexpected.txt").write_text("invalid entry\n")
        with self.assertRaisesRegex(ValueError, "unexpected status entry"):
            cards.links(lane)

    def test_exact_commit_id_and_file_scope(self):
        (self.root / "src" / "shared.py").write_text("unrelated change\n")
        self.git("add", "src/shared.py")
        self.commit("C123 unrelated change")
        (self.root / "src" / "target.py").write_text("target\n")
        self.git("add", "src/target.py")
        self.commit("C12 target change")
        (self.root / "notes" / "C12" / "index.org").write_text(
            (self.root / "notes" / "C12" / "index.org").read_text() + "\nCard clarification\n")
        self.git("add", "notes/C12/index.org")
        self.commit("Clarify card")

        commits = card_related.related_commits(self.root, "C12")
        self.assertEqual({row["subject"] for row in commits},
                         {"C12 target change", "Clarify card", "Base files"})
        files = {row["path"]: row["source"] for row in card_related.related_files(self.root, "C12", commits)}
        self.assertEqual(files["notes/C12/index.org"], "card")
        self.assertEqual(files["src/linked.py"], "card-link")
        self.assertEqual(files["src/revlinked.py"], "card-link")
        self.assertEqual(files["src/target.py"], "commit")
        self.assertNotIn("src/shared.py", files)
        self.assertNotIn("outside.txt", files)

    def test_session_scope_includes_declared_history_only(self):
        current = str(self.root)
        old = str(Path(self.temp.name) / "old-project")
        calls = []

        def fake_run(args, **_kwargs):
            calls.append(args)
            if args[1] == "+projects":
                data = [{"path": current, "name": "current"}, {"path": old, "name": "old"}]
            else:
                project = args[args.index("--project") + 1]
                data = {"matches": [{"short_id": f"codex:{project}", "project": project,
                                     "agent": "codex", "ordinal": 4, "msg_timestamp": 100,
                                     "snippet": "C12 exact mention"},
                                    {"short_id": "codex:foreign", "project": "foreign",
                                     "ordinal": 8, "msg_timestamp": 200,
                                     "snippet": "C12 foreign mention"}]}
            return subprocess.CompletedProcess(args, 0, json.dumps(data), "")

        from card_locations import project, using
        location = project(self.root)
        with using(location), patch.object(card_related.shutil, "which", return_value="asg"), \
             patch.object(card_related.subprocess, "run", side_effect=fake_run):
            rows = card_related.related_sessions(self.root, "C12")
        self.assertEqual({row["project"] for row in rows}, {"current", "old"})
        search_calls = [args for args in calls if args[1] == "+search"]
        self.assertEqual({args[args.index("--project") + 1] for args in search_calls},
                         {"current", "old"})
        self.assertTrue(all(args[-1] == r"/\bC12\b/" for args in search_calls))

    def test_top_comment_metadata_remains_routable_and_sequenced(self):
        lane = self.root / "notes" / "lane"
        card_path = self.root / "notes" / "C12" / "index.org"
        card_path.write_text(
            "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C12\n:LANE: lane\n"
            ":ID: org:meta\n:ADDED: [2026-09-25 Fri]\n:END:\n"
            "#+title: C12\n#+TODO: TODO STARTED WAITING | DONE\n"
            "* TODO C12 — scoped lookup\n:PROPERTIES:\n:ID: org:card\n"
            ":ADDED: [2026-09-25 Fri]\n:END:\nVisible summary.\n")
        (lane / "sequence.org").write_text(
            "* COMMENT meta\n:PROPERTIES:\n:ID: org:seqmeta\n"
            ":ADDED: [2026-09-25 Fri]\n:END:\n"
            "- C999 metadata is not queue order\n"
            "* Sequence\n:PROPERTIES:\n:ID: org:seq\n:ADDED: [2026-09-25 Fri]\n"
            ":END:\n- C12 — first\n")
        (lane / "index.org").write_text(
            "* COMMENT meta\n:PROPERTIES:\n:ASG_IMPORTED_PROJECTS: ~/old\n"
            ":ID: org:lanemeta\n:ADDED: [2026-09-25 Fri]\n:END:\n"
            "* Lane\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-09-25 Fri]\n:END:\n")
        data = cards.card(card_path)
        self.assertEqual((data["id"], data["lane"], data["summary"]),
                         ("C12", "lane", "Visible summary."))
        self.assertEqual(cards.sequence(lane), ["C12"])
        self.assertEqual(cards.meta_properties((lane / "index.org").read_text())
                         ["ASG_IMPORTED_PROJECTS"], "~/old")

    def test_archive_append_stays_outside_top_comment_meta(self):
        lane = self.root / "notes" / "lane"
        archive = lane / "archive-log.org"
        archive.write_text("* COMMENT meta\n:PROPERTIES:\n:KIND: archive\n:END:\n"
                           "* Archive\nExisting body.\n")
        cards.append_archive(lane, "C12", "done")
        content = archive.read_text()
        link = "[[file:../C12/index.org][C12]]"
        self.assertLess(content.index("* Archive"), content.index(link))
        self.assertEqual(content.count(link), 1)
        cards.append_archive(lane, "C12", "done")
        self.assertEqual(archive.read_text(), content)

    def test_archive_recognises_older_file_links(self):
        lane = self.root / "notes" / "lane"
        archive = lane / "archive-log.org"
        archive.write_text("* Archive\n- [2026-09-25 Fri 10:00] [[file:../C12/index.org][C12]] — done\n"
                           "* meta\n:PROPERTIES:\n:KIND: archive\n:END:\n")
        before = archive.read_text()
        cards.append_archive(lane, "C12", "again")
        self.assertEqual(archive.read_text(), before)


    def test_created_card_stamps_top_comment_meta(self):
        path = cards.create_card(self.root, "lane", "C13", "New contract",
                                 "origin", "test-agent", "session:test")
        self.assertTrue(path.read_text().startswith("* COMMENT meta\n:PROPERTIES:"))
        self.assertIn("#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED", path.read_text())
        self.assertEqual(len(cards.heading_ids(path)), 4)
        self.assertEqual(cards.meta_properties(path.read_text())["TODO_STATE"], "TODO")
        self.assertIn("* Context\n", path.read_text())
        self.assertIn("* TODO New contract\n", path.read_text())
        self.assertNotIn("* TODO First action\n", path.read_text())
        self.assertNotIn("* TODO C13", path.read_text())
        self.assertEqual(cards.card(path)["todo"], "TODO")
        self.assertEqual(cards.card(path)["lane"], "lane")
        self.assertTrue((self.root / "notes" / "lane" / "next" / "C13").is_symlink())

    def test_card_state_transition_logs_on_metadata_heading(self):
        path = cards.create_card(self.root, "lane", "C13", "New contract",
                                 "origin", "Codex", "session:test")
        args = SimpleNamespace(session_id="session:test", agent="Codex",
                               note="Begin work", turn_id=None, model=None,
                               effort=None)
        cards.edit_card(cards.card(path), "set", args, "STARTED")
        text = path.read_text()
        self.assertEqual(cards.meta_properties(text)["TODO_STATE"], "STARTED")
        self.assertIn("Card state TODO → STARTED", text)
        self.assertIn("Begin work", text)
        self.assertEqual(cards.card(path)["todo"], "STARTED")

    def test_card_clock_attaches_to_metadata_without_a_wrapper_task(self):
        path = cards.create_card(self.root, "lane", "C13", "New contract",
                                 "origin", "Codex", "session:test")
        args = SimpleNamespace(session_id="session:test", agent="Codex",
                               note="Bounded review", turn_id=None, model=None,
                               effort=None)
        cards.edit_card(cards.card(path), "clock-in", args)
        cards.edit_card(cards.card(path), "clock-out", args)
        meta = path.read_text().split("\n* Context", 1)[0]
        self.assertIn(":CLOCK:\nCLOCK: [", meta)
        self.assertIn("Clock-in", meta)
        self.assertIn("Clock-out", meta)
        self.assertNotIn("* TODO C13", path.read_text())

    def test_multi_clock_is_idempotent_and_rejects_other_session(self):
        from agent_context import AgentContext
        shutil.rmtree(self.root / "notes/C12")
        for name in ("index.org", "sequence.org", "archive-log.org"):
            (self.root / "notes/lane" / name).write_text(
                f"* {name}\n:PROPERTIES:\n:ID: org:{name}\n:ADDED: [2026-09-30 Wed]\n:END:\n")
        for task_id in ("C13", "C14"):
            cards.create_card(self.root, "lane", task_id, "Clock batch",
                              "origin", "opus-5.5-medium", "parent/agent:kid")
        args = SimpleNamespace(card_id=["C13-C14"], lane=None, command="clock-in",
                               session_id="parent/agent:kid", agent="opus-5.5-medium",
                               note=None, turn_id=None, model="claude-opus-5-5",
                               effort="medium", verbose=False)
        ctx = AgentContext(args.session_id, args.agent)
        with contextlib.redirect_stdout(io.StringIO()) as output:
            cards.clock_many(self.root, cards.cards(self.root), args, ctx)
            cards.clock_many(self.root, cards.cards(self.root), args, ctx)
        self.assertEqual(output.getvalue(), "- C13-14 clock-in\n- C13-14 clock-in\n")
        path = self.root / "notes/C13/index.org"
        text = path.read_text()
        self.assertEqual(text.count("Clock-in"), 1)
        self.assertIn("opus-5.5-medium", text)
        args.session_id = "parent"
        with self.assertRaises(ValueError):
            cards.clock_many(self.root, cards.cards(self.root), args, ctx)
        self.assertEqual(path.read_text(), text)
        args.session_id = "parent/agent:kid"
        args.command = "clock-out"
        with contextlib.redirect_stdout(io.StringIO()):
            cards.clock_many(self.root, cards.cards(self.root), args, ctx)
        self.assertNotIn("CLOCK_SESSION_ID", path.read_text())

    def test_status_is_org_sequenced_first_and_bounded(self):
        for number in range(13, 20):
            cards.create_card(self.root, "lane", f"C{number}", f"Task {number}",
                              "origin", "test", "observed")
        lane = self.root / "notes/lane"
        (lane / "sequence.org").write_text("* Sequence\n- C19\n- C17\n")
        data = cards.cards(self.root)
        result = cards.status(self.root, data)
        rows = result.splitlines()
        self.assertEqual(rows[0], "* lane :: active:0 next:0 started:0 stale:0 waiting:0 todo:7 sequenced:2")
        self.assertEqual(len(rows), 12)
        self.assertNotIn("** active 0", rows)
        self.assertEqual(rows[1], f"** sequenced 2 :: [[file:{lane / 'sequence.org'}][sequence.org]]")
        self.assertEqual(rows[2:5], ["*** Sequence", "1. C19", "2. C17"])
        self.assertEqual(rows[5], "** todo 7")
        self.assertFalse(any(row.endswith(" 0") for row in rows if row.startswith("** ")))
        self.assertEqual(rows[6], "- C19 Task 19")
        self.assertEqual(rows[7], "- C17 Task 17")
        self.assertEqual(rows[8], "- C13 Task 13")
        self.assertEqual(rows[-1], "- ... (2 more; increase --limit)")
        self.assertNotIn("PASS", result)
        rich = cards.status(self.root, data, pretty=True, limit=20)
        self.assertEqual(len([row for row in rich.splitlines() if not row.startswith(":")]), 13)
        self.assertIn('][C19]]', rich)
        self.assertNotIn('- ...', rich)
        limited = cards.status(self.root, data, pretty=True, limit=1)
        self.assertEqual(len([row for row in limited.splitlines() if not row.startswith(":")]), 8)
        self.assertIn('][C19]]', limited)
        self.assertNotIn('][C17]]', limited)
        data["C20"] = {"lane": "lane", "todo": "DONE"}
        summary = cards.status(self.root, data, shortlist=False)
        self.assertEqual(summary, "* lane :: active:0 next:0 started:0 stale:0 waiting:0 todo:7 done:1 cancelled:0 sequenced:2")
        second = self.root / "notes/other"
        (second / "active").mkdir(parents=True)
        (second / "next").mkdir()
        (second / "index.org").write_text("* Other\n")
        (second / "sequence.org").write_text("* Sequence\n")
        self.assertIn("* other :: active:0 next:0 started:0 stale:0 waiting:0 todo:0 sequenced:0", cards.status(self.root, data))
        self.assertNotIn("* other", cards.status(self.root, data, "lane"))

    def test_status_sequence_shortlist_preserves_order_notes_and_ellipsis(self):
        lane = self.root / 'notes/lane'
        for number in range(30, 37):
            cards.create_card(self.root, 'lane', f'C{number}', f'Task {number}', 'test', 'test', 'session')
        (lane / 'sequence.org').write_text('* Sequence\n' + ''.join(
            f'- C{number} — Authored task {number} (dependency note).\n' for number in range(30, 37)))
        data = cards.cards(self.root)
        for pretty in (False, True):
            output = cards.status(self.root, data, pretty=pretty)
            section = output.split('** sequenced 7 ::', 1)[1].split('** todo', 1)[0]
            self.assertIn('5. ', section)
            self.assertIn('Authored task 34 (dependency note).', section)
            self.assertNotIn('C35', section)
            self.assertNotIn('C36', section)
            self.assertTrue(section.endswith('...\n'), section)
            self.assertIn('sequence.org]]' if pretty else 'sequence.org', section)
            if not pretty:
                self.assertIn(f'[[file:{lane / "sequence.org"}][sequence.org]]', section)
        full = cards.sequence_view(self.root, lane, data)
        self.assertIn('7. C36', full)
        self.assertNotIn('\n...', full)

    def test_sequence_preserves_group_context_subtrees_and_literal_blocks(self):
        lane = self.root / 'notes/lane'
        for cid in ('C30', 'C31'):
            cards.create_card(self.root, 'lane', cid, 'Task', 'test', 'test', 'session')
        path = lane / 'sequence.org'
        text = '''#+title: Forward order
#+date: 2026-10-02

Preamble before the outline.
* Forward priority order
:PROPERTIES:
:ID: org:priority
:ADDED: [2026-10-02 Fri 12:00]
:END:

Take the first card whose gate is met. WAITING retains priority.
** 1. Language and host
Group context with [[file:guide.org][Guide]].
- [[file:../C30/index.org][C30]] — authored acceptance gate.
  - Nested evidence and context.
*** Acceptance details
Useful subtree body.
#+begin_example
* Literal heading
- C999 is an example, not a sequence entry.
[[file:literal.org][Literal]]
#+end_example
** 2. Checked structure
Second group context.
- C31 — checked structure gate.
  Continuation note.
* COMMENT meta
:PROPERTIES:
:ID: org:meta
:END:
Hidden bookkeeping.
** Hidden child
Secret.
'''
        path.write_text(text)
        data = cards.cards(self.root)
        self.assertEqual(cards.sequence(lane), ['C30', 'C31'])
        for pretty in (False, True):
            full = cards.sequence_view(self.root, lane, data, pretty=pretty)
            for expected in ('Preamble before the outline.', '*** Forward priority order',
                             'Take the first card whose gate is met.', '**** 1. Language and host',
                             '   - Nested evidence and context.', '***** Acceptance details',
                             'Useful subtree body.', '**** 2. Checked structure',
                             'Second group context.', '   Continuation note.'):
                self.assertIn(expected, full)
            literal = text.split('#+begin_example')[1].split('#+end_example')[0]
            self.assertIn('#+begin_example' + literal + '#+end_example', full)
            for hidden in ('PROPERTIES', 'ADDED', '#+title:', '#+date:', 'org:priority',
                           'Hidden bookkeeping', 'Hidden child', 'Secret'):
                self.assertNotIn(hidden, full)
            if pretty:
                self.assertIn(f'[[file:{lane / "guide.org"}][Guide]]', full)
                self.assertIn(f'1. [[file:{self.root / "notes/C30/index.org"}][C30]]', full)
                self.assertIn(f'2. [[file:{self.root / "notes/C31/index.org"}][C31]]', full)
            else:
                self.assertIn('Group context with [[file:guide.org][Guide]].', full)
                self.assertIn('1. C30 — authored acceptance gate.', full)
                self.assertIn('2. C31 — checked structure gate.', full)
            limited = cards.sequence_view(self.root, lane, data, pretty=pretty, limit=1)
            self.assertIn('sequenced 2 ::', limited)
            self.assertIn('Useful subtree body.', limited)
            self.assertNotIn('Checked structure', limited)
            self.assertNotIn('C31', limited)
            self.assertTrue(limited.endswith('\n...'))
        self.assertEqual(path.read_text(), text)

    def test_sequence_without_cards_retains_its_context(self):
        lane = self.root / 'notes/lane'
        (lane / 'sequence.org').write_text('* Planned work\nContext without card entries.\n** Decision\nAwaiting direction.\n')
        view = cards.sequence_view(self.root, lane, cards.cards(self.root))
        self.assertIn(f'** sequenced 0 :: [[file:{lane / "sequence.org"}][sequence.org]]\n*** Planned work', view)
        self.assertIn('**** Decision\nAwaiting direction.', view)

    def test_missing_asg_is_empty(self):
        with patch.object(card_related.shutil, "which", return_value=None):
            self.assertEqual(card_related.related_sessions(self.root, "C12"), [])


if __name__ == "__main__":
    unittest.main()
