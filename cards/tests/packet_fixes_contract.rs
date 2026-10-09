//! C175: packets budget per section so a card's own contract always survives.
use cards::{
    model::load_card,
    packet::{self, BriefOptions},
    project::Project,
};
use std::path::Path;

const PAD: usize = 60;

fn meta(id: u64, state: &str, logbook: &str) -> String {
    format!(
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: {state}\n:ID: org:meta-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\n{logbook}#+title: C{id} — Fixture {id}\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n"
    )
}

fn section(title: &str, id: &str, body: &str) -> String {
    format!("* {title}\n:PROPERTIES:\n:ID: org:{id}\n:ADDED: [2026-10-04 Sun]\n:END:\n{body}\n")
}

/// A project with card C201 (link target) and C200 written from `body`.
fn fixture(card: &str) -> anyhow::Result<(tempfile::TempDir, Project, std::path::PathBuf)> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    std::fs::write(root.join("AGENTS.md"), "fixture")?;
    let target = root.join("notes/C201/index.org");
    std::fs::create_dir_all(target.parent().unwrap())?;
    std::fs::write(
        &target,
        meta(201, "TODO", "")
            + &section("Context", "ctx-201", "Linked card context marker.")
            + &section("Scope and gate", "gate-201", "Linked gate."),
    )?;
    let path = root.join("notes/C200/index.org");
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, card.to_owned() + &"\n".repeat(PAD))?;
    let project = Project::new(root, None)?;
    Ok((directory, project, path))
}

fn brief(project: &Project, path: &Path, options: BriefOptions) -> anyhow::Result<String> {
    Ok(packet::brief(project, &[load_card(path)?], options)?.text)
}

fn words(n: usize, stem: &str) -> String {
    (0..n)
        .map(|i| format!("{stem}{i}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn long_single_line_gate_with_link_is_clipped_not_dropped() -> anyhow::Result<()> {
    let gate = format!("Gate: {}", words(3000, "clause"));
    let card = meta(200, "STARTED", "")
        + &section(
            "Context",
            "ctx",
            "See [[file:../C201/index.org][the linked card]] for context.",
        )
        + &section("Scope and gate", "gate", &gate)
        + &section("STARTED Current task", "task", "Current task evidence.")
        + &section("TODO Later task", "later", "Later body.");
    let (_directory, project, path) = fixture(&card)?;
    let text = brief(&project, &path, BriefOptions::default())?;
    assert!(packet::token_count(&text)? <= 1500);
    let scope = text.split("** Scope and gate").nth(1).unwrap();
    assert!(scope.trim_start().starts_with("Gate: clause0 clause1"));
    assert!(text.contains("[...]"), "{text}");
    assert!(text.contains("** STARTED Current task"));
    assert!(text.contains("Current task evidence."));
    assert!(text.contains("*** TODO Later task"));
    assert!(text.contains("** C201\n*** Context"), "{text}");
    assert!(text.contains("- More context; c 200 --tokens 3000"));
    // The packet uses most of its budget instead of collapsing to a few words.
    assert!(text.split_whitespace().count() > 600, "{text}");
    Ok(())
}

#[test]
fn long_context_does_not_push_out_gate_or_current_task() -> anyhow::Result<()> {
    let context = (0..400)
        .map(|i| format!("Context line {i} with several filler words."))
        .collect::<Vec<_>>()
        .join("\n");
    let card = meta(200, "TODO", "")
        + &section("Context", "ctx", &context)
        + &section("Scope and gate", "gate", "Gate: the gate marker holds.")
        + &section("TODO First task", "task", "First task body marker.")
        + "** TODO Nested step\n:PROPERTIES:\n:ID: org:nested\n:ADDED: [2026-10-04 Sun]\n:END:\nNested body.\n"
        + &section("TODO Second task", "second", "Second body.");
    let (_directory, project, path) = fixture(&card)?;
    let text = brief(&project, &path, BriefOptions::default())?;
    assert!(packet::token_count(&text)? <= 1500);
    assert!(text.contains("Context line 0 "));
    assert!(text.contains("Gate: the gate marker holds."));
    assert!(text.contains("** TODO First task"));
    assert!(text.contains("First task body marker."));
    assert!(text.contains("*** TODO Nested step"));
    assert!(text.contains("*** TODO Second task"));
    assert!(text.contains("** omitted\n- More context; c 200 --tokens 3000"));
    // Deterministic output.
    assert_eq!(text, brief(&project, &path, BriefOptions::default())?);
    Ok(())
}

#[test]
fn https_only_link_keeps_the_full_card_budget() -> anyhow::Result<()> {
    let filler = (0..300)
        .map(|i| format!("Context line {i} with several filler words."))
        .collect::<Vec<_>>()
        .join("\n");
    let make = |link: &str| {
        meta(200, "TODO", "")
            + &section("Context", "ctx", &format!("{link}\n{filler}"))
            + &section("Scope and gate", "gate", "Gate.")
            + &section("TODO Task", "task", "Body.")
    };
    let (_one, project, path) = fixture(&make("See [[https://example.org][web]]."))?;
    let linked = brief(&project, &path, BriefOptions::default())?;
    let (_two, project, path) = fixture(&make("See web."))?;
    let plain = brief(&project, &path, BriefOptions::default())?;
    assert!(packet::token_count(&linked)? <= 1500);
    assert!(
        packet::token_count(&linked)? + 40 >= packet::token_count(&plain)?,
        "an https link must not reserve linked-context budget"
    );
    assert!(packet::token_count(&linked)? > 1300);
    assert!(linked.contains("** References:\n- web: https://example.org"));
    assert!(!linked.contains("non-Org"));
    Ok(())
}

#[test]
fn closed_card_shows_closeout_note_and_last_result() -> anyhow::Result<()> {
    let logbook = ":LOGBOOK:\n- Card state STARTED → DONE [2026-10-05 Mon 10:06]\n  Note: abc123: shipped the closeout marker\n  Agent: fixture\n:END:\n";
    let card = meta(200, "DONE", logbook)
        + &section("Context", "ctx", "Context.")
        + &section("Scope and gate", "gate", "Gate.")
        + &section("DONE Earlier step", "one", "Earlier body.")
        + &section(
            "DONE Final step",
            "two",
            ":LOGBOOK:\n- State \"DONE\" from \"STARTED\" [2026-10-05 Mon 10:06] \\\\\n  done\n:END:\nResult: the result paragraph marker.",
        );
    let (_directory, project, path) = fixture(&card)?;
    let text = brief(&project, &path, BriefOptions::default())?;
    assert!(text.contains("** Closeout note\n\nabc123: shipped the closeout marker"));
    assert!(text.contains("** DONE Final step\n\nResult: the result paragraph marker."));
    assert!(!text.contains("Earlier body."));
    assert!(text.contains("- 1 earlier completed task; c show-full 200"));
    assert!(!text.contains("Agent: fixture"));
    Ok(())
}

#[test]
fn reopened_card_has_no_closeout_note() -> anyhow::Result<()> {
    let logbook = ":LOGBOOK:\n- Card state STARTED → DONE [2026-10-05 Mon 10:06]\n  Note: stale closeout\n- Card state DONE → STARTED [2026-10-05 Mon 11:00]\n:END:\n";
    let card = meta(200, "STARTED", logbook)
        + &section("Context", "ctx", "Context.")
        + &section("Scope and gate", "gate", "Gate.")
        + &section("TODO Work", "work", "Body.");
    let (_directory, project, path) = fixture(&card)?;
    let text = brief(&project, &path, BriefOptions::default())?;
    assert!(!text.contains("Closeout note"));
    assert!(!text.contains("stale closeout"));
    Ok(())
}

#[test]
fn non_org_links_do_not_consume_expansion_slots() -> anyhow::Result<()> {
    let mut links = (0..9)
        .map(|i| format!("[[https://example.org/{i}][web {i}]]"))
        .collect::<Vec<_>>();
    links.push("[[file:../../cards/][cards/]]".into());
    links.push("[[file:../../README.md][readme]]".into());
    links.push("[[file:../C201/index.org][the card]]".into());
    let card = meta(200, "TODO", "")
        + &section("Context", "ctx", &links.join("\n"))
        + &section("Scope and gate", "gate", "Gate.")
        + &section("TODO Task", "task", "Body.");
    let (_directory, project, path) = fixture(&card)?;
    let text = brief(&project, &path, BriefOptions::default())?;
    assert!(text.contains("** C201\n*** Context"), "{text}");
    assert!(!text.contains("non-Org"));
    assert!(!text.contains("limit 8"));
    assert!(text.contains("- [[file:../../cards/][cards/]]"));
    Ok(())
}

#[test]
fn more_than_eight_org_links_report_only_org_overflow() -> anyhow::Result<()> {
    let mut sections = String::new();
    let mut links = vec!["[[https://example.org][web]]".to_owned()];
    for i in 0..10 {
        sections += &section(&format!("Note {i}"), &format!("n{i}"), &format!("note {i}"));
        links.push(format!("[[id:org:n{i}][note {i}]]"));
    }
    let card = meta(200, "TODO", "")
        + &section("Context", "ctx", &links.join("\n"))
        + &section("Scope and gate", "gate", "Gate.")
        + &section("TODO Task", "task", "Body.")
        + &sections;
    let (_directory, project, path) = fixture(&card)?;
    let text = brief(&project, &path, BriefOptions::default())?;
    assert!(text.contains("- 2 more Org links; limit 8."), "{text}");
    Ok(())
}

#[test]
fn open_tasks_that_cannot_fit_are_named_under_omitted() -> anyhow::Result<()> {
    let mut card = meta(200, "TODO", "")
        + &section("Context", "ctx", "Context.")
        + &section("Scope and gate", "gate", "Gate: the gate marker holds.");
    for i in 0..120 {
        card += &section(
            &format!("TODO Task number {i} with a fairly long descriptive title"),
            &format!("t{i}"),
            "Body.",
        );
    }
    let (_directory, project, path) = fixture(&card)?;
    let options = BriefOptions {
        tokens: 600,
        ..BriefOptions::default()
    };
    let text = brief(&project, &path, options)?;
    assert!(packet::token_count(&text)? <= 600);
    assert!(text.contains("Gate: the gate marker holds."));
    assert!(text.contains("** TODO Task number 0 with"));
    let omitted = text.split("** omitted").nth(1).unwrap();
    assert!(
        omitted.contains(" open tasks not shown: TODO Task number"),
        "{text}"
    );
    Ok(())
}

#[test]
fn pretty_packets_keep_locators_under_budget() -> anyhow::Result<()> {
    let gate = format!("Gate: {}", words(3000, "clause"));
    let card = meta(200, "TODO", "")
        + &section("Context", "ctx", "Context.")
        + &section("Scope and gate", "gate", &gate)
        + &section("TODO Task", "task", "Body.");
    let (_directory, project, path) = fixture(&card)?;
    let options = BriefOptions {
        pretty: true,
        ..BriefOptions::default()
    };
    let text = brief(&project, &path, options)?;
    assert!(packet::token_count(&text)? <= 1500);
    assert!(text.contains("** Scope and gate [[id:org:gate][L:"));
    assert!(text.contains("** TODO Task [[id:org:task][L:"));
    assert!(text.contains("Gate: clause0"));
    Ok(())
}

#[test]
fn decorated_structure_and_search_use_shared_org_names() -> anyhow::Result<()> {
    let card = meta(200, "STARTED", "")
        + &section("Context :research:", "ctx", "Context marker")
        + &section("[#A] Scope and gate :contract:", "gate", "Gate marker")
        + &section("STARTED [#B] Current task :work:", "task", "Task marker")
        + &section("COMMENT Secret :hidden:", "secret", "Secret marker");
    let (_temp, project, path) = fixture(&card)?;
    let output = brief(
        &project,
        &path,
        BriefOptions {
            tokens: 2000,
            ..Default::default()
        },
    )?;
    assert!(output.contains("Context :research:"));
    assert!(output.contains("[#A] Scope and gate :contract:"));
    assert!(output.contains("STARTED [#B] Current task :work:"));
    assert!(!output.contains("Secret marker"));
    let peek = packet::peek(
        &project,
        &["file:index.org::*Current task".into()],
        &path,
        1000,
        false,
    )?
    .text;
    assert!(peek.contains("Task marker"), "{peek}");
    Ok(())
}

#[test]
fn literal_links_stay_literal_and_do_not_expand() -> anyhow::Result<()> {
    let card = meta(200, "STARTED", "")
        + &section(
            "Context",
            "ctx",
            "#+begin_example\n[[file:../C201/index.org][literal reference]]\n* Fake task\n:ID: fake\n#+end_example",
        )
        + &section("Scope and gate", "gate", "Own gate")
        + &section("STARTED Current", "task", "Own task");
    let (_temp, project, path) = fixture(&card)?;
    let output = brief(
        &project,
        &path,
        BriefOptions {
            tokens: 2000,
            ..Default::default()
        },
    )?;
    assert!(output.contains("[[file:../C201/index.org][literal reference]]"));
    assert!(!output.contains("Linked card context marker"));
    let rows = packet::sections(
        "* Body\n:properties:\n:ID: real\n:end:\n:LOGBOOK:\nordinary\n* Next\n:properties:\n:ID: next\n:end:\n",
        false,
    )?;
    assert_eq!(rows[1].org_id.as_deref(), Some("real"));
    assert!(rows[1].body.contains(&":LOGBOOK:".into()));
    assert_eq!(rows[2].org_id.as_deref(), Some("next"));
    Ok(())
}
