//! Regression tests for logged-note validation (C171), structural headings
//! in c todo (C172) and atomic checkout-local transitions (C173). Every
//! fixture lives in a temporary directory.

use anyhow::Result;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
    notes: PathBuf,
}

const ARCHIVE: &str = "* COMMENT meta\n:PROPERTIES:\n:ID: org:archive-meta\n:ADDED: [2026-10-04 Sun]\n:END:\n* Archive\n:PROPERTIES:\n:ID: org:archive\n:ADDED: [2026-10-04 Sun]\n:END:\n";

impl Fixture {
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("application");
        let notes = root.join("notes");
        fs::create_dir_all(notes.join("main/active"))?;
        fs::create_dir_all(notes.join("main/next"))?;
        fs::write(root.join("AGENTS.md"), "Lifecycle fixture\n")?;
        fs::write(
            notes.join("main/index.org"),
            "* Main\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-10-04 Sun]\n:END:\n",
        )?;
        fs::write(
            notes.join("main/sequence.org"),
            "* Sequence\n:PROPERTIES:\n:ID: org:sequence\n:ADDED: [2026-10-04 Sun]\n:END:\n- [[file:../C149/index.org][C149]] first\n",
        )?;
        fs::write(notes.join("main/archive-log.org"), ARCHIVE)?;
        let fixture = Self {
            directory,
            root,
            notes,
        };
        fixture.card(149)?;
        Ok(fixture)
    }

    fn card(&self, id: u64) -> Result<()> {
        let directory = self.notes.join(format!("C{id}"));
        fs::create_dir_all(&directory)?;
        fs::write(
            directory.join("index.org"),
            format!(
                "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: TODO\n:MODE: CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\n#+title: C{id} — Fixture\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nContext evidence\n* Scope and gate\n:PROPERTIES:\n:ID: org:scope-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nFixture only\n* TODO Task\n:PROPERTIES:\n:ID: org:task-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\n"
            ),
        )?;
        std::os::unix::fs::symlink(
            format!("../../C{id}"),
            self.notes.join(format!("main/next/C{id}")),
        )?;
        Ok(())
    }

    fn card_path(&self, id: u64) -> PathBuf {
        self.notes.join(format!("C{id}/index.org"))
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_c"));
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.directory.path())
            .env("USER", "fixture-human")
            .current_dir(&self.root);
        Ok(command.args(arguments).output()?)
    }

    /// Card, status links, sequence and archive, for before/after comparison.
    fn state(&self, ids: &[u64]) -> Result<Vec<String>> {
        let mut state = Vec::new();
        for id in ids {
            state.push(fs::read_to_string(self.card_path(*id))?);
        }
        for directory in ["active", "next"] {
            let mut entries = fs::read_dir(self.notes.join("main").join(directory))?
                .map(|entry| {
                    let path = entry?.path();
                    let target = fs::read_link(&path)
                        .map(|t| t.display().to_string())
                        .unwrap_or_else(|_| "non-symlink".into());
                    Ok(format!("{}->{target}", path.display()))
                })
                .collect::<Result<Vec<_>>>()?;
            entries.sort();
            state.extend(entries);
        }
        for name in ["sequence.org", "archive-log.org"] {
            state.push(fs::read_to_string(self.notes.join("main").join(name))?);
        }
        Ok(state)
    }
}

fn failed(output: &Output) -> String {
    assert!(
        !output.status.success(),
        "command unexpectedly succeeded: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn succeeded(output: &Output) {
    assert!(
        output.status.success(),
        "command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Root ignores directory permissions, so permission-injected failures
/// cannot be produced there.
fn permissions_enforced(directory: &Path) -> Result<bool> {
    let probe = directory.join("probe");
    fs::create_dir(&probe)?;
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o500))?;
    let enforced = fs::write(probe.join("file"), "x").is_err();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700))?;
    let _ = fs::remove_file(probe.join("file"));
    fs::remove_dir(&probe)?;
    Ok(enforced)
}

// C171

#[test]
fn state_notes_that_close_drawers_or_blocks_are_rejected_before_writing() -> Result<()> {
    let fixture = Fixture::new()?;
    let card = fixture.card_path(149);
    let before = fs::read_to_string(&card)?;
    for note in [
        ":END:",
        "  :end:  ",
        ":LOGBOOK:",
        "#+begin_src sh",
        "#+END_SRC",
        "CLOCK: [2026-10-04 Sun 10:00]",
        "tab\there",
    ] {
        let output = fixture.run(&[
            "todo",
            "notes/C149/index.org",
            "org:task-149",
            "STARTED",
            "--note",
            note,
        ])?;
        assert!(failed(&output).contains("--note"), "note {note:?}");
        assert_eq!(fs::read_to_string(&card)?, before, "note {note:?}");
    }
    // Delimiter text inside an ordinary sentence stays valid.
    succeeded(&fixture.run(&[
        "todo",
        "notes/C149/index.org",
        "org:task-149",
        "STARTED",
        "--note",
        "fixed the :END: parser",
    ])?);
    succeeded(&fixture.run(&["check"])?);
    Ok(())
}

#[test]
fn provenance_fields_reject_newlines_empty_values_and_negative_indices() -> Result<()> {
    let fixture = Fixture::new()?;
    let card = fixture.card_path(149);
    let before = fs::read_to_string(&card)?;
    let base = [
        "todo",
        "notes/C149/index.org",
        "org:task-149",
        "STARTED",
        "--session-id",
        "fixture-session",
        "--agent",
        "fixture-agent",
    ];
    for (extra, flag) in [
        (
            vec!["--turn-id", "t1\n:END:\n* Injected heading"],
            "--turn-id",
        ),
        (vec!["--turn-id", ""], "--turn-id"),
        (vec!["--msg-idx=-1"], "--msg-idx"),
        (vec!["--agent", "two\nlines"], "--agent"),
        (vec!["--session-id", "s\r1"], "--session-id"),
    ] {
        let mut arguments = base.to_vec();
        arguments.extend(extra);
        let error = failed(&fixture.run(&arguments)?);
        assert!(error.contains(flag), "{flag}: {error}");
        assert_eq!(fs::read_to_string(&card)?, before, "{flag}");
    }
    let mut arguments = base.to_vec();
    arguments.extend(["--turn-id", "turn-7", "--msg-idx", "0"]);
    succeeded(&fixture.run(&arguments)?);
    let text = fs::read_to_string(&card)?;
    assert!(text.contains("  Turn-ID: turn-7\n  Msg-Idx: 0\n"));
    succeeded(&fixture.run(&["check"])?);
    Ok(())
}

// C172

#[test]
fn todo_refuses_context_and_scope_and_gate_headings() -> Result<()> {
    let fixture = Fixture::new()?;
    let card = fixture.card_path(149);
    let before = fs::read_to_string(&card)?;
    for (id, heading) in [
        ("org:context-149", "Context"),
        ("org:scope-149", "Scope and gate"),
    ] {
        let error = failed(&fixture.run(&["todo", "notes/C149/index.org", id, "DONE"])?);
        assert!(error.contains(heading), "{error}");
        assert!(error.contains("C149/index.org"), "{error}");
        assert_eq!(fs::read_to_string(&card)?, before);
    }
    succeeded(&fixture.run(&["check"])?);
    succeeded(&fixture.run(&["149"])?);
    Ok(())
}

// C173

#[test]
fn closeout_without_archive_meta_leaves_every_file_unchanged() -> Result<()> {
    let fixture = Fixture::new()?;
    finish(&fixture)?;
    let archive = fixture.notes.join("main/archive-log.org");
    fs::write(
        &archive,
        "* Archive\n:PROPERTIES:\n:ID: org:archive\n:ADDED: [2026-10-04 Sun]\n:END:\n",
    )?;
    let before = fixture.state(&[149])?;
    let error = failed(&fixture.run(&["set", "149", "done", "--note", "result X"])?);
    assert!(error.contains("archive-log.org"), "{error}");
    assert_eq!(fixture.state(&[149])?, before);

    // With a valid archive the same closeout applies every step once.
    fs::write(&archive, ARCHIVE)?;
    succeeded(&fixture.run(&["set", "149", "done", "--note", "result X"])?);
    let card = fs::read_to_string(fixture.card_path(149))?;
    assert!(card.contains(":TODO_STATE: DONE"));
    assert!(!fixture.notes.join("main/next/C149").is_symlink());
    assert!(!fs::read_to_string(fixture.notes.join("main/sequence.org"))?.contains("C149"));
    assert!(fs::read_to_string(&archive)?.contains("[[file:../C149/index.org][C149]] — result X"));
    succeeded(&fixture.run(&["check"])?);
    Ok(())
}

#[test]
fn directory_at_status_link_path_fails_before_any_write() -> Result<()> {
    let fixture = Fixture::new()?;
    let occupied = fixture.notes.join("main/active/C149");
    fs::create_dir(&occupied)?;
    let before = fixture.state(&[149])?;
    let error = failed(&fixture.run(&["set", "149", "started"])?);
    assert!(error.contains("notes/main/active/C149"), "{error}");
    assert_eq!(fixture.state(&[149])?, before);
    assert!(fixture.notes.join("main/next/C149").is_symlink());
    Ok(())
}

#[test]
fn wrong_target_status_link_fails_before_any_write() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(150)?;
    let link = fixture.notes.join("main/next/C149");
    fs::remove_file(&link)?;
    std::os::unix::fs::symlink("../../C150", &link)?;
    let before = fixture.state(&[149, 150])?;
    let error = failed(&fixture.run(&["set", "149", "waiting", "--note", "blocked"])?);
    assert!(error.contains("notes/main/next/C149"), "{error}");
    assert_eq!(fixture.state(&[149, 150])?, before);
    Ok(())
}

/// Each later step fails after earlier writes; the journal restores the card,
/// status links, sequence and archive.
#[test]
fn injected_write_failures_roll_back_every_step() -> Result<()> {
    let fixture = Fixture::new()?;
    if !permissions_enforced(fixture.directory.path())? {
        return Ok(());
    }
    let lane = fixture.notes.join("main");
    // Create the lane lock directory before the lane is made read-only.
    succeeded(&fixture.run(&["check"])?);

    // Link step: active/ cannot accept the new link after next/ was removed.
    let active = lane.join("active");
    let before = fixture.state(&[149])?;
    fs::set_permissions(&active, fs::Permissions::from_mode(0o500))?;
    let result = fixture.run(&["set", "149", "started"]);
    fs::set_permissions(&active, fs::Permissions::from_mode(0o700))?;
    let error = failed(&result?);
    assert!(error.contains("notes/main/active/C149"), "{error}");
    assert_eq!(fixture.state(&[149])?, before);

    // Sequence step: the lane directory refuses the sequence rewrite.
    for (args, step) in [
        (vec!["set", "149", "started"], "sequence.org"),
        (
            vec!["set", "149", "done", "--note", "result"],
            "archive-log.org",
        ),
    ] {
        if step == "archive-log.org" {
            // Leave only the archive write: the card is no longer sequenced.
            finish(&fixture)?;
            succeeded(&fixture.run(&["set", "149", "next"])?);
        }
        let before = fixture.state(&[149])?;
        fs::set_permissions(&lane, fs::Permissions::from_mode(0o500))?;
        let result = fixture.run(&args);
        fs::set_permissions(&lane, fs::Permissions::from_mode(0o700))?;
        let error = failed(&result?);
        assert!(error.contains(step), "{step}: {error}");
        assert_eq!(fixture.state(&[149])?, before, "{step}");
        if step == "sequence.org" {
            succeeded(&fixture.run(&["set", "149", "started"])?);
        }
    }
    succeeded(&fixture.run(&["check"])?);
    Ok(())
}

#[test]
fn interrupted_checkout_local_transition_is_reported_and_repaired() -> Result<()> {
    let fixture = Fixture::new()?;
    for arguments in [
        vec!["init", "-q"],
        vec!["config", "commit.gpgsign", "false"],
        vec!["config", "tag.gpgsign", "false"],
        vec!["config", "user.name", "Fixture"],
        vec!["config", "user.email", "fixture@example.invalid"],
        vec!["add", "."],
        vec!["commit", "-qm", "Fixture baseline"],
    ] {
        succeeded(
            &Command::new("git")
                .current_dir(&fixture.root)
                .args(arguments)
                .output()?,
        );
    }
    // A crash after the card edit leaves the journal and a changed card.
    // The first transition creates the lane lock beside the journal path.
    succeeded(&fixture.run(&["set", "149", "next"])?);
    let card = fixture.card_path(149);
    let before = fs::read_to_string(&card)?;
    let lane = fixture.notes.join("main");
    let journals: Vec<_> = fs::read_dir(fixture.root.join(".git/c-lanes"))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    let lock = journals
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "lock"))
        .expect("lane lock");
    let journal = lock.with_extension("json");
    let receipt = serde_json::json!({
        "lane": lane.canonicalize()?.to_string_lossy(),
        "files": {card.canonicalize()?.to_string_lossy().to_string(): before},
        "links": {},
    });
    fs::write(&journal, serde_json::to_string(&receipt)?)?;
    fs::write(
        &card,
        before.replace(":TODO_STATE: TODO", ":TODO_STATE: DONE"),
    )?;
    assert!(failed(&fixture.run(&["set", "149", "started"])?).contains("c repair"));
    assert!(failed(&fixture.run(&["check"])?).contains("c repair"));
    succeeded(&fixture.run(&["repair", "--lane", "main"])?);
    assert_eq!(fs::read_to_string(&card)?, before);
    assert!(!journal.exists());
    succeeded(&fixture.run(&["check"])?);
    Ok(())
}

#[test]
fn multi_card_clock_checks_every_card_before_writing_any() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(150)?;
    // C150 has an Org clock opened outside c (no CLOCK_SESSION_ID).
    let path = fixture.card_path(150);
    let text = fs::read_to_string(&path)?;
    fs::write(
        &path,
        text.replacen(
            ":END:\n",
            ":END:\n:CLOCK:\nCLOCK: [2026-10-04 Sun 10:00]\n:END:\n",
            1,
        ),
    )?;
    let before = fixture.state(&[149, 150])?;
    let error = failed(&fixture.run(&["clock-in", "149", "150"])?);
    assert!(error.contains("C150"), "{error}");
    assert_eq!(fixture.state(&[149, 150])?, before);
    succeeded(&fixture.run(&["clock-in", "149"])?);
    assert!(fs::read_to_string(fixture.card_path(149))?.contains(":CLOCK_SESSION_ID:"));
    Ok(())
}

// C179
fn initialize_fixture_git(root: &Path) -> Result<()> {
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.name", "Fixture"],
        vec!["config", "user.email", "fixture@example.invalid"],
        vec!["config", "commit.gpgsign", "false"],
        vec!["add", "."],
        vec!["commit", "-qm", "Fixture"],
    ] {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "git fixture: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

fn finish(fixture: &Fixture) -> Result<()> {
    succeeded(&fixture.run(&[
        "todo",
        fixture.card_path(149).to_str().unwrap(),
        "org:task-149",
        "DONE",
    ])?);
    Ok(())
}

#[test]
fn closeouts_ignore_incidental_links_and_preserve_reopened_history() -> Result<()> {
    for (scheduled, shared) in [(false, false), (true, false), (false, true), (true, true)] {
        let fixture = Fixture::new()?;
        if shared {
            let store = fixture.directory.path().join("notes-store");
            fs::rename(&fixture.notes, &store)?;
            std::os::unix::fs::symlink(&store, &fixture.notes)?;
            fs::write(
                fixture.root.join(".c.toml"),
                "[project]\nid=\"fixture\"\n[notes]\npath=\"notes\"\nmode=\"shared\"\n",
            )?;
            fs::write(
                store.join("codex-task-id-allocations.json"),
                serde_json::to_string(&serde_json::json!({
                    "schema": "codex-task-id-allocations-v1", "next_id": 150,
                    "allocations": [{"sequence": 1, "kind": "legacy-bootstrap", "first": 1,
                        "last": 149, "count": 149, "lane": "legacy", "purpose": "fixture"}]
                }))?,
            )?;
            initialize_fixture_git(&fixture.root)?;
            initialize_fixture_git(&store)?;
            succeeded(&fixture.run(&["worktree", "init"])?);
        } else {
            initialize_fixture_git(&fixture.root)?;
        }
        if scheduled {
            fs::write(
                fixture.notes.join("main/index.org"),
                "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane-meta\n:ADDED: [2026-10-09 Fri]\n:SCHEDULING_SCHEMA: 1\n:END:\n* Main\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-10-09 Fri]\n:END:\n",
            )?;
        }
        let archive = fixture.notes.join("main/archive-log.org");
        let history = format!(
            "{ARCHIVE}- [2026-10-01 Thu] [[file:../C150/index.org][C150]] — mentions [[file:../C149/index.org][C149]]\n"
        );
        fs::write(&archive, &history)?;
        finish(&fixture)?;
        succeeded(&fixture.run(&["set", "149", "done", "--note", "first result"])?);
        let first = fs::read_to_string(&archive)?;
        assert!(first.starts_with(&history));
        assert!(first.contains("[C149]] — first result"), "{first}");
        let before = fixture.state(&[149])?;
        let repeat = fixture.run(&["set", "149", "done"])?;
        succeeded(&repeat);
        assert!(String::from_utf8_lossy(&repeat.stdout).contains("already"));
        assert_eq!(fixture.state(&[149])?, before);
        assert!(
            failed(&fixture.run(&["set", "149", "done", "--note", "discarded"])?)
                .contains("unchanged state")
        );
        assert_eq!(fixture.state(&[149])?, before);
        succeeded(&fixture.run(&[
            "set",
            "149",
            "started",
            "--reopen",
            "--note",
            "new evidence",
        ])?);
        succeeded(&fixture.run(&["set", "149", "done", "--note", "second result"])?);
        let second = fs::read_to_string(&archive)?;
        assert!(second.starts_with(&first));
        assert!(second.contains("[C149]] — second result"), "{second}");
        assert_eq!(second.matches("[C149]] —").count(), 2);
    }
    Ok(())
}

#[test]
fn done_failures_are_distinct_and_cancelled_can_keep_open_tasks() -> Result<()> {
    let fixture = Fixture::new()?;
    let before = fixture.state(&[149])?;
    assert!(failed(&fixture.run(&["set", "149", "done"])?).contains("result note"));
    assert!(
        failed(&fixture.run(&["set", "149", "done", "--note", "superseded"])?)
            .contains("unfinished task")
    );
    assert_eq!(fixture.state(&[149])?, before);
    succeeded(&fixture.run(&["set", "149", "started"])?);
    succeeded(&fixture.run(&["clock-in", "149"])?);
    let clocked = fixture.state(&[149])?;
    assert!(
        failed(&fixture.run(&["set", "149", "done", "--note", "result"])?).contains("open clock")
    );
    assert_eq!(fixture.state(&[149])?, clocked);
    succeeded(&fixture.run(&["clock-out", "149"])?);
    succeeded(&fixture.run(&["set", "149", "cancelled", "--note", "superseded"])?);
    assert!(fs::read_to_string(fixture.card_path(149))?.contains("* TODO Task"));
    assert!(
        fs::read_to_string(fixture.notes.join("main/archive-log.org"))?
            .contains("CANCELLED: superseded")
    );
    Ok(())
}

#[test]
fn done_rejects_creation_placeholders_but_ignores_literal_and_commented_tasks() -> Result<()> {
    let fixture = Fixture::new()?;
    finish(&fixture)?;
    let path = fixture.card_path(149);
    let good = fs::read_to_string(&path)?;
    for placeholder in [
        "Define allowed paths and acceptance evidence before implementation.",
        "Refine this headline into a short, concrete outcome or unit of work before\ndispatch. Put dependencies in Context and detailed steps and the stopping\ncondition in this task body.",
    ] {
        fs::write(&path, good.replace("Fixture only", placeholder))?;
        let before = fixture.state(&[149])?;
        assert!(
            failed(&fixture.run(&["set", "149", "done", "--note", "result"])?)
                .contains("creation placeholder")
        );
        assert_eq!(fixture.state(&[149])?, before);
    }
    fs::write(
        &path,
        good + "#+begin_example\n* TODO Literal\nDefine allowed paths and acceptance evidence before implementation.\n#+end_example\n* COMMENT Hidden :tag:\n:PROPERTIES:\n:ID: hidden\n:ADDED: [2026-10-09 Fri]\n:END:\n** TODO Ignored\n:PROPERTIES:\n:ID: ignored\n:ADDED: [2026-10-09 Fri]\n:END:\n",
    )?;
    succeeded(&fixture.run(&["set", "149", "done", "--note", "real result"])?);
    Ok(())
}

#[test]
fn reopen_guards_and_same_state_notes_leave_files_unchanged() -> Result<()> {
    let fixture = Fixture::new()?;
    initialize_fixture_git(&fixture.root)?;
    for args in [
        vec!["set", "149", "todo", "--note", "reason"],
        vec!["set", "149", "started", "--reopen", "--note", "reason"],
    ] {
        let before = fixture.state(&[149])?;
        failed(&fixture.run(&args)?);
        assert_eq!(fixture.state(&[149])?, before);
    }
    succeeded(&fixture.run(&["set", "149", "cancelled", "--note", "stopped"])?);
    for args in [
        vec!["set", "149", "started"],
        vec!["set", "149", "next", "--reopen", "--note", "reason"],
        vec!["set", "149", "started", "--reopen", "--note", " "],
    ] {
        let before = fixture.state(&[149])?;
        failed(&fixture.run(&args)?);
        assert_eq!(fixture.state(&[149])?, before);
    }
    succeeded(&fixture.run(&["set", "149", "started", "--reopen", "--note", "reviewed"])?);
    Ok(())
}

#[test]
fn archive_preserves_crlf_bottom_metadata_and_all_previous_results() -> Result<()> {
    let fixture = Fixture::new()?;
    finish(&fixture)?;
    let archive = fixture.notes.join("main/archive-log.org");
    let meta = "* meta\r\n:PROPERTIES:\r\n:ID: archive-meta\r\n:ADDED: [2026-10-09 Fri]\r\n:END:";
    let body = "* Archive\r\n:PROPERTIES:\r\n:ID: archive-body\r\n:ADDED: [2026-10-09 Fri]\r\n:END:\r\n- [2026-10-01 Thu] [[file:../C149/index.org][C149]] — original result\r\n";
    fs::write(&archive, format!("{body}{meta}"))?;
    succeeded(&fixture.run(&["set", "149", "done", "--note", "new result"])?);
    let text = fs::read_to_string(&archive)?;
    assert!(text.starts_with(body));
    assert!(text.ends_with(meta));
    assert!(text.contains("[C149]] — new result\r\n"));
    assert!(!text.replace("\r\n", "").contains('\n'));
    Ok(())
}

#[test]
fn done_respects_custom_declared_task_completion_keywords() -> Result<()> {
    let fixture = Fixture::new()?;
    let path = fixture.card_path(149);
    fs::write(
        &path,
        fs::read_to_string(&path)?
            .replace(
                "#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED",
                "#+TODO: OPEN | RESOLVED",
            )
            .replace("* TODO Task", "* OPEN [#A] Task :tag:"),
    )?;
    let before = fixture.state(&[149])?;
    assert!(
        failed(&fixture.run(&["set", "149", "done", "--note", "result"])?)
            .contains("unfinished tasks")
    );
    assert_eq!(fixture.state(&[149])?, before);
    succeeded(&fixture.run(&["todo", path.to_str().unwrap(), "org:task-149", "RESOLVED"])?);
    succeeded(&fixture.run(&["set", "149", "done", "--note", "result"])?);
    Ok(())
}

/// Primary retains lane coordination while an assigned checkout owns its new
/// contract. This never makes an arbitrary broken status link acceptable.
#[test]
fn check_resolves_only_registered_foreign_card_status_links() -> Result<()> {
    use cards::{allocator, coordination, git, project::Project};
    let fixture = Fixture::new()?;
    fixture.card(150)?;
    let ledger = serde_json::json!({
        "schema": allocator::SCHEMA,
        "next_id": 151,
        "allocations": [{
            "sequence": 1, "kind": "legacy-bootstrap", "first": 1,
            "last": 150, "count": 150, "lane": "main", "purpose": "fixture"
        }]
    });
    fs::write(
        fixture.notes.join(allocator::LEDGER),
        serde_json::to_string(&ledger)?,
    )?;
    git::run(&fixture.root, &["init", "-q"])?;
    git::run(&fixture.root, &["config", "user.name", "Test"])?;
    git::run(
        &fixture.root,
        &["config", "user.email", "test@example.invalid"],
    )?;
    git::run(&fixture.root, &["config", "commit.gpgsign", "false"])?;
    git::run(&fixture.root, &["add", "."])?;
    git::run(&fixture.root, &["commit", "-qm", "Base"])?;
    let project = Project::new(&fixture.root, None)?;
    coordination::initialize(&project)?;
    let worktree = fixture.directory.path().join("task");
    git::run(
        &fixture.root,
        &[
            "worktree",
            "add",
            "-qb",
            "task-C150",
            worktree.to_str().unwrap(),
        ],
    )?;
    fs::remove_dir_all(fixture.notes.join("C150"))?;
    let error = failed(&fixture.run(&["check"])?);
    assert!(
        error.contains("valid registered task checkout: C150"),
        "{error}"
    );

    coordination::assign(&project, "C150", &worktree)?;
    let card = worktree.join("notes/C150/index.org");
    let before = fs::read(&card)?;
    let link = fixture.notes.join("main/next/C150");
    succeeded(&fixture.run(&["check"])?);
    assert!(!fixture.notes.join("C150").exists());
    assert_eq!(fs::read(&card)?, before);
    assert_eq!(fs::read_link(&link)?, Path::new("../../C150"));

    for target in ["../../C151", "../../missing/../C150"] {
        fs::remove_file(&link)?;
        std::os::unix::fs::symlink(target, &link)?;
        let error = failed(&fixture.run(&["check"])?);
        assert!(error.contains("bad status link"), "{error}");
    }
    fs::remove_file(&link)?;
    std::os::unix::fs::symlink("../../C150", &link)?;

    fs::rename(&card, card.with_extension("saved"))?;
    let error = failed(&fixture.run(&["check"])?);
    assert!(
        error.contains("valid registered task checkout: C150"),
        "{error}"
    );
    fs::rename(card.with_extension("saved"), &card)?;
    git::run(&worktree, &["switch", "-qc", "wrong-owner-branch"])?;
    let error = failed(&fixture.run(&["check"])?);
    assert!(error.contains("unassigned worktree"), "{error}");
    Ok(())
}
