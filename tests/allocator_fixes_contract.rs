//! C174: stale `_meta_c_state` allocator state never hands out existing IDs,
//! a project without `_meta_c_state` points at `c init`, and concurrent
//! reservations stay contiguous. Every fixture lives in a temporary Git
//! repository.

mod common;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MISSING: &str = "no _meta_c_state branch in this repository; run c init to start a new project, or fetch _meta_c_state from the repository that issued its cards";
const RETIRED_LEDGER: &str = "notes/codex-task-id-allocations.json";

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// A committed scheduling lane whose `_meta_c_state` issues `next_id` next.
    fn new(next_id: u64, cards: &[u64]) -> Result<Self> {
        let fixture = Self::without_coordination(cards)?;
        common::publish_coordination(&fixture.root, next_id);
        Ok(fixture)
    }

    /// A committed scheduling lane with no `_meta_c_state` branch.
    fn without_coordination(cards: &[u64]) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("primary");
        let notes = root.join("notes");
        for lane in ["main/active", "main/next"] {
            fs::create_dir_all(notes.join(lane))?;
            fs::write(notes.join(lane).join(".gitignore"), "# keep\n")?;
        }
        fs::write(root.join("AGENTS.md"), "Allocator fixture\n")?;
        for name in ["index", "archive-log"] {
            let heading = format!(
                "* {name}\n:PROPERTIES:\n:ID: org:lane-{name}\n:ADDED: [2026-10-05 Mon]\n:END:\n"
            );
            let text = if name == "index" {
                common::lane_index("main", &heading)
            } else {
                heading
            };
            fs::write(notes.join(format!("main/{name}.org")), text)?;
        }
        let fixture = Self { directory, root };
        for id in cards {
            fixture.card(*id)?;
        }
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

    fn peek(&self) -> Result<String> {
        Ok(success(self.run(&["allocator", "peek"])?)?
            .trim()
            .to_owned())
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

#[test]
fn existing_target_card_refuses_reservation_without_burning_an_id() -> Result<()> {
    // The clone-of-origin shape: allocator next C3, cards already run to C5.
    let fixture = Fixture::new(3, &[1, 2, 3, 4, 5])?;
    let head = fixture.head()?;
    let state = fixture.git(&["rev-parse", "_meta_c_state"])?;
    for _ in 0..2 {
        let error = failure(fixture.run(&["new", "Collides", "--origin", "test"])?);
        assert!(error.contains("C3 already exists"), "{error}");
        assert!(!error.contains("os error 17"), "{error}");
    }
    assert_eq!(fixture.head()?, head, "no reservation commit may be made");
    assert_eq!(
        fixture.git(&["rev-parse", "_meta_c_state"])?,
        state,
        "a refused reservation publishes nothing"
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
fn stale_allocator_fails_allocation_and_both_checks() -> Result<()> {
    // Next C3 is free, but C7 exists: the allocator is behind the notes store.
    let fixture = Fixture::new(3, &[1, 2, 7])?;
    let head = fixture.head()?;
    let error = failure(fixture.run(&["new", "Behind", "--origin", "test"])?);
    assert!(
        error.contains("is stale: next ID C3 is not above existing card C7"),
        "{error}"
    );
    assert!(error.contains("fetch the latest _meta_c_state"), "{error}");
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
    Ok(())
}

#[test]
fn missing_meta_c_state_points_at_c_init_and_writes_nothing() -> Result<()> {
    let fixture = Fixture::without_coordination(&[])?;
    let head = fixture.head()?;
    for arguments in [
        &["new", "First", "--origin", "test"][..],
        &["allocate", "--purpose", "batch"],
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
        &["allocator", "peek"],
        &["allocator", "check"],
    ] {
        let error = failure(fixture.run(arguments)?);
        assert!(error.contains(MISSING), "{arguments:?}: {error}");
    }
    assert_eq!(fixture.head()?, head);
    assert!(fixture.git(&["status", "--porcelain"])?.is_empty());
    assert!(
        fixture
            .git(&["branch", "--list", "_meta_c_state"])?
            .is_empty()
    );
    assert!(!fixture.root.join("notes/C1").exists());
    // Reading needs no allocator state.
    success(fixture.run(&["check"])?)?;

    // A clone of main lacks a local _meta_c_state and gets the same route.
    let origin = Fixture::new(3, &[1, 2])?;
    let clone = origin.directory.path().join("clone");
    git(
        origin.directory.path(),
        &[
            "clone",
            "-q",
            origin.root.to_str().context("path")?,
            "clone",
        ],
    )?;
    let error = failure(
        origin
            .command(&clone)
            .args(["new", "Clone", "--origin", "test"])
            .output()?,
    );
    assert!(error.contains(MISSING), "{error}");
    Ok(())
}

#[test]
fn retired_ledger_file_is_ignored() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2])?;
    // A stale, retired ledger: its frozen next ID is behind the cards.
    fs::write(
        fixture.root.join(RETIRED_LEDGER),
        serde_json::to_string_pretty(&json!({
            "schema": "codex-task-id-allocations-v1",
            "next_id": 2,
            "allocations": [{
                "sequence": 1, "kind": "legacy-bootstrap", "first": 1, "last": 1,
                "count": 1, "lane": "main", "purpose": "fixture bootstrap",
            }],
            "migrated_to": "_meta_c_state",
        }))?,
    )?;
    fixture.git(&["add", RETIRED_LEDGER])?;
    fixture.git(&["commit", "-qm", "Retired ledger"])?;
    let head = fixture.head()?;
    success(fixture.run(&["check"])?)?;
    success(fixture.run(&["allocator", "check"])?)?;
    assert!(success(fixture.run(&["new", "After", "--origin", "test"])?)?.contains("C3"));
    assert_eq!(fixture.peek()?, "C4");
    // Allocation never rewrites or commits the retired file.
    assert_eq!(fixture.head()?, head);
    assert!(
        fixture
            .git(&["status", "--porcelain", "--", RETIRED_LEDGER])?
            .is_empty()
    );
    Ok(())
}

#[test]
fn worktree_init_in_a_checkout_local_project_points_at_c_init() -> Result<()> {
    for fixture in [
        Fixture::new(3, &[1, 2])?,
        Fixture::without_coordination(&[])?,
    ] {
        let before = fixture.git(&["for-each-ref"])?;
        let error = failure(fixture.run(&["worktree", "init"])?);
        assert!(
            error.contains(
                "c worktree init attaches a shared notes store; checkout-local projects get _meta_c_state from c init"
            ),
            "{error}"
        );
        assert_eq!(fixture.git(&["for-each-ref"])?, before);
    }
    Ok(())
}

#[test]
fn concurrent_processes_reserve_contiguous_unique_ids() -> Result<()> {
    let fixture = Fixture::new(3, &[1, 2])?;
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
