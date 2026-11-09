//! Parked cards: the `parked` file tag, its own group in the overviews, and
//! the park and unpark commands.

mod common;

use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
    notes: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("application");
        let notes = root.join("notes");
        fs::create_dir_all(notes.join("main/active"))?;
        fs::create_dir_all(notes.join("main/next"))?;
        fs::write(root.join("AGENTS.md"), "Parked fixture\n")?;
        let stamp = |name: &str| {
            format!("* {name}\n:PROPERTIES:\n:ID: org:{name}\n:ADDED: [2026-10-04 Sun]\n:END:\n")
        };
        // The sequence is the authored order these overview tests assert.
        fs::write(
            notes.join("main/index.org"),
            common::active_sequence_lane_index("main", &stamp("Main")),
        )?;
        fs::write(
            notes.join("main/sequence.org"),
            stamp("Rows")
                + "- C1 Card 1\n  detail of one\n- C2 Card 2\n  detail of two\n- C3 Card 3\n",
        )?;
        fs::write(
            notes.join("main/archive-log.org"),
            stamp("Archive") + &stamp("COMMENT meta"),
        )?;
        let fixture = Self {
            directory,
            root,
            notes,
        };
        for id in 1..=3 {
            fixture.card(id, "")?;
        }
        Ok(fixture)
    }

    fn card(&self, id: u64, header: &str) -> Result<()> {
        let directory = self.notes.join(format!("C{id}"));
        fs::create_dir_all(&directory)?;
        fs::write(
            directory.join("index.org"),
            format!(
                "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: TODO\n:MODE: CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\n#+title: C{id} — Card {id}\n{header}* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nContext evidence\n"
            ),
        )?;
        let link = self.notes.join(format!("main/next/C{id}"));
        if link.is_symlink() {
            fs::remove_file(&link)?;
        }
        std::os::unix::fs::symlink(format!("../../C{id}"), link)?;
        Ok(())
    }

    fn card_path(&self, id: u64) -> PathBuf {
        self.notes.join(format!("C{id}/index.org"))
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        Ok(command(&self.root, self.directory.path())
            .args(arguments)
            .output()?)
    }

    fn ok(&self, arguments: &[&str]) -> Result<String> {
        let output = self.run(arguments)?;
        anyhow::ensure!(
            output.status.success(),
            "{arguments:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    }
}

fn command(cwd: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_c"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("USER", "fixture-human")
        .env("TERM", "xterm-256color")
        .current_dir(cwd);
    command
}

#[test]
fn filetags_with_other_tags_park_a_card_and_group_it_apart() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(2, "#+filetags: :foo:parked:\n")?;
    for view in [
        ["--plain", "next"],
        ["--plain", "status"],
        ["--plain", "list"],
    ] {
        let text = fixture.ok(&view)?;
        assert!(
            text.contains("** parked 1\n- C2 Card 2"),
            "{view:?}\n{text}"
        );
        assert!(text.contains("sequenced:2") || view[1] == "list", "{text}");
        assert!(!text.contains("detail of two"), "{text}");
        assert!(text.contains("detail of one"), "{text}");
        let todo = text.split("** todo").nth(1).unwrap_or("");
        let todo = todo.split("** parked").next().unwrap_or("");
        assert!(!todo.contains("C2"), "{text}");
    }
    let list = fixture.ok(&["--plain", "list", "--state", "parked"])?;
    assert!(list.contains("- C2 Card 2"), "{list}");
    assert!(!list.contains("** todo"), "{list}");
    let brief = fixture.ok(&["--plain", "2"])?;
    assert!(brief.contains("| todo | foo | parked |"), "{brief}");
    Ok(())
}

#[test]
fn park_and_unpark_log_provenance_and_keep_the_todo_state() -> Result<()> {
    let fixture = Fixture::new()?;
    assert!(
        fixture
            .ok(&["park", "1", "--note", "measure first"])?
            .contains("C1 parked")
    );
    let text = fs::read_to_string(fixture.card_path(1))?;
    assert!(
        text.contains("\n#+title: C1 — Card 1\n#+filetags: :parked:\n"),
        "{text}"
    );
    assert!(text.contains("- Card tag +parked"), "{text}");
    assert!(text.contains("Note: measure first"), "{text}");
    assert!(text.contains(":TODO_STATE: TODO"), "{text}");
    assert!(fixture.ok(&["park", "1"])?.contains("already parked"));
    fixture.ok(&["check"])?;
    assert!(
        fixture
            .ok(&["unpark", "1", "--note", "measured"])?
            .contains("C1 unparked")
    );
    let text = fs::read_to_string(fixture.card_path(1))?;
    assert!(!text.contains("#+filetags"), "{text}");
    assert!(text.contains("- Card tag -parked"), "{text}");
    assert!(text.contains(":TODO_STATE: TODO"), "{text}");
    assert!(fixture.ok(&["unpark", "1"])?.contains("not parked"));
    fixture.ok(&["check"])?;
    Ok(())
}

#[test]
fn other_tags_survive_park_and_unpark() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(3, "#+filetags: :foo:\n")?;
    fixture.ok(&["park", "3"])?;
    assert!(fs::read_to_string(fixture.card_path(3))?.contains("#+filetags: :foo:parked:\n"));
    fixture.ok(&["unpark", "3"])?;
    assert!(fs::read_to_string(fixture.card_path(3))?.contains("#+filetags: :foo:\n"));
    Ok(())
}

#[test]
fn malformed_filetags_fail_check_with_a_clear_message() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(2, "#+filetags: parked\n")?;
    let output = fixture.run(&["--plain", "check"])?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("malformed #+filetags"), "{stderr}");
    Ok(())
}

#[test]
fn parked_cards_pass_check_and_closed_cards_cannot_be_parked() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(2, "#+filetags: :parked:\n")?;
    fixture.ok(&["check"])?;
    fixture.ok(&["set", "3", "cancelled", "--note", "gone"])?;
    assert!(!fixture.run(&["park", "3"])?.status.success());
    Ok(())
}
