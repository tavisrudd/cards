//! C181: Git children ignore inherited repository-selecting variables, reads
//! share the per-store graph lock while mutations hold it exclusively,
//! concurrent `_meta_c_state` writers and readers stay consistent, branch
//! revisions are fully qualified and the primary branch is derived from the
//! primary checkout. Every fixture lives in a temporary Git repository.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const LEDGER: &str = "notes/codex-task-id-allocations.json";
const META: &str = "refs/heads/_meta_c_state";

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// A committed legacy lane on `branch` whose ledger issues `next_id` next.
    fn new(next_id: u64, cards: &[u64], branch: &str) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("primary");
        let notes = root.join("notes");
        for lane in ["main/active", "main/next"] {
            fs::create_dir_all(notes.join(lane))?;
            fs::write(notes.join(lane).join(".gitignore"), "# keep\n")?;
        }
        fs::write(root.join("AGENTS.md"), "Git and lock fixture\n")?;
        fs::write(
            notes.join("main/index.org"),
            "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane-meta\n:ADDED: [2026-10-05 Mon]\n:END:\n#+title: Main\n* Main\n:PROPERTIES:\n:ID: org:lane-index\n:ADDED: [2026-10-05 Mon]\n:END:\n",
        )?;
        for name in ["sequence", "archive-log"] {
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
        fs::write(
            fixture.root.join(LEDGER),
            serde_json::to_string_pretty(&ledger(next_id))? + "\n",
        )?;
        git(&fixture.root, &["init", "-q", "-b", branch])?;
        for (key, value) in [
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.invalid"),
        ] {
            git(&fixture.root, &["config", key, value])?;
        }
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
                "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: TODO\n:MODE: CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-05 Mon]\n:END:\n#+title: C{id} — Fixture\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-05 Mon]\n:END:\nFixture\n* TODO Task\n:PROPERTIES:\n:ID: org:task-{id}\n:ADDED: [2026-10-05 Mon]\n:END:\n"
            ),
        )?;
        std::os::unix::fs::symlink(
            format!("../../C{id}"),
            self.root.join(format!("notes/main/next/C{id}")),
        )?;
        Ok(())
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
            .current_dir(cwd)
            .stdin(Stdio::null());
        command
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        Ok(self.command(&self.root).args(arguments).output()?)
    }

    fn spawn(&self, arguments: &[&str]) -> Result<Child> {
        Ok(self
            .command(&self.root)
            .args(arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?)
    }

    /// The per-store graph lock that `scheduling::lock` takes.
    fn graph_lock(&self) -> Result<PathBuf> {
        let key = cards::store::stable_key(&self.root.join("notes"))?;
        let path = self
            .root
            .join(".git/c-scheduling")
            .join(format!("{key}.lock"));
        fs::create_dir_all(path.parent().context("lock parent")?)?;
        Ok(path)
    }

    fn worktree(&self, branch: &str) -> Result<PathBuf> {
        let path = self.directory.path().join("task");
        self.git(&[
            "worktree",
            "add",
            "-qb",
            branch,
            path.to_str().context("path")?,
        ])?;
        git(&path, &["config", "commit.gpgsign", "false"])?;
        Ok(path)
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

fn git(root: &Path, arguments: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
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

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The child's output, or None after killing it at the deadline.
fn finish_within(mut child: Child, limit: Duration) -> Result<Option<Output>> {
    let deadline = Instant::now() + limit;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(Some(child.wait_with_output()?));
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Some process is blocked on an flock of `path` (Linux /proc/locks).
#[cfg(target_os = "linux")]
fn lock_waiter(path: &Path) -> Result<bool> {
    let inode = fs::metadata(path)?.ino();
    Ok(fs::read_to_string("/proc/locks")?
        .lines()
        .any(|line| line.contains("->") && line.contains(&format!(":{inode} "))))
}

#[cfg(target_os = "linux")]
fn wait_for_lock_waiter(path: &Path, child: &mut Child) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if lock_waiter(path)? {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            anyhow::bail!("command finished ({status}) instead of waiting for the graph lock");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    anyhow::bail!("no process waited for {}", path.display())
}

const READ_LIMIT: Duration = Duration::from_secs(15);

/// Every read-only project command; each must complete while a shared
/// holder keeps the graph lock. `true` marks commands that must succeed in
/// this legacy fixture; the others may report a usage error but not wait.
fn read_commands() -> Vec<(Vec<&'static str>, bool)> {
    let read = |arguments: &[&'static str], ok| (arguments.to_vec(), ok);
    vec![
        read(&["--plain"], true),
        read(&["--plain", "next"], true),
        read(&["--plain", "status"], true),
        read(&["--plain", "list"], true),
        read(&["--plain", "list", "--state", "ready"], false),
        read(&["--plain", "stale"], true),
        read(&["--plain", "lanes"], true),
        read(&["--plain", "show-brief", "1"], true),
        // show-full renders through pere, which the Nix sandbox lacks; the lock
        // timing is still checked, its exit status is not.
        read(&["--plain", "show-full", "1"], false),
        read(&["--plain", "peek", "C1"], false),
        read(&["--plain", "check"], true),
        read(&["--plain", "go", "1"], true),
        read(&["--plain", "route", "1"], false),
        read(&["--plain", "path", "1"], true),
        read(&["--plain", "related", "1", "commits"], true),
        read(&["--plain", "priority", "1"], false),
        read(&["--plain", "deps", "1"], false),
        read(&["--plain", "groups", "1"], false),
        read(&["--plain", "members", "1"], false),
        read(&["--plain", "migrate-scheduling"], false),
        read(&["--plain", "worktree", "list"], true),
        read(&["--plain", "allocator", "peek"], true),
        read(&["--plain", "allocator", "check"], true),
        read(&["--plain", "allocator", "self-test"], true),
    ]
}

/// Every project mutation reachable here; each must wait for a shared holder.
#[cfg(target_os = "linux")]
fn mutation_commands() -> Vec<Vec<&'static str>> {
    vec![
        vec!["new", "Blocked", "--origin", "test"],
        vec!["allocate", "--purpose", "test"],
        vec![
            "allocator",
            "reserve",
            "--count",
            "1",
            "--lane",
            "main",
            "--purpose",
            "test",
        ],
        vec!["allocator"],
        vec!["set", "1", "started"],
        vec!["clock-in", "1"],
        vec!["clock-out", "1"],
        vec!["todo", "notes/C1/index.org", "org:task-1", "DONE"],
        vec!["stamp", "notes/C1/index.org"],
        vec!["priority", "1", "A"],
        vec!["deps", "1", "add", "2"],
        vec!["groups", "1", "add", "2"],
        vec!["repair"],
        vec!["migrate-scheduling", "--apply"],
        vec!["migrate-scheduling", "--recover"],
        vec!["worktree", "init"],
        vec!["worktree", "assign", "1", "--path", "/nonexistent"],
        vec!["worktree", "complete", "1"],
        vec!["worktree", "integrate", "1", "--commit", "HEAD"],
    ]
}

#[test]
fn inherited_git_environment_does_not_redirect_the_repository() -> Result<()> {
    // The cwd repository issues C3; the foreign one is stale for it (next C2).
    let local = Fixture::new(3, &[1, 2], "main")?;
    success(local.run(&["worktree", "init"])?)?;
    let foreign = Fixture::new(2, &[1], "main")?;
    success(foreign.run(&["worktree", "init"])?)?;
    let foreign_git = foreign.root.join(".git");
    let foreign_meta = foreign.git(&["rev-parse", META])?;
    let alien_index = local.directory.path().join("alien-index");
    let redirected = |arguments: &[&str]| -> Result<Output> {
        Ok(local
            .command(&local.root)
            .env("GIT_DIR", &foreign_git)
            .env("GIT_WORK_TREE", &foreign.root)
            .env("GIT_INDEX_FILE", &alien_index)
            .env("GIT_COMMON_DIR", &foreign_git)
            .env("GIT_OBJECT_DIRECTORY", foreign_git.join("objects"))
            .env("GIT_NAMESPACE", "alien")
            .args(arguments)
            .output()?)
    };
    let peek = redirected(&["allocator", "peek"])?;
    assert_eq!(success(peek)?.trim(), "C3", "peek must read the cwd repo");
    let check = redirected(&["--plain", "check"])?;
    assert!(check.status.success(), "{}", text(&check));
    let created = success(redirected(&["new", "Here", "--origin", "test"])?)?;
    assert!(created.contains("C3"), "{created}");
    assert!(local.root.join("notes/C3/index.org").is_file());
    assert!(!foreign.root.join("notes/C3").exists());
    assert_eq!(foreign.git(&["rev-parse", META])?, foreign_meta);
    assert_eq!(success(local.run(&["allocator", "peek"])?)?.trim(), "C4");
    assert!(!alien_index.exists(), "no foreign index may be written");
    Ok(())
}

#[test]
fn inherited_index_file_cannot_capture_the_legacy_ledger_commit() -> Result<()> {
    // A hook exports GIT_INDEX_FILE; the legacy commit --only path must still
    // commit against the repository's own index and keep the rest of HEAD.
    let fixture = Fixture::new(3, &[1, 2], "main")?;
    let alien_index = fixture.directory.path().join("hook-index");
    let output = fixture
        .command(&fixture.root)
        .env("GIT_INDEX_FILE", &alien_index)
        .args(["new", "Hooked", "--origin", "test"])
        .output()?;
    assert!(success(output)?.contains("C3"));
    assert!(
        !alien_index.exists(),
        "the hook's index must stay untouched"
    );
    let tree = fixture.git(&["ls-tree", "-r", "--name-only", "HEAD"])?;
    assert!(tree.lines().any(|line| line == "AGENTS.md"), "{tree}");
    assert!(tree.lines().any(|line| line == LEDGER), "{tree}");
    assert!(
        fixture
            .git(&["status", "--porcelain", "--", LEDGER])?
            .is_empty()
    );
    Ok(())
}

#[test]
fn reads_share_the_graph_lock() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2], "main")?;
    success(fixture.run(&["worktree", "init"])?)?;
    let lock = fixture.graph_lock()?;
    for migrated in [false, true] {
        if migrated {
            success(fixture.run(&["migrate-scheduling", "--apply"])?)?;
        }
        let _reader = cards::store::lock_file(&lock, false)?;
        for (arguments, must_succeed) in read_commands() {
            let child = fixture.spawn(&arguments)?;
            let output = finish_within(child, READ_LIMIT)?
                .with_context(|| format!("{arguments:?} waited behind a shared reader"))?;
            // A migrated lane answers every scheduling query.
            if must_succeed || (migrated && !["peek", "show-full"].contains(&arguments[1])) {
                assert!(
                    output.status.success(),
                    "{arguments:?} (migrated={migrated}): {}",
                    text(&output)
                );
            }
        }
    }
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn mutations_wait_for_shared_readers() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2], "main")?;
    let lock = fixture.graph_lock()?;
    let head = fixture.git(&["rev-parse", "HEAD"])?;
    let reader = cards::store::lock_file(&lock, false)?;
    for arguments in mutation_commands() {
        let mut child = fixture.spawn(&arguments)?;
        let waited = wait_for_lock_waiter(&lock, &mut child);
        child.kill()?;
        let output = child.wait_with_output()?;
        waited.with_context(|| format!("{arguments:?}: {}", text(&output)))?;
    }
    // Nothing was written while every mutation waited.
    assert_eq!(fixture.git(&["rev-parse", "HEAD"])?, head);
    assert!(fixture.git(&["status", "--porcelain"])?.is_empty());
    drop(reader);
    // Released, a mutation proceeds.
    assert!(success(fixture.run(&["new", "Released", "--origin", "test"])?)?.contains("C3"));
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn an_exclusive_writer_blocks_reads_and_other_writers() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2], "main")?;
    success(fixture.run(&["worktree", "init"])?)?;
    let lock = fixture.graph_lock()?;
    let writer = cards::store::lock_file(&lock, true)?;
    let mut read = fixture.spawn(&["--plain", "list"])?;
    wait_for_lock_waiter(&lock, &mut read)?;
    let mut write = fixture.spawn(&["new", "Queued", "--origin", "test"])?;
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        assert!(read.try_wait()?.is_none(), "a read ran under a writer");
        assert!(write.try_wait()?.is_none(), "two writers overlapped");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(writer);
    success(finish_within(read, READ_LIMIT)?.context("read never resumed")?)?;
    let created = success(finish_within(write, READ_LIMIT)?.context("write never resumed")?)?;
    assert!(created.contains("C3"), "{created}");
    Ok(())
}

#[test]
fn concurrent_meta_writers_and_readers_stay_consistent() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2], "main")?;
    success(fixture.run(&["worktree", "init"])?)?;
    let before = fixture
        .git(&["rev-list", "--count", META])?
        .parse::<u64>()?;
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fixture = std::sync::Arc::new(fixture);
    let mut readers = Vec::new();
    for arguments in [
        vec!["--plain", "next"],
        vec!["--plain", "list"],
        vec!["allocator", "peek"],
        vec!["--plain", "worktree", "list"],
    ] {
        let fixture = fixture.clone();
        let stop = stop.clone();
        readers.push(std::thread::spawn(move || -> Result<usize> {
            let mut runs = 0;
            while !stop.load(std::sync::atomic::Ordering::SeqCst) || runs == 0 {
                let output = fixture.run(&arguments)?;
                anyhow::ensure!(
                    output.status.success(),
                    "{arguments:?} failed during writes: {}",
                    text(&output)
                );
                runs += 1;
            }
            Ok(runs)
        }));
    }
    let counts = [1u64, 3, 2, 4, 1, 2, 3, 1];
    let mut children = Vec::new();
    for (index, count) in counts.iter().enumerate() {
        let title = format!("Worker {index}");
        let purpose = format!("worker {index}");
        let count = count.to_string();
        let child = if index % 2 == 0 {
            fixture.spawn(&["new", &title, "--origin", "test"])?
        } else {
            fixture.spawn(&[
                "allocator",
                "reserve",
                "--count",
                &count,
                "--lane",
                "main",
                "--purpose",
                &purpose,
                "--json",
            ])?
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
            ranges.push((
                item["first"].as_u64().context("first")?,
                item["last"].as_u64().context("last")?,
            ));
        }
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    for reader in readers {
        let runs = reader
            .join()
            .map_err(|_| anyhow::anyhow!("reader panicked"))??;
        assert!(runs > 0);
    }
    ranges.sort();
    let mut next = 3;
    for (first, last) in &ranges {
        assert_eq!(*first, next, "reservations must be contiguous and unique");
        next = last + 1;
    }
    let after = fixture
        .git(&["rev-list", "--count", META])?
        .parse::<u64>()?;
    assert_eq!(after - before, counts.len() as u64, "one commit per writer");
    let subjects = fixture.git(&["log", "--format=%s", &format!("-{}", counts.len()), META])?;
    assert!(
        subjects.lines().all(|line| line.starts_with("Reserve ")),
        "{subjects}"
    );
    assert_eq!(
        success(fixture.run(&["allocator", "peek"])?)?.trim(),
        format!("C{next}")
    );
    success(fixture.run(&["--plain", "check"])?)?;
    Ok(())
}

/// Assign C1 to a fresh `task-C1` worktree and commit its terminal card there.
fn assigned_done_branch(fixture: &Fixture) -> Result<PathBuf> {
    success(fixture.run(&["worktree", "init"])?)?;
    let task = fixture.worktree("task-C1")?;
    success(fixture.run(&[
        "worktree",
        "assign",
        "1",
        "--path",
        task.to_str().context("path")?,
    ])?)?;
    let file = task.join("notes/C1/index.org");
    fs::write(
        &file,
        fs::read_to_string(&file)?.replace(":TODO_STATE: TODO", ":TODO_STATE: DONE"),
    )?;
    git(&task, &["add", "notes/C1/index.org"])?;
    git(&task, &["commit", "-qm", "Complete C1"])?;
    Ok(task)
}

#[test]
fn a_tag_named_like_the_task_branch_does_not_change_completion() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2], "main")?;
    let base = fixture.git(&["rev-parse", "HEAD"])?;
    let task = assigned_done_branch(&fixture)?;
    let tip = git(&task, &["rev-parse", "HEAD"])?;
    // The tag points at the base commit, where C1 is still TODO.
    fixture.git(&["tag", "task-C1", &base])?;
    let receipt = fixture.run(&["--plain", "worktree", "complete", "1"])?;
    assert!(receipt.status.success(), "{}", text(&receipt));
    let state: Value = serde_json::from_str(&success(fixture.run(&["worktree", "list"])?)?)?;
    assert_eq!(state["owners"]["C1"]["phase"], "completed");
    assert_eq!(state["owners"]["C1"]["commit"], tip.as_str());
    Ok(())
}

#[test]
fn branch_metrics_use_the_primary_checkouts_branch() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2], "trunk")?;
    success(fixture.run(&["set", "1", "started"])?)?;
    fixture.git(&["add", "-A"])?;
    fixture.git(&["commit", "-qm", "Start C1"])?;
    success(fixture.run(&["worktree", "init"])?)?;
    let task = fixture.worktree("task-C1")?;
    success(fixture.run(&[
        "worktree",
        "assign",
        "1",
        "--path",
        task.to_str().context("path")?,
    ])?)?;
    let state: Value = serde_json::from_str(&success(fixture.run(&["worktree", "list"])?)?)?;
    assert_eq!(state["owners"]["C1"]["base_commits"], 0, "{state}");
    git(&task, &["commit", "--allow-empty", "-qm", "Branch work"])?;
    fixture.git(&["commit", "--allow-empty", "-qm", "Trunk work"])?;
    for arguments in [&["--plain", "list"][..], &["--plain", "next"]] {
        let output = success(fixture.run(arguments)?)?;
        assert!(
            output.contains("task-C1 (1 commit ahead trunk, "),
            "{arguments:?}: {output}"
        );
        assert!(
            output.contains("1 behind trunk, 1 commit since start)"),
            "{arguments:?}: {output}"
        );
    }
    let output = success(fixture.command(&task).args(["--plain", "next"]).output()?)?;
    assert!(output.contains("1 commit ahead trunk, "), "{output}");

    // A detached primary has no primary branch: report unknown, never main.
    fixture.git(&["branch", "main"])?;
    fixture.git(&["checkout", "-q", "--detach"])?;
    let output = success(fixture.run(&["--plain", "list"])?)?;
    assert!(
        output.contains("task-C1 (unknown commits ahead primary, "),
        "{output}"
    );
    assert!(output.contains("unknown behind primary"), "{output}");
    Ok(())
}

#[test]
fn a_terminal_owners_worktree_is_reusable_with_a_fresh_branch() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2], "main")?;
    let task = assigned_done_branch(&fixture)?;
    let path = task.to_str().context("path")?;
    git(&task, &["switch", "-qc", "task-C2", "main"])?;
    let held = fixture.run(&["worktree", "assign", "2", "--path", path])?;
    assert!(!held.status.success(), "assigned owner's worktree reused");
    assert!(text(&held).contains("already allocated"), "{}", text(&held));

    git(&task, &["switch", "-q", "task-C1"])?;
    success(fixture.run(&["--plain", "worktree", "complete", "1"])?)?;
    let reused = fixture.run(&["worktree", "assign", "2", "--path", path])?;
    assert!(!reused.status.success(), "completed owner's branch reused");
    assert!(
        text(&reused).contains("already allocated"),
        "{}",
        text(&reused)
    );

    git(&task, &["switch", "-q", "task-C2"])?;
    success(fixture.run(&["worktree", "assign", "2", "--path", path])?)?;
    let state: Value = serde_json::from_str(&success(fixture.run(&["worktree", "list"])?)?)?;
    assert_eq!(state["owners"]["C1"]["phase"], "completed");
    assert_eq!(state["owners"]["C2"]["phase"], "assigned");
    assert_eq!(state["owners"]["C2"]["branch"], "task-C2");
    assert_eq!(
        state["owners"]["C2"]["worktree"],
        state["owners"]["C1"]["worktree"]
    );
    Ok(())
}
