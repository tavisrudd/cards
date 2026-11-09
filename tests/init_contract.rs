//! C214: `c init` bootstraps a fresh Git repository so the first card is C1,
//! `c check` passes and a card closes end to end, without touching the index,
//! the checked-out branch or any user change.

use anyhow::{Context, Result};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SCOPE_PLACEHOLDER: &str =
    "Define allowed paths and acceptance evidence before implementation.";
const TASK_PLACEHOLDER: &str =
    "Refine this headline into a short, concrete outcome or unit of work before
dispatch. Put dependencies in Context and detailed steps and the stopping
condition in this task body.";

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// An empty Git repository with no commits.
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("project");
        fs::create_dir(&root)?;
        git(&root, &["init", "-q", "-b", "main"])?;
        for (key, value) in [
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.invalid"),
        ] {
            git(&root, &["config", key, value])?;
        }
        Ok(Self { directory, root })
    }

    fn run_in(&self, cwd: &Path, arguments: &[&str]) -> Result<Output> {
        Ok(Command::new(env!("CARGO_BIN_EXE_c"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.directory.path())
            .env("USER", "fixture-human")
            .env("TERM", "dumb")
            .current_dir(cwd)
            .args(arguments)
            .output()?)
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        self.run_in(&self.root, arguments)
    }

    /// Run `c` and require success, returning stdout.
    fn ok(&self, arguments: &[&str]) -> Result<String> {
        let output = self.run(arguments)?;
        anyhow::ensure!(
            output.status.success(),
            "c {arguments:?} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    }

    fn git(&self, arguments: &[&str]) -> Result<String> {
        git(&self.root, arguments)
    }

    fn read(&self, relative: &str) -> Result<String> {
        fs::read_to_string(self.root.join(relative)).with_context(|| relative.to_owned())
    }
}

fn git(root: &Path, arguments: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "git {arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The `:ID:` of the first heading whose line starts with `prefix`.
fn heading_id(text: &str, prefix: &str) -> Result<String> {
    let mut lines = text.lines().skip_while(|line| !line.starts_with(prefix));
    lines
        .find_map(|line| line.strip_prefix(":ID: "))
        .map(str::to_owned)
        .with_context(|| format!("no ID under {prefix}"))
}

#[test]
fn fresh_repository_initializes_and_closes_its_first_card() -> Result<()> {
    let fixture = Fixture::new()?;
    let receipt = fixture.ok(&["init"])?;
    assert!(receipt.contains("first card is C1"), "{receipt}");
    assert!(receipt.contains("AGENTS.md: starter"), "{receipt}");

    let agents = fixture.read("AGENTS.md")?;
    for step in [
        "c next",
        "c set ID started",
        "c set ID done --note RESULT",
        "c new TITLE --origin TEXT",
        "c check",
    ] {
        assert!(agents.contains(step), "AGENTS.md lacks {step}");
    }
    let index = fixture.read("notes/main/index.org")?;
    assert!(index.contains(":SCHEDULING_SCHEMA: 1"), "{index}");
    assert!(index.contains(":KIND: lane-entry"), "{index}");
    assert!(!fixture.root.join("notes/main/sequence.org").exists());
    assert!(
        !fixture
            .root
            .join("notes/codex-task-id-allocations.json")
            .exists()
    );
    // `c worktree init` adopts shared notes stores only; c init already
    // published this checkout-local project's coordination.
    let refused = fixture.run(&["worktree", "init"])?;
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("checkout-local projects get _meta_c_state from c init"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    for keep in ["notes/main/active/.gitignore", "notes/main/next/.gitignore"] {
        assert!(fixture.root.join(keep).is_file(), "{keep}");
    }

    // The only Git write is the coordination ref; the branch stays unborn.
    assert!(git(&fixture.root, &["rev-parse", "--verify", "HEAD"]).is_err());
    let state: Value = serde_json::from_str(
        &fixture.git(&["show", "refs/heads/_meta_c_state:coordination.json"])?,
    )?;
    assert_eq!(state["allocator"]["next_id"], 1);

    assert!(fixture.ok(&["check"])?.contains("PASS main"));
    assert!(
        fixture
            .ok(&["new", "First feature", "--origin", "Fixture"])?
            .contains("C1 created")
    );
    assert!(
        fixture
            .ok(&["next", "--print"])?
            .contains("C1 First feature")
    );
    fixture.ok(&["check"])?;

    fixture.ok(&["set", "1", "started"])?;
    let card_path = fixture.root.join("notes/C1/index.org");
    let card = fs::read_to_string(&card_path)?
        .replace(
            SCOPE_PLACEHOLDER,
            "Scope: fixture only. Gate: archive entry.",
        )
        .replace(TASK_PLACEHOLDER, "Wrote the first feature.");
    fs::write(&card_path, &card)?;
    let task = heading_id(&card, "* TODO First feature")?;
    fixture.ok(&["todo", "notes/C1/index.org", &task, "DONE"])?;
    fixture.ok(&["set", "1", "done", "--note", "First feature shipped"])?;

    let archive = fixture.read("notes/main/archive-log.org")?;
    assert!(
        archive.contains("[[file:../C1/index.org][C1]] — First feature shipped"),
        "{archive}"
    );
    fixture.ok(&["check"])?;
    assert!(
        fixture
            .ok(&["new", "Second", "--origin", "Fixture"])?
            .contains("C2 created")
    );
    Ok(())
}

#[test]
fn init_preserves_agents_md_and_user_changes() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.root.join("AGENTS.md"), "Existing guide\n")?;
    fs::write(fixture.root.join("tracked.txt"), "base\n")?;
    fixture.git(&["add", "."])?;
    fixture.git(&["commit", "-qm", "Baseline"])?;
    let head = fixture.git(&["rev-parse", "HEAD"])?;
    fs::write(fixture.root.join("tracked.txt"), "unstaged edit\n")?;
    fs::write(fixture.root.join("staged.txt"), "staged\n")?;
    fixture.git(&["add", "staged.txt"])?;
    fs::write(fixture.root.join("untracked.txt"), "untracked\n")?;
    let status = fixture.git(&["status", "--porcelain"])?;

    let receipt = fixture.ok(&["init", "--lane", "work"])?;
    assert!(
        receipt.contains("AGENTS.md exists and was left unchanged"),
        "{receipt}"
    );
    assert_eq!(fixture.read("AGENTS.md")?, "Existing guide\n");
    assert!(fixture.root.join("notes/work/index.org").is_file());

    assert_eq!(fixture.git(&["rev-parse", "HEAD"])?, head);
    assert_eq!(
        fixture.git(&["diff", "--cached", "--name-only"])?,
        "staged.txt\n"
    );
    let after = fixture.git(&["status", "--porcelain"])?;
    assert_eq!(
        after.replace("?? notes/\n", ""),
        status,
        "init changed user state"
    );
    assert_eq!(fixture.read("tracked.txt")?, "unstaged edit\n");
    fixture.ok(&["check"])?;
    assert!(
        fixture
            .ok(&["new", "Work", "--origin", "Fixture"])?
            .contains("C1 created")
    );
    Ok(())
}

#[test]
fn init_refuses_existing_stores_without_writing() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir(fixture.root.join("notes"))?;
    let output = fixture.run(&["init"])?;
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("already exists"),
        "{}",
        stderr(&output)
    );
    assert!(!fixture.root.join("AGENTS.md").exists());
    assert!(fs::read_dir(fixture.root.join("notes"))?.next().is_none());
    fs::remove_dir(fixture.root.join("notes"))?;

    // A second init sees the store the first one created.
    fixture.ok(&["init"])?;
    let before = fixture.git(&["rev-parse", "refs/heads/_meta_c_state"])?;
    let output = fixture.run(&["init"])?;
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("already exists"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fixture.git(&["rev-parse", "refs/heads/_meta_c_state"])?,
        before
    );

    let invalid = Fixture::new()?;
    let output = invalid.run(&["init", "--lane", "Bad Lane"])?;
    assert!(!output.status.success());
    assert!(!invalid.root.join("notes").exists());
    Ok(())
}

#[test]
fn init_refuses_outside_git_and_in_linked_worktrees() -> Result<()> {
    let fixture = Fixture::new()?;
    let plain = fixture.directory.path().join("plain");
    fs::create_dir(&plain)?;
    let output = fixture.run_in(&plain, &["init"])?;
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("requires a Git work tree"),
        "{}",
        stderr(&output)
    );
    assert!(fs::read_dir(&plain)?.next().is_none());

    fs::write(fixture.root.join("README"), "base\n")?;
    fixture.git(&["add", "README"])?;
    fixture.git(&["commit", "-qm", "Baseline"])?;
    let linked = fixture.directory.path().join("linked");
    fixture.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "task",
        linked.to_str().unwrap(),
    ])?;
    let output = fixture.run_in(&linked, &["init"])?;
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("primary checkout"),
        "{}",
        stderr(&output)
    );
    assert!(!linked.join("notes").exists() && !linked.join("AGENTS.md").exists());
    assert!(!fixture.root.join("notes").exists());
    Ok(())
}

#[test]
fn init_help_works_outside_a_project() -> Result<()> {
    let fixture = Fixture::new()?;
    let help = fixture.ok(&["init", "--help"])?;
    assert!(help.contains("Example: c init"), "{help}");
    let top = fixture.ok(&["--help"])?;
    assert!(top.contains("c init"), "{top}");
    Ok(())
}
