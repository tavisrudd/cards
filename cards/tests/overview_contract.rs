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
        "* Main\n* COMMENT meta\n:PROPERTIES:\n:ID: org:lane\n:END:\n",
    )
    .unwrap();
    let project = Project::new(temp.path(), None).unwrap();
    (temp, project)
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
    let mut group = card(&project, 1, "NEXT");
    group.scheduling = true;
    let mut member = card(&project, 2, "TODO");
    member.scheduling = true;
    member.groups = vec![CardId(1)];
    let graph = Graph::new(vec![group, member]).unwrap();
    // Lane migration marker is a metadata property, matching the native detector.
    fs::write(
        project.notes.join("main/index.org"),
        "* COMMENT meta\n:PROPERTIES:\n:SCHEDULING_SCHEMA: 1\n:END:\n",
    )
    .unwrap();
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
        member.scheduling = true;
        member.priority = model::Priority::A;
        member.groups = vec![CardId(3), CardId(4)];
        let mut first = card(&project, 3, group_state);
        first.scheduling = true;
        let mut second = card(&project, 4, "STARTED");
        second.scheduling = true;
        let graph = Graph::new(vec![member, first, second]).unwrap();
        fs::write(
            project.notes.join("main/index.org"),
            "* COMMENT meta\n:PROPERTIES:\n:SCHEDULING_SCHEMA: 1\n:END:\n",
        )
        .unwrap();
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
fn assigned_legacy_overview_ignores_unrelated_malformed_cards() {
    let (temp, project) = fixture();
    card(&project, 1, "TODO");
    fs::create_dir(project.notes.join("C2")).unwrap();
    fs::write(
        project.notes.join("C2/index.org"),
        "malformed unrelated queue card",
    )
    .unwrap();
    let ledger = serde_json::json!({"schema":"codex-task-id-allocations-v1", "next_id":3,
        "allocations":[{"sequence":1,"kind":"legacy-bootstrap","first":1,"last":2,
        "count":2,"lane":"legacy","purpose":"fixture"}]});
    fs::write(
        project.notes.join("codex-task-id-allocations.json"),
        serde_json::to_string(&ledger).unwrap(),
    )
    .unwrap();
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
    // Git discovery occurs before registration; reconstruct the command snapshot.
    let project = Project::new(&project.root, None).unwrap();
    cards::coordination::initialize(&project).unwrap();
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
    let text = overview::render_focused_legacy(&task, &options(OverviewKind::Status))
        .unwrap()
        .unwrap();
    assert!(text.contains("- C1 Card 1"));
    assert!(!text.contains("C2"));
    let path = task.notes.join("C1/index.org");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace(":TODO_STATE: TODO", ":TODO_STATE: DONE");
    fs::write(&path, text).unwrap();
    cards::git::run(&worktree, &["add", "notes/C1/index.org"]).unwrap();
    cards::git::run(&worktree, &["commit", "-qm", "Complete C1"]).unwrap();
    cards::coordination::receipt(&project, "C1", "complete", None, false, None).unwrap();
    fs::remove_dir_all(task.notes.join("C1")).unwrap();
    let text = overview::render_focused_legacy(&task, &options(OverviewKind::Status))
        .unwrap()
        .unwrap();
    assert!(text.contains("complete/completed"));
    assert!(text.contains("no next dispatch here"));
}
