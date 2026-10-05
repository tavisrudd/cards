//! C188: single-card views show that card's problems, and a malformed graph
//! property leaves the card readable and repairable by a `c` command while
//! `c check` and new edits stay strict.

use anyhow::Result;
use cards::{model, scheduling::Graph};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
        fs::write(root.join("AGENTS.md"), "Single-card fixture\n")?;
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
        Ok(Self {
            directory,
            root,
            notes,
        })
    }

    fn card_with_context(
        &self,
        id: u64,
        state: &str,
        properties: &str,
        context: &str,
    ) -> Result<PathBuf> {
        let directory = self.notes.join(format!("C{id}"));
        fs::create_dir_all(&directory)?;
        let path = directory.join("index.org");
        fs::write(
            &path,
            format!(
                "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: {state}\n:MODE: CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-04 Sun]\n{properties}:END:\n#+title: C{id} — Card {id}\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\n{context}\n* Scope and gate\n:PROPERTIES:\n:ID: org:scope-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nFixture only\n"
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

    fn card(&self, id: u64, state: &str, properties: &str) -> Result<PathBuf> {
        self.card_with_context(id, state, properties, &format!("Context evidence {id}"))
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

fn property(path: &Path, key: &str) -> Result<Option<String>> {
    let prefix = format!(":{key}:");
    Ok(fs::read_to_string(path)?
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).map(|v| v.trim().to_owned())))
}

// Gap 1: single-card views show the card's own problems.

#[test]
fn brief_packet_lists_missing_prerequisite_as_blocker_and_problem() -> Result<()> {
    let fixture = Fixture::new(true)?;
    fixture.card(1, "DONE", "")?;
    fixture.card(2, "NEXT", ":DEPENDS_ON: C1 C99\n")?;
    let packet = fixture.ok(&["--print", "2"])?;
    assert!(packet.contains("Context evidence 2"), "{packet}");
    assert!(packet.contains("- Blocked by :: C99 (missing)"), "{packet}");
    assert!(
        packet.contains("- Problem :: C2: missing deps card C99"),
        "{packet}"
    );
    assert!(packet.contains("fix: c 2 deps remove 99"), "{packet}");
    let deps = fixture.ok(&["--print", "2", "deps"])?;
    assert!(deps.contains("- Blocked by :: C99 (missing)"), "{deps}");
    assert!(deps.contains("fix: c 2 deps remove 99"), "{deps}");
    let groups = fixture.ok(&["--print", "2", "groups"])?;
    assert!(groups.contains("fix: c 2 deps remove 99"), "{groups}");
    Ok(())
}

#[test]
fn brief_packet_shows_problems_in_a_legacy_lane() -> Result<()> {
    let fixture = Fixture::new(false)?;
    fixture.card(2, "TODO", ":DEPENDS_ON: C99\n")?;
    let packet = fixture.ok(&["--print", "2"])?;
    assert!(packet.contains("Context evidence 2"), "{packet}");
    assert!(
        packet.contains("- Problem :: C2: missing deps card C99"),
        "{packet}"
    );
    assert!(packet.contains("fix: c 2 deps remove 99"), "{packet}");
    Ok(())
}

#[test]
fn unreadable_prerequisite_is_a_blocker_with_a_problem_line() -> Result<()> {
    let fixture = Fixture::new(true)?;
    let broken = fixture.card(5, "TODO", "")?;
    fs::write(&broken, "not an org card\n")?;
    fixture.card(2, "NEXT", ":DEPENDS_ON: C5\n")?;
    for arguments in [vec!["--print", "2"], vec!["--print", "2", "deps"]] {
        let text = fixture.ok(&arguments)?;
        assert!(
            text.contains("- Blocked by :: C5 (unreadable)"),
            "{arguments:?}: {text}"
        );
        assert!(
            text.contains("- Problem :: C2: prerequisite C5 is unreadable"),
            "{arguments:?}: {text}"
        );
        assert!(text.contains("c 2 deps remove 5"), "{arguments:?}: {text}");
    }
    Ok(())
}

#[test]
fn problem_line_survives_a_tight_packet_budget() -> Result<()> {
    let fixture = Fixture::new(true)?;
    let long = "Long context sentence that fills the budget. ".repeat(200);
    fixture.card_with_context(2, "NEXT", ":DEPENDS_ON: C99\n", &long)?;
    let packet = fixture.ok(&["--print", "2", "--tokens", "250"])?;
    assert!(
        packet.contains("- Problem :: C2: missing deps card C99"),
        "{packet}"
    );
    assert!(packet.contains("fix: c 2 deps remove 99"), "{packet}");
    assert!(packet.contains("- Blocked by :: C99 (missing)"), "{packet}");
    Ok(())
}

// Gap 2: malformed graph properties.

#[test]
fn malformed_depends_on_reads_normally_and_is_repaired_by_removing_junk() -> Result<()> {
    let fixture = Fixture::new(true)?;
    fixture.card(1, "TODO", "")?;
    let path = fixture.card(3, "NEXT", ":DEPENDS_ON: C1 C1 junk\n")?;
    let packet = fixture.ok(&["--print", "3"])?;
    assert!(packet.contains("Context evidence 3"), "{packet}");
    // Valid references still count: C1 is open, so C3 is blocked by it.
    assert!(packet.contains("- Blocked by :: C1 (TODO)"), "{packet}");
    assert!(
        packet.contains(
            "- Problem :: C3: DEPENDS_ON \"C1 C1 junk\" is not a unique canonical ID list"
        ),
        "{packet}"
    );
    assert!(packet.contains("fix: c 3 deps remove junk"), "{packet}");
    let deps = fixture.ok(&["--print", "3", "deps"])?;
    assert!(deps.contains("- Prerequisites :: C1"), "{deps}");
    assert!(deps.contains("fix: c 3 deps remove junk"), "{deps}");
    let next = fixture.ok(&["--print", "next"])?;
    assert!(next.contains("Fix :: c 3 deps remove junk"), "{next}");
    let check = fixture.fails(&["check"])?;
    assert!(check.contains("DEPENDS_ON \"C1 C1 junk\""), "{check}");
    // Other edits of the damaged card stay refused until the repair.
    let refused = fixture.fails(&["3", "priority", "A"])?;
    assert!(refused.contains("c 3 deps remove junk"), "{refused}");
    fixture.ok(&["3", "deps", "remove", "junk"])?;
    assert_eq!(property(&path, "DEPENDS_ON")?.as_deref(), Some("C1"));
    let log = fs::read_to_string(&path)?;
    assert!(log.contains("- DEPENDS_ON C1 C1 junk → C1"), "{log}");
    fixture.ok(&["check"])?;
    assert!(!fixture.ok(&["--print", "3"])?.contains("Problem ::"));
    Ok(())
}

#[test]
fn duplicate_and_lowercase_ids_are_normalised_by_an_idempotent_add() -> Result<()> {
    let fixture = Fixture::new(true)?;
    fixture.card(1, "TODO", "")?;
    fixture.card(2, "DONE", "")?;
    let path = fixture.card(3, "NEXT", ":DEPENDS_ON: C1 C1 c2\n")?;
    let deps = fixture.ok(&["--print", "3", "deps"])?;
    assert!(deps.contains("- Prerequisites :: C1, C2"), "{deps}");
    assert!(deps.contains("fix: c 3 deps add 1 2"), "{deps}");
    fixture.fails(&["check"])?;
    fixture.ok(&["3", "deps", "add", "1", "2"])?;
    assert_eq!(property(&path, "DEPENDS_ON")?.as_deref(), Some("C1 C2"));
    fixture.ok(&["check"])?;
    Ok(())
}

#[test]
fn malformed_value_in_a_legacy_lane_can_be_repaired() -> Result<()> {
    let fixture = Fixture::new(false)?;
    fixture.card(1, "TODO", "")?;
    let path = fixture.card(3, "TODO", ":DEPENDS_ON: C1 C1\n")?;
    assert!(
        fixture
            .ok(&["--print", "3"])?
            .contains("fix: c 3 deps add 1")
    );
    fixture.ok(&["3", "deps", "add", "1"])?;
    assert_eq!(property(&path, "DEPENDS_ON")?.as_deref(), Some("C1"));
    fixture.ok(&["check"])?;
    // A real addition in a legacy lane is still refused.
    fixture.card(4, "TODO", "")?;
    fixture.fails(&["3", "deps", "add", "4"])?;
    Ok(())
}

#[test]
fn malformed_groups_property_is_repaired_by_groups_remove() -> Result<()> {
    let fixture = Fixture::new(true)?;
    fixture.card(10, "NEXT", "")?;
    let path = fixture.card(3, "TODO", ":GROUPS: C10 bogus!\n")?;
    let groups = fixture.ok(&["--print", "3", "groups"])?;
    assert!(groups.contains("- Groups :: C10"), "{groups}");
    assert!(
        groups.contains("GROUPS \"C10 bogus!\" is not a unique canonical ID list"),
        "{groups}"
    );
    assert!(
        groups.contains("fix: c 3 groups remove 'bogus!'"),
        "{groups}"
    );
    // C10 still selects its member.
    assert!(fixture.ok(&["--print", "next"])?.contains("C3 Card 3"));
    fixture.fails(&["check"])?;
    fixture.ok(&["3", "groups", "remove", "bogus!"])?;
    assert_eq!(property(&path, "GROUPS")?.as_deref(), Some("C10"));
    fixture.ok(&["check"])?;
    Ok(())
}

#[test]
fn each_printed_fix_works_when_a_card_has_several_problems() -> Result<()> {
    let fixture = Fixture::new(true)?;
    fixture.card(1, "TODO", "")?;
    let path = fixture.card(3, "NEXT", ":DEPENDS_ON: C1 C1 junk C99\n")?;
    let deps = fixture.ok(&["--print", "3", "deps"])?;
    assert!(deps.contains("fix: c 3 deps remove junk"), "{deps}");
    assert!(deps.contains("fix: c 3 deps remove 99"), "{deps}");
    // The first fix is a partial repair: it clears one problem and adds none.
    fixture.ok(&["3", "deps", "remove", "junk"])?;
    assert_eq!(property(&path, "DEPENDS_ON")?.as_deref(), Some("C1 C99"));
    fixture.fails(&["check"])?;
    // An edit that clears nothing on the damaged card stays refused.
    fixture.fails(&["3", "priority", "A"])?;
    fixture.ok(&["3", "deps", "remove", "99"])?;
    assert_eq!(property(&path, "DEPENDS_ON")?.as_deref(), Some("C1"));
    fixture.ok(&["check"])?;
    Ok(())
}

#[test]
fn malformed_values_are_still_refused_as_new_edits() -> Result<()> {
    let fixture = Fixture::new(true)?;
    fixture.card(1, "TODO", "")?;
    fixture.card(3, "NEXT", ":DEPENDS_ON: C1 junk\n")?;
    fixture.card(4, "NEXT", "")?;
    fixture.fails(&["4", "deps", "add", "junk"])?;
    fixture.fails(&["4", "deps", "add", "0"])?;
    // Removing a token the property does not contain is refused.
    fixture.fails(&["3", "deps", "remove", "other"])?;
    fixture.fails(&["4", "deps", "remove", "junk"])?;
    fixture.ok(&["check"]).unwrap_err();
    Ok(())
}

#[test]
fn strict_graph_rejects_a_malformed_property() -> Result<()> {
    let fixture = Fixture::new(true)?;
    let path = fixture.card(3, "TODO", ":DEPENDS_ON: C3x\n")?;
    let card = model::parse_card(&path, fs::read_to_string(&path)?)?;
    assert!(card.deps.is_empty());
    let error = Graph::new(vec![card]).unwrap_err().to_string();
    assert!(error.contains("DEPENDS_ON \"C3x\""), "{error}");
    Ok(())
}
