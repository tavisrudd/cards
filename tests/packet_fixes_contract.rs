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
fn explicit_self_link_prepares_an_omitted_completed_body() -> anyhow::Result<()> {
    let card = meta(200, "STARTED", "")
        + &section("Context", "ctx", "See [[id:org:old-result][old result]].")
        + &section("Scope and gate", "gate", "Preserve selected evidence.")
        + &section("STARTED Current task", "task", "Current work.")
        + &section(
            "DONE Old result",
            "old-result",
            "Explicitly requested old evidence. [[file-rev:1234:artifact.txt][artifact]]",
        );
    let (_directory, project, path) = fixture(&card)?;
    let output = brief(
        &project,
        &path,
        BriefOptions {
            pretty: true,
            tokens: 10000,
            ..BriefOptions::default()
        },
    )?;
    assert!(
        output.contains("Explicitly requested old evidence."),
        "{output}"
    );
    assert!(
        output.contains(&format!(
            "file-rev:1234:{}",
            project.root.join("artifact.txt").display()
        )),
        "{output}"
    );
    Ok(())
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
    assert!(text.contains(&format!(
        "** Scope and gate [[file:{}::*Scope and gate][L:",
        path.display()
    )));
    assert!(text.contains(&format!(
        "** TODO Task [[file:{}::*Task][L:",
        path.display()
    )));
    assert!(!text.contains("[[id:org:gate][L:"));
    assert!(text.contains("Gate: clause0"));
    Ok(())
}

#[test]
fn source_locators_work_without_ids_and_keep_pinned_revisions() -> anyhow::Result<()> {
    let card = meta(200, "TODO", "")
        + &section("Context", "ctx", "[[file:../C201/index.org::*Context]]")
        + &section("Scope and gate", "gate", "Gate.");
    let (_directory, project, path) = fixture(&card)?;
    let linked = project.notes.join("C201/index.org");
    let text = std::fs::read_to_string(&linked)?.replace(":ID: org:ctx-201\n", "");
    std::fs::write(&linked, text)?;
    let output = brief(
        &project,
        &path,
        BriefOptions {
            pretty: true,
            tokens: 10000,
            ..BriefOptions::default()
        },
    )?;
    let target = format!("file:{}::*Context", linked.display());
    assert!(output.contains(&format!("[[{target}][L:")), "{output}");
    let followed = packet::peek(&project, &[target], &path, 1000, false)?.text;
    assert!(
        followed.contains("Linked card context marker."),
        "{followed}"
    );
    assert!(
        followed.contains(&format!("[[file:{}::*Context][L:", linked.display())),
        "{followed}"
    );
    let text = std::fs::read_to_string(&linked)?;
    let bracket_line = text.lines().count() + 1;
    std::fs::write(&linked, text + "* Bracket [x]\nBracket body.\n")?;
    let bracket = packet::peek(
        &project,
        &[format!("file:{}::*Bracket [x]", linked.display())],
        &path,
        1000,
        true,
    )?
    .text;
    assert!(
        bracket.contains(&format!(
            "[[file:{}::{bracket_line}][L:{bracket_line}]]",
            linked.display()
        )),
        "{bracket}"
    );

    cards::git::run(&project.root, &["init", "-q"])?;
    cards::git::run(&project.root, &["add", "."])?;
    cards::git::run(
        &project.root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Fixture",
        ],
    )?;
    let revision = cards::git::run(&project.root, &["rev-parse", "HEAD"])?;
    let target = format!(
        "file-rev:{}:notes/C201/index.org::*Context",
        revision.trim()
    );
    let pinned = packet::peek(&project, &[target], &path, 2000, true)?.text;
    assert!(
        pinned.contains(&format!(
            "[[file-rev:{}:{}::*Context][L:",
            revision.trim(),
            linked.display()
        )),
        "{pinned}"
    );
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

#[test]
fn generated_source_nodes_preserve_links_and_resolve_inherited_bases() -> anyhow::Result<()> {
    use cards::org::OrgDocument;
    let card_text = meta(200, "TODO", "")
        + &section(
            "Context",
            "ctx",
            "[[file:artifact.txt][own artifact]]\n#+begin_example\n:PROPERTIES:\n:BASE-DIRECTORY: /literal-only\n:END:\n[[file:literal.txt]]\n#+end_example",
        )
        + &section("Scope and gate", "gate", "Gate.")
        + &section(
            "TODO Task",
            "task",
            "[[file:../C201/index.org::*Context][linked context]]",
        );
    let (_directory, project, path) = fixture(&card_text)?;
    let authored = std::fs::read_to_string(&path)?
        .replace(":ID: org:ctx\n", ":ID: org:ctx\n:BASE-DIRECTORY: assets\n");
    std::fs::write(&path, &authored)?;
    let linked = project.notes.join("C201/index.org");
    let linked_text = std::fs::read_to_string(&linked)?.replace(
        ":ID: org:ctx-201\n",
        ":ID: org:ctx-201\n:BASE-DIRECTORY: data\n",
    ).replace("Linked card context marker.", "Linked card context marker.\n** Nested\n:PROPERTIES:\n:ID: org:nested-base\n:ADDED: [2026-10-14 Wed]\n:BASE-DIRECTORY: child\n:END:\n[[file:nested.txt]]");
    std::fs::write(&linked, &linked_text)?;
    let first = load_card(&path)?;
    let second = load_card(&linked)?;
    let output = packet::brief(
        &project,
        &[first.clone(), second.clone()],
        BriefOptions {
            pretty: true,
            tokens: 8000,
            ..Default::default()
        },
    )?
    .text;
    let doc = OrgDocument::parse(output.clone())?;
    let bases: Vec<_> = doc
        .headings
        .iter()
        .map(|heading| {
            doc.properties(heading)
                .map(|properties| properties.get("BASE-DIRECTORY").cloned())
        })
        .collect::<anyhow::Result<_>>()?;
    for base in [
        project.notes.join("C200"),
        project.notes.join("C200/assets"),
        project.notes.join("C201"),
        project.notes.join("C201/data"),
        project.notes.join("C201/data/child"),
    ] {
        assert!(
            bases.contains(&Some(base.display().to_string())),
            "missing {} in {output}",
            base.display()
        );
    }
    assert!(output.contains("[[file:artifact.txt][own artifact]]"));
    assert!(output.contains("#+begin_example\n:PROPERTIES:\n:BASE-DIRECTORY: /literal-only\n:END:\n[[file:literal.txt]]\n#+end_example"));
    let full = packet::pretty_full(&project, &first)?;
    assert!(full.contains("** Context\n:PROPERTIES:"), "{full}");
    assert!(full.contains("[[file:artifact.txt][own artifact]]"));
    let full = packet::pretty_full(&project, &second)?;
    assert!(full.contains("*** Nested\n:PROPERTIES:"), "{full}");
    let plain = packet::brief(
        &project,
        &[first],
        BriefOptions {
            pretty: false,
            expand: false,
            tokens: 8000,
            ..Default::default()
        },
    )?
    .text;
    assert!(!plain.contains(&format!(":BASE-DIRECTORY: {}", project.notes.display())));
    assert_eq!(std::fs::read_to_string(path)?, authored);
    assert_eq!(std::fs::read_to_string(linked)?, linked_text);
    Ok(())
}

#[test]
fn file_level_bases_and_repository_relative_revision_links_survive_generation() -> anyhow::Result<()>
{
    let card_text = ":PROPERTIES:\n:BASE-DIRECTORY: ../assets\n:END:\n[[file:preamble.txt]]\n"
        .to_owned()
        + &meta(200, "TODO", "")
        + &section("Context", "ctx", "[[file:item.txt]]")
        + &section("Scope and gate", "gate", "Gate.");
    let (_directory, project, path) = fixture(&card_text)?;
    let card = load_card(&path)?;
    let output = packet::pretty_full(&project, &card)?;
    assert!(output.contains("[[file:preamble.txt]]"));
    let root = cards::org::OrgDocument::parse(output.clone())?;
    assert_eq!(
        root.properties(&root.headings[0])?.get("BASE-DIRECTORY"),
        Some(&project.notes.join("assets").display().to_string())
    );
    assert!(
        output.contains(&format!(
            ":BASE-DIRECTORY: {}",
            project.notes.join("assets").display()
        )),
        "{output}"
    );
    for (root, args) in [
        (&project.root, vec!["init", "-q"]),
        (&project.root, vec!["config", "user.name", "Fixture"]),
        (
            &project.root,
            vec!["config", "user.email", "test@example.invalid"],
        ),
        (&project.root, vec!["config", "commit.gpgsign", "false"]),
    ] {
        cards::git::run(root, &args)?;
    }
    std::fs::write(
        project.root.join("shared.org"),
        "* Shared\nRevision body.\n",
    )?;
    cards::git::run(&project.root, &["add", "."])?;
    cards::git::run(&project.root, &["commit", "-qm", "Fixture"])?;
    let revision = cards::git::run(&project.root, &["rev-parse", "--short=8", "HEAD"])?;
    let revision = revision.trim();
    let authored = meta(200, "TODO", "")
        + &section(
            "Context",
            "ctx",
            &format!("[[file-rev:{revision}:shared.org][shared]]"),
        )
        + &section("Scope and gate", "gate", "Gate.");
    std::fs::write(&path, &authored)?;
    let card = load_card(&path)?;
    let output = packet::pretty_full(&project, &card)?;
    assert!(
        output.contains(&format!(
            "[[file-rev:{revision}:{}][shared]]",
            project.root.join("shared.org").display()
        )),
        "{output}"
    );
    let plain = packet::brief(&project, &[card], BriefOptions::default())?.text;
    assert!(
        plain.contains(&format!("file-rev:{revision}:shared.org")),
        "{plain}"
    );
    std::fs::write(
        project.notes.join("C200/shared.org"),
        "* Shared\nCard-specific body.\n",
    )?;
    cards::git::run(&project.root, &["add", "notes/C200/shared.org"])?;
    cards::git::run(&project.root, &["commit", "-qm", "Card-specific target"])?;
    let revision = cards::git::run(&project.root, &["rev-parse", "--short=8", "HEAD"])?;
    let revision = revision.trim();
    let authored = meta(200, "TODO", "")
        + &section(
            "Context",
            "ctx",
            &format!("[[file-rev:{revision}:shared.org::*Shared][card shared]]"),
        )
        + &section("Scope and gate", "gate", "Gate.")
        + &"\n".repeat(PAD);
    let authored = authored.replace(":ID: org:ctx\n", ":ID: org:ctx\n:BASE-DIRECTORY: .\n");
    std::fs::write(&path, authored)?;
    let card = load_card(&path)?;
    let output = packet::brief(
        &project,
        &[card],
        BriefOptions {
            pretty: true,
            tokens: 8000,
            ..Default::default()
        },
    )?
    .text;
    assert!(output.contains("Card-specific body."), "{output}");
    assert!(
        output.contains(&format!(
            "file-rev:{revision}:{}",
            project.notes.join("C200/shared.org").display()
        )),
        "{output}"
    );
    Ok(())
}

#[test]
fn clipping_keeps_generated_base_drawers_atomic() -> anyhow::Result<()> {
    let base = format!("/{}", "a-directory-component/".repeat(200));
    let text = format!(
        "* [[file:heading.org][First]]\n:PROPERTIES:\n:BASE-DIRECTORY: {base}\n:END:\n[[file:first.org]]\n* Second\n:PROPERTIES:\n:BASE-DIRECTORY: /second\n:END:\n[[file:second.org]]\n"
    );
    let heading_end = text.find('\n').unwrap();
    assert!(!packet::bounded(&text, heading_end + 1, "more", Some("")).contains("heading.org"));
    for limit in [29, 50, 100, 250, 500, 1000, 3000, 4500] {
        let bounded = packet::bounded(&text, limit, "more", Some(""));
        assert_eq!(
            bounded.matches(":PROPERTIES:").count(),
            bounded.matches(":END:").count(),
            "{bounded}"
        );
        let bounded = packet::token_bounded(&text, limit, "more", Some(""))?;
        assert_eq!(
            bounded.matches(":PROPERTIES:").count(),
            bounded.matches(":END:").count(),
            "{bounded}"
        );
        assert!(packet::token_count(&bounded)? <= limit);
        if bounded.contains("heading.org") {
            assert!(bounded.contains(&base), "{bounded}");
        }
        for target in ["first.org", "second.org"] {
            if bounded.contains(target) {
                assert!(bounded.contains(":BASE-DIRECTORY:"), "{bounded}");
            }
        }
    }
    Ok(())
}

#[test]
fn first_line_excerpt_keeps_children_with_their_own_base() -> anyhow::Result<()> {
    let card_text = meta(200, "TODO", "") + &section("Context", "ctx", "Context.");
    let (_directory, project, path) = fixture(&card_text)?;
    let report = project.root.join("report.org");
    std::fs::write(
        &report,
        "* Root\n:PROPERTIES:\n:BASE-DIRECTORY: assets\n:END:\nRoot body.\n** [[file:item.org][nested link]]\n:PROPERTIES:\n:BASE-DIRECTORY: child\n:END:\n",
    )?;
    let output = packet::peek(
        &project,
        &["file:../../report.org::*Root".to_owned()],
        &path,
        8000,
        true,
    )?
    .text;
    assert!(
        output.contains("[[file:item.org][nested link]]"),
        "{output}"
    );
    assert!(
        output.contains(&format!(
            ":BASE-DIRECTORY: {}",
            project.root.join("assets/child").display()
        )),
        "{output}"
    );
    Ok(())
}

#[test]
fn pinned_source_identity_survives_a_separate_notes_repository() -> anyhow::Result<()> {
    let card_text = meta(200, "TODO", "") + &section("Context", "ctx", "Context.");
    let (_directory, mut project, path) = fixture(&card_text)?;
    for root in [&project.root, &project.notes] {
        for args in [
            &["init", "-q"][..],
            &["config", "user.name", "Fixture"],
            &["config", "user.email", "test@example.invalid"],
            &["config", "commit.gpgsign", "false"],
        ] {
            cards::git::run(root, args)?;
        }
    }
    std::fs::create_dir(project.root.join("docs"))?;
    let target = project.root.join("docs/code-context.org");
    std::fs::write(&target, "* Code context\nCode evidence.\n")?;
    cards::git::run(
        &project.root,
        &["add", "AGENTS.md", "docs/code-context.org"],
    )?;
    cards::git::run(&project.root, &["commit", "-qm", "Code context"])?;
    let revision = cards::git::run(&project.root, &["rev-parse", "--short=8", "HEAD"])?;
    cards::git::run(&project.notes, &["add", "."])?;
    cards::git::run(&project.notes, &["commit", "-qm", "Notes"])?;
    let text = card_text.replace(
        "Context.\n",
        &format!(
            "[[file-rev:{}:docs/code-context.org::*Code context][code]]\n",
            revision.trim()
        ),
    );
    std::fs::write(&path, text)?;
    let card = load_card(&path)?;
    let output = packet::pretty_full(&project, &card)?;
    let brief = packet::brief(
        &project,
        &[card],
        BriefOptions {
            pretty: true,
            tokens: 8000,
            ..Default::default()
        },
    )?
    .text;
    assert!(
        !brief.contains(&format!(
            "file-rev:{}:{}/docs/code-context.org",
            revision.trim(),
            project.notes.display()
        )),
        "{brief}"
    );
    assert!(
        output.contains(&format!(
            "file-rev:{}:{}::*Code context",
            revision.trim(),
            target.display()
        )),
        "{output}"
    );
    let bad = card_text.replace(
        "Context.\n",
        "[[file-rev:--help:docs/code-context.org][bad pin]]\n",
    );
    std::fs::write(&path, bad)?;
    assert!(
        packet::pretty_full(&project, &load_card(&path)?)?
            .contains("file-rev:--help:docs/code-context.org")
    );
    let related = project.root.join("related-copy");
    cards::git::run(
        &project.root,
        &[
            "clone",
            "-q",
            "--no-hardlinks",
            project.root.to_str().unwrap(),
            related.to_str().unwrap(),
        ],
    )?;
    project.related_roots.push(related);
    std::fs::write(
        &path,
        card_text.replace(
            "Context.\n",
            &format!(
                "[[file-rev:{}:docs/code-context.org][code]]\n",
                revision.trim()
            ),
        ),
    )?;
    let error = packet::pretty_full(&project, &load_card(&path)?)
        .unwrap_err()
        .to_string();
    assert!(error.contains("matches multiple"), "{error}");
    Ok(())
}

#[test]
fn dedicated_target_in_a_list_item_resolves_an_anchor_link() -> anyhow::Result<()> {
    let card = meta(200, "STARTED", "")
        + &section(
            "Context",
            "ctx",
            "See [[file:../C201/index.org::spot-rule][the rule]].",
        )
        + &section("Scope and gate", "gate", "Gate.");
    let (_directory, project, path) = fixture(&card)?;
    let target = path.parent().unwrap().join("../C201/index.org");
    let mut text = std::fs::read_to_string(&target)?;
    text.push_str("* Rules\n:PROPERTIES:\n:ID: org:rules\n:ADDED: [2026-10-04 Sun]\n:END:\n- item <<spot-rule>> anchored marker text\n");
    std::fs::write(&target, text)?;
    let text = brief(&project, &path, BriefOptions::default())?;
    assert!(text.contains("anchored marker text"), "{text}");
    assert!(!text.contains("missing or ambiguous"), "{text}");
    Ok(())
}
