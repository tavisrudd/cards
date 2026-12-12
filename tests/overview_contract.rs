mod common;

use cards::{
    activity::Activity,
    model::{self, Card, CardId},
    org::OrgDocument,
    overview::{self, OverviewKind, OverviewOptions},
    project::Project,
    scheduling::Graph,
};
use chrono::NaiveDateTime;
use std::fs;

fn date(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
}
fn fixture() -> (tempfile::TempDir, Project) {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("AGENTS.md"), "fixture").unwrap();
    let lane = temp.path().join("notes/main");
    fs::create_dir_all(lane.join("active")).unwrap();
    fs::create_dir(lane.join("next")).unwrap();
    fs::write(
        lane.join("index.org"),
        common::lane_index("main", "* Main\n"),
    )
    .unwrap();
    let project = Project::new(temp.path(), None).unwrap();
    (temp, project)
}
/// Make the lane's `sequence.org` an active dispatch plan.
fn activate_sequence(project: &Project) {
    fs::write(
        project.notes.join("main/index.org"),
        common::active_sequence_lane_index("main", "* Main\n"),
    )
    .unwrap();
}
fn card(project: &Project, id: u64, state: &str) -> Card {
    let directory = project.notes.join(format!("C{id}"));
    fs::create_dir(&directory).unwrap();
    let text = format!(
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: {state}\n:END:\n#+title: C{id} — Card {id}\n* Context\nTest\n"
    );
    let mut document = OrgDocument::parse(text).unwrap();
    document.stamp(None, date("2026-10-01 10:00")).unwrap();
    let path = directory.join("index.org");
    fs::write(&path, &document.text).unwrap();
    if matches!(state, "TODO" | "NEXT" | "WAITING") {
        std::os::unix::fs::symlink(
            format!("../../C{id}"),
            project.notes.join(format!("main/next/C{id}")),
        )
        .unwrap();
    }
    model::parse_card(&path, document.text).unwrap()
}
fn options(kind: OverviewKind) -> OverviewOptions {
    OverviewOptions {
        kind,
        now: Some(date("2026-10-04 10:00")),
        ..Default::default()
    }
}

#[test]
fn started_partition_precedes_context_and_hides_empty_subgroups() {
    let (_temp, project) = fixture();
    let mut first = card(&project, 1, "STARTED");
    first.activity = Activity {
        clocked_in: false,
        last_work: Some(date("2026-10-04 09:00")),
    };
    let mut second = card(&project, 2, "STARTED");
    second.activity.last_work = Some(date("2026-10-01 10:00"));
    let third = card(&project, 3, "TODO");
    activate_sequence(&project);
    fs::write(
        project.notes.join("main/sequence.org"),
        "* Group\nHelpful context\n- C3 Card 3\n  child detail\n",
    )
    .unwrap();
    let graph = Graph::new(vec![first.clone(), second, third]).unwrap();
    let text = overview::render(&project, &graph, &options(OverviewKind::Status)).unwrap();
    assert!(text.contains("** started 2\n*** active 1\n- C1 Card 1\n*** stale 1\n- C2 Card 2"));
    assert!(text.find("** started").unwrap() < text.find("** sequenced").unwrap());
    assert!(text.contains("*** Group\nHelpful context\n1. C3 Card 3\n   child detail"));
    let graph = Graph::new(vec![first]).unwrap();
    let text = overview::render(&project, &graph, &options(OverviewKind::Status)).unwrap();
    assert!(!text.contains("*** stale"));
    assert!(!text.lines().next().unwrap().contains(":0"));
    let graph = Graph::new(Vec::new()).unwrap();
    let text = overview::render(&project, &graph, &options(OverviewKind::Status)).unwrap();
    assert!(!text.contains("** started"));
}

#[test]
fn selected_group_members_nest_once_with_compact_metadata() {
    let (_temp, project) = fixture();
    let group = card(&project, 1, "NEXT");
    let mut member = card(&project, 2, "TODO");
    member.groups = vec![CardId(1)];
    let graph = Graph::new(vec![group, member]).unwrap();
    let text = overview::render(&project, &graph, &options(OverviewKind::List)).unwrap();
    assert!(
        text.contains("** next 2\n- C1 Card 1\n  - C2 Card 2"),
        "{text}"
    );
    assert_eq!(text.matches("C2 Card 2").count(), 1);
    assert!(!text.contains("(via"));
    assert!(!text.contains("** selected"));
    assert!(!text.contains("** ready"));
}

#[test]
fn via_suffix_links_each_group_and_preserves_nesting_and_plain_output() {
    for group_state in ["NEXT", "STARTED"] {
        let (_temp, project) = fixture();
        let mut member = card(&project, 1, "TODO");
        member.priority = model::Priority::A;
        member.groups = vec![CardId(3), CardId(4)];
        let first = card(&project, 3, group_state);
        let second = card(&project, 4, "STARTED");
        let graph = Graph::new(vec![member, first, second]).unwrap();
        let link = |id| {
            format!(
                "[[file:{}][C{id}]]",
                project.notes.join(format!("C{id}/index.org")).display()
            )
        };
        for kind in [OverviewKind::List, OverviewKind::Status] {
            for limit in [None, Some(1)] {
                let nested = group_state == "NEXT" && limit.is_none();
                let mut opts = options(kind);
                opts.limit = limit;
                let plain = overview::render(&project, &graph, &opts).unwrap();
                let sources = if nested { "C4" } else { "C3, C4" };
                let indent = if nested { "  " } else { "" };
                assert!(
                    plain
                        .lines()
                        .any(|line| line == format!("{indent}- C1 Card 1 [#A] (via {sources})")),
                    "{plain}"
                );
                opts.pretty = true;
                let rich = overview::render(&project, &graph, &opts).unwrap();
                let sources = if nested {
                    link(4)
                } else {
                    format!("{}, {}", link(3), link(4))
                };
                let row = format!("{indent}- {} Card 1 [#A] (via {sources})", link(1));
                assert!(rich.lines().any(|line| line == row), "{rich}");
                assert_eq!(rich.matches(" Card 1 ").count(), 1);
                for id in [3, 4] {
                    assert!(project.notes.join(format!("C{id}/index.org")).is_file());
                }
            }
        }
    }
}

#[test]
fn sequence_shortlist_preserves_group_context_and_literal_blocks() {
    let (_temp, project) = fixture();
    let graph = Graph::new(vec![card(&project, 1, "TODO"), card(&project, 2, "TODO")]).unwrap();
    let sequence = "Preamble [[https://example.test][context]]\n* First\n- C1 Card 1\n  details\n#+begin_example\n- C99 literal\n#+end_example\n* Second\n- C2 Card 2\n";
    activate_sequence(&project);
    fs::write(project.notes.join("main/sequence.org"), sequence).unwrap();
    let mut opts = options(OverviewKind::Status);
    opts.limit = Some(1);
    let text = overview::render(&project, &graph, &opts).unwrap();
    assert!(text.contains("Preamble [[https://example.test][context]]"));
    assert!(text.contains("- C99 literal"));
    assert!(!text.contains("*** Second"));
    assert!(text.contains("\n...\n"));
    opts.kind = OverviewKind::List;
    let text = overview::render(&project, &graph, &opts).unwrap();
    assert!(text.contains("*** Second\n2. C2 Card 2"));
}

#[test]
fn rich_section_links_are_stable_and_resolve_to_drawers() {
    let (_temp, project) = fixture();
    let graph = Graph::new(vec![card(&project, 1, "TODO")]).unwrap();
    let mut opts = options(OverviewKind::Status);
    opts.pretty = true;
    let text = overview::render(&project, &graph, &opts).unwrap();
    assert_eq!(text, overview::render(&project, &graph, &opts).unwrap());
    let id = text
        .lines()
        .next()
        .unwrap()
        .split("[[id:")
        .nth(1)
        .unwrap()
        .split(']')
        .next()
        .unwrap();
    assert!(text.contains(&format!(":ID: {id}\n")));
    assert!(text.contains(&format!(
        "[[file:{}][C1]]",
        project.notes.join("C1/index.org").display()
    )));
}

/// A closed card whose meta LOGBOOK records the given lifecycle transitions.
fn closed_card(project: &Project, id: u64, state: &str, events: &[(&str, &str)]) -> Card {
    let directory = project.notes.join(format!("C{id}"));
    fs::create_dir(&directory).unwrap();
    let logbook: String = events
        .iter()
        .map(|(to, at)| format!("- Card state STARTED → {to} [{at}]\n"))
        .collect();
    let text = format!(
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: {state}\n:END:\n:LOGBOOK:\n{logbook}:END:\n#+title: C{id} — Card {id}\n* Context\nTest\n"
    );
    let mut document = OrgDocument::parse(text).unwrap();
    document.stamp(None, date("2026-10-01 10:00")).unwrap();
    let path = directory.join("index.org");
    fs::write(&path, &document.text).unwrap();
    model::parse_card(&path, document.text).unwrap()
}

#[test]
fn closed_sections_list_newest_closeout_first() {
    let (_temp, project) = fixture();
    let mut early = closed_card(&project, 1, "DONE", &[("DONE", "2026-10-01 Thu 09:00")]);
    early.priority = model::Priority::A;
    // Reopened and closed again: the latest closeout counts.
    let reclosed = closed_card(
        &project,
        2,
        "DONE",
        &[
            ("DONE", "2026-09-01 Tue 09:00"),
            ("DONE", "2026-10-03 Sat 09:00"),
        ],
    );
    let middle = closed_card(&project, 3, "DONE", &[("DONE", "2026-10-02 Fri 09:00")]);
    let unrecorded = closed_card(&project, 4, "DONE", &[]);
    let dropped = closed_card(
        &project,
        5,
        "CANCELLED",
        &[("CANCELLED", "2026-10-01 Thu 08:00")],
    );
    let later = closed_card(
        &project,
        6,
        "CANCELLED",
        &[("CANCELLED", "2026-10-02 Fri 08:00")],
    );
    let graph = Graph::new(vec![early, reclosed, middle, unrecorded, dropped, later]).unwrap();
    let text = overview::render(&project, &graph, &options(OverviewKind::List)).unwrap();
    let position = |id: &str| text.find(&format!("- {id} ")).unwrap();
    assert!(position("C2") < position("C3"), "{text}");
    assert!(position("C3") < position("C1"), "{text}");
    assert!(position("C1") < position("C4"), "{text}");
    assert!(position("C6") < position("C5"), "{text}");
}

#[test]
fn tui_list_views_declare_a_wide_fill_column() {
    let (_temp, project) = fixture();
    let graph = Graph::new(vec![card(&project, 1, "TODO")]).unwrap();
    let mut list = options(OverviewKind::List);
    list.pretty = true;
    let pretty = overview::render(&project, &graph, &list).unwrap();
    assert!(!pretty.contains("fill-column"), "{pretty}");
    list.tui = true;
    let text = overview::render(&project, &graph, &list).unwrap();
    let last = format!(
        "\n* COMMENT local variables\n# Local Variables:\n# fill-column: {}\n# End:\n",
        overview::LIST_FILL_COLUMN
    );
    assert!(text.ends_with(&last), "{text}");
    list.pretty = false;
    list.tui = false;
    let plain = overview::render(&project, &graph, &list).unwrap();
    assert!(!plain.contains("fill-column"), "{plain}");
    let mut status = options(OverviewKind::Status);
    status.pretty = true;
    status.tui = true;
    let status = overview::render(&project, &graph, &status).unwrap();
    assert!(!status.contains("fill-column"), "{status}");
}

#[test]
fn list_without_lane_shows_every_lane_under_its_heading() {
    let (_temp, project) = fixture();
    let other = project.notes.join("other");
    fs::create_dir_all(other.join("active")).unwrap();
    fs::create_dir(other.join("next")).unwrap();
    fs::write(
        other.join("index.org"),
        common::lane_index("other", "* Other\n"),
    )
    .unwrap();
    let main_card = card(&project, 1, "TODO");
    let mut other_card = card(&project, 2, "TODO");
    fs::remove_file(project.notes.join("main/next/C2")).unwrap();
    std::os::unix::fs::symlink("../../C2", other.join("next/C2")).unwrap();
    other_card.lane = "other".into();
    let graph = Graph::new(vec![main_card, other_card]).unwrap();
    let text = overview::render(&project, &graph, &options(OverviewKind::List)).unwrap();
    let main = text.find("* main").expect(&text);
    let lane = text.find("* other").expect(&text);
    let position = |id: &str| text.find(&format!("- {id} ")).expect(&text);
    assert!(main < position("C1") && position("C1") < lane, "{text}");
    assert!(lane < position("C2"), "{text}");
    let mut selected = options(OverviewKind::List);
    selected.lane = Some("other".into());
    let text = overview::render(&project, &graph, &selected).unwrap();
    assert!(
        !text.contains("* main") && !text.contains("- C1 "),
        "{text}"
    );
    assert!(text.contains("- C2 "), "{text}");
}

#[test]
fn lane_order_leads_with_main_or_the_project_named_lane() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("zproject");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("AGENTS.md"), "fixture").unwrap();
    let lane = |name: &str| {
        let path = root.join("notes").join(name);
        fs::create_dir_all(path.join("active")).unwrap();
        fs::create_dir(path.join("next")).unwrap();
        fs::write(path.join("index.org"), common::lane_index(name, "* Lane\n")).unwrap();
    };
    for name in ["alpha", "zproject", "zzz"] {
        lane(name);
    }
    let project = Project::new(&root, None).unwrap();
    assert_eq!(
        overview::lane_names(&project).unwrap(),
        ["zproject", "alpha", "zzz"]
    );
    lane("main");
    assert_eq!(
        overview::lane_names(&project).unwrap(),
        ["main", "alpha", "zproject", "zzz"]
    );
}

#[test]
fn stale_dates_are_oldest_first_with_unknown_last() {
    let (_temp, project) = fixture();
    let mut a = card(&project, 1, "STARTED");
    a.activity.last_work = Some(date("2026-10-02 10:00"));
    let mut b = card(&project, 2, "STARTED");
    b.activity.last_work = Some(date("2026-10-01 10:00"));
    let c = card(&project, 3, "STARTED");
    let graph = Graph::new(vec![a, b, c]).unwrap();
    let text = overview::render(&project, &graph, &options(OverviewKind::Stale)).unwrap();
    assert!(text.find("- C2").unwrap() < text.find("- C1").unwrap());
    assert!(text.find("- C1").unwrap() < text.find("- C3").unwrap());
    assert!(text.contains("Last work :: unknown"));
    assert!(text.contains("Inactive :: 3d 0h 0m"));
    assert_eq!(
        overview::stale_count(&graph, None, date("2026-10-04 10:00")),
        3
    );
}

#[test]
fn completed_assignment_checkout_sees_only_the_return_route() {
    let (temp, project) = fixture();
    card(&project, 1, "TODO");
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.invalid"][..],
        &["config", "commit.gpgsign", "false"][..],
        &["add", "."][..],
        &["commit", "-qm", "Baseline"][..],
    ] {
        cards::git::run(&project.root, args).unwrap();
    }
    common::publish_coordination(&project.root, 2);
    // Git discovery occurs before registration; reconstruct the command snapshot.
    let project = Project::new(&project.root, None).unwrap();
    let worktree = temp.path().join("task");
    cards::git::run(
        &project.root,
        &[
            "worktree",
            "add",
            "-qb",
            "task-C1",
            worktree.to_str().unwrap(),
        ],
    )
    .unwrap();
    cards::coordination::assign(&project, "C1", &worktree).unwrap();
    let task = Project::new(&worktree, None).unwrap();
    // An assigned checkout renders its card through the normal snapshot.
    assert!(
        overview::render_focused(&task, &options(OverviewKind::Status))
            .unwrap()
            .is_none()
    );
    let path = task.notes.join("C1/index.org");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace(":TODO_STATE: TODO", ":TODO_STATE: DONE");
    fs::write(&path, text).unwrap();
    cards::git::run(&worktree, &["add", "notes/C1/index.org"]).unwrap();
    cards::git::run(&worktree, &["commit", "-qm", "Complete C1"]).unwrap();
    cards::coordination::receipt(&project, "C1", "complete", None, false, None).unwrap();
    fs::remove_dir_all(task.notes.join("C1")).unwrap();
    let text = overview::render_focused(&task, &options(OverviewKind::Status))
        .unwrap()
        .unwrap();
    assert!(text.contains("complete/completed"));
    assert!(text.contains("no next dispatch here"));
}
