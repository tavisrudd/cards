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
import unittest
from unittest.mock import patch


sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bin"))
import card_finder  # noqa: E402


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
            "* meta\n:PROPERTIES:\n:CARD_ID: C12\n:LANE: lane\n:ID: org:meta\n:ADDED: [2026-09-25 Fri]\n:END:\n")
        (self.root / "src" / "shared.py").write_text("shared\n")
        (self.root / "src" / "linked.py").write_text("linked\n")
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

    def test_missing_asg_is_empty(self):
        with patch.object(card_finder.shutil, "which", return_value=None):
            self.assertEqual(card_finder.related_sessions(self.root, "C12"), [])

    def test_picker_uses_bottom_preview_on_narrow_terminal(self):
        def fake_run(args, **_kwargs):
            self.assertIn("--preview-window=bottom:50%:wrap", args)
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
        self.assertEqual(output.getvalue(), sha + "\n")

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

    @unittest.skipUnless(shutil.which("emacs"), "batch Emacs unavailable")
    def test_org_preview_hides_metadata_and_never_evaluates_babel(self):
        path = self.root / "notes" / "C12" / "index.org"
        sentinel = Path(self.temp.name) / "babel-executed"
        path.write_text(
            "* TODO C12 — scoped lookup\n"
            ":PROPERTIES:\n:ID: org:card\n:END:\n"
            ":LOGBOOK:\n- State \"TODO\" from \"WAITING\"\n"
            "CLOCK: [2026-09-25 Fri 10:00]--[2026-09-25 Fri 10:01] =>  0:01\n:END:\n"
            "** TODO Action\n- [ ] Pending\n- [X] Finished\n"
            "#+begin_src sh :results output\n"
            f"touch {sentinel}\n"
            "#+end_src\n"
            "* meta\n:PROPERTIES:\n:CARD_ID: C12\n:LANE: lane\n:END:\n"
            "Hidden accounting text.\n")
        cache = Path(self.temp.name) / "cache"
        with patch.dict(os.environ, {"XDG_CACHE_HOME": str(cache)}):
            first = card_finder._org_preview_text(path, 72)
            self.assertIn("TODO Action", first)
            self.assertIn("[ ] Pending", first)
            self.assertIn("[X] Finished", first)
            self.assertNotIn(":PROPERTIES:", first)
            self.assertNotIn("LOGBOOK", first)
            self.assertNotIn("CLOCK:", first)
            self.assertNotIn("Hidden accounting text", first)
            self.assertFalse(sentinel.exists())
            with patch.object(card_finder.subprocess, "run", side_effect=AssertionError("cache miss")):
                self.assertEqual(card_finder._org_preview_text(path, 72), first)
            path.write_text(path.read_text().replace("* meta\n", "New action detail.\n* meta\n"))
            self.assertIn("New action detail", card_finder._org_preview_text(path, 72))

    @unittest.skipUnless(shutil.which("emacs"), "batch Emacs unavailable")
    def test_card_preview_preserves_color_and_hides_meta(self):
        output = io.StringIO()
        with patch.dict(os.environ, {"XDG_CACHE_HOME": str(Path(self.temp.name) / "cache")}):
            with contextlib.redirect_stdout(output):
                card_finder.preview_card(self.root, "C12")
        rendered = output.getvalue()
        self.assertIn("\x1b[", rendered)
        self.assertIn("scoped lookup", rendered)
        self.assertNotIn("C12  TODO  lane", rendered)
        self.assertNotIn(":PROPERTIES:", rendered)
        self.assertNotIn("* meta", rendered)

    @unittest.skipUnless(shutil.which("emacs") and shutil.which("emacsclient"),
                         "Emacs daemon tools unavailable")
    def test_preview_daemon_reuses_renderer_and_stops(self):
        path = self.root / "notes" / "C12" / "index.org"
        with patch.dict(os.environ, {"XDG_CACHE_HOME": str(Path(self.temp.name) / "batch-cache")}):
            batch = card_finder._org_preview_text(path, 72)
        calls = []
        original_run = subprocess.run

        def recorded_run(args, **kwargs):
            calls.append(Path(args[0]).name)
            return original_run(args, **kwargs)

        with patch.dict(os.environ, {"XDG_CACHE_HOME": str(Path(self.temp.name) / "daemon-cache")}):
            with card_finder._preview_daemon():
                server = os.environ.get("C_ORG_PREVIEW_SERVER")
                self.assertTrue(server)
                with patch.object(card_finder.subprocess, "run", side_effect=recorded_run):
                    self.assertEqual(card_finder._org_preview_text(path, 72), batch)
        self.assertEqual(calls, ["emacsclient"])
        self.assertNotIn("C_ORG_PREVIEW_SERVER", os.environ)
        probe = original_run(["emacsclient", "-s", server, "--eval", "t"],
                             capture_output=True, text=True, timeout=3)
        self.assertNotEqual(probe.returncode, 0)


if __name__ == "__main__":
    unittest.main()
