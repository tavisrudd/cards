//! C212: `c lanes rename OLD NEW` moves a lane's directory, its cards' and
//! lane files' `:LANE:` metadata and its coordination records to the new name
//! in one journaled operation, previews without changing anything, refuses
//! unsafe states and recovers or rolls back after an interruption. Every
//! fixture is a temporary checkout-local Git project.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const OLD: &str = "old-lane";
const NEW: &str = "new-lane";
const META_REF: &str = "refs/heads/_meta_c_state";

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
}

fn card_text(id: u64, lane: &str, state: &str, body: &str) -> String {
    format!(
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID:  C{id}\n:LANE:     {lane}\n:TODO_STATE: {state}\n:MODE:     CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-05 Mon]\n:END:\n#+title: C{id} — Fixture\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-05 Mon]\n:END:\n{body}\n"
    )
}

impl Fixture {
    /// Lane `old-lane` holds C1-C4 (C1 sequenced, C3 done) and lane `other`
    /// holds C5. With `init`, coordination is migrated, C6 is created in the
    /// old lane, one ID is reserved for `other`, C2 is started and C4 is
    /// assigned and then reassigned to fresh task worktrees.
    fn new(init: bool) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("primary");
        let notes = root.join("notes");
        fs::create_dir_all(&notes)?;
        fs::write(root.join("AGENTS.md"), "Lane rename fixture\n")?;
        for lane in [OLD, "other"] {
            for status in ["active", "next"] {
                fs::create_dir_all(notes.join(lane).join(status))?;
                fs::write(notes.join(lane).join(status).join(".gitignore"), "# keep\n")?;
            }
            fs::write(
                notes.join(lane).join("index.org"),
                format!(
                    "#+title: {lane} lane\n\n* Lane\n:PROPERTIES:\n:ID: org:{lane}-entry\n:ADDED: [2026-10-05 Mon]\n:END:\nRouting for {lane}.\n\n* meta\n:PROPERTIES:\n:LANE:     {lane}\n:KIND:     lane-entry\n:ID:       org:{lane}-meta\n:ADDED:    [2026-10-05 Mon]\n:END:\n"
                ),
            )?;
            let entries = if lane == OLD { "- C1 First\n" } else { "" };
            fs::write(
                notes.join(lane).join("sequence.org"),
                format!(
                    "* Sequence\n:PROPERTIES:\n:ID: org:{lane}-sequence\n:ADDED: [2026-10-05 Mon]\n:END:\n{entries}\n* meta\n:PROPERTIES:\n:LANE:     {lane}\n:KIND:     lane-sequence\n:ID:       org:{lane}-sequence-meta\n:ADDED:    [2026-10-05 Mon]\n:END:\n"
                ),
            )?;
            fs::write(
                notes.join(lane).join("archive-log.org"),
                format!(
                    "* Archive\n:PROPERTIES:\n:ID: org:{lane}-archive\n:ADDED: [2026-10-05 Mon]\n:END:\n"
                ),
            )?;
        }
        let fixture = Self { directory, root };
        fixture.card(
            1,
            OLD,
            "TODO",
            "See [[file:../old-lane/sequence.org][the plan]].",
        )?;
        fixture.card(2, OLD, "TODO", "Second.")?;
        fixture.card(3, OLD, "DONE", "Closed.")?;
        fixture.card(4, OLD, "TODO", "Fourth.")?;
        fixture.card(5, "other", "TODO", "Other lane.")?;
        fs::write(
            notes.join("codex-task-id-allocations.json"),
            serde_json::to_string_pretty(&json!({
                "schema": "codex-task-id-allocations-v1",
                "next_id": 6,
                "allocations": [{
                    "sequence": 1, "kind": "legacy-bootstrap", "first": 1, "last": 5,
                    "count": 5, "lane": "legacy", "purpose": "fixture bootstrap",
                }],
            }))? + "\n",
        )?;
        git(&fixture.root, &["init", "-q", "-b", "main"])?;
        for (key, value) in [
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.invalid"),
        ] {
            fixture.git(&["config", key, value])?;
        }
        fixture.git(&["add", "."])?;
        fixture.git(&["commit", "-qm", "Fixture baseline"])?;
        if init {
            fixture.ok(&["worktree", "init"])?;
            fixture.ok(&["--lane", OLD, "new", "Fresh", "--origin", "test"])?;
            fixture.ok(&[
                "--lane",
                "other",
                "allocate",
                "--count",
                "1",
                "--purpose",
                "spare",
            ])?;
            fixture.ok(&["set", "2", "started"])?;
            fixture.git(&["add", "."])?;
            fixture.git(&["commit", "-qm", "Fixture work"])?;
            for (branch, name) in [("task-c4", "task-c4"), ("task-c4-again", "task-c4-again")] {
                let path = fixture.worktree(name);
                fixture.git(&[
                    "worktree",
                    "add",
                    "-qb",
                    branch,
                    path.to_str().context("path")?,
                ])?;
            }
            fixture.ok(&[
                "worktree",
                "assign",
                "4",
                "--path",
                fixture.worktree("task-c4").to_str().context("path")?,
            ])?;
            fixture.ok(&[
                "worktree",
                "reassign",
                "4",
                "--path",
                fixture.worktree("task-c4-again").to_str().context("path")?,
            ])?;
            fixture.ok(&["check"])?;
        }
        Ok(fixture)
    }

    fn notes(&self) -> PathBuf {
        self.root.join("notes")
    }

    fn worktree(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn card(&self, id: u64, lane: &str, state: &str, body: &str) -> Result<()> {
        let directory = self.notes().join(format!("C{id}"));
        fs::create_dir_all(&directory)?;
        fs::write(
            directory.join("index.org"),
            card_text(id, lane, state, body),
        )?;
        if state != "DONE" {
            std::os::unix::fs::symlink(
                format!("../../C{id}"),
                self.notes().join(lane).join("next").join(format!("C{id}")),
            )?;
        }
        Ok(())
    }

    fn git(&self, arguments: &[&str]) -> Result<String> {
        git(&self.root, arguments)
    }

    fn run_at(&self, cwd: &Path, arguments: &[&str]) -> Result<Output> {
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

    fn ok(&self, arguments: &[&str]) -> Result<String> {
        let output = self.run_at(&self.root, arguments)?;
        anyhow::ensure!(
            output.status.success(),
            "c {arguments:?} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    }

    fn fails(&self, arguments: &[&str]) -> Result<String> {
        let output = self.run_at(&self.root, arguments)?;
        anyhow::ensure!(
            !output.status.success(),
            "c {arguments:?} unexpectedly passed"
        );
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }

    fn store(&self) -> Result<Value> {
        Ok(serde_json::from_str(&self.git(&[
            "show",
            &format!("{META_REF}:coordination.json"),
        ])?)?)
    }

    fn store_tip(&self) -> Result<String> {
        self.git(&["rev-parse", META_REF])
    }

    /// Every file's bytes and every symlink's target under notes/.
    fn tree(&self) -> Result<BTreeMap<PathBuf, String>> {
        let mut out = BTreeMap::new();
        let mut pending = vec![self.notes()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(&directory)? {
                let entry = entry?;
                let path = entry.path();
                let kind = entry.file_type()?;
                let key = path.strip_prefix(self.notes())?.to_path_buf();
                if kind.is_symlink() {
                    out.insert(key, format!("-> {}", fs::read_link(&path)?.display()));
                } else if kind.is_dir() {
                    pending.push(path);
                } else {
                    out.insert(key, fs::read_to_string(&path)?);
                }
            }
        }
        Ok(out)
    }

    fn journal(&self) -> PathBuf {
        self.root.join(".git/c-lane-rename.json")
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
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn lanes_of(store: &Value) -> Vec<String> {
    let mut lanes = Vec::new();
    for allocation in store["allocator"]["allocations"].as_array().unwrap() {
        lanes.push(allocation["lane"].as_str().unwrap().to_owned());
    }
    for owner in store["owners"].as_object().unwrap().values() {
        lanes.push(owner["lane"].as_str().unwrap().to_owned());
        for old in owner["history"].as_array().into_iter().flatten() {
            lanes.push(old["lane"].as_str().unwrap().to_owned());
        }
    }
    lanes
}

#[test]
fn rename_moves_directory_metadata_and_coordination_records() -> Result<()> {
    let f = Fixture::new(true)?;
    let before = f.tree()?;
    let store_before = f.store()?;
    let receipt = f.ok(&["lanes", "rename", OLD, NEW])?;
    assert!(
        receipt.contains("* Lane rename :: old-lane → new-lane (renamed)"),
        "{receipt}"
    );
    assert!(receipt.contains("- Card metadata :: 5 cards"), "{receipt}");
    assert!(
        receipt.contains("- Coordination records :: 1 allocations, 1 owners, 1 owner history"),
        "{receipt}"
    );
    assert!(
        receipt.contains("C4 at"),
        "assigned checkout warning: {receipt}"
    );

    let after = f.tree()?;
    assert!(!f.notes().join(OLD).exists());
    for (path, text) in &before {
        let moved = match path.strip_prefix(OLD) {
            Ok(rest) => Path::new(NEW).join(rest),
            Err(_) => path.clone(),
        };
        let now = after
            .get(&moved)
            .with_context(|| moved.display().to_string())?;
        let name = path.to_string_lossy();
        if name.ends_with("index.org")
            && name.starts_with('C')
            && text.contains(":LANE:     old-lane")
        {
            // Only the metadata value changes; the prose mention stays.
            assert_eq!(
                *now,
                text.replacen(":LANE:     old-lane", ":LANE:     new-lane", 1)
            );
        } else if moved == Path::new(NEW).join("sequence.org") {
            assert_eq!(
                *now,
                text.replace(":LANE:     old-lane", ":LANE:     new-lane")
            );
        } else if moved == Path::new(NEW).join("index.org") {
            let renamed = text.replace(":LANE:     old-lane", ":LANE:     new-lane");
            assert!(now.starts_with(&renamed), "{now}");
            assert!(
                now.contains(":LOGBOOK:\n- Lane name old-lane → new-lane ["),
                "{now}"
            );
            assert!(now.contains("  User: fixture-human\n:END:"), "{now}");
        } else {
            assert_eq!(now, text, "{}", path.display());
        }
    }
    assert_eq!(after.len(), before.len());
    assert!(
        fs::read_to_string(f.notes().join("C1/index.org"))?.contains("../old-lane/sequence.org")
    );
    assert!(fs::read_to_string(f.notes().join("C5/index.org"))?.contains(":LANE:     other"));

    let store = f.store()?;
    assert_eq!(
        f.git(&["log", "-1", "--format=%s", META_REF])?,
        "Rename lane old-lane to new-lane"
    );
    let lanes = lanes_of(&store);
    assert!(!lanes.iter().any(|lane| lane == OLD), "{lanes:?}");
    assert_eq!(lanes.iter().filter(|lane| *lane == NEW).count(), 3);
    assert!(lanes.iter().any(|lane| lane == "legacy"));
    assert!(lanes.iter().any(|lane| lane == "other"));
    // Everything except lane values is preserved.
    let mut expected = store_before.clone();
    for allocation in expected["allocator"]["allocations"].as_array_mut().unwrap() {
        if allocation["lane"] == OLD {
            allocation["lane"] = json!(NEW);
        }
    }
    let owner = &mut expected["owners"]["C4"];
    owner["lane"] = json!(NEW);
    owner["history"][0]["lane"] = json!(NEW);
    assert_eq!(store, expected);
    assert!(!f.journal().exists());

    // Every command sees only the new name.
    let check = f.ok(&["check"])?;
    assert!(check.contains("PASS new-lane"), "{check}");
    assert!(!check.contains(OLD), "{check}");
    let next = f.ok(&["next", "--print"])?;
    assert!(next.contains("new-lane"), "{next}");
    assert!(!next.contains(OLD), "{next}");
    assert!(f.ok(&["--lane", NEW, "list", "--print"])?.contains("C6"));
    assert!(
        f.fails(&["--lane", OLD, "list", "--print"])?
            .contains("old-lane")
    );
    let list = f.ok(&["worktree", "list"])?;
    assert!(!list.contains(OLD), "{list}");
    let lanes = f.ok(&["lanes"])?;
    assert!(
        lanes.contains("new-lane") && !lanes.contains(OLD),
        "{lanes}"
    );
    // The renamed lane keeps working: allocation and transitions use it.
    let created = f.ok(&["--lane", NEW, "new", "After rename", "--origin", "test"])?;
    assert!(created.contains("C8"), "{created}");
    assert!(f.notes().join(NEW).join("next/C8").is_symlink());
    f.ok(&["set", "1", "started"])?;
    assert!(f.notes().join(NEW).join("active/C1").is_symlink());
    f.ok(&["check"])?;
    let store = f.store()?;
    assert_eq!(
        store["allocator"]["allocations"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["lane"],
        NEW
    );
    Ok(())
}

#[test]
fn dry_run_reports_counts_and_changes_nothing() -> Result<()> {
    let f = Fixture::new(true)?;
    let tree = f.tree()?;
    let tip = f.store_tip()?;
    let status = f.git(&["status", "--porcelain"])?;
    let preview = f.ok(&["lanes", "rename", OLD, NEW, "--dry-run"])?;
    for expected in [
        "* Lane rename :: old-lane → new-lane (dry run; nothing changed)",
        "11 entries, 1 active and 3 next links",
        "- Card metadata :: 5 cards",
        "- Lane metadata :: index.org, sequence.org",
        "- Coordination records :: 1 allocations, 1 owners, 1 owner history",
        "- Prose mentions not rewritten :: 1 in 1 files",
        "- Assigned checkout keeps old-lane until rebased :: C4 at",
    ] {
        assert!(preview.contains(expected), "missing {expected}: {preview}");
    }
    assert_eq!(f.tree()?, tree);
    assert_eq!(f.store_tip()?, tip);
    assert_eq!(f.git(&["status", "--porcelain"])?, status);
    assert!(!f.journal().exists());
    f.ok(&["check"])?;
    Ok(())
}

#[test]
fn refusals_leave_everything_unchanged() -> Result<()> {
    let f = Fixture::new(true)?;
    let tree = f.tree()?;
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["lanes", "rename", "missing", NEW], "no lane missing"),
        (vec!["lanes", "rename", OLD, "other"], "already exists"),
        (
            vec!["lanes", "rename", OLD, "Bad_Name"],
            "invalid lane name",
        ),
        (vec!["lanes", "rename", OLD, OLD], "equals the old one"),
        (
            vec!["lanes", "rename", OLD, NEW, "--recover"],
            "no interrupted lane rename",
        ),
    ];
    for (arguments, message) in cases {
        let error = f.fails(&arguments)?;
        assert!(error.contains(message), "{arguments:?}: {error}");
    }

    // A pending lane transaction journal must be repaired first.
    let journal = cards::store::lane_paths(&f.notes().join(OLD))?.1;
    fs::write(&journal, "{}")?;
    let error = f.fails(&["lanes", "rename", OLD, NEW])?;
    assert!(
        error.contains("interrupted lane update for old-lane"),
        "{error}"
    );
    fs::remove_file(&journal)?;

    // Coordination records already naming the target are refused, even
    // after that lane's directory is gone.
    let third = f.notes().join("third");
    for status in ["active", "next"] {
        fs::create_dir_all(third.join(status))?;
    }
    fs::write(third.join("index.org"), "* Lane\n")?;
    f.ok(&[
        "--lane",
        "third",
        "allocate",
        "--count",
        "1",
        "--purpose",
        "gone",
    ])?;
    fs::remove_dir_all(&third)?;
    let tip = f.store_tip()?;
    let error = f.fails(&["lanes", "rename", OLD, "third"])?;
    assert!(
        error.contains("already has records for lane third"),
        "{error}"
    );

    // Only the primary checkout may rename.
    let task = f.worktree("task-c4-again");
    let output = f.run_at(
        &task,
        &[
            "--root",
            f.root.to_str().context("path")?,
            "lanes",
            "rename",
            OLD,
            NEW,
        ],
    )?;
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("primary checkout"), "{error}");
    let output = f.run_at(&task, &["lanes", "rename", OLD, NEW, "--dry-run"])?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("primary checkout"));

    // A card that already names the target lane is refused.
    let card = f.notes().join("C5/index.org");
    let original = fs::read_to_string(&card)?;
    fs::write(
        &card,
        original.replace(":LANE:     other", ":LANE:     new-lane"),
    )?;
    let error = f.fails(&["lanes", "rename", OLD, NEW, "--dry-run"])?;
    assert!(error.contains("already names lane new-lane"), "{error}");
    fs::write(&card, original)?;

    assert_eq!(f.tree()?, tree);
    assert_eq!(f.store_tip()?, tip);
    f.ok(&["check"])?;
    Ok(())
}

#[test]
fn unmigrated_coordination_is_refused() -> Result<()> {
    let f = Fixture::new(false)?;
    let tree = f.tree()?;
    let error = f.fails(&["lanes", "rename", OLD, NEW])?;
    assert!(error.contains("coordination not migrated"), "{error}");
    assert_eq!(f.tree()?, tree);
    Ok(())
}

#[test]
fn ordinary_failure_rolls_back_to_the_old_name() -> Result<()> {
    let f = Fixture::new(true)?;
    let tip = f.store_tip()?;
    let cards: Vec<_> = [1, 2, 3, 4, 6]
        .iter()
        .map(|id| fs::read_to_string(f.notes().join(format!("C{id}/index.org"))))
        .collect::<std::io::Result<_>>()?;
    // The directory move fails after every card was rewritten.
    let notes = f.notes();
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o555))?;
    let result = f.fails(&["lanes", "rename", OLD, NEW]);
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o755))?;
    let error = result?;
    assert!(error.contains("rolled back"), "{error}");
    for (id, text) in [1, 2, 3, 4, 6].iter().zip(&cards) {
        assert_eq!(
            &fs::read_to_string(notes.join(format!("C{id}/index.org")))?,
            text
        );
    }
    assert!(notes.join(OLD).is_dir() && !notes.join(NEW).exists());
    assert_eq!(f.store_tip()?, tip);
    assert!(!f.journal().exists());
    let index = fs::read_to_string(notes.join(OLD).join("index.org"))?;
    assert!(index.contains(":LANE:     old-lane"), "{index}");
    assert!(index.contains("- Lane name new-lane → old-lane"), "{index}");
    f.ok(&["check"])?;
    Ok(())
}

/// Simulate a crash after the first card and the coordination step: the
/// journal blocks every command until recovery finishes or rolls back.
fn interrupt(f: &Fixture) -> Result<()> {
    let card = f.notes().join("C1/index.org");
    let text = fs::read_to_string(&card)?;
    fs::write(
        &card,
        text.replacen(":LANE:     old-lane", ":LANE:     new-lane", 1),
    )?;
    fs::write(
        f.journal(),
        serde_json::to_string(&json!({
            "schema": "c-lane-rename-v1",
            "notes": f.notes().canonicalize()?,
            "old": OLD,
            "new": NEW,
            "cards": ["C1", "C2", "C3", "C4", "C6"],
            "lane_files": ["index.org", "sequence.org"],
        }))?,
    )?;
    Ok(())
}

#[test]
fn interrupted_rename_blocks_commands_and_recovers_forward() -> Result<()> {
    let f = Fixture::new(true)?;
    interrupt(&f)?;
    for arguments in [
        &["next", "--print"][..],
        &["check"],
        &["lanes", "rename", OLD, NEW],
    ] {
        let error = f.fails(arguments)?;
        assert!(
            error.contains("interrupted lane rename old-lane → new-lane"),
            "{arguments:?}: {error}"
        );
    }
    let error = f.fails(&["lanes", "rename", OLD, "third", "--recover"])?;
    assert!(
        error.contains("the interrupted rename is old-lane → new-lane"),
        "{error}"
    );
    let receipt = f.ok(&["lanes", "rename", OLD, NEW, "--recover"])?;
    assert!(receipt.contains("(recovered)"), "{receipt}");
    assert!(!f.journal().exists());
    assert!(f.notes().join(NEW).is_dir() && !f.notes().join(OLD).exists());
    assert!(!lanes_of(&f.store()?).iter().any(|lane| lane == OLD));
    for id in [1, 2, 3, 4, 6] {
        assert!(
            fs::read_to_string(f.notes().join(format!("C{id}/index.org")))?
                .contains(":LANE:     new-lane")
        );
    }
    f.ok(&["check"])?;
    Ok(())
}

#[test]
fn interrupted_rename_rolls_back_with_swapped_names() -> Result<()> {
    let f = Fixture::new(true)?;
    let tip = f.store_tip()?;
    let tree = f.tree()?;
    interrupt(&f)?;
    let receipt = f.ok(&["lanes", "rename", NEW, OLD, "--recover"])?;
    assert!(receipt.contains("(rolled back)"), "{receipt}");
    assert_eq!(f.tree()?, tree);
    assert_eq!(f.store_tip()?, tip);
    f.ok(&["check"])?;
    Ok(())
}
