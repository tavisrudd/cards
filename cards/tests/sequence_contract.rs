//! C209/C210: authored sequence ordering is independent of NEXT/group selection.
use anyhow::Result;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
    notes: PathBuf,
}

const LANE_META: &str = "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-10-04 Sun]\n:END:\n* Main\n:PROPERTIES:\n:ID: org:main\n:ADDED: [2026-10-04 Sun]\n:END:\n";
const SCHEDULED_META: &str = "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-10-04 Sun]\n:SCHEDULING_SCHEMA: 1\n:END:\n* Main\n:PROPERTIES:\n:ID: org:main\n:ADDED: [2026-10-04 Sun]\n:END:\n";

impl Fixture {
    fn new(scheduled: bool) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("application");
        let notes = root.join("notes");
        fs::create_dir_all(notes.join("main/active"))?;
        fs::create_dir_all(notes.join("main/next"))?;
        for status in ["active", "next"] {
            fs::write(
                notes.join("main").join(status).join(".gitignore"),
                "!.gitignore\n",
            )?;
        }
        fs::write(root.join("AGENTS.md"), "Combined sequence fixture\n")?;
        let lane = notes.join("main");
        fs::write(
            lane.join("index.org"),
            if scheduled { SCHEDULED_META } else { LANE_META },
        )?;
        for (name, title) in [("sequence.org", "Sequence"), ("archive-log.org", "Archive")] {
            fs::write(
                lane.join(name),
                format!(
                    "* {title}\n:PROPERTIES:\n:ID: org:{name}\n:ADDED: [2026-10-04 Sun]\n:END:\n"
                ),
            )?;
        }
        fs::write(
            lane.join("archive-log.org"),
            "* COMMENT meta\n:PROPERTIES:\n:ID: org:archive\n:ADDED: [2026-10-04 Sun]\n:END:\n* Archive\n:PROPERTIES:\n:ID: org:archive-body\n:ADDED: [2026-10-04 Sun]\n:END:\n",
        )?;
        let fixture = Self {
            directory,
            root,
            notes,
        };
        fixture.git_init()?;
        Ok(fixture)
    }

    fn card(&self, id: u64, state: &str, properties: &str) -> Result<PathBuf> {
        let directory = self.notes.join(format!("C{id}"));
        fs::create_dir_all(&directory)?;
        let path = directory.join("index.org");
        fs::write(
            &path,
            format!(
                "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: {state}\n:MODE: CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-04 Sun]\n{properties}:END:\n#+title: C{id} — Card {id}\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nContext evidence {id}\n* Scope and gate\n:PROPERTIES:\n:ID: org:scope-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nFixture only\n"
            ),
        )?;
        let link = match state {
            "TODO" | "NEXT" | "WAITING" => Some("next"),
            "STARTED" => Some("active"),
            _ => None,
        };
        if let Some(link) = link {
            std::os::unix::fs::symlink(
                format!("../../C{id}"),
                self.notes.join(format!("main/{link}/C{id}")),
            )?;
        }
        Ok(path)
    }

    fn git_init(&self) -> Result<()> {
        for arguments in [
            vec!["init", "-q"],
            vec!["config", "commit.gpgsign", "false"],
            vec!["config", "tag.gpgsign", "false"],
            vec!["config", "user.name", "Fixture"],
            vec!["config", "user.email", "fixture@example.invalid"],
        ] {
            let status = Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(arguments)
                .status()?;
            anyhow::ensure!(status.success(), "git setup failed");
        }
        Ok(())
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        self.run_at(&self.root, arguments)
    }

    fn run_at(&self, root: &Path, arguments: &[&str]) -> Result<Output> {
        Ok(Command::new(env!("CARGO_BIN_EXE_c"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.directory.path())
            .env("USER", "fixture-human")
            .env("TERM", "dumb")
            .current_dir(root)
            .args(arguments)
            .output()?)
    }

    fn ok(&self, arguments: &[&str]) -> Result<String> {
        let output = self.run(arguments)?;
        anyhow::ensure!(
            output.status.success(),
            "c {arguments:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    }

    fn fails(&self, arguments: &[&str]) -> Result<String> {
        let output = self.run(arguments)?;
        anyhow::ensure!(
            !output.status.success(),
            "c {arguments:?} unexpectedly succeeded: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        Ok(String::from_utf8(output.stderr)?)
    }
}

fn plan(f: &Fixture, entries: &str) -> Result<String> {
    let text = format!(
        "#+title: Forward plan\n\n* Execution rules\n:PROPERTIES:\n:ID: org:rules\n:ADDED: [2026-10-04 Sun]\n:END:\nUser-selected work goes first.\n\n* Real bugs\n:PROPERTIES:\n:ID: org:bugs\n:ADDED: [2026-10-04 Sun]\n:END:\n{entries}\n* Small fixes\n:PROPERTIES:\n:ID: org:small\n:ADDED: [2026-10-04 Sun]\n:END:\nOne implementer; each card has its own commit.\n\n#+begin_src org\n- C999 literal example, never selected\n#+end_src\n"
    );
    fs::write(f.notes.join("main/sequence.org"), &text)?;
    Ok(text)
}
fn record(f: &Fixture, id: u64) -> Result<serde_json::Value> {
    Ok(serde_json::from_str(&f.ok(&[&id.to_string(), "--json"])?)?)
}
#[test]
fn sequence_orders_independently_selected_work() -> Result<()> {
    let f = Fixture::new(true)?;
    f.card(149, "TODO", ":CARD_PRIORITY: C\n:GROUPS: C150\n")?;
    f.card(150, "NEXT", "")?; // group selection is independent of sequencing
    f.card(151, "TODO", ":GROUPS: C150\n")?;
    f.card(152, "NEXT", ":CARD_PRIORITY: A\n")?;
    f.card(153, "TODO", "")?;
    f.card(154, "NEXT", "")?; // automatic group independent of plan
    f.card(155, "TODO", ":GROUPS: C154\n")?;
    let original = plan(
        &f,
        "- [[file:../C149/index.org][C149]] — manual first\n- [[file:../C150/index.org][C150]] — grouped fixes\n",
    )?;
    assert!(f.ok(&["sequence"])?.contains("context"));
    assert_eq!(record(&f, 149)?["selected"], true);
    assert!(
        f.fails(&["list", "--state", "sequenced"])?
            .contains("sequence enable")
    );
    f.ok(&["sequence", "enable"])?;
    assert_eq!(
        fs::read_to_string(f.notes.join("main/sequence.org"))?,
        original
    );
    let a = record(&f, 149)?;
    assert_eq!(a["todo"], "TODO");
    assert_eq!(a["selected"], true);
    assert_eq!(a["sequence_position"], 0);
    assert_eq!(a["selected_by"], serde_json::json!(["C150"]));
    assert_eq!(record(&f, 151)?["selected"], true);
    assert_eq!(record(&f, 152)?["selected"], true);
    assert_eq!(record(&f, 153)?["selected"], false);
    assert_eq!(record(&f, 155)?["selected"], true);
    let text = f.ok(&["next", "--limit", "20"])?;
    let pending = text.split("** next").nth(1).unwrap();
    assert!(
        pending.find("C149").unwrap() < pending.find("C150").unwrap(),
        "{text}"
    );
    assert!(
        pending.find("C150").unwrap() < pending.find("C152").unwrap(),
        "{text}"
    );
    assert!(pending.contains("\n  - C151"), "{text}");
    assert_eq!(pending.matches("- C149").count(), 1);
    assert!(text.contains("User-selected work goes first."));
    let full = f.ok(&["list", "--state", "sequenced"])?;
    assert!(full.contains("One implementer; each card has its own commit."));
    assert!(full.contains("- C999 literal example, never selected"));
    assert!(!full.contains("** next"));
    let next = f.ok(&["list", "--state", "next"])?;
    // NEXT filter remains the lifecycle filter, excluding TODO group members.
    let next = next.split("** next").nth(1).unwrap();
    assert!(next.contains("C152"));
    assert!(!next.contains("C149"));
    f.ok(&["sequence", "disable"])?;
    assert_eq!(record(&f, 149)?["selected"], true);
    assert_eq!(record(&f, 152)?["selected"], true);
    assert_eq!(record(&f, 155)?["selected"], true);
    assert_eq!(
        fs::read_to_string(f.notes.join("main/sequence.org"))?,
        original
    );
    Ok(())
}

#[test]
fn holds_prerequisites_and_removal_do_not_rewrite_states() -> Result<()> {
    let f = Fixture::new(true)?;
    f.card(149, "NEXT", ":DEPENDS_ON: C150\n")?;
    f.card(150, "TODO", "")?;
    f.card(
        151,
        "WAITING",
        ":WAITING_REASON: User decision\n:GROUPS: C152\n",
    )?;
    f.card(152, "NEXT", "")?;
    f.card(153, "TODO", ":GROUPS: C152\n")?;
    f.card(154, "TODO", "")?;
    plan(
        &f,
        "- C149 blocked\n- C151 held\n- C152 NEXT too\n- C153 member too\n- C154 manual only\n",
    )?;
    f.ok(&["sequence", "enable"])?;
    let before = fs::read_to_string(f.notes.join("main/sequence.org"))?;
    for id in [149, 151] {
        assert_eq!(record(&f, id)?["blocked"], true);
        assert_eq!(record(&f, id)?["ready"], false);
        f.fails(&["set", &id.to_string(), "started"])?;
    }
    assert_eq!(
        fs::read_to_string(f.notes.join("main/sequence.org"))?,
        before
    );
    // Supervisor edits only the plan; all card metadata stays untouched.
    let paths = (149..=154)
        .map(|id| f.notes.join(format!("C{id}/index.org")))
        .collect::<Vec<_>>();
    let originals = paths
        .iter()
        .map(fs::read)
        .collect::<std::io::Result<Vec<_>>>()?;
    plan(&f, "")?;
    assert_eq!(record(&f, 152)?["selected"], true);
    assert_eq!(record(&f, 153)?["selected"], true);
    assert_eq!(record(&f, 154)?["selected"], false);
    for (path, original) in paths.iter().zip(originals) {
        assert_eq!(fs::read(path)?, original);
    }
    Ok(())
}

#[test]
fn lifecycle_prunes_forward_entries_and_preserves_authored_context() -> Result<()> {
    let f = Fixture::new(true)?;
    for id in [149, 150, 151] {
        f.card(id, "TODO", "")?;
    }
    let original = plan(
        &f,
        "- C149 start\n  owned continuation\n- C150 done\n- C151 cancel\n",
    )?;
    f.ok(&["sequence", "enable"])?;
    f.ok(&["set", "149", "started"])?;
    f.ok(&["set", "150", "done", "--note", "Fixture complete"])?;
    f.ok(&["set", "151", "cancelled", "--note", "No longer needed"])?;
    let expected = original
        .replace("- C149 start\n  owned continuation\n", "")
        .replace("- C150 done\n", "")
        .replace("- C151 cancel\n", "");
    assert_eq!(
        fs::read_to_string(f.notes.join("main/sequence.org"))?,
        expected
    );
    assert!(f.ok(&["check"])?.contains("0 sequenced"));
    Ok(())
}

#[test]
fn activation_preflights_and_missing_sequences_remain_optional() -> Result<()> {
    let f = Fixture::new(true)?;
    f.card(149, "DONE", "")?;
    let lane = f.notes.join("main/index.org");
    let before = fs::read(&lane)?;
    plan(&f, "- C149 closed\n")?;
    assert!(
        f.fails(&["sequence", "enable"])?
            .contains("TODO/NEXT/WAITING")
    );
    assert_eq!(fs::read(&lane)?, before);
    plan(&f, "- C999 missing\n")?;
    assert!(f.fails(&["sequence", "enable"])?.contains("unknown card"));
    assert_eq!(fs::read(&lane)?, before);
    f.card(150, "TODO", "")?;
    plan(&f, "- C150 duplicate\n- C150 twice\n")?;
    assert!(f.fails(&["sequence", "enable"])?.contains("duplicate"));
    assert_eq!(fs::read(&lane)?, before);
    fs::remove_file(f.notes.join("main/sequence.org"))?;
    f.ok(&["sequence", "enable"])?;
    f.ok(&["set", "150", "started"])?;
    assert!(!f.notes.join("main/sequence.org").exists());
    f.ok(&["check"])?;
    // Invalid active plans are detected by check; disabling always repairs mode.
    plan(&f, "- C149 closed\n")?;
    assert!(f.fails(&["check"])?.contains("TODO/NEXT/WAITING"));
    f.ok(&["sequence", "disable"])?;
    f.ok(&["check"])?;
    Ok(())
}

#[test]
fn assigned_checkout_keeps_lane_bookkeeping_and_cannot_change_mode() -> Result<()> {
    use cards::git;
    let f = Fixture::new(true)?;
    f.card(1, "TODO", "")?;
    let original = plan(&f, "- C1 assigned work\n")?;
    f.ok(&["sequence", "enable"])?;
    fs::write(
        f.notes.join("codex-task-id-allocations.json"),
        serde_json::to_string(&serde_json::json!({
            "schema": cards::allocator::SCHEMA, "next_id": 2,
            "allocations": [{"sequence":1,"kind":"legacy-bootstrap","first":1,"last":1,"count":1,"lane":"legacy","purpose":"fixture"}]
        }))?,
    )?;
    git::run(&f.root, &["add", "."])?;
    git::run(&f.root, &["commit", "-qm", "Fixture"])?;
    f.ok(&["worktree", "init"])?;
    let task = f.directory.path().join("task");
    git::run(
        &f.root,
        &["worktree", "add", "-qb", "task-C1", task.to_str().unwrap()],
    )?;
    f.ok(&["worktree", "assign", "1", "--path", task.to_str().unwrap()])?;
    let output = f.run_at(&task, &["set", "1", "started"])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(task.join("notes/main/sequence.org"))?,
        original
    );
    let output = f.run_at(&task, &["check"])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for args in [
        vec!["sequence", "disable"],
        vec!["--root", f.root.to_str().unwrap(), "sequence", "disable"],
    ] {
        let output = f.run_at(&task, &args)?;
        assert!(!output.status.success());
    }
    assert!(
        fs::read_to_string(task.join("notes/main/index.org"))?.contains(":SEQUENCE_MODE: active")
    );
    Ok(())
}

#[test]
fn shared_notes_use_the_canonical_plan() -> Result<()> {
    use cards::git;
    let mut f = Fixture::new(true)?;
    f.card(149, "TODO", "")?;
    let original = plan(&f, "- C149 shared work\n")?;
    let shared = f.directory.path().join("shared-notes");
    fs::rename(&f.notes, &shared)?;
    f.notes = shared;
    git::run(&f.notes, &["init", "-q"])?;
    fs::write(
        f.root.join(".c.toml"),
        "[project]\nid='fixture'\n[notes]\npath='../shared-notes'\nmode='shared'\n",
    )?;
    fs::write(
        f.notes.join("codex-task-id-allocations.json"),
        serde_json::to_string(&serde_json::json!({
            "schema": cards::allocator::SCHEMA, "next_id": 150,
            "allocations": [{"sequence":1,"kind":"legacy-bootstrap","first":1,"last":149,"count":149,"lane":"legacy","purpose":"fixture"}]
        }))?,
    )?;
    for args in [
        vec!["config", "user.name", "Fixture"],
        vec!["config", "user.email", "fixture@example.invalid"],
        vec!["config", "commit.gpgsign", "false"],
        vec!["add", "."],
        vec!["commit", "-qm", "Notes fixture"],
    ] {
        git::run(&f.notes, &args)?;
    }
    git::run(&f.root, &["add", "."])?;
    git::run(&f.root, &["commit", "-qm", "Application fixture"])?;
    f.ok(&["worktree", "init"])?;
    f.ok(&["sequence", "enable"])?;
    assert_eq!(record(&f, 149)?["selected"], false);
    assert_eq!(record(&f, 149)?["sequence_position"], 0);
    f.ok(&["set", "149", "started"])?;
    assert_eq!(
        fs::read_to_string(f.notes.join("main/sequence.org"))?,
        original.replace("- C149 shared work\n", "")
    );
    assert!(!f.root.join("notes").exists());
    f.ok(&["check"])?;
    Ok(())
}

fn state_section<'a>(text: &'a str, label: &str) -> &'a str {
    text.split_once(&format!("\n** {label} "))
        .map(|(_, rest)| rest.split("\n** ").next().unwrap())
        .unwrap_or("")
}

#[test]
fn sequenced_todo_cards_and_groups_stay_in_backlog_after_demotion() -> Result<()> {
    let f = Fixture::new(true)?;
    f.card(149, "NEXT", "")?;
    f.card(150, "NEXT", "")?;
    f.card(151, "TODO", ":GROUPS: C150\n")?;
    f.card(152, "NEXT", ":CARD_PRIORITY: A\n")?;
    let original = plan(
        &f,
        "- C149 manual first\n- C150 manual group\n- C151 manual member\n",
    )?;
    f.ok(&["sequence", "enable"])?;
    assert_eq!(record(&f, 149)?["selected"], true);
    assert_eq!(record(&f, 151)?["selected"], true);
    // This is the reported workflow: demote NEXT cards while keeping the plan.
    f.ok(&["set", "149", "todo"])?;
    f.ok(&["set", "150", "todo"])?;
    assert_eq!(
        fs::read_to_string(f.notes.join("main/sequence.org"))?,
        original
    );
    for id in [149, 150, 151] {
        let card = record(&f, id)?;
        assert_eq!(card["todo"], "TODO");
        assert_eq!(card["selected"], false);
        assert_eq!(card["ready"], false);
        assert_eq!(card["blocked"], false);
        assert!(card["sequence_position"].is_number());
        assert_eq!(card["selected_by"], serde_json::json!([]));
        // TODO and NEXT share physical pending storage, independent of selection.
        assert!(f.notes.join(format!("main/next/C{id}")).is_symlink());
    }
    for command in ["list", "next", "status"] {
        let text = f.ok(&[command, "--limit", "20"])?;
        let pending = state_section(&text, "next");
        assert!(pending.contains("C152"), "{text}");
        for id in [149, 150, 151] {
            assert!(!pending.contains(&format!("C{id}")), "{text}");
            assert!(
                state_section(&text, "todo").contains(&format!("C{id}")),
                "{text}"
            );
        }
        assert!(text.contains("** sequenced 3"), "{text}");
        assert!(!text.contains("via sequence.org"), "{text}");
    }
    for filter in ["selected", "ready", "blocked", "next"] {
        let text = f.ok(&["list", "--state", filter])?;
        for id in [149, 150, 151] {
            assert!(
                !state_section(&text, filter).contains(&format!("C{id}")),
                "{text}"
            );
        }
    }
    let full = f.ok(&["list", "--state", "sequenced"])?;
    for id in [149, 150, 151] {
        assert!(full.contains(&format!("C{id}")));
    }
    // Plain and rich overview rendering share the separation.
    let project = cards::project::Project::new(&f.root, None)?;
    let graph = cards::scheduling::snapshot(&project)?;
    let rich = cards::overview::render(
        &project,
        &graph,
        &cards::overview::OverviewOptions {
            pretty: true,
            kind: cards::overview::OverviewKind::List,
            limit: Some(20),
            ..Default::default()
        },
    )?;
    for id in [149, 150, 151] {
        assert!(
            !state_section(&rich, "next").contains(&format!("C{id}")),
            "{rich}"
        );
        assert!(
            state_section(&rich, "todo").contains(&format!("C{id}")),
            "{rich}"
        );
    }
    // Re-selecting a group still selects its TODO members without changing states.
    f.ok(&["set", "150", "next"])?;
    assert_eq!(record(&f, 151)?["selected"], true);
    assert_eq!(record(&f, 151)?["todo"], "TODO");
    assert_eq!(record(&f, 149)?["selected"], false);
    Ok(())
}

#[test]
fn migration_and_sequence_activation_preserve_card_states_and_selection() -> Result<()> {
    let f = Fixture::new(false)?;
    f.card(149, "TODO", "")?;
    f.card(150, "NEXT", "")?;
    f.card(151, "WAITING", ":WAITING_REASON: Review\n")?;
    f.card(152, "STARTED", "")?;
    let original = plan(
        &f,
        "- C149 sequenced TODO\n- C150 explicit NEXT\n- C151 held\n",
    )?;
    let paths = (149..=152)
        .map(|id| f.notes.join(format!("C{id}/index.org")))
        .collect::<Vec<_>>();
    let before = paths
        .iter()
        .map(fs::read)
        .collect::<std::io::Result<Vec<_>>>()?;
    assert!(
        f.ok(&["migrate-scheduling"])?
            .contains("Keep sequenced TODO as TODO: C149")
    );
    for args in [
        vec!["migrate-scheduling", "--apply"],
        vec!["sequence", "enable"],
    ] {
        f.ok(&args)?;
        for (path, original) in paths.iter().zip(&before) {
            assert_eq!(&fs::read(path)?, original);
        }
        assert_eq!(
            fs::read_to_string(f.notes.join("main/sequence.org"))?,
            original
        );
        assert_eq!(record(&f, 149)?["selected"], false);
        assert_eq!(record(&f, 150)?["selected"], true);
        assert_eq!(record(&f, 151)?["selected"], false);
        assert_eq!(record(&f, 152)?["selected"], true);
    }
    f.ok(&["check"])?;
    Ok(())
}
