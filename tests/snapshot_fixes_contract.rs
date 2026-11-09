//! C176: one bad card, reference or directory must not stop every read.
//! Reads build a tolerant snapshot that reports problems; `c check` and edits
//! that touch the damaged cards stay strict; parse errors name their file.

use anyhow::Result;
use cards::{
    model::{self, CardId, Lifecycle},
    provider::CardFilesystem,
    scheduling::{Graph, ProblemKind},
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
    notes: PathBuf,
}

const UNSCHEDULED_META: &str = "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-10-04 Sun]\n:END:\n* Main\n:PROPERTIES:\n:ID: org:main\n:ADDED: [2026-10-04 Sun]\n:END:\n";
const SCHEDULED_META: &str = "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-10-04 Sun]\n:SCHEDULING_SCHEMA: 1\n:END:\n* Main\n:PROPERTIES:\n:ID: org:main\n:ADDED: [2026-10-04 Sun]\n:END:\n";

impl Fixture {
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("application");
        let notes = root.join("notes");
        fs::create_dir_all(notes.join("main/active"))?;
        fs::create_dir_all(notes.join("main/next"))?;
        fs::write(root.join("AGENTS.md"), "Snapshot fixture\n")?;
        let lane = notes.join("main");
        fs::write(lane.join("index.org"), SCHEDULED_META)?;
        for (name, title) in [("sequence.org", "Sequence"), ("archive-log.org", "Archive")] {
            fs::write(
                lane.join(name),
                format!(
                    "* {title}\n:PROPERTIES:\n:ID: org:{name}\n:ADDED: [2026-10-04 Sun]\n:END:\n"
                ),
            )?;
        }
        Ok(Self {
            directory,
            root,
            notes,
        })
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
        Ok(Command::new(env!("CARGO_BIN_EXE_c"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.directory.path())
            .env("USER", "fixture-human")
            .env("TERM", "dumb")
            .current_dir(&self.root)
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

/// Views abbreviate the home directory, so match the path below it.
fn shown(path: &Path) -> String {
    path.components()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<PathBuf>()
        .display()
        .to_string()
}

fn read_views_succeed(fixture: &Fixture, expected: &[&str]) -> Result<()> {
    for arguments in [
        vec!["--print", "next"],
        vec!["--print", "list"],
        vec!["--print", "stale"],
        vec!["--print", "lanes"],
    ] {
        let text = fixture.ok(&arguments)?;
        assert!(text.contains("* Problems :: "), "{arguments:?}: {text}");
        for needle in expected {
            assert!(
                text.contains(needle),
                "{arguments:?} lacks {needle}: {text}"
            );
        }
    }
    Ok(())
}

#[test]
fn missing_prerequisite_on_an_unselected_card_is_reported_and_removable() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "TODO", "")?;
    let path = fixture.card(2, "TODO", ":DEPENDS_ON: C99\n")?;
    fixture.ok(&["--lane", "main", "check"]).unwrap_err();
    read_views_succeed(
        &fixture,
        &[
            "C2 :: C2: missing deps card C99",
            &shown(&path),
            "Fix :: c 2 deps remove 99",
        ],
    )?;
    assert!(fixture.ok(&["--print", "next"])?.contains("- C1 Card 1"));
    // Reading the damaged card and its neighbours still works.
    assert!(
        fixture
            .ok(&["--print", "2"])?
            .contains("Context evidence 2")
    );
    assert!(
        fixture
            .ok(&["--print", "1"])?
            .contains("Context evidence 1")
    );
    let deps = fixture.ok(&["--print", "2", "deps"])?;
    assert!(deps.contains("C99 (missing)"), "{deps}");
    let check = fixture.fails(&["check"])?;
    assert!(check.contains(&shown(&path)), "{check}");
    assert!(check.contains("missing deps card C99"), "{check}");
    // Edits to the damaged card that leave the problem are refused.
    let refused = fixture.fails(&["set", "2", "done", "--note", "Result"])?;
    assert!(refused.contains("missing deps card C99"), "{refused}");
    // Removing the reference repairs the card.
    fixture.ok(&["2", "deps", "remove", "99"])?;
    assert!(!fs::read_to_string(&path)?.contains(":DEPENDS_ON:"));
    assert!(!fixture.ok(&["--print", "next"])?.contains("* Problems"));
    fixture.ok(&["check"])?;
    // Re-adding the missing reference is refused.
    let refused = fixture.fails(&["2", "deps", "add", "99"])?;
    assert!(refused.contains("unknown card: C99"), "{refused}");
    Ok(())
}

#[test]
fn lanes_without_scheduling_schema_one_are_refused_by_reads_checks_and_new() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "TODO", "")?;
    let index = fixture.notes.join("main/index.org");
    for (meta, expected) in [
        (
            UNSCHEDULED_META.to_owned(),
            "lane main is not a scheduling lane; this version of c supports only SCHEDULING_SCHEMA 1",
        ),
        (
            SCHEDULED_META.replace(":SCHEDULING_SCHEMA: 1", ":SCHEDULING_SCHEMA: 2"),
            "lane main: unsupported SCHEDULING_SCHEMA: 2",
        ),
    ] {
        fs::write(&index, &meta)?;
        for arguments in [
            vec!["check"],
            vec!["--print", "list"],
            vec!["--print", "next"],
            vec!["--print", "1"],
            vec!["new", "Another card", "--origin", "Fixture"],
        ] {
            let error = fixture.fails(&arguments)?;
            assert!(error.contains(expected), "{arguments:?}: {error}");
        }
        assert!(!fixture.notes.join("C2").exists());
    }
    Ok(())
}

#[test]
fn missing_prerequisite_blocks_a_selected_card() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "NEXT", ":DEPENDS_ON: C99\n")?;
    let blocked = fixture.ok(&["--print", "list", "--state", "blocked"])?;
    assert!(blocked.contains("- C1 Card 1"), "{blocked}");
    assert!(blocked.contains("blocked: C99 (missing)"), "{blocked}");
    assert!(blocked.contains("[problem: see Problems]"), "{blocked}");
    let ready = fixture.ok(&["--print", "list", "--state", "ready"])?;
    assert!(!ready.contains("- C1 Card 1"), "{ready}");
    let refused = fixture.fails(&["set", "1", "started"])?;
    assert!(refused.contains("C99 (missing)"), "{refused}");
    Ok(())
}

#[test]
fn closed_group_with_open_member_can_be_repaired_either_way() -> Result<()> {
    for repair in [
        vec!["2", "groups", "remove", "1"],
        vec!["set", "1", "started", "--reopen", "--note", "More work"],
    ] {
        let fixture = Fixture::new()?;
        // Reopening is a primary-checkout operation.
        fixture.git_init()?;
        let group = fixture.card(1, "DONE", "")?;
        let member = fixture.card(2, "TODO", ":GROUPS: C1\n")?;
        fixture.card(3, "TODO", "")?;
        read_views_succeed(&fixture, &["open member of closed container C1"])?;
        assert!(fixture.ok(&["--print", "1", "members"])?.contains("C2"));
        let check = fixture.fails(&["check"])?;
        assert!(check.contains(&shown(&member)), "{check}");
        // An unrelated edit to the involved card leaves the problem: refused.
        fixture.fails(&["2", "priority", "A"])?;
        // Unrelated cards remain editable.
        fixture.ok(&["3", "priority", "A"])?;
        fixture.ok(&repair)?;
        assert!(!fixture.ok(&["--print", "next"])?.contains("* Problems"));
        if repair[0] == "set" {
            assert!(fs::read_to_string(&group)?.contains(":TODO_STATE: STARTED"));
        } else {
            assert!(!fs::read_to_string(&member)?.contains(":GROUPS:"));
        }
    }
    Ok(())
}

#[test]
fn new_violations_are_still_rejected_in_a_damaged_project() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "TODO", ":DEPENDS_ON: C2\n")?;
    let path = fixture.card(2, "TODO", "")?;
    fixture.card(3, "TODO", ":DEPENDS_ON: C99\n")?;
    fixture.card(4, "TODO", "")?;
    let before = fs::read(&path)?;
    for arguments in [
        vec!["2", "deps", "add", "1"],
        vec!["2", "deps", "add", "99"],
        vec!["2", "deps", "add", "2"],
    ] {
        fixture.fails(&arguments)?;
        assert_eq!(fs::read(&path)?, before, "{arguments:?}");
    }
    // A violation introduced on another card (nesting) is also rejected.
    fixture.ok(&["4", "groups", "add", "2"])?;
    let nested = fixture.fails(&["2", "groups", "add", "3"])?;
    assert!(nested.contains("nested containers"), "{nested}");
    Ok(())
}

#[test]
fn stray_card_directory_is_a_problem_not_a_fatal_error() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "TODO", "")?;
    fs::create_dir(fixture.notes.join("C500"))?;
    let missing = fixture.notes.join("C500/index.org");
    read_views_succeed(&fixture, &["C500 :: card directory has no index.org"])?;
    let shown = fixture.fails(&["--print", "500"])?;
    assert!(shown.contains(&self::shown(&missing)), "{shown}");
    let check = fixture.fails(&["check"])?;
    assert!(check.contains(&self::shown(&missing)), "{check}");
    fixture.ok(&["set", "1", "next"])?;
    Ok(())
}

#[test]
fn unstamped_heading_is_reported_and_blocks_only_its_own_edits() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "TODO", "")?;
    let path = fixture.card(2, "TODO", "")?;
    fs::write(
        &path,
        fs::read_to_string(&path)? + "* TODO Unstamped task\nBody\n",
    )?;
    let fix = format!("Fix :: c stamp ~/{}", shown(&path));
    read_views_succeed(
        &fixture,
        &["heading lacks ID or ADDED: TODO Unstamped task", &fix],
    )?;
    assert!(
        fixture
            .ok(&["--print", "2"])?
            .contains("Context evidence 2")
    );
    let refused = fixture.fails(&["set", "2", "next"])?;
    assert!(refused.contains(&shown(&path)), "{refused}");
    let clock = fixture.fails(&["clock-in", "2"])?;
    assert!(clock.contains(&shown(&path)), "{clock}");
    let check = fixture.fails(&["check"])?;
    assert!(
        check.contains(&format!("fix: c stamp ~/{}", shown(&path))),
        "{check}"
    );
    fixture.ok(&["set", "1", "next"])?;
    fixture.ok(&["stamp", &path.display().to_string()])?;
    fixture.ok(&["set", "2", "next"])?;
    fixture.ok(&["check"])?;
    Ok(())
}

#[test]
fn unparseable_card_is_listed_and_named_by_every_strict_path() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "TODO", "")?;
    let path = fixture.card(2, "TODO", "")?;
    fs::write(
        &path,
        fs::read_to_string(&path)? + "* Broken\n#+begin_example\n",
    )?;
    let named = shown(&path);
    read_views_succeed(&fixture, &["C2 :: unclosed Org block", &named])?;
    for arguments in [
        vec!["--print", "2"],
        vec!["set", "2", "next"],
        vec!["2", "priority", "A"],
        vec!["check"],
    ] {
        let error = fixture.fails(&arguments)?;
        assert!(
            error.contains(&format!("{named}: unclosed Org block")),
            "{arguments:?}: {error}"
        );
    }
    // Adding a reference to an unreadable card is refused with its path.
    let refused = fixture.fails(&["1", "deps", "add", "2"])?;
    assert!(refused.contains(&named), "{refused}");
    fixture.ok(&["set", "1", "next"])?;
    Ok(())
}

#[test]
fn every_card_parse_error_names_its_file() -> Result<()> {
    let fixture = Fixture::new()?;
    let path = fixture.card(7, "TODO", "")?;
    let good = fs::read_to_string(&path)?;
    let broken = [
        (good.clone() + "#+begin_src\n", "unclosed Org block"),
        (
            good.replace("* Context\n", "* Background\n"),
            "card needs Context",
        ),
        (
            good.replace(":MODE: CONTRACT\n", ":MODE: CONTRACT\n:mode: AGAIN\n"),
            "duplicate Org property: MODE",
        ),
        (good.replace(":LANE: main\n", ""), "bad card properties"),
    ];
    for (text, message) in broken {
        fs::write(&path, &text)?;
        let parsed = model::parse_card(&path, text.clone()).unwrap_err();
        let loaded = model::load_card(&path).unwrap_err();
        for error in [parsed, loaded] {
            let rendered = format!("{error:#}");
            assert!(
                rendered.starts_with(&format!("{}: ", path.display())),
                "{rendered}"
            );
            assert!(rendered.contains(message), "{rendered}");
        }
        let edit = cards::org::modify(&path, &fixture.directory.path().join("locks"), |_| Ok(()));
        if message.starts_with("unclosed") {
            let rendered = format!("{:#}", edit.unwrap_err());
            assert!(rendered.contains(&path.display().to_string()), "{rendered}");
        }
    }
    Ok(())
}

#[test]
fn provider_catalog_skips_broken_cards() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.card(1, "TODO", "")?;
    let path = fixture.card(2, "TODO", "")?;
    fs::write(
        &path,
        fs::read_to_string(&path)? + "* Broken\n#+begin_example\n",
    )?;
    let project = cards::project::Project::new(&fixture.root, None)?;
    let provider = CardFilesystem::new(project);
    let catalog = provider.catalog()?;
    assert!(catalog.contains_key(&CardId(1)));
    assert!(!catalog.contains_key(&CardId(2)));
    let entries = provider.entries("cards:", false)?;
    assert!(entries.contains(&"cards:C1/".to_string()), "{entries:?}");
    assert_eq!(provider.members("todo")?, vec!["C1".to_string()]);
    Ok(())
}

fn parsed(path: &Path, id: u64, state: &str, properties: &str) -> model::Card {
    let text = format!(
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: {state}\n:ID: org:m{id}\n:ADDED: [2026-10-04 Sun]\n{properties}:END:\n#+title: C{id} — Card\n* Context\n:PROPERTIES:\n:ID: org:c{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nText\n"
    );
    model::parse_card(&path.join(format!("C{id}/index.org")), text).unwrap()
}

#[test]
fn tolerant_graph_records_problems_and_strict_graph_rejects_them() {
    let root = Path::new("/fixture/notes");
    let cards = || {
        vec![
            parsed(root, 1, "NEXT", ":DEPENDS_ON: C99\n"),
            parsed(root, 2, "DONE", ""),
            parsed(root, 3, "TODO", ":GROUPS: C2\n"),
            parsed(root, 4, "TODO", ":DEPENDS_ON: C5\n"),
            parsed(root, 5, "TODO", ":DEPENDS_ON: C4\n"),
        ]
    };
    assert!(Graph::new(cards()).is_err());
    let graph = Graph::tolerant(cards(), Vec::new()).unwrap();
    let kinds: Vec<_> = graph.problems.iter().map(|p| (p.card, p.kind)).collect();
    assert!(kinds.contains(&(CardId(1), ProblemKind::Reference)));
    assert!(kinds.contains(&(CardId(3), ProblemKind::Reference)));
    assert!(kinds.contains(&(CardId(4), ProblemKind::Cycle)));
    assert_eq!(graph.problems.len(), 3, "{:?}", graph.problems);
    let first = graph.get(CardId(1)).unwrap();
    assert!(first.selected && first.blocked && !first.ready);
    assert_eq!(first.unmet, vec![CardId(99)]);
    assert!(graph.ensure_valid().is_err());
    // Reopening the group repairs C3's problem; C4/C5 are not involved.
    assert!(
        graph
            .ensure_transition(CardId(2), Lifecycle::Started)
            .is_ok()
    );
    // Closing C4 leaves its cycle: rejected.
    assert!(
        graph
            .ensure_transition(CardId(4), Lifecycle::Cancelled)
            .is_err()
    );
}
