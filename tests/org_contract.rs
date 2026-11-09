use cards::provenance::AgentContext;
use cards::{
    activity, lifecycle,
    model::{self, CardId, Lifecycle},
    org::{self, OrgDocument},
    scheduling::Graph,
};
use chrono::{Duration, NaiveDateTime};
use std::{fs, path::Path, process::Command};

fn now() -> NaiveDateTime {
    NaiveDateTime::parse_from_str("2026-10-01 12:00", "%Y-%m-%d %H:%M").unwrap()
}

fn caller() -> AgentContext {
    AgentContext {
        session_id: Some("observed-session".into()),
        agent: "test-agent".into(),
        harness: Some("test".into()),
        model: None,
        effort: None,
        observed_at: None,
        source: None,
        agent_id: None,
        coordinator: false,
        user: None,
        turn_id: Some("turn-2".into()),
        msg_idx: Some(3),
    }
}

fn task() -> OrgDocument {
    OrgDocument::parse("#+TODO: TODO(t) STARTED(s!) WAITING(w@/!) | DONE(d!) CANCELLED(c@)\n* TODO [#B] Work :tag:\n:PROPERTIES:\n:ID: org:task\n:ADDED: [2020-01-01 Wed]\n:END:\n:LOGBOOK:\n- Existing evidence\n:END:\nText.\n** Child\nChild body.\n").unwrap()
}

fn card(id: u64, state: Lifecycle, fields: &str) -> model::Card {
    let path = format!("/fixture/C{id}/index.org");
    let text = format!(
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: {state}\n:ID: org:meta-{id}\n:ADDED: [2020-01-01 Wed]\n{fields}:END:\n#+title: C{id} — Work {id}\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2020-01-01 Wed]\n:END:\nContext text.\n* TODO Work\n:PROPERTIES:\n:ID: org:task-{id}\n:ADDED: [2020-01-01 Wed]\n:END:\n"
    );
    model::parse_card(Path::new(&path), text).unwrap()
}

#[test]
fn scanner_preserves_literals_and_bounds_drawers_at_real_headings() {
    let source = "* Real\n#+begin_src org\n* Fake\n:PROPERTIES:\n:ID: fake\n:END:\n#+end_src\n:CLOCK:\n* Fake again\n:END:\n** Child\n";
    let document = OrgDocument::parse(source).unwrap();
    assert_eq!(document.text, source);
    assert_eq!(document.headings.len(), 3);
    assert_eq!(document.title(&document.headings[2]), "Child");
    assert!(OrgDocument::parse("* Work\n#+begin_src org\nUnclosed\n").is_err());
    assert!(OrgDocument::parse("* Work\n:PROPERTIES:\n:ID: lost\n").is_ok());
}

#[test]
fn stamping_retains_planning_properties_and_literal_examples() {
    let prefix = "* TODO Existing\nSCHEDULED: <2026-10-01 Thu>\n:PROPERTIES:\n:ID: org:existing\n:ADDED: [2020-01-01 Wed]\n:CUSTOM_ID: public\n:END:\n#+begin_src org\n* Literal\n#+end_src\n";
    let mut document = OrgDocument::parse(format!(
        "{prefix}** New\nBody\n* Partial\n:PROPERTIES:\n:ID:\n:ADDED:\n:OTHER: Keep\n:END:\n"
    ))
    .unwrap();
    assert_eq!(document.stamp(Some("org:clock"), now()).unwrap(), 2);
    assert!(document.text.starts_with(prefix));
    for heading in &document.headings[1..] {
        let properties = document.properties(heading).unwrap();
        assert_eq!(
            uuid::Uuid::parse_str(properties["ID"].strip_prefix("org:").unwrap())
                .unwrap()
                .get_version_num(),
            7
        );
        assert_eq!(properties["CLOCK-WHEN-ADDED"], "org:clock");
        assert_eq!(properties["ADDED"], "[2026-10-01 Thu 12:00]");
    }
    assert_eq!(
        document.properties(&document.headings[2]).unwrap()["OTHER"],
        "Keep"
    );
    let before = document.text.clone();
    assert_eq!(document.stamp(None, now()).unwrap(), 0);
    assert_eq!(document.text, before);
}

#[test]
fn duplicate_properties_and_ids_fail_before_stamp() {
    let duplicate =
        OrgDocument::parse("* Work\n:PROPERTIES:\n:ID: one\n:id: two\n:END:\n").unwrap();
    assert!(duplicate.properties(&duplicate.headings[0]).is_err());
    let mut duplicate = OrgDocument::parse(
        "* One\n:PROPERTIES:\n:ID: same\n:END:\n* Two\n:PROPERTIES:\n:ID: same\n:END:\n",
    )
    .unwrap();
    let original = duplicate.text.clone();
    assert!(duplicate.stamp(None, now()).is_err());
    assert_eq!(duplicate.text, original);
}

#[test]
fn transition_keeps_org_syntax_provenance_and_idempotence() {
    let mut document = task();
    lifecycle::transition(
        &mut document,
        "org:task",
        "DONE",
        &caller(),
        Some("Fixed issue"),
        false,
        now(),
    )
    .unwrap();
    assert!(document.text.contains("* DONE [#B] Work :tag:\n"));
    assert!(
        document
            .text
            .contains("- Existing evidence\n- State \"DONE\"")
    );
    for field in [
        "Fixed issue",
        "Agent: test-agent",
        "Session-ID: observed-session",
        "Turn-ID: turn-2",
        "Msg-Idx: 3",
    ] {
        assert!(document.text.contains(&format!("  {field}")));
    }
    assert!(!document.text.contains("Model:"));
    assert!(!document.text.contains("Effort:"));
    assert!(document.text.ends_with("Text.\n** Child\nChild body.\n"));
    let before = document.text.clone();
    lifecycle::transition(
        &mut document,
        "org:task",
        "DONE",
        &caller(),
        None,
        false,
        now(),
    )
    .unwrap();
    assert_eq!(document.text, before);
}

#[test]
fn repeated_tasks_unknown_states_and_metadata_transitions_are_guarded() {
    let mut document = task();
    let before = document.text.clone();
    assert!(
        lifecycle::transition(
            &mut document,
            "org:task",
            "PAUSED",
            &caller(),
            None,
            false,
            now()
        )
        .is_err()
    );
    assert_eq!(document.text, before);
    let mut document =
        OrgDocument::parse(before.replace("Text.", "SCHEDULED: <2026-10-01 Thu +1w>")).unwrap();
    assert!(
        lifecycle::transition(
            &mut document,
            "org:task",
            "DONE",
            &caller(),
            None,
            false,
            now()
        )
        .is_err()
    );
    let mut card = card(1, Lifecycle::Todo, "");
    assert!(
        lifecycle::transition(
            &mut card.document,
            "org:meta-1",
            "DONE",
            &caller(),
            None,
            false,
            now()
        )
        .is_err()
    );
    lifecycle::transition(
        &mut card.document,
        "org:meta-1",
        "STARTED",
        &caller(),
        None,
        true,
        now(),
    )
    .unwrap();
    assert!(card.document.text.contains(":TODO_STATE: STARTED\n"));
    assert!(card.document.text.contains("- Card state TODO → STARTED"));
}

#[test]
fn clock_owner_and_duration_are_preserved() {
    let mut document = task();
    lifecycle::clock_document(
        &mut document,
        "org:task",
        "clock-in",
        &caller(),
        None,
        now(),
    )
    .unwrap();
    let before = document.text.clone();
    let mut other = caller();
    other.session_id = Some("another-session".into());
    assert!(
        lifecycle::clock_document(&mut document, "org:task", "clock-out", &other, None, now())
            .is_err()
    );
    assert_eq!(document.text, before);
    lifecycle::clock_document(
        &mut document,
        "org:task",
        "clock-out",
        &caller(),
        None,
        now() + Duration::minutes(67),
    )
    .unwrap();
    assert!(
        document
            .text
            .contains("CLOCK: [2026-10-01 Thu 12:00]--[2026-10-01 Thu 13:07] => 1:07")
    );
    assert!(!document.text.contains(":CLOCK_SESSION_ID:"));
}

#[test]
fn crlf_and_no_final_newline_survive_mutations() {
    let mut document =
        OrgDocument::parse("* TODO Task\r\n:PROPERTIES:\r\n:ID: org:task\r\n:ADDED: old\r\n:END:")
            .unwrap();
    lifecycle::transition(
        &mut document,
        "org:task",
        "DONE",
        &caller(),
        None,
        false,
        now(),
    )
    .unwrap();
    assert!(!document.text.replace("\r\n", "").contains('\n'));
    assert!(document.text.contains(":LOGBOOK:\r\n"));
}

#[test]
fn atomic_edits_preserve_external_changes_and_skip_unchanged_writes() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("document.org");
    fs::write(&path, task().text).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    org::modify(&path, &temporary.path().join("locks"), |_| Ok(())).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    let result = org::modify(&path, &temporary.path().join("locks"), |document| {
        fs::write(&path, "External edit\n")?;
        document.insert_lines(document.lines.len(), "Our edit")
    });
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "External edit\n");
}

#[test]
fn activity_counts_drawer_evidence_only_and_checks_window_boundary() {
    let work = OrgDocument::parse("* Work\n:LOGBOOK:\n- Card state TODO → STARTED [2026-09-30 Wed 12:00]\n:END:\n#+begin_example\n:CLOCK:\nCLOCK: [2026-10-01 Thu 12:00]\n:END:\n#+end_example\n").unwrap();
    let evidence = activity::activity(&work).unwrap();
    assert!(evidence.active(now()));
    assert!(!evidence.active(now() + Duration::minutes(1)));
    assert!(!evidence.active(now() - Duration::days(2)));
    let work =
        OrgDocument::parse("* Work\n:CLOCK:\nCLOCK: [2020-01-01 Wed 12:00]\n:END:\n").unwrap();
    assert!(activity::activity(&work).unwrap().active(now()));
}

#[test]
fn latest_lifecycle_start_survives_waiting_and_resets_on_reopen() {
    let doc = OrgDocument::parse("* COMMENT meta\n:LOGBOOK:\n- Card state TODO → STARTED [2026-01-01 Thu 10:00]\n- Card state STARTED → WAITING [2026-01-02 Fri 10:00]\n- Card state WAITING → STARTED [2026-01-03 Sat 10:00]\n- Card state STARTED → DONE [2026-01-04 Sun 10:00]\n- Card state DONE → STARTED [2026-09-30 Wed 12:00]\n:END:\n").unwrap();
    assert_eq!(
        activity::card_start_time(&doc).unwrap(),
        Some(now() - Duration::days(1))
    );
}

#[test]
fn graph_derives_group_selection_but_never_marks_cancelled_dependency_done() {
    let graph = Graph::new(vec![
        card(1, Lifecycle::Todo, ":GROUPS: C3\n:DEPENDS_ON: C2\n"),
        card(2, Lifecycle::Cancelled, ""),
        card(3, Lifecycle::Next, ""),
    ])
    .unwrap();
    let member = graph.get(CardId(1)).unwrap();
    assert!(member.selected && member.blocked && !member.ready);
    assert_eq!(member.selected_by, vec![CardId(3)]);
    assert_eq!(member.unmet, vec![CardId(2)]);
    assert!(graph.ensure_start(CardId(1)).is_err());
    assert_eq!(graph.get(CardId(3)).unwrap().members, vec![CardId(1)]);
    assert!(graph.ensure_transition(CardId(3), Lifecycle::Done).is_err());
    assert!(
        graph
            .ensure_transition(CardId(3), Lifecycle::Cancelled)
            .is_ok()
    );
}

#[test]
fn graph_rejects_nested_groups_and_completion_dependency_cycles() {
    assert!(
        Graph::new(vec![
            card(1, Lifecycle::Todo, ":GROUPS: C2\n"),
            card(2, Lifecycle::Todo, ":GROUPS: C3\n"),
            card(3, Lifecycle::Todo, "")
        ])
        .is_err()
    );
    assert!(
        Graph::new(vec![
            card(1, Lifecycle::Todo, ":GROUPS: C2\n:DEPENDS_ON: C2\n"),
            card(2, Lifecycle::Todo, "")
        ])
        .is_err()
    );
    assert!(
        Graph::new(vec![
            card(1, Lifecycle::Todo, ":GROUPS: C2\n"),
            card(2, Lifecycle::Done, "")
        ])
        .is_err()
    );
    assert!(
        Graph::new(vec![
            card(1, Lifecycle::Todo, ":GROUPS: C2\n"),
            card(2, Lifecycle::Cancelled, "")
        ])
        .is_ok()
    );
}

#[test]
fn scheduling_output_omits_defaults_and_retains_nondefaults() {
    let graph = Graph::new(vec![card(1, Lifecycle::Todo, "")]).unwrap();
    assert_eq!(graph.detail(CardId(1)).unwrap(), "");
    assert_eq!(graph.row_summary(CardId(1), None, false).unwrap(), "");
    let graph = Graph::new(vec![
        card(1, Lifecycle::Todo, ":CARD_PRIORITY: A\n:GROUPS: C2\n"),
        card(2, Lifecycle::Next, ""),
    ])
    .unwrap();
    assert_eq!(
        graph.detail(CardId(1)).unwrap(),
        "- Priority :: [#A]\n- Groups :: C2"
    );
    assert_eq!(
        graph.row_summary(CardId(1), None, false).unwrap(),
        " [#A] (via C2)"
    );
    assert_eq!(
        graph
            .row_summary(CardId(1), Some(CardId(2)), false)
            .unwrap(),
        " [#A]"
    );
}

#[test]
fn serde_ids_and_states_preserve_persistent_contract() {
    let card = card(12, Lifecycle::Next, "");
    let json = serde_json::to_value(card).unwrap();
    assert_eq!(json["id"], "C12");
    assert_eq!(json["todo"], "NEXT");
    assert_eq!(
        model::expand_card_ids(&["1-3".into(), "C2".into()]).unwrap(),
        vec![CardId(1), CardId(2), CardId(3)]
    );
    assert!(model::expand_card_ids(&["3-1".into()]).is_err());
}

fn project_fixture() -> (tempfile::TempDir, cards::project::Project) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
    fs::write(root.join("AGENTS.md"), "Fixture\n").unwrap();
    let lane = root.join("notes/main");
    fs::create_dir_all(lane.join("next")).unwrap();
    fs::create_dir_all(lane.join("active")).unwrap();
    for (name, body) in [
        ("index.org", "* Main\n"),
        ("sequence.org", "* Sequence\n"),
        ("archive-log.org", "* Archive\n"),
    ] {
        let mut document =
            OrgDocument::parse(format!("* COMMENT meta\n:PROPERTIES:\n:END:\n{body}")).unwrap();
        document.stamp(None, now()).unwrap();
        fs::write(lane.join(name), document.text).unwrap();
    }
    let project = cards::project::Project::new(root, None).unwrap();
    (directory, project)
}

#[test]
fn lifecycle_create_start_close_reopen_and_clock_receipts_preserve_lane_contract() {
    let (_directory, project) = project_fixture();
    let id = CardId(125);
    let path = lifecycle::create_card(
        &project,
        "main",
        id,
        "Fixture task",
        "Request",
        &caller(),
        None,
    )
    .unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    assert!(
        lifecycle::check(&project, &graph, None)
            .unwrap()
            .contains("1 cards, 0 started, 1 todo")
    );
    assert!(project.notes.join("main/next/C125").is_symlink());
    lifecycle::set_state(
        &project,
        &graph,
        id,
        Lifecycle::Started,
        &caller(),
        None,
        false,
    )
    .unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    assert!(project.notes.join("main/active/C125").is_symlink());
    assert!(!project.notes.join("main/next/C125").exists());
    lifecycle::clock(&project, &graph, id, "clock-in", &caller(), None).unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    let before = fs::read_to_string(&path).unwrap();
    lifecycle::clock(&project, &graph, id, "clock-in", &caller(), None).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    assert!(
        lifecycle::set_state(
            &project,
            &graph,
            id,
            Lifecycle::Done,
            &caller(),
            Some("Result"),
            false
        )
        .is_err()
    );
    lifecycle::clock(&project, &graph, id, "clock-out", &caller(), None).unwrap();
    let text = fs::read_to_string(&path).unwrap()
        .replace("Define allowed paths and acceptance evidence before implementation.", "Temporary fixture only; receipts and transitions pass.")
        .replace("Refine this headline into a short, concrete outcome or unit of work before\ndispatch. Put dependencies in Context and detailed steps and the stopping\ncondition in this task body.", "Native lifecycle checks passed.");
    fs::write(&path, text).unwrap();
    let doc = OrgDocument::parse(fs::read_to_string(&path).unwrap()).unwrap();
    let task_id = doc
        .heading_id(
            doc.headings
                .iter()
                .find(|h| h.keyword.as_deref() == Some("TODO"))
                .unwrap(),
        )
        .unwrap()
        .unwrap();
    lifecycle::todo(&project, &path, &task_id, "DONE", &caller(), None).unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    lifecycle::set_state(
        &project,
        &graph,
        id,
        Lifecycle::Done,
        &caller(),
        Some("Result"),
        false,
    )
    .unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    assert!(lifecycle::check(&project, &graph, None).is_ok());
    assert!(!project.notes.join("main/active/C125").exists());
    let archive = fs::read_to_string(project.notes.join("main/archive-log.org")).unwrap();
    assert!(archive.contains("[[file:../C125/index.org][C125]] — Result"));
    assert!(
        lifecycle::set_state(
            &project,
            &graph,
            id,
            Lifecycle::Cancelled,
            &caller(),
            Some("Changed mind"),
            false
        )
        .is_err()
    );
    lifecycle::set_state(
        &project,
        &graph,
        id,
        Lifecycle::Started,
        &caller(),
        Some("Reviewed reason"),
        true,
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(project.notes.join("main/archive-log.org")).unwrap(),
        archive
    );
}

#[test]
fn migration_preserves_sequence_and_native_property_edits_guard_the_graph() {
    let (_directory, project) = project_fixture();
    for number in [125, 126] {
        lifecycle::create_card(
            &project,
            "main",
            CardId(number),
            "Fixture task",
            "Request",
            &caller(),
            None,
        )
        .unwrap();
    }
    let sequence_path = project.notes.join("main/sequence.org");
    let mut sequence = fs::read_to_string(&sequence_path).unwrap();
    sequence.push_str("- [[file:../C125/index.org][C125]] selected\n#+begin_src org\n- C126 not selected\n:PROPERTIES:\n:END:\n- C126 still literal\n#+end_src\n");
    fs::write(&sequence_path, &sequence).unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    assert_eq!(
        lifecycle::sequence_ids(&project.notes.join("main"), true).unwrap(),
        vec![CardId(125)]
    );
    let preview = cards::scheduling::migrate(&project, "main", &graph, false, false, None).unwrap();
    assert!(preview.contains("Keep sequenced TODO as TODO: C125"));
    assert_eq!(
        model::load_card(&project.notes.join("C125/index.org"))
            .unwrap()
            .todo,
        Lifecycle::Todo
    );
    cards::scheduling::migrate(&project, "main", &graph, true, false, Some(&caller())).unwrap();
    assert_eq!(fs::read_to_string(&sequence_path).unwrap(), sequence);
    let graph = cards::scheduling::snapshot(&project).unwrap();
    assert_eq!(graph.get(CardId(125)).unwrap().todo, Lifecycle::Todo);
    assert_eq!(graph.get(CardId(126)).unwrap().todo, Lifecycle::Todo);
    cards::scheduling::property_edit(
        &project,
        &graph,
        CardId(126),
        "DEPENDS_ON",
        "C125",
        &caller(),
        None,
    )
    .unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    assert!(graph.ensure_start(CardId(126)).is_err());
    let original = fs::read_to_string(project.notes.join("C125/index.org")).unwrap();
    assert!(
        cards::scheduling::property_edit(
            &project,
            &graph,
            CardId(125),
            "DEPENDS_ON",
            "C126",
            &caller(),
            None
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(project.notes.join("C125/index.org")).unwrap(),
        original
    );
    assert!(lifecycle::check(&project, &graph, None).is_ok());
}

#[test]
fn interrupted_migration_blocks_reads_and_recovery_checks_destination_binding() {
    let (_directory, project) = project_fixture();
    let path = lifecycle::create_card(
        &project,
        "main",
        CardId(125),
        "Fixture",
        "Request",
        &caller(),
        None,
    )
    .unwrap();
    let lane = project.notes.join("main");
    let before = fs::read_to_string(&path).unwrap();
    let directory = project
        .notes_repo()
        .unwrap()
        .unwrap()
        .common
        .join("c-scheduling");
    fs::create_dir_all(&directory).unwrap();
    let journal = directory.join(format!("{}.json", cards::store::stable_key(&lane).unwrap()));
    let receipt = serde_json::json!({"lane": lane, "cards": ["C125"], "files": {path.to_string_lossy().as_ref(): before}});
    fs::write(&journal, serde_json::to_vec(&receipt).unwrap()).unwrap();
    assert!(cards::scheduling::snapshot(&project).is_err());
    fs::write(&path, "Interrupted intermediate state\n").unwrap();
    assert!(
        cards::scheduling::recover(&project, "main")
            .unwrap()
            .contains("Restored pre-migration")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    assert!(cards::scheduling::snapshot(&project).is_ok());
    let bad = serde_json::json!({
        "lane": lane,
        "cards": ["C125"],
        "files": {
            project.root.join("AGENTS.md").to_string_lossy().as_ref(): "Malicious replacement",
        },
    });
    fs::write(&journal, serde_json::to_vec(&bad).unwrap()).unwrap();
    assert!(cards::scheduling::recover(&project, "main").is_err());
    assert_eq!(
        fs::read_to_string(project.root.join("AGENTS.md")).unwrap(),
        "Fixture\n"
    );
}

#[test]
fn native_mutations_reject_card_changes_after_snapshot_preflight() {
    let (_directory, project) = project_fixture();
    let path = lifecycle::create_card(
        &project,
        "main",
        CardId(125),
        "Fixture",
        "Request",
        &caller(),
        None,
    )
    .unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    let changed = fs::read_to_string(&path).unwrap() + "External evidence\n";
    fs::write(&path, &changed).unwrap();
    assert!(
        lifecycle::set_state(
            &project,
            &graph,
            CardId(125),
            Lifecycle::Started,
            &caller(),
            None,
            false
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);
    assert!(project.notes.join("main/next/C125").is_symlink());
}

#[test]
fn legacy_closeout_removes_only_the_real_sequence_item_and_its_continuations() {
    let (_directory, project) = project_fixture();
    for id in [125, 126] {
        lifecycle::create_card(
            &project,
            "main",
            CardId(id),
            "Fixture",
            "Request",
            &caller(),
            None,
        )
        .unwrap();
    }
    let path = project.notes.join("main/sequence.org");
    let examples = "#+begin_example\n- C125 literal example\n:PROPERTIES:\n- C125 literal drawer example\n:END:\n#+end_example\n:DETAILS:\n- C125 drawer content\n:END:\n";
    let source = fs::read_to_string(&path).unwrap()
        + "* Group\n- C125 real work\n  Attached continuation.\n  - C126 nested mention\n\n  More continuation.\n\n- C126 other work\n"
        + examples
        + "* COMMENT Hidden context\n- C125 hidden example\n* COMMENT meta\n- C125 metadata example\n";
    let mut document = OrgDocument::parse(source).unwrap();
    document.stamp(None, now()).unwrap();
    fs::write(&path, &document.text).unwrap();
    let graph = cards::scheduling::snapshot(&project).unwrap();
    assert_eq!(
        lifecycle::sequence_ids(&project.notes.join("main"), true).unwrap(),
        vec![CardId(125), CardId(126)]
    );
    lifecycle::set_state(
        &project,
        &graph,
        CardId(125),
        Lifecycle::Started,
        &caller(),
        None,
        false,
    )
    .unwrap();
    let result = fs::read_to_string(&path).unwrap();
    assert!(!result.contains("- C125 real work"));
    assert!(!result.contains("Attached continuation"));
    assert!(!result.contains("nested mention"));
    assert!(!result.contains("More continuation"));
    assert!(result.contains("- C126 other work\n"));
    assert!(result.contains(examples));
    assert!(result.contains("- C125 hidden example\n"));
    assert!(result.contains("- C125 metadata example\n"));
    assert_eq!(
        lifecycle::sequence_ids(&project.notes.join("main"), true).unwrap(),
        vec![CardId(126)]
    );
    assert!(
        lifecycle::check(
            &project,
            &cards::scheduling::snapshot(&project).unwrap(),
            None
        )
        .is_ok()
    );
}

#[test]
fn legacy_lanes_without_metadata_do_not_activate_scheduling() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("index.org");
    for text in [
        "* Main\n",
        "* COMMENT meta\n* Main\n",
        "* COMMENT meta\n:PROPERTIES:\n:ID: existing\n:END:\n* Main\n",
    ] {
        fs::write(&path, text).unwrap();
        assert!(!cards::scheduling::enabled_lane(directory.path()).unwrap());
    }
    fs::write(
        &path,
        "* COMMENT meta\n:PROPERTIES:\n:SCHEDULING_SCHEMA: 1\n:END:\n* Main\n",
    )
    .unwrap();
    assert!(cards::scheduling::enabled_lane(directory.path()).unwrap());
    fs::write(
        &path,
        "* COMMENT meta\n:PROPERTIES:\n:SCHEDULING_SCHEMA: 2\n:END:\n* Main\n",
    )
    .unwrap();
    assert!(cards::scheduling::enabled_lane(directory.path()).is_err());
    fs::write(&path, "* meta\n* COMMENT meta\n").unwrap();
    assert!(cards::scheduling::enabled_lane(directory.path()).is_err());
}

#[test]
fn bounded_drawers_keep_heading_ids_and_full_property_keys() -> anyhow::Result<()> {
    let source = "* First\r\n:LOGBOOK:\r\nordinary\r\n* TODO [#A] Work :tag:\r\n:properties:\r\n:ID: org:work\r\n:header-args:python: :results output\r\n:header-args:sh: :results silent\r\n:header-args:python+: :var x=1\r\n:eNd:\r\n";
    let mut doc = OrgDocument::parse(source)?;
    let work = doc.find("org:work")?;
    let props = doc.properties(&work)?;
    assert_eq!(props["HEADER-ARGS:PYTHON"], ":results output");
    assert_eq!(props["HEADER-ARGS:SH"], ":results silent");
    assert_eq!(props["HEADER-ARGS:PYTHON+"], ":var x=1");
    assert!(doc.drawer(&doc.headings[0], "LOGBOOK")?.is_none());
    doc.put("org:work", "header-args:python", Some(":results value"))?;
    assert_eq!(
        doc.properties(&doc.find("org:work")?)?["HEADER-ARGS:PYTHON"],
        ":results value"
    );
    assert!(doc.text.contains(":header-args:sh: :results silent\r\n"));
    let duplicate = OrgDocument::parse(
        "* H\n:PROPERTIES:\n:header-args:python: a\n:header-args:python: b\n:END:\n",
    )?;
    assert!(duplicate.properties(&duplicate.headings[0]).is_err());
    Ok(())
}

#[test]
fn heading_names_respect_declared_states_and_keep_progress() -> anyhow::Result<()> {
    let doc = OrgDocument::parse(
        "#+TODO: OPEN | RESOLVED\n* OPEN [#A] Work :tag:other:\n* COMMENT Hidden :tag:\n* OPEN Progress [1/2] :tag:\n* TODO ordinary leading word\n* RESOLVED Finished\n",
    )?;
    assert_eq!(doc.name(&doc.headings[0]), "Work");
    assert_eq!(doc.headings[0].keyword.as_deref(), Some("OPEN"));
    assert!(doc.headings[1].commented);
    assert_eq!(doc.name(&doc.headings[2]), "Progress [1/2]");
    assert_eq!(doc.name(&doc.headings[3]), "TODO ordinary leading word");
    assert!(doc.headings[4].done);
    Ok(())
}

/// Preserve the independent Emacs receipt oracle formerly exercised by the
/// Python suite. Only whitespace and the event timestamp are normalized.
#[test]
fn native_receipts_match_emacs_generated_reference() -> anyhow::Result<()> {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/org-edit-reference.json"))?;
    let mut context = caller();
    context.agent = fixture["context"]["agent"].as_str().unwrap().into();
    context.session_id = Some(fixture["context"]["session_id"].as_str().unwrap().into());
    context.turn_id = None;
    context.msg_idx = None;
    let note = fixture["context"]["note"].as_str().unwrap();
    let timestamp = regex::Regex::new(r"\[\d{4}-\d{2}-\d{2} \w{3} \d{2}:\d{2}\]")?;
    let whitespace = regex::Regex::new(r"[ \t]+")?;
    let normalize = |text: &str| {
        whitespace
            .replace_all(&timestamp.replace_all(text, "[TIME]"), " ")
            .into_owned()
    };
    for case in fixture["cases"].as_array().unwrap() {
        let mut document = OrgDocument::parse(case["source"].as_str().unwrap())?;
        for (action, expected) in case["actions"]
            .as_array()
            .unwrap()
            .iter()
            .zip(case["expected"].as_array().unwrap())
        {
            let action = action.as_str().unwrap();
            if action == "set" {
                lifecycle::transition(
                    &mut document,
                    "org:task",
                    "DONE",
                    &context,
                    Some(note),
                    case["name"] == "card",
                    now(),
                )?;
            } else {
                lifecycle::clock_document(
                    &mut document,
                    "org:task",
                    action,
                    &context,
                    Some(note),
                    now(),
                )?;
            }
            assert_eq!(
                normalize(&document.text),
                expected.as_str().unwrap(),
                "{} {action}",
                case["name"]
            );
        }
    }
    Ok(())
}
