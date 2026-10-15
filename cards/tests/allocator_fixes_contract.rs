//! C174: stale or retired legacy ledgers never hand out existing IDs, and the
//! legacy reservation path is serialized against migration and rolls back a
//! failed ledger commit. Every fixture lives in a temporary Git repository.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

const MIGRATED_MISSING: &str = "coordination migrated to _meta_c_state, which is missing here; fetch _meta_c_state or allocate from the primary checkout";
const LEDGER: &str = "notes/codex-task-id-allocations.json";

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// A committed legacy lane whose ledger issues `next_id` next.
    fn new(next_id: u64, cards: &[u64]) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("primary");
        let notes = root.join("notes");
        for lane in ["main/active", "main/next"] {
            fs::create_dir_all(notes.join(lane))?;
            fs::write(notes.join(lane).join(".gitignore"), "# keep\n")?;
        }
        fs::write(root.join("AGENTS.md"), "Allocator fixture\n")?;
        for name in ["index", "sequence", "archive-log"] {
            fs::write(
                notes.join(format!("main/{name}.org")),
                format!(
                    "* {name}\n:PROPERTIES:\n:ID: org:lane-{name}\n:ADDED: [2026-10-05 Mon]\n:END:\n"
                ),
            )?;
        }
        let fixture = Self { directory, root };
        for id in cards {
            fixture.card(*id)?;
        }
        fixture.write_ledger(&ledger(next_id))?;
        git_init(&fixture.root)?;
        fixture.git(&["add", "."])?;
        fixture.git(&["commit", "-qm", "Fixture baseline"])?;
        Ok(fixture)
    }

    fn card(&self, id: u64) -> Result<()> {
        let directory = self.root.join(format!("notes/C{id}"));
        fs::create_dir_all(&directory)?;
        fs::write(
            directory.join("index.org"),
            format!(
                "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: TODO\n:MODE: CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-05 Mon]\n:END:\n#+title: C{id} — Fixture\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-05 Mon]\n:END:\nFixture\n"
            ),
        )?;
        std::os::unix::fs::symlink(
            format!("../../C{id}"),
            self.root.join(format!("notes/main/next/C{id}")),
        )?;
        Ok(())
    }

    fn write_ledger(&self, state: &Value) -> Result<()> {
        fs::write(
            self.root.join(LEDGER),
            serde_json::to_string_pretty(state)? + "\n",
        )?;
        Ok(())
    }

    fn ledger(&self) -> Result<Value> {
        Ok(serde_json::from_str(&fs::read_to_string(
            self.root.join(LEDGER),
        )?)?)
    }

    fn git(&self, arguments: &[&str]) -> Result<String> {
        git(&self.root, arguments)
    }

    fn command(&self, cwd: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_c"));
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.directory.path())
            .env("USER", "fixture-human")
            .env("TERM", "dumb")
            .current_dir(cwd);
        command
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        Ok(self.command(&self.root).args(arguments).output()?)
    }

    fn head(&self) -> Result<String> {
        self.git(&["rev-parse", "HEAD"])
    }
}

fn ledger(next_id: u64) -> Value {
    json!({
        "schema": "codex-task-id-allocations-v1",
        "next_id": next_id,
        "allocations": [{
            "sequence": 1,
            "kind": "legacy-bootstrap",
            "first": 1,
            "last": next_id - 1,
            "count": next_id - 1,
            "lane": "legacy",
            "purpose": "fixture bootstrap",
        }],
    })
}

fn git_init(root: &Path) -> Result<()> {
    git(root, &["init", "-q", "-b", "main"])?;
    git(root, &["config", "commit.gpgsign", "false"])?;
    git(root, &["config", "tag.gpgsign", "false"])?;
    git(root, &["config", "user.name", "Fixture"])?;
    git(root, &["config", "user.email", "fixture@example.invalid"])?;
    Ok(())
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
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn success(output: Output) -> Result<String> {
    anyhow::ensure!(
        output.status.success(),
        "command failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn failure(output: Output) -> String {
    assert!(
        !output.status.success(),
        "command unexpectedly passed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Install an executable script without this process ever holding a writable
/// descriptor for it. Test threads fork concurrently; a child forked while
/// such a descriptor is open keeps the file "busy" until it execs, and
/// executing the script then fails with ETXTBSY. `install` writes the final
/// file in its own process, which has exited before the script is used.
fn install_script(path: &Path, body: &str) -> Result<()> {
    let staged = path.with_file_name(format!(
        "{}.staged",
        path.file_name().context("script name")?.to_string_lossy()
    ));
    fs::write(&staged, body)?;
    let status = Command::new("install")
        .args(["-m", "755"])
        .arg(&staged)
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "install {} failed", path.display());
    fs::remove_file(staged)?;
    Ok(())
}

#[test]
fn existing_target_card_refuses_reservation_without_burning_an_id() -> Result<()> {
    // The clone-of-origin shape: ledger next C3, cards already run to C5.
    let fixture = Fixture::new(3, &[1, 2, 3, 4, 5])?;
    let head = fixture.head()?;
    for _ in 0..2 {
        let error = failure(fixture.run(&["new", "Collides", "--origin", "test"])?);
        assert!(error.contains("C3 already exists"), "{error}");
        assert!(!error.contains("os error 17"), "{error}");
    }
    assert_eq!(fixture.head()?, head, "no reservation commit may be made");
    assert_eq!(fixture.ledger()?["next_id"], 3);
    assert!(
        fixture
            .git(&["status", "--porcelain", "--", LEDGER])?
            .is_empty()
    );
    let error = failure(fixture.run(&[
        "allocator",
        "reserve",
        "--count",
        "1",
        "--lane",
        "main",
        "--purpose",
        "x",
    ])?);
    assert!(error.contains("C3 already exists"), "{error}");
    Ok(())
}

#[test]
fn stale_ledger_fails_allocation_and_both_checks() -> Result<()> {
    // Next C3 is free, but C7 exists: the ledger is behind the notes store.
    let fixture = Fixture::new(3, &[1, 2, 7])?;
    let head = fixture.head()?;
    let error = failure(fixture.run(&["new", "Behind", "--origin", "test"])?);
    assert!(
        error.contains("is stale: next ID C3 is not above existing card C7"),
        "{error}"
    );
    assert!(error.contains("fetch _meta_c_state"), "{error}");
    assert_eq!(fixture.head()?, head);
    assert!(!fixture.root.join("notes/C3").exists());
    for check in [
        &["allocator", "check"][..],
        &["allocator", "peek"],
        &["check"],
    ] {
        let error = failure(fixture.run(check)?);
        assert!(error.contains("is stale"), "{check:?}: {error}");
    }
    // Migration refuses to seed _meta_c_state from a stale ledger.
    let error = failure(fixture.run(&["worktree", "init"])?);
    assert!(error.contains("is stale"), "{error}");
    assert!(
        fixture
            .git(&["branch", "--list", "_meta_c_state"])?
            .is_empty()
    );
    Ok(())
}

#[test]
fn init_marks_ledger_and_a_clone_without_meta_refuses_clearly() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2])?;
    success(fixture.run(&["worktree", "init"])?)?;
    assert_eq!(fixture.ledger()?["migrated_to"], "_meta_c_state");
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%s"])?,
        "Mark allocation ledger migrated to _meta_c_state"
    );
    assert_eq!(
        fixture.git(&["show", "--name-only", "--format=", "HEAD"])?,
        LEDGER
    );
    assert!(fixture.git(&["status", "--porcelain"])?.is_empty());
    // Idempotent: a second init makes no further commit.
    let head = fixture.head()?;
    success(fixture.run(&["worktree", "init"])?)?;
    assert_eq!(fixture.head()?, head);
    // Primary still allocates from _meta_c_state and passes both checks.
    assert!(success(fixture.run(&["new", "Primary", "--origin", "test"])?)?.contains("C3"));
    success(fixture.run(&["allocator", "check"])?)?;
    success(fixture.run(&["check"])?)?;

    // A clone of main has no local _meta_c_state, only the marked ledger.
    let clone = fixture.directory.path().join("clone");
    git(
        fixture.directory.path(),
        &[
            "clone",
            "-q",
            fixture.root.to_str().context("path")?,
            "clone",
        ],
    )?;
    git(&clone, &["config", "commit.gpgsign", "false"])?;
    git(&clone, &["config", "tag.gpgsign", "false"])?;
    let head = git(&clone, &["rev-parse", "HEAD"])?;
    for arguments in [
        &["new", "Clone", "--origin", "test"][..],
        &[
            "allocator",
            "reserve",
            "--count",
            "1",
            "--lane",
            "main",
            "--purpose",
            "x",
        ],
        &["allocator", "check"],
        &["worktree", "init"],
    ] {
        let error = failure(fixture.command(&clone).args(arguments).output()?);
        assert!(error.contains(MIGRATED_MISSING), "{arguments:?}: {error}");
    }
    assert_eq!(git(&clone, &["rev-parse", "HEAD"])?, head);
    assert!(git(&clone, &["branch", "--list", "_meta_c_state"])?.is_empty());
    // A retired ledger is not authoritative, so c check itself still passes.
    success(fixture.command(&clone).arg("check").output()?)?;
    Ok(())
}

#[test]
fn init_retires_the_stale_ledger_of_an_already_migrated_repository() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2])?;
    success(fixture.run(&["worktree", "init"])?)?;
    // Recreate the pre-fix shape: _meta_c_state exists, ledger unmarked and behind.
    fixture.write_ledger(&ledger(3))?;
    fixture.git(&["commit", "-qam", "Unmarked ledger"])?;
    for _ in 0..3 {
        success(fixture.run(&["new", "Orphan", "--origin", "test"])?)?;
    }
    assert!(fixture.ledger()?.get("migrated_to").is_none());
    success(fixture.run(&["check"])?)?;
    success(fixture.run(&["worktree", "init"])?)?;
    assert_eq!(fixture.ledger()?["migrated_to"], "_meta_c_state");
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%s"])?,
        "Mark allocation ledger migrated to _meta_c_state"
    );
    assert_eq!(success(fixture.run(&["allocator", "peek"])?)?.trim(), "C6");
    Ok(())
}

#[test]
fn failed_ledger_commit_restores_the_ledger_and_allocation_continues() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2])?;
    // Hooks and signing are bypassed like the orphan write.
    let hooks = fixture.directory.path().join("hooks");
    fs::create_dir(&hooks)?;
    for hook in ["pre-commit", "commit-msg"] {
        let path = hooks.join(hook);
        install_script(&path, "#!/bin/sh\nexit 1\n")?;
    }
    fixture.git(&["config", "core.hooksPath", hooks.to_str().context("path")?])?;
    fixture.git(&["config", "commit.gpgsign", "true"])?;
    fixture.git(&["config", "gpg.program", "false"])?;
    assert!(success(fixture.run(&["new", "Hooked", "--origin", "test"])?)?.contains("C3"));
    assert!(
        fixture
            .git(&["status", "--porcelain", "--", LEDGER])?
            .is_empty()
    );

    // Make the commit itself fail: no usable identity.
    fixture.git(&["config", "--unset", "user.name"])?;
    fixture.git(&["config", "--unset", "user.email"])?;
    fixture.git(&["config", "user.useConfigOnly", "true"])?;
    let head = fixture.head()?;
    let error = failure(fixture.run(&["new", "Unsigned", "--origin", "test"])?);
    assert!(error.contains("rolled back"), "{error}");
    assert_eq!(fixture.head()?, head);
    assert!(
        fixture
            .git(&["status", "--porcelain", "--", LEDGER])?
            .is_empty()
    );
    assert_eq!(fixture.ledger()?["next_id"], 4);
    assert!(!fixture.root.join("notes/C4").exists());

    fixture.git(&["config", "user.name", "Fixture"])?;
    fixture.git(&["config", "user.email", "fixture@example.invalid"])?;
    assert!(success(fixture.run(&["new", "Recovered", "--origin", "test"])?)?.contains("C4"));
    Ok(())
}

/// Wait until some process is blocked on an flock of `path` (Linux /proc/locks).
#[cfg(target_os = "linux")]
fn wait_for_lock_waiter(path: &Path) -> Result<()> {
    let inode = fs::metadata(path)?.ino();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let locks = fs::read_to_string("/proc/locks")?;
        if locks
            .lines()
            .any(|line| line.contains("->") && line.contains(&format!(":{inode} ")))
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::bail!("no process waited for {}", path.display())
}

#[test]
#[cfg(target_os = "linux")]
fn legacy_reserve_rechecks_migration_under_the_allocator_lock() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2])?;
    let common = fixture.root.join(".git");
    let lock_path = common.join("codex-task-id-allocations.lock");
    let held = cards::store::lock_file(&lock_path, true)?;
    let child = fixture
        .command(&fixture.root)
        .args(["new", "Racing", "--origin", "test"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    wait_for_lock_waiter(&lock_path)?;
    // Publish _meta_c_state while the legacy reserve waits (what init does).
    let state = json!({"schema": "c-coordination-v1", "allocator": ledger(3), "owners": {}});
    let blob = run_input(
        &fixture.root,
        &["hash-object", "-w", "--stdin"],
        &(serde_json::to_string_pretty(&state)? + "\n"),
    )?;
    let tree = run_input(
        &fixture.root,
        &["mktree"],
        &format!("100644 blob {blob}\tcoordination.json\n"),
    )?;
    let commit = run_input(&fixture.root, &["commit-tree", &tree], "Initialize\n")?;
    fixture.git(&["update-ref", "refs/heads/_meta_c_state", &commit])?;
    let head = fixture.head()?;
    drop(held);
    let error = failure(child.wait_with_output()?);
    assert!(
        error.contains("migrated to _meta_c_state while this reservation waited"),
        "{error}"
    );
    assert_eq!(fixture.head()?, head);
    assert_eq!(fixture.ledger()?["next_id"], 3);
    assert!(!fixture.root.join("notes/C3").exists());
    // The retry allocates from the orphan branch.
    assert!(success(fixture.run(&["new", "Retry", "--origin", "test"])?)?.contains("C3"));
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_input(root: &Path, arguments: &[&str], input: &str) -> Result<String> {
    use std::io::Write;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("stdin")?
        .write_all(input.as_bytes())?;
    let output = child.wait_with_output()?;
    anyhow::ensure!(output.status.success(), "git {arguments:?} failed");
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

#[test]
fn concurrent_processes_reserve_contiguous_unique_ids_after_init() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2])?;
    success(fixture.run(&["worktree", "init"])?)?;
    let counts = [1u64, 3, 2, 4, 1, 2, 3, 1];
    let mut children = Vec::new();
    for (index, count) in counts.iter().enumerate() {
        let child = if index % 2 == 0 {
            fixture
                .command(&fixture.root)
                .args(["new", &format!("Worker {index}"), "--origin", "test"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()?
        } else {
            fixture
                .command(&fixture.root)
                .args([
                    "allocator",
                    "reserve",
                    "--count",
                    &count.to_string(),
                    "--lane",
                    "main",
                    "--purpose",
                    &format!("worker {index}"),
                    "--json",
                ])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()?
        };
        children.push((index, child));
    }
    let mut ranges = Vec::new();
    for (index, child) in children {
        let text = success(child.wait_with_output()?)?;
        if index % 2 == 0 {
            let id: u64 = text
                .split_whitespace()
                .find_map(|word| word.strip_prefix('C')?.parse().ok())
                .with_context(|| format!("no card ID in {text}"))?;
            assert!(
                fixture
                    .root
                    .join(format!("notes/C{id}/index.org"))
                    .is_file()
            );
            ranges.push((id, id));
        } else {
            let item: Value = serde_json::from_str(&text)?;
            let first = item["first"].as_u64().context("first")?;
            let last = item["last"].as_u64().context("last")?;
            assert_eq!(last - first + 1, counts[index]);
            ranges.push((first, last));
        }
    }
    ranges.sort();
    let mut next = 3;
    for (first, last) in ranges {
        assert_eq!(first, next, "reservations must be contiguous and unique");
        next = last + 1;
    }
    let expected = 3 + counts
        .iter()
        .enumerate()
        .map(|(index, count)| if index % 2 == 0 { 1 } else { *count })
        .sum::<u64>();
    assert_eq!(next, expected);
    assert_eq!(
        success(fixture.run(&["allocator", "peek"])?)?.trim(),
        format!("C{expected}")
    );
    success(fixture.run(&["allocator", "check"])?)?;
    Ok(())
}
