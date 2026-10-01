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
import card_finder  # noqa: E402
import cards  # noqa: E402


class FinderTests(unittest.TestCase):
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

        commits = card_finder.related_commits(self.root, "C12")
        self.assertEqual({row["subject"] for row in commits},
                         {"C12 target change", "Clarify card", "Base files"})
        files = {row["path"]: row["source"] for row in card_finder.related_files(self.root, "C12", commits)}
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

        with patch.object(card_finder.shutil, "which", return_value="asg"), \
             patch.object(card_finder.subprocess, "run", side_effect=fake_run):
            rows = card_finder.related_sessions(self.root, "C12")
        self.assertEqual({row["project"] for row in rows}, {"current", "old"})
        search_calls = [args for args in calls if args[1] == "+search"]
        self.assertEqual({args[args.index("--project") + 1] for args in search_calls},
                         {"current", "old"})
        self.assertTrue(all(args[-1] == r"/\bC12\b/" for args in search_calls))

    def test_top_comment_metadata_remains_routable_and_ranked(self):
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
        sha = self.git("rev-parse", "--short", "HEAD").strip()
        link = f"[[file-rev:{sha}:notes/C12/index.org][C12]]"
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

    def test_native_preview_command_uses_rust_for_cards_and_org_files(self):
        binary = Path(self.temp.name) / "c-org-preview"
        binary.write_text("#!/bin/sh\nprintf '\\033[36m%s\\033[0m\\n' \"$1\"\n")
        binary.chmod(0o755)
        org = self.root / "notes" / "C12" / "index.org"
        with patch.dict(os.environ, {"C_ORG_PREVIEW_RUST": str(binary)}):
            command = card_finder._preview_command(self.root, "preview-card")
            run = subprocess.run(["sh", "-c", command.replace("{1}", "C12")],
                                 capture_output=True, text=True, check=True)
            self.assertIn(str(org), run.stdout)
            self.assertIn("\x1b[36m", run.stdout)
            rel = "notes/C12/index.org"
            command = card_finder._preview_command(self.root, "preview-file")
            run = subprocess.run(["sh", "-c", command.replace("{1}", rel)],
                                 capture_output=True, text=True, check=True)
            self.assertIn(str(org), run.stdout)
            self.assertIn("\x1b[36m", run.stdout)
            full = card_finder._full_preview_command(command.replace("{1}", rel))
            self.assertEqual(subprocess.run(["sh", "-n", "-c", full]).returncode, 0)

    def test_native_preview_asks_for_pretty_only_when_org_view_knows_it(self):
        log = Path(self.temp.name) / "args.log"
        script = ("#!/bin/sh\ncase \"$1\" in --help) echo '%s' ;; "
                  "*) echo \"$CLICOLOR_FORCE $*\" >> " + str(log) + " ;; esac\n")
        binary = Path(self.temp.name) / "c-org-preview"
        org = self.root / "notes" / "C12" / "index.org"
        for help_text, expected in (("  --pretty  decorated", "1 --pretty "),
                                    ("  --plain  plain", " ")):
            log.unlink(missing_ok=True)
            binary.write_text(script % help_text)
            binary.chmod(0o755)
            with patch.dict(os.environ, {"C_ORG_PREVIEW_RUST": str(binary)}):
                try:
                    card_finder._rust_preview_text(org, 60)
                except ValueError:
                    pass  # the stub prints nothing
                command = card_finder._preview_command(self.root, "preview-card")
                subprocess.run(["sh", "-c", command.replace("{1}", "C12")], check=True)
            lines = log.read_text().splitlines()
            self.assertEqual(len(lines), 2, lines)
            for line in lines:
                self.assertTrue(line.startswith(expected), (help_text, line))
                self.assertEqual("--pretty" in line, "--pretty" in help_text, line)

    def test_meta_slash_uses_org_explorer_for_selected_org_file(self):
        binary = Path(self.temp.name) / "c-org-preview"
        binary.write_text("#!/bin/sh\nprintf '%s\\n' \"$@\"\n")
        binary.chmod(0o755)
        with patch.dict(os.environ, {"C_ORG_PREVIEW_RUST": str(binary)}):
            command = card_finder._full_preview_command("printf pager", self.root)
            selected = command.replace("{1}", "'notes/C12/index.org'")
            run = subprocess.run(["sh", "-c", selected], capture_output=True,
                                 text=True, check=True)
        self.assertEqual(run.stdout.splitlines(),
                         ["--tui", str(self.root / "notes/C12/index.org")])
        self.assertEqual(subprocess.run(["sh", "-n", "-c", command]).returncode, 0)

        with patch.dict(os.environ, {"C_ORG_PREVIEW_RUST": str(binary)}):
            card_command = card_finder._full_preview_command("printf pager", self.root,
                                                             org_card=True)
            card_run = subprocess.run(["sh", "-c", card_command.replace("{1}", "'C12'")],
                                      capture_output=True, text=True, check=True)
        self.assertEqual(card_run.stdout.splitlines(),
                         ["--tui", str(self.root / "notes/C12/index.org")])

    def test_org_preview_has_no_fallback_when_native_binary_is_missing(self):
        missing = str(Path(self.temp.name) / "missing-native-preview")
        with patch.dict(os.environ, {"C_ORG_PREVIEW_RUST": missing}):
            with self.assertRaisesRegex(ValueError, "native Org preview is unavailable"):
                card_finder._preview_command(self.root, "preview-card")
            with self.assertRaisesRegex(ValueError, "native Org preview is unavailable"):
                card_finder.preview_file(self.root, "notes/C12/index.org")

    @unittest.skipUnless(shutil.which("emacs"), "batch Emacs unavailable")
    def test_created_card_stamps_top_comment_meta(self):
        path = cards.create_card(self.root, "lane", "C13", "New contract",
                                 "origin", "test-agent", "session:test")
        self.assertTrue(path.read_text().startswith("* COMMENT meta\n:PROPERTIES:"))
        self.assertIn("#+TODO: TODO STARTED WAITING | DONE", path.read_text())
        self.assertEqual(len(cards.heading_ids(path)), 4)
        self.assertEqual(cards.meta_properties(path.read_text())["TODO_STATE"], "TODO")
        self.assertIn("* Context\n", path.read_text())
        self.assertIn("* TODO First action\n", path.read_text())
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
        cards.edit_with_emacs(cards.card(path), "set", args, "STARTED")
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
        cards.edit_with_emacs(cards.card(path), "clock-in", args)
        cards.edit_with_emacs(cards.card(path), "clock-out", args)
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

    def test_status_is_org_ranked_first_and_bounded(self):
        for number in range(13, 20):
            cards.create_card(self.root, "lane", f"C{number}", f"Task {number}",
                              "origin", "test", "observed")
        lane = self.root / "notes/lane"
        (lane / "sequence.org").write_text("* Sequence\n- C19\n- C17\n")
        data = cards.cards(self.root)
        result = cards.status(self.root, data)
        rows = result.splitlines()
        self.assertEqual(rows[0], "* lane :: active:0 next:7 ranked:2 done:0")
        self.assertEqual(len(rows), 7)
        self.assertEqual(rows[1], "- C19 Task 19")
        self.assertEqual(rows[2], "- C17 Task 17")
        self.assertEqual(rows[3], "- C13 Task 13")
        self.assertEqual(rows[-1], "- ...")
        self.assertNotIn("PASS", result)
        rich = cards.status(self.root, data, pretty=True)
        self.assertEqual(len(rich.splitlines()), 8)
        self.assertIn('][C19]]', rich)
        self.assertNotIn('- ...', rich)
        limited = cards.status(self.root, data, pretty=True, limit=1)
        self.assertEqual(len(limited.splitlines()), 3)
        self.assertIn('][C19]]', limited)
        self.assertNotIn('][C17]]', limited)
        data["C20"] = {"lane": "lane", "todo": "DONE"}
        summary = cards.status(self.root, data, shortlist=False)
        self.assertEqual(summary, "* lane :: active:0 next:7 ranked:2 done:1")
        second = self.root / "notes/other"
        (second / "active").mkdir(parents=True)
        (second / "next").mkdir()
        (second / "index.org").write_text("* Other\n")
        (second / "sequence.org").write_text("* Sequence\n")
        self.assertIn("* other :: active:0 next:0 ranked:0 done:0", cards.status(self.root, data))
        self.assertNotIn("* other", cards.status(self.root, data, "lane"))

    def test_missing_asg_is_empty(self):
        with patch.object(card_finder.shutil, "which", return_value=None):
            self.assertEqual(card_finder.related_sessions(self.root, "C12"), [])

    def test_picker_uses_adaptive_bottom_preview_on_narrow_terminal(self):
        def fake_run(args, **_kwargs):
            self.assertIn("--preview-window=bottom:16:wrap", args)
            self.assertIn("--bind=ctrl-a:beginning-of-line", args)
            self.assertIn("--bind=ctrl-f:forward-char", args)
            self.assertIn("--bind=ctrl-k:kill-line", args)
            self.assertTrue(any(x.startswith("--bind=alt-/:execute(") for x in args))
            self.assertIn("--expect=ctrl-g,alt-enter", args)
            return subprocess.CompletedProcess(args, 0, "C12\n\nC12\tTODO\tcard\tsummary\n", "")

        with patch.object(card_finder.shutil, "which", return_value="fzf"), \
             patch.object(card_finder.shutil, "get_terminal_size", return_value=os.terminal_size((80, 24))), \
             patch.object(card_finder.subprocess, "run", side_effect=fake_run):
            self.assertEqual(card_finder._pick(["C12\tTODO\tcard\tsummary"],
                                                "cards> ", "header", "preview", "C12"),
                             ("C12", "", "C12"))

    def test_all_pickers_give_unused_list_height_to_preview(self):
        seen = []

        def fake_run(args, **_kwargs):
            seen.append(args)
            return subprocess.CompletedProcess(args, 1, "", "")

        with patch.object(card_finder.shutil, "which", return_value="fzf"), \
             patch.object(card_finder.shutil, "get_terminal_size", return_value=os.terminal_size((120, 40))), \
             patch.object(card_finder.subprocess, "run", side_effect=fake_run):
            for count in (1, 7, 20):
                card_finder._pick([f"file-{index}" for index in range(count)],
                                  "files> ", "header", "preview")
        for args, expected in zip(seen, ("bottom:32:wrap", "bottom:26:wrap", "bottom:23:wrap")):
            self.assertIn(f"--preview-window={expected}", args)

    def test_org_preview_width_uses_the_available_columns(self):
        with patch.dict(os.environ, {"FZF_PREVIEW_COLUMNS": "180"}):
            self.assertEqual(card_finder._org_preview_width(), 176)

    def test_opening_file_in_editor_returns_to_files_with_query(self):
        relation = [{"path": "notes/C12/index.org", "source": "card", "via": ""}]
        selections = [("index", "alt-enter", "notes/C12/index.org"), None]
        with patch.object(card_finder, "related", return_value=relation), \
             patch.object(card_finder, "_pick", side_effect=selections) as picker, \
             patch.object(card_finder, "_editor") as editor:
            self.assertFalse(card_finder._pick_related(self.root, "C12", "files"))
        editor.assert_called_once_with(self.root / "notes/C12/index.org")
        self.assertEqual(picker.call_count, 2)
        self.assertEqual(picker.call_args_list[1].kwargs["query"], "index")
        self.assertIn("alt-v", picker.call_args_list[1].kwargs["keys"])

    def test_org_explorer_returns_to_files_and_rejects_non_org_files(self):
        relation = [{"path": "notes/C12/index.org", "source": "card", "via": ""}]
        selections = [("index", "alt-v", "notes/C12/index.org"), None]
        with patch.object(card_finder, "related", return_value=relation), \
             patch.object(card_finder, "_pick", side_effect=selections) as picker, \
             patch.object(card_finder, "open_org_explorer") as explorer:
            self.assertFalse(card_finder._pick_related(self.root, "C12", "files"))
        explorer.assert_called_once_with(self.root, self.root / "notes/C12/index.org")
        self.assertEqual(picker.call_args_list[1].kwargs["query"], "index")

        binary = Path(self.temp.name) / "native"
        binary.write_text("#!/bin/sh\nexit 0\n")
        binary.chmod(0o755)
        with patch.dict(os.environ, {"C_ORG_PREVIEW_RUST": str(binary)}), \
             patch.object(card_finder.subprocess, "run") as run:
            card_finder.open_org_explorer(self.root, self.root / "notes/C12/index.org")
            run.assert_called_once_with([str(binary), "--tui",
                                         str(self.root / "notes/C12/index.org")], check=True)
            with self.assertRaisesRegex(ValueError, "requires an .org file"):
                card_finder.open_org_explorer(self.root, self.root / "src/shared.py")

    def test_org_command_resolves_card_id_and_rejects_external_path(self):
        with patch.object(sys, "argv", ["c", "--root", str(self.root), "org", "12"]), \
             patch.object(card_finder, "open_org_explorer") as explorer:
            cards.main()
        explorer.assert_called_once_with(self.root, self.root / "notes/C12/index.org")
        with patch.object(sys, "argv", ["c", "--root", str(self.root), "org", "../outside.txt"]):
            with self.assertRaisesRegex(ValueError, "outside this project"):
                cards.main()

    def test_commit_picker_shows_only_date_and_subject(self):
        sha = "a" * 40
        commit = {"sha": sha, "date": "2026-09-25", "source": "message",
                  "subject": "C12 finish", "epoch": "1"}
        def fake_run(args, **kwargs):
            self.assertIn("--with-nth=2", args)
            self.assertFalse(any(arg.startswith("--nth=") for arg in args))
            self.assertEqual(kwargs["input"], f"{sha}\t2026-09-25 - C12 finish\n")
            return subprocess.CompletedProcess(args, 0,
                                               f"\n\n{sha}\t2026-09-25 - C12 finish\n", "")

        output = io.StringIO()
        with patch.object(card_finder, "related", return_value=[commit]), \
             patch.object(card_finder.shutil, "which", return_value="fzf"), \
             patch.object(card_finder.subprocess, "run", side_effect=fake_run), \
             contextlib.redirect_stdout(output):
            self.assertTrue(card_finder._pick_related(self.root, "C12", "commits"))
        self.assertEqual(output.getvalue(), sha[:10] + "\n")

    def test_commit_open_uses_isolated_bat_cache(self):
        sha = "a" * 40
        commit = {"sha": sha, "date": "2026-09-25", "source": "message",
                  "subject": "C12 finish", "epoch": "1"}
        with patch.dict(os.environ, {"C_BAT_CACHE_HOME": "/isolated-bat",
                                    "XDG_CACHE_HOME": "/user-cache"}), \
             patch.object(card_finder, "related", return_value=[commit]), \
             patch.object(card_finder, "_pick", return_value=("", "alt-enter", sha)), \
             patch.object(card_finder.shutil, "which", return_value="git-forgit"), \
             patch.object(card_finder.subprocess, "run") as run:
            self.assertFalse(card_finder._pick_related(self.root, "C12", "commits"))
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0], ["git-forgit", "show", sha[:10]])
        self.assertEqual(run.call_args.kwargs["env"]["XDG_CACHE_HOME"], "/isolated-bat")

    @unittest.skipUnless(shutil.which("fzf"), "fzf unavailable")
    def test_commit_search_ignores_hidden_sha(self):
        row = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\t2026-09-25 - C12 finish\n"
        args = ["fzf", "--delimiter=\t", "--with-nth=2"]
        visible = subprocess.run([*args, "--filter=C12"], input=row, text=True,
                                 capture_output=True, check=True)
        hidden = subprocess.run([*args, "--filter=aaaaaaaa"], input=row, text=True,
                                capture_output=True)
        self.assertEqual(visible.stdout, row)
        self.assertEqual(hidden.stdout, "")

    def test_ctrl_g_exits_even_without_a_selected_row(self):
        with patch.object(card_finder.shutil, "which", return_value="fzf"), \
             patch.object(card_finder.subprocess, "run", return_value=subprocess.CompletedProcess(
                 ["fzf"], 1, "missing\nctrl-g\n", "")):
            with self.assertRaises(card_finder.FinderExit):
                card_finder._pick(["C12\tTODO\tcard\tsummary"],
                                  "cards> ", "header", "preview", "missing")

    def test_packaged_bat_uses_its_own_cache(self):
        with patch.dict(card_finder.os.environ, {"C_BAT_CACHE_HOME": "/isolated-bat",
                                               "XDG_CACHE_HOME": "/user-cache"}):
            self.assertEqual(card_finder._bat_env()["XDG_CACHE_HOME"], "/isolated-bat")



if __name__ == "__main__":
    unittest.main()
