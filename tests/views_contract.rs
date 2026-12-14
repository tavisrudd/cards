//! Observable view and provider contracts independent of a viewer installation.
mod common;

use cards::{
    display,
    model::{Card, load_card},
    packet::{self, BriefOptions},
    project::Project,
    provider::CardFilesystem,
    provider_socket::ProviderConnection,
};
use serde_json::json;
use std::path::Path;

/// Install an executable script without this process ever holding a writable
/// descriptor for it. Test threads fork concurrently; a child forked while
/// such a descriptor is open keeps the file "busy" until it execs, and
/// executing the script then fails with ETXTBSY. `install` writes the final
/// file in its own process, which has exited before the script is used.
fn install_script(path: &Path, body: &str) -> anyhow::Result<()> {
    let staged = path.with_file_name(format!(
        "{}.staged",
        path.file_name().unwrap().to_string_lossy()
    ));
    std::fs::write(&staged, body)?;
    let status = std::process::Command::new("install")
        .args(["-m", "755"])
        .arg(&staged)
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "install {} failed", path.display());
    std::fs::remove_file(staged)?;
    Ok(())
}

fn fixture() -> anyhow::Result<(tempfile::TempDir, Project, Card)> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    std::fs::write(root.join("AGENTS.md"), "fixture")?;
    let card = root.join("notes/C149/index.org");
    std::fs::create_dir_all(card.parent().unwrap())?;
    std::fs::write(
        &card,
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C149\n:LANE: main\n:TODO_STATE: WAITING\n:ID: org:meta\n:ADDED: [2026-10-04 Sun]\n:END:\n#+title: C149 — Fixture\n* Context\n:PROPERTIES:\n:ID: org:context\n:ADDED: [2026-10-04 Sun]\n:END:\nOld text\n* Scope and gate\n:PROPERTIES:\n:ID: org:scope\n:ADDED: [2026-10-04 Sun]\n:END:\nScope evidence\n",
    )?;
    let project = Project::new(root, None)?;
    let card = load_card(&card)?;
    Ok((directory, project, card))
}

#[test]
fn rich_id_lookup_does_not_resolve_unrelated_revision_links() -> anyhow::Result<()> {
    use std::process::Command;

    let (_directory, project, card) = fixture()?;
    let root = &project.root;
    cards::git::run(root, &["init", "-q"])?;
    let text = std::fs::read_to_string(&card.path)?
        + "\n[[id:org:selected-context][selected context]]\n"
        + "[[file-rev:1234:one.txt]] [[file-rev:1234:two.txt]] [[file-rev:1234:three.txt]]\n"
        + "* DONE Old task\n:PROPERTIES:\n:ID: org:old-task\n:END:\n[[file-rev:cafebabe:completed.txt][old revision]]\n"
        + &"\n".repeat(60);
    std::fs::write(&card.path, text)?;
    std::fs::write(
        root.join("selected.org"),
        "* Parent\n:PROPERTIES:\n:BASE-DIRECTORY: assets\n:END:\n** Selected\n:PROPERTIES:\n:ID: org:selected-context\n:END:\nSelected excerpt marker. [[file:kept.txt][kept link]]\n",
    )?;
    std::fs::write(
        root.join("unrelated.org"),
        "* Unrelated\n:PROPERTIES:\n:ID: org:unrelated\n:END:\n[[file-rev:deadbeef:unused.txt][unused revision]]\n#+begin_example\n* Literal\n:PROPERTIES:\n:ID: org:selected-context\n:END:\n#+end_example\n",
    )?;

    // Observe child Git commands without changing PATH in the threaded parent.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let git = std::env::split_paths(&path)
        .map(|directory| directory.join("git"))
        .find(|candidate| candidate.is_file())
        .expect("Git is available for contract fixtures");
    let bin = root.join("bin");
    std::fs::create_dir(&bin)?;
    install_script(
        &bin.join("git"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$C_TEST_GIT_LOG\"\nexec \"$C_TEST_REAL_GIT\" \"$@\"\n",
    )?;
    install_script(&bin.join("pere"), "#!/bin/sh\ncat\n")?;
    let log = root.join("git-queries");
    let output = Command::new(env!("CARGO_BIN_EXE_c"))
        .args(["149", "--pretty", "--tokens", "10000"])
        .current_dir(root)
        .env(
            "PATH",
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)))?,
        )
        .env("C_TEST_REAL_GIT", git)
        .env("C_TEST_GIT_LOG", &log)
        .output()?;
    assert!(output.status.success(), "{:?}", output);
    let packet = String::from_utf8(output.stdout)?;
    assert!(packet.contains("Selected excerpt marker."), "{packet}");
    assert!(packet.contains("[[file:kept.txt][kept link]]"), "{packet}");
    assert!(
        packet.contains(&format!(
            ":BASE-DIRECTORY: {}",
            root.join("assets").display()
        )),
        "{packet}"
    );
    let queries = std::fs::read_to_string(log)?;
    assert!(!queries.contains("deadbeef:"), "{queries}");
    assert!(!queries.contains("cafebabe:"), "{queries}");
    let discovery = format!(
        "-C {} worktree list --porcelain",
        card.path.parent().unwrap().display()
    );
    assert_eq!(
        queries.lines().filter(|line| *line == discovery).count(),
        1,
        "{queries}"
    );
    Ok(())
}

#[test]
fn generated_packets_keep_context_separate_and_resolve_their_original_base() -> anyhow::Result<()> {
    let (_directory, project, card) = fixture()?;
    let mut backend = CardFilesystem::new(project.clone());
    let source = backend.publish_context_source(&card.path)?;
    let uri = backend.publish_packet(
        "* Packet\n".into(),
        "*c list*".into(),
        card.path.parent().unwrap().to_owned(),
        Some(source.clone()),
        "list",
    )?;
    assert!(
        backend
            .entries("cards:", false)?
            .contains(&"cards:C149/".to_owned())
    );
    backend.list_only_packet(&uri)?;
    assert_eq!(backend.entries("cards:", false)?, vec![uri.clone()]);
    let first = backend.read(&uri, None, true)?;
    assert_eq!(first["name"], "*c list*");
    assert_eq!(first["text"], "* Packet\n");
    assert!(first.get("origin").is_none());
    assert_eq!(
        first["navigation"],
        json!({
            "directory": project.root.to_string_lossy(),
            "project_root": project.root.to_string_lossy(),
        })
    );
    assert_eq!(first["producer_context"]["uri"], source);
    let original = backend.read(&source, None, true)?;
    assert!(original.get("navigation").is_none());
    assert_eq!(
        original["origin"]["path"],
        card.path.to_string_lossy().as_ref()
    );
    assert!(
        original["text"]
            .as_str()
            .unwrap()
            .contains(":CARD_ID: C149")
    );
    // Links leave the provider: the real file opens from disk, resolved
    // against the packet's cwd exactly as `pere - --cwd` would.
    assert_eq!(
        backend.resolve(&uri, "index.org")?["uri"],
        format!("file:{}", card.path.canonicalize()?.display())
    );
    assert_eq!(
        backend.resolve(&source, "index.org")?["uri"],
        format!("file:{}", card.path.canonicalize()?.display())
    );
    std::fs::write(&card.path, "Changed outside editor\n")?;
    assert_eq!(
        backend.read(&uri, None, true)?["revision"],
        first["revision"]
    );
    assert_eq!(
        backend.read(&source, original["revision"].as_str(), false)?["text"],
        original["text"]
    );
    assert!(backend.canonical("cards:generated/unknown.org").is_err());
    Ok(())
}

#[test]
fn generated_packet_navigation_uses_project_root_not_packet_cwd() -> anyhow::Result<()> {
    let (directory, project, card) = fixture()?;
    let nested = directory.path().join("tools/subdir");
    std::fs::create_dir_all(&nested)?;
    let discovered = Project::discover(&nested, false, None)?;
    assert_eq!(discovered.root, project.root);

    let mut backend = CardFilesystem::new(discovered.clone());
    let cases = [
        ("overview", discovered.root.clone()),
        ("C149", card.path.parent().unwrap().to_owned()),
        ("C149-C150", nested),
    ];
    for (label, cwd) in cases {
        let uri =
            backend.publish_packet(format!("* {label}\n"), String::new(), cwd, None, label)?;
        let row = backend.read(&uri, None, false)?;
        assert_eq!(
            row["navigation"],
            json!({
                "directory": discovered.root.to_string_lossy(),
                "project_root": discovered.root.to_string_lossy(),
            }),
            "{label}"
        );
        assert!(row.get("origin").is_none());
    }
    assert!(
        backend
            .entries("cards:", false)?
            .iter()
            .any(|uri| uri == "cards:C149/")
    );
    Ok(())
}

#[test]
fn generated_packet_navigation_uses_application_root_with_shared_notes() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("application");
    let notes = directory.path().join("shared-notes");
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(notes.join("C149"))?;
    std::fs::write(root.join("AGENTS.md"), "fixture")?;
    std::fs::write(
        root.join(".c.toml"),
        format!(
            "[project]\nid = \"fixture\"\n[notes]\npath = \"{}\"\nmode = \"shared\"\n",
            notes.display()
        ),
    )?;
    let card_path = notes.join("C149/index.org");
    std::fs::write(&card_path, "* Shared card\n")?;

    // This is the Project chosen by an explicit --root, with an external
    // shared notes attachment. The packet cwd remains its link base.
    let project = Project::discover(&root, true, None)?;
    assert_eq!(project.root, root.canonicalize()?);
    assert_eq!(project.notes, notes.canonicalize()?);
    let mut backend = CardFilesystem::new(project.clone());
    let source = backend.publish_context_source(&card_path)?;
    let uri = backend.publish_packet(
        "* Shared packet\n".into(),
        String::new(),
        card_path.parent().unwrap().to_owned(),
        Some(source.clone()),
        "C149",
    )?;
    let packet = backend.read(&uri, None, false)?;
    assert_eq!(
        packet["navigation"],
        json!({
            "directory": project.root.to_string_lossy(),
            "project_root": project.root.to_string_lossy(),
        })
    );
    assert!(packet.get("origin").is_none());
    assert_eq!(packet["producer_context"]["uri"], source);
    assert_eq!(
        backend.resolve(&uri, "index.org")?["uri"],
        format!("file:{}", card_path.canonicalize()?.display())
    );
    Ok(())
}

#[test]
#[cfg(feature = "socket-viewer")]
fn socket_context_accepts_the_original_four_mib_query_budget() -> anyhow::Result<()> {
    let (_directory, project, card) = fixture()?;
    let text = format!("* Large original\n{}", "x".repeat(2 * 1024 * 1024));
    std::fs::write(&card.path, &text)?;
    let mut backend = CardFilesystem::new(project);
    let uri = backend.publish_context_source(&card.path)?;
    assert_eq!(backend.read(&uri, None, true)?["text"], text);
    std::fs::write(&card.path, "x".repeat(cards::provider::MAX_BYTES + 1))?;
    assert!(backend.read(&uri, None, true).is_err());
    Ok(())
}

#[test]
fn socket_driver() -> anyhow::Result<()> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::fd::FromRawFd;
    use std::os::unix::net::UnixStream;
    let Some(fd) = std::env::var_os("CARDS_TEST_SOCKET_FD") else {
        return Ok(());
    };
    let fd = fd.to_str().unwrap().parse()?;
    // SAFETY: the launcher transfers this inherited descriptor to the child.
    let mut socket = unsafe { UnixStream::from_raw_fd(fd) };
    socket.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    let mut reader = BufReader::new(socket.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let initialized: serde_json::Value = serde_json::from_str(&line)?;
    assert_eq!(initialized["method"], "session.initialize");
    writeln!(
        socket,
        "{}",
        json!({"jsonrpc":"2.0","id":initialized["id"],"result":{"mode":"print"}})
    )?;
    let uri = std::env::var("CARDS_TEST_SOCKET_URI")?;
    writeln!(
        socket,
        "{}",
        json!({"jsonrpc":"2.0","id":"pere:test-read","method":"fs.read","params":{"provider":"cards","uri":uri}})
    )?;
    line.clear();
    reader.read_line(&mut line)?;
    let response: serde_json::Value = serde_json::from_str(&line)?;
    assert_eq!(response["result"]["text"], "* Socket packet\n");
    assert!(response["result"].get("origin").is_none());
    let project_root = std::env::var("CARDS_TEST_SOCKET_ROOT")?;
    assert_eq!(
        response["result"]["navigation"],
        json!({"directory": project_root, "project_root": project_root})
    );
    // Generated packets are named by project and label, never by counter.
    assert!(
        uri.starts_with("cards:") && uri.ends_with("/C149.org"),
        "{uri}"
    );
    assert!(!uri.contains("generated/"), "{uri}");
    let source = response["result"]["producer_context"]["uri"]
        .as_str()
        .unwrap()
        .to_owned();
    writeln!(
        socket,
        "{}",
        json!({"jsonrpc":"2.0","id":"pere:context","method":"fs.read","params":{"provider":"cards","uri":source}})
    )?;
    line.clear();
    reader.read_line(&mut line)?;
    let original: serde_json::Value = serde_json::from_str(&line)?;
    assert!(
        original["result"]["text"]
            .as_str()
            .unwrap()
            .contains(":CARD_ID: C149")
    );
    let directory = format!("{}/", uri.rsplit_once('/').unwrap().0);
    for (index, (scope, recursive, expected)) in [
        ("cards:", false, json!([{"uri": uri}])),
        ("cards:", true, json!([{"uri": uri}])),
        (directory.as_str(), false, json!([{"uri": uri}])),
        (directory.as_str(), true, json!([{"uri": uri}])),
        ("cards:C149/", true, json!([])),
        ("cards:waiting/", false, json!([])),
    ]
    .into_iter()
    .enumerate()
    {
        writeln!(
            socket,
            "{}",
            json!({"jsonrpc":"2.0","id":format!("pere:list-{index}"),"method":"fs.list","params":{"provider":"cards","uri":scope,"recursive":recursive}})
        )?;
        line.clear();
        reader.read_line(&mut line)?;
        let listed: serde_json::Value = serde_json::from_str(&line)?;
        assert_eq!(listed["result"]["entries"], expected, "{line}");
    }
    // Following links out of the synthetic packet must open real files from
    // disk, as pere does for the same packet on stdin with `--cwd` = root.
    for (index, target) in [
        "notes/C149/index.org",
        "file:notes/C149/index.org",
        "id:org:context",
    ]
    .into_iter()
    .enumerate()
    {
        writeln!(
            socket,
            "{}",
            json!({"jsonrpc":"2.0","id":format!("pere:resolve-{index}"),"method":"fs.resolve","params":{"provider":"cards","uri":uri,"target":target}})
        )?;
        line.clear();
        reader.read_line(&mut line)?;
        let response: serde_json::Value = serde_json::from_str(&line)?;
        let resolved = response["result"]["uri"].as_str().unwrap_or_default();
        let path = resolved.strip_prefix("file:").unwrap_or_default();
        assert!(
            Path::new(path).is_absolute() && path.ends_with("/notes/C149/index.org"),
            "{target}: {line}"
        );
        assert!(Path::new(path).is_file());
    }
    let mut stdin = Vec::new();
    std::io::stdin().read_to_end(&mut stdin)?;
    assert!(stdin.is_empty(), "document bytes arrived on stdin");
    println!("SOCKET_PACKET_RECEIVED");
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn event_viewer_driver() -> anyhow::Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::FromRawFd;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let Ok(fd) = std::env::var("CARDS_TEST_EVENT_FD") else {
        return Ok(());
    };
    // SAFETY: the launcher transfers this inherited descriptor to the child.
    let mut socket = unsafe { UnixStream::from_raw_fd(fd.parse()?) };
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(socket.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let initialization: serde_json::Value = serde_json::from_str(&line)?;
    writeln!(
        socket,
        "{}",
        json!({"jsonrpc":"2.0", "id":initialization["id"], "result":{"mode":"print"}})
    )?;
    let uri = std::env::var("CARDS_TEST_EVENT_URI")?;
    let root = std::path::PathBuf::from(std::env::var("CARDS_TEST_EVENT_ROOT")?);
    let request = json!({"jsonrpc":"2.0", "id":"pere:read", "method":"fs.read", "params":{"provider":"cards", "uri":uri}});
    writeln!(socket, "{request}")?;
    line.clear();
    reader.read_line(&mut line)?;
    assert!(
        serde_json::from_str::<serde_json::Value>(&line)?["result"]["text"]
            .as_str()
            .unwrap()
            .contains("Fixture")
    );
    // No spurious reloads while idle, or notifications caused by our own reads.
    socket.set_read_timeout(Some(Duration::from_millis(1200)))?;
    line.clear();
    let error = reader.read_line(&mut line).unwrap_err();
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let card = root.join("notes/C149/index.org");
    let original = std::fs::read_to_string(&card)?;
    for step in 0..4 {
        match step {
            0 => {
                let staged = card.with_extension("tmp");
                std::fs::write(&staged, original.replace("Fixture", "Atomic save"))?;
                std::fs::rename(staged, &card)?;
            }
            1 => {
                let new = root.join("notes/C150/index.org");
                std::fs::create_dir_all(new.parent().unwrap())?;
                std::fs::write(
                    new,
                    original
                        .replace("C149", "C150")
                        .replace("Fixture", "New card"),
                )?;
            }
            2 => {
                let new = root.join("notes/C150/index.org");
                std::fs::write(
                    new,
                    original
                        .replace("C149", "C150")
                        .replace("Fixture", "Edited new card"),
                )?;
            }
            _ => std::fs::remove_dir_all(root.join("notes/C150"))?,
        }
        line.clear();
        reader.read_line(&mut line)?;
        let changed: serde_json::Value = serde_json::from_str(&line)?;
        assert_eq!(changed["method"], "fs.changed", "{line}");
        assert_eq!(changed["params"]["uri"], uri);
        writeln!(socket, "{request}")?;
        loop {
            line.clear();
            reader.read_line(&mut line)?;
            let response: serde_json::Value = serde_json::from_str(&line)?;
            if response["id"] != "pere:read" {
                continue;
            }
            let text = response["result"]["text"].as_str().unwrap();
            match step {
                0 => assert!(text.contains("Atomic save")),
                1 => assert!(text.contains("New card")),
                2 => assert!(text.contains("Edited new card")),
                _ => assert!(!text.contains("C150")),
            }
            break;
        }
    }
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn idle_socket_views_reload_on_atomic_saves_new_cards_and_deletion() -> anyhow::Result<()> {
    let (_directory, project, _card) = fixture()?;
    let lane = project.notes.join("main");
    std::fs::create_dir_all(lane.join("active"))?;
    std::fs::create_dir_all(lane.join("next"))?;
    std::fs::write(
        lane.join("index.org"),
        common::lane_index("main", "* Main\n"),
    )?;
    let executable = project.root.join("mock-event-pere");
    install_script(
        &executable,
        &format!(
            "#!/bin/sh\nexport CARDS_TEST_EVENT_FD=\"$2\" CARDS_TEST_EVENT_URI=\"$3\" CARDS_TEST_EVENT_ROOT='{}'\nexec '{}' --exact event_viewer_driver --nocapture\n",
            project.root.to_string_lossy().replace('\'', "'\\''"),
            std::env::current_exe()?
                .to_string_lossy()
                .replace('\'', "'\\''")
        ),
    )?;
    let output = cards::provider_socket::launch(
        CardFilesystem::new(project),
        vec!["cards:list".into()],
        &executable,
        cards::provider_socket::ViewerStyle::Pretty,
    )?;
    assert_eq!(
        output.code,
        0,
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    Ok(())
}

#[test]
fn socket_launch_delivers_packets_without_stdin_and_collects_print_output() -> anyhow::Result<()> {
    let (_directory, project, card) = fixture()?;
    let executable = project.root.join("mock-pere");
    let root = project.root.to_string_lossy().replace('\'', "'\\''");
    install_script(
        &executable,
        &format!(
            "#!/bin/sh\nexport CARDS_TEST_SOCKET_FD=\"$2\" CARDS_TEST_SOCKET_URI=\"$3\" CARDS_TEST_SOCKET_ROOT='{}'\nexec '{}' --exact socket_driver --nocapture\n",
            root,
            std::env::current_exe()?
                .to_string_lossy()
                .replace('\'', "'\\''")
        ),
    )?;
    let mut backend = CardFilesystem::new(project.clone());
    let source = backend.publish_context_source(&card.path)?;
    let uri = backend.publish_packet(
        "* Socket packet\n".into(),
        String::new(),
        project.root,
        Some(source),
        "C149",
    )?;
    backend.list_only_packet(&uri)?;
    let output = cards::provider_socket::launch(
        backend,
        vec![uri],
        &executable,
        cards::provider_socket::ViewerStyle::Pretty,
    )?;
    assert_eq!(output.code, 0);
    assert!(String::from_utf8(output.stdout)?.contains("SOCKET_PACKET_RECEIVED"));
    Ok(())
}

#[test]
fn generated_packet_labels_name_views_and_subject_cards() -> anyhow::Result<()> {
    use cards::provider::packet_label;
    use std::path::PathBuf;
    let card = |id: u32| PathBuf::from(format!("/p/notes/C{id}/index.org"));
    assert_eq!(packet_label("status", "* Next\n", &[]), "next");
    assert_eq!(packet_label("list", "", &[]), "list");
    assert_eq!(packet_label("stale", "", &[]), "stale");
    assert_eq!(packet_label("lanes", "", &[]), "lanes");
    let brief = "* C170 | todo | inactive | One\n** [[file-rev:abc:notes/C132/index.org][C132]]\n";
    assert_eq!(
        packet_label("show-brief", brief, &[card(132), card(170)]),
        "C170"
    );
    assert_eq!(
        packet_label(
            "show-brief",
            "* C170 | a\n* C171 | b\n",
            &[card(170), card(171)]
        ),
        "C170-C171"
    );
    assert_eq!(
        packet_label(
            "show-full",
            "* [[file:/p/notes/C170/index.org][C170 - One:]]\n",
            &[card(170)]
        ),
        "C170-full"
    );
    assert_eq!(
        packet_label("members", "* C170 members :: 0\n", &[]),
        "C170-members"
    );
    assert_eq!(
        packet_label("show-full", "", &[card(170), card(171)]),
        "C170-C171-full"
    );
    let many = (125..=140)
        .filter(|id| id % 4 != 3)
        .map(|id| format!("* C{id} | x\n"))
        .collect::<String>();
    assert_eq!(
        packet_label("show-brief", &many, &[]),
        "C125-to-C140-12-cards"
    );
    assert_eq!(
        packet_label(
            "peek",
            "",
            &[PathBuf::from("/p/notes/C170/report--socket handoff.org")]
        ),
        "peek-report--socket-handoff"
    );
    assert_eq!(packet_label("peek", "", &[card(170)]), "peek-C170");
    assert_eq!(packet_label("show-brief", "", &[]), "show-brief");
    assert_eq!(packet_label("???", "", &[]), "packet");

    let (directory, project, _card) = fixture()?;
    let mut backend = CardFilesystem::new(project.clone());
    let segment = backend.project_segment();
    assert!(!segment.is_empty() && !segment.contains('/'));
    let first = backend.publish_packet(
        "* a\n".into(),
        String::new(),
        project.root.clone(),
        None,
        "next",
    )?;
    let second = backend.publish_packet(
        "* b\n".into(),
        String::new(),
        project.root.clone(),
        None,
        "next",
    )?;
    let odd = backend.publish_packet(
        "* c\n".into(),
        String::new(),
        project.root.clone(),
        None,
        "../x y",
    )?;
    assert_eq!(first, format!("cards:{segment}/next.org"));
    assert_eq!(second, format!("cards:{segment}/next-2.org"));
    assert_eq!(odd, format!("cards:{segment}/x-y.org"));
    assert_eq!(backend.read(&second, None, false)?["text"], "* b\n");
    // Generated keys are exact: no phantom project directory in listings.
    assert!(
        backend
            .entries("cards:", false)?
            .iter()
            .all(|entry| !entry.contains(&segment))
    );
    assert!(backend.canonical(&format!("cards:{segment}/")).is_err());
    for (name, expected) in [
        ("notes", "project-notes"),
        ("active", "project-active"),
        ("C12", "project-C12"),
        ("files", "project-files"),
        ("my repo", "my-repo"),
    ] {
        let root = directory.path().join("segments").join(name);
        std::fs::create_dir_all(root.join("notes"))?;
        std::fs::write(root.join("AGENTS.md"), "fixture")?;
        let backend = CardFilesystem::new(Project::new(&root, None)?);
        assert_eq!(backend.project_segment(), expected);
    }
    Ok(())
}

/// A viewer that installs the initial URI under the address fs.resolve gives
/// it, then expects one ui.open for the second URI.
#[test]
#[cfg(target_os = "linux")]
fn two_uri_viewer_driver() -> anyhow::Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::FromRawFd;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let Ok(fd) = std::env::var("CARDS_TEST_TWO_URI_FD") else {
        return Ok(());
    };
    let first = std::env::var("CARDS_TEST_TWO_URI_FIRST")?;
    let second = std::env::var("CARDS_TEST_TWO_URI_SECOND")?;
    // SAFETY: the launcher transfers this inherited descriptor to the child.
    let mut socket = unsafe { UnixStream::from_raw_fd(fd.parse()?) };
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(socket.try_clone()?);
    let mut next = || -> anyhow::Result<serde_json::Value> {
        let mut line = String::new();
        anyhow::ensure!(reader.read_line(&mut line)? > 0, "controller closed");
        Ok(serde_json::from_str(&line)?)
    };
    let snapshot = |buffer: serde_json::Value, uri: &str, busy: bool| {
        json!({"session":"s1","connection":"e1",
            "frames":[{"id":"f0","windows":[{"id":"w0","buffer":buffer}]}],
            "buffers":[{"id":buffer,"uri":uri}],"busy":busy})
    };
    let initialization = next()?;
    anyhow::ensure!(initialization["method"] == "session.initialize");
    writeln!(
        socket,
        "{}",
        json!({"jsonrpc":"2.0","id":initialization["id"],"result":snapshot(json!(null), "", true)})
    )?;
    writeln!(
        socket,
        "{}",
        json!({"jsonrpc":"2.0","id":"pere:1","method":"fs.resolve",
            "params":{"provider":"cards","uri":first,"target":first}})
    )?;
    let mut installed = None;
    let mut opened = false;
    loop {
        let message = next()?;
        if message["id"] == "pere:1" {
            let uri = message["result"]["uri"].as_str().unwrap().to_owned();
            anyhow::ensure!(uri.starts_with("file:"), "card resolved to {uri}");
            installed = Some(uri);
            continue;
        }
        let Some(uri) = installed.as_deref() else {
            anyhow::bail!("request before the initial resource was installed: {message}");
        };
        match message["method"].as_str() {
            Some("session.snapshot") if opened => {
                writeln!(
                    socket,
                    "{}",
                    json!({"jsonrpc":"2.0","id":message["id"],"result":snapshot(json!("b2"), &second, false)})
                )?;
                println!("TWO_URIS_OPENED");
                return Ok(());
            }
            Some("session.snapshot") => writeln!(
                socket,
                "{}",
                json!({"jsonrpc":"2.0","id":message["id"],"result":snapshot(json!("b1"), uri, false)})
            )?,
            Some("ui.open") => {
                anyhow::ensure!(message["params"]["uri"] == second.as_str());
                anyhow::ensure!(message["params"]["buffer"] == "b1");
                opened = true;
                writeln!(
                    socket,
                    "{}",
                    json!({"jsonrpc":"2.0","id":message["id"],"result":snapshot(json!("b2"), &second, false)})
                )?;
            }
            _ => anyhow::bail!("unexpected controller message: {message}"),
        }
    }
}

#[test]
#[cfg(target_os = "linux")]
fn interactive_view_opens_a_second_uri_after_a_card_resolved_to_its_file() -> anyhow::Result<()> {
    let (_directory, project, _card) = fixture()?;
    let second = project.root.join("notes/C150/index.org");
    std::fs::create_dir_all(second.parent().unwrap())?;
    std::fs::write(&second, "#+title: C150 — Second\n")?;
    let marker = project.root.join("driver.out");
    let executable = project.root.join("two-uri-pere");
    install_script(
        &executable,
        &format!(
            "#!/bin/sh\nexport CARDS_TEST_TWO_URI_FD=\"$2\" CARDS_TEST_TWO_URI_FIRST=\"$3\" CARDS_TEST_TWO_URI_SECOND=cards:C150\nexec '{}' --exact two_uri_viewer_driver --nocapture > '{}' 2>&1 </dev/null\n",
            std::env::current_exe()?
                .to_string_lossy()
                .replace('\'', "'\\''"),
            marker.to_string_lossy().replace('\'', "'\\''"),
        ),
    )?;
    let started = std::time::Instant::now();
    let code = cards::provider_socket::launch_viewer(
        CardFilesystem::new(project),
        vec!["cards:C149".into(), "cards:C150".into()],
        executable.to_str().unwrap(),
    )?;
    let output = std::fs::read_to_string(&marker)?;
    assert_eq!(code, 0, "{output}");
    assert!(output.contains("TWO_URIS_OPENED"), "{output}");
    // The client's controller deadline is ten seconds; reaching it means
    // the initial-resource wait never matched.
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    Ok(())
}

#[test]
fn socket_viewer_exiting_without_reading_returns_its_status() -> anyhow::Result<()> {
    let (_directory, project, _card) = fixture()?;
    let executable = project.root.join("early-pere");
    // Exit before reading session.initialize: the controller then sees a
    // broken pipe, a reset connection or end of stream depending on timing.
    install_script(
        &executable,
        "#!/bin/sh\n[ \"$4\" = --tui ] || printf 'early\\n'\nexit 98\n",
    )?;
    for style in [
        cards::provider_socket::ViewerStyle::Pretty,
        cards::provider_socket::ViewerStyle::Plain,
        cards::provider_socket::ViewerStyle::Interactive,
    ] {
        for _ in 0..5 {
            let mut backend = CardFilesystem::new(project.clone());
            let uri = backend.publish_packet(
                "* Early exit\n".into(),
                String::new(),
                project.root.clone(),
                None,
                "next",
            )?;
            let output = cards::provider_socket::launch(backend, vec![uri], &executable, style)?;
            assert_eq!(output.code, 98);
            if !matches!(style, cards::provider_socket::ViewerStyle::Interactive) {
                assert_eq!(output.stdout, b"early\n");
            }
        }
    }
    Ok(())
}

#[test]
fn only_card_entry_links_are_simplified_and_literals_stay_exact() {
    let source = "[[../C1041/index.org]] [[file:notes/C3/index.org::#task][label]] [[file:C3/report--x.org][report]] [[https://example.org][web]]\n#+begin_example\n[[../C1041/index.org]]\n#+end_example\n";
    assert_eq!(
        packet::plain_links(source),
        "C1041 C3 [[file:C3/report--x.org][report]] [[https://example.org][web]]\n#+begin_example\n[[../C1041/index.org]]\n#+end_example\n"
    );
}

#[test]
fn brief_retains_one_live_origin_and_omits_default_scheduling() -> anyhow::Result<()> {
    let (_directory, project, mut card) = fixture()?;
    card.todo = cards::model::Lifecycle::Todo;
    let output = packet::brief(&project, &[card], BriefOptions::default())?;
    assert!(!output.text.contains("Scheduling"));
    assert!(!output.text.contains("COMMENT meta"));
    assert!(!output.text.contains("[L:"));
    assert!(output.text.contains("Scope evidence"));
    assert_eq!(output.sources.len(), 1);
    assert!(output.sources.first().unwrap().revision.is_none());
    assert!(packet::token_count(&output.text)? <= 1500);
    Ok(())
}

#[test]
fn token_bounds_close_literal_blocks_and_include_footer() -> anyhow::Result<()> {
    let source = format!(
        "* Context\n#+begin_src rust\n{}\n#+end_src\n",
        "let α = \"🌍\";\n".repeat(400)
    );
    let output = packet::token_bounded(&source, 250, "c 1 --tokens 500", None)?;
    assert!(packet::token_count(&output)? <= 250);
    assert!(output.contains("#+end_src"));
    assert!(output.contains("** omitted"));
    Ok(())
}

#[test]
fn source_structure_preserves_literal_heading_and_drawer_text() {
    let sections = packet::sections(
        "* Context\n#+begin_example\n* literal\n:PROPERTIES:\n:ID: bogus\n:END:\n#+end_example\n* Actual\n:PROPERTIES:\n:CUSTOM_ID: actual\n:END:\nBody",
        false,
    ).unwrap();
    assert_eq!(sections.len(), 3);
    assert_eq!(sections[1].title, "Context");
    assert!(sections[1].body.contains(&"* literal".to_owned()));
    assert_eq!(sections[2].custom_id.as_deref(), Some("actual"));
}

#[test]
fn home_abbreviation_is_display_only_and_literal_safe() {
    let text = "/home/alice/src (/home/alice) /home/alice-other\n#+begin_example\n/home/alice/src\n#+end_example\n";
    assert_eq!(
        display::abbreviate(text, Path::new("/home/alice")),
        "~/src (~) /home/alice-other\n#+begin_example\n/home/alice/src\n#+end_example\n"
    );
}

#[test]
fn provider_aliases_and_retained_revisions_are_immutable() -> anyhow::Result<()> {
    let (_directory, project, card) = fixture()?;
    let mut backend = CardFilesystem::new(project);
    let old = backend.read("cards:C149", None, true)?;
    let alias = backend.read("cards:notes/C149/index.org", None, true)?;
    assert_eq!(old["canonical_uri"], alias["canonical_uri"]);
    assert_eq!(old["revision"], alias["revision"]);
    std::fs::write(
        &card.path,
        card.document.text.replace("Old text", "New text"),
    )?;
    let changes = backend.changes()?;
    assert_eq!(changes.len(), 1);
    let revision = old["revision"].as_str().unwrap();
    assert!(
        backend.read("cards:C149", Some(revision), true)?["text"]
            .as_str()
            .unwrap()
            .contains("Old text")
    );
    assert!(
        backend.read("cards:C149", None, true)?["text"]
            .as_str()
            .unwrap()
            .contains("New text")
    );
    Ok(())
}

#[test]
fn provider_rejects_traversal_and_symlink_escape() -> anyhow::Result<()> {
    let (directory, project, card) = fixture()?;
    let mut backend = CardFilesystem::new(project);
    for uri in [
        "cards:../C149",
        "cards:C149/%2e%2e/secret",
        "cards:C149//index.org",
        "cards:main/C149",
    ] {
        assert!(backend.read(uri, None, true).is_err());
    }
    let secret = directory.path().join("secret");
    std::fs::write(&secret, "private")?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret, card.path.parent().unwrap().join("escape"))?;
        assert!(backend.read("cards:C149/escape", None, true).is_err());
    }
    assert_eq!(
        backend.resolve("cards:C149", "../C149/index.org")?["uri"],
        format!("file:{}", card.path.canonicalize()?.display())
    );
    assert_eq!(
        backend.resolve("cards:C149", "id:org:context")?["target"],
        json!({"id":"org:context"})
    );
    Ok(())
}

#[test]
fn list_view_renders_c_list_live_and_links_open_real_files() -> anyhow::Result<()> {
    let (_directory, project, card) = fixture()?;
    let lane = project.notes.join("main");
    std::fs::create_dir_all(lane.join("active"))?;
    std::fs::create_dir_all(lane.join("next"))?;
    std::fs::write(
        lane.join("index.org"),
        common::lane_index("main", "* Main\n"),
    )?;
    std::fs::write(lane.join("sequence.org"), "* Sequence\n")?;
    std::fs::write(lane.join("archive-log.org"), "* Archive\n")?;
    let mut backend = CardFilesystem::new(project.clone());
    let expected = |project: &Project| -> anyhow::Result<String> {
        let graph = cards::scheduling::snapshot(project)?;
        Ok(display::text(&cards::overview::render(
            project,
            &graph,
            &cards::overview::OverviewOptions {
                kind: cards::overview::OverviewKind::List,
                pretty: true,
                tui: true,
                ..Default::default()
            },
        )?))
    };
    let root = backend.entries("cards:", false)?;
    assert!(root.contains(&"cards:list".to_owned()), "{root:?}");
    let first = backend.read("cards:list", None, true)?;
    assert_eq!(first["text"], expected(&project)?);
    assert_eq!(first["name"], "*c list*");
    assert_eq!(
        first["navigation"],
        json!({
            "directory": project.root.to_string_lossy(),
            "project_root": project.root.to_string_lossy(),
        })
    );
    assert!(first["text"].as_str().unwrap().contains("C149"));
    assert!(
        first["text"]
            .as_str()
            .unwrap()
            .contains("* COMMENT local variables\n# Local Variables:\n# fill-column: 120\n")
    );
    // A card change re-renders the view and is reported to watchers.
    let text = std::fs::read_to_string(&card.path)?
        .replace("#+title: C149 — Fixture", "#+title: C149 — Renamed");
    std::fs::write(&card.path, text)?;
    let changes = backend.changes()?;
    assert!(
        changes.iter().any(|row| row["uri"] == "cards:list"),
        "{changes:?}"
    );
    let second = backend.read("cards:list", None, false)?;
    assert!(second["text"].as_str().unwrap().contains("Renamed"));
    // Links out of the view open the real card file, as from stdin.
    assert_eq!(
        backend.resolve("cards:list", "notes/C149/index.org")?["uri"],
        format!("file:{}", card.path.canonicalize()?.display())
    );
    // Headline count links target headings inside the view itself.
    let text = second["text"].as_str().unwrap();
    let id = regex::Regex::new(r"\[\[id:([^\]]+)\]")?
        .captures(text)
        .map(|c| c[1].to_owned())
        .expect("c list headline has an id link");
    assert_eq!(
        backend.resolve("cards:list", &format!("id:{id}"))?,
        json!({"uri":"cards:list","target":{"id":id}})
    );
    // A fresh backend renders the view on demand to resolve the same link.
    let mut fresh = CardFilesystem::new(project.clone());
    assert_eq!(
        fresh.resolve("cards:list", &format!("id:{id}"))?["uri"],
        "cards:list"
    );
    // IDs not defined in the view still resolve through the notes files.
    assert_eq!(
        backend.resolve("cards:list", "id:org:context")?["target"],
        json!({"id":"org:context"})
    );
    Ok(())
}

#[test]
fn live_overview_packets_rerender_on_card_changes() -> anyhow::Result<()> {
    let (_directory, project, card) = fixture()?;
    let lane = project.notes.join("main");
    std::fs::create_dir_all(lane.join("active"))?;
    std::fs::create_dir_all(lane.join("next"))?;
    std::fs::write(
        lane.join("index.org"),
        common::lane_index("main", "* Main\n"),
    )?;
    std::fs::write(lane.join("sequence.org"), "* Sequence\n")?;
    std::fs::write(lane.join("archive-log.org"), "* Archive\n")?;
    let options = cards::overview::OverviewOptions {
        kind: cards::overview::OverviewKind::List,
        pretty: true,
        ..Default::default()
    };
    let mut backend = CardFilesystem::new(project.clone());
    let text = cards::overview::render_current(&project, &options)?;
    let uri = backend.publish_packet(
        display::text(&text),
        "*c list*".into(),
        project.root.clone(),
        None,
        "list",
    )?;
    backend.make_live(&uri, options);
    backend.list_only_packet(&uri)?;
    assert_eq!(backend.entries("cards:", true)?, vec![uri.clone()]);
    // Resolution must not consume or refresh the already-rendered launch packet.
    let renamed = std::fs::read_to_string(&card.path)?.replace(
        "#+title: C149 — Fixture",
        "#+title: C149 — Before first read",
    );
    std::fs::write(&card.path, renamed)?;
    assert_eq!(backend.resolve(&uri, &uri)?["uri"], uri);
    let first = backend.initial_resource(&uri)?.unwrap();
    assert!(first["text"].as_str().unwrap().contains("Fixture"));
    assert!(
        !first["text"]
            .as_str()
            .unwrap()
            .contains("Before first read")
    );
    // `c list` in the socket viewer follows card changes, not its launch text.
    let text = std::fs::read_to_string(&card.path)?.replace(
        "#+title: C149 — Before first read",
        "#+title: C149 — Renamed",
    );
    std::fs::write(&card.path, text)?;
    let changes = backend.changes()?;
    assert!(changes.iter().any(|row| row["uri"] == uri), "{changes:?}");
    let second = backend.read(&uri, None, false)?;
    assert!(second["text"].as_str().unwrap().contains("Renamed"));
    // The launch revision stays retained and immutable.
    let pinned = backend.read(&uri, first["revision"].as_str(), false)?;
    assert_eq!(pinned["text"], first["text"]);
    Ok(())
}

#[test]
fn generated_views_have_no_fabricated_origin() -> anyhow::Result<()> {
    let (_directory, project, _card) = fixture()?;
    let mut backend = CardFilesystem::new(project.clone());
    let waiting = backend.read("cards:waiting/", None, true)?;
    assert!(waiting.get("origin").is_none());
    assert_eq!(
        waiting["navigation"],
        json!({
            "directory": project.root.to_string_lossy(),
            "project_root": project.root.to_string_lossy(),
        })
    );
    let root = backend.read("cards:", None, false)?;
    assert!(root.get("origin").is_none());
    assert_eq!(root["navigation"], waiting["navigation"]);
    assert!(
        waiting["text"]
            .as_str()
            .unwrap()
            .contains("cards:C149/index.org")
    );
    Ok(())
}

#[test]
fn socket_provider_serves_reads_and_rejects_mutation() -> anyhow::Result<()> {
    let (_directory, project, _card) = fixture()?;
    let (controller, _viewer) = std::os::unix::net::UnixStream::pair()?;
    let mut connection = ProviderConnection::new(controller, CardFilesystem::new(project))?;
    connection.handle(json!({"jsonrpc":"2.0","id":"pere:1","method":"fs.read","params":{"provider":"cards","uri":"cards:C149"}}))?;
    let reply: serde_json::Value = serde_json::from_slice(&connection.outgoing)?;
    assert_eq!(reply["result"]["canonical_uri"], "cards:C149/index.org");
    connection.outgoing.clear();
    connection.handle(
        json!({"jsonrpc":"2.0","id":"pere:2","method":"fs.write","params":{"provider":"cards"}}),
    )?;
    let reply: serde_json::Value = serde_json::from_slice(&connection.outgoing)?;
    assert_eq!(reply["error"]["code"], -32601);
    Ok(())
}

#[test]
fn brief_nondefault_scheduling_is_valid_org_and_compact() -> anyhow::Result<()> {
    let (_directory, project, mut card) = fixture()?;
    card.todo = cards::model::Lifecycle::Todo;
    card.groups = vec![cards::model::CardId(154)];
    let output = packet::brief(&project, &[card], BriefOptions::default())?;
    assert!(output.text.contains("** Scheduling\n- Groups :: C154"));
    for noise in [
        "Priority :: B",
        "Selected :: no",
        "Prerequisites :: none",
        "Blocked by :: none",
    ] {
        assert!(!output.text.contains(noise));
    }
    Ok(())
}

#[test]
fn peek_resolves_custom_ids_and_duplicate_ids_fail_explicitly() -> anyhow::Result<()> {
    let (directory, project, card) = fixture()?;
    let report = card.path.parent().unwrap().join("report--finding.org");
    std::fs::write(
        &report,
        "* Finding\n:PROPERTIES:\n:ID: org:finding\n:CUSTOM_ID: finding\n:END:\nEvidence\n",
    )?;
    let output = packet::peek(&project, &["#finding".to_owned()], &card.path, 1500, false)?;
    assert!(output.text.contains("Evidence"));
    assert_eq!(output.sources.first().unwrap().path, report);
    std::fs::write(
        directory.path().join("notes/duplicate.org"),
        "* Duplicate\n:PROPERTIES:\n:ID: org:finding\n:END:\n",
    )?;
    assert!(
        packet::peek(
            &project,
            &["id:org:finding".to_owned()],
            &card.path,
            1500,
            false
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn pretty_full_keeps_source_link_bases_and_literal_examples() -> anyhow::Result<()> {
    let (_directory, _project, mut card) = fixture()?;
    let addition = "\n[[file:report--finding.org][finding]]\n#+begin_example\n[[file:relative.org]]\n#+end_example\n";
    card.document.text.push_str(addition);
    std::fs::write(&card.path, &card.document.text)?;
    let output = packet::pretty_full(&_project, &card)?;
    assert!(output.contains("[[file:report--finding.org][finding]]"));
    assert!(output.contains(&format!(
        ":BASE-DIRECTORY: {}",
        card.path.parent().unwrap().display()
    )));
    assert!(output.contains("#+begin_example\n[[file:relative.org]]\n#+end_example"));
    Ok(())
}

#[cfg(unix)]
#[test]
#[cfg(not(feature = "socket-viewer"))]
fn pretty_cli_handoff_has_private_live_context_and_no_empty_banner() -> anyhow::Result<()> {
    let (directory, project, card) = fixture()?;
    let viewer = directory.path().join("pere");
    install_script(
        &viewer,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$C_TEST_ARGS\"\nprevious=''\nfor argument do\n  if [ \"$previous\" = '--source-context' ]; then\n    printf '%s' \"$argument\" > \"$C_TEST_CONTEXT_PATH\"\n    cp \"$argument\" \"$C_TEST_CONTEXT\"\n  fi\n  previous=\"$argument\"\ndone\ncat > \"$C_TEST_INPUT\"\nprintf '\\n\\n\\nrendered body\\n\\n  retained spacing\\n'\n",
    )?;
    let args = directory.path().join("args");
    let input = directory.path().join("input");
    let context = directory.path().join("context");
    let context_path = directory.path().join("context-path");
    let path = std::env::join_paths(std::iter::once(directory.path().to_owned()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))?;
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_c"))
        .args([
            "--root",
            project.root.to_str().unwrap(),
            "show-brief",
            "149",
            "--pretty",
        ])
        .env("PATH", path)
        .env("C_TEST_ARGS", &args)
        .env("C_TEST_INPUT", &input)
        .env("C_TEST_CONTEXT", &context)
        .env("C_TEST_CONTEXT_PATH", &context_path)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout)?,
        "rendered body\n\n  retained spacing\n"
    );
    let arguments = std::fs::read_to_string(args)?;
    assert!(arguments.contains("--name\n\n--pretty\n"));
    assert!(arguments.contains(&format!(
        "--cwd\n{}\n",
        card.path.parent().unwrap().display()
    )));
    let context: serde_json::Value = serde_json::from_slice(&std::fs::read(context)?)?;
    assert_eq!(context["version"], 1);
    assert_eq!(context["document"], card.path.to_string_lossy().as_ref());
    let temporary = std::fs::read_to_string(context_path)?;
    assert!(!Path::new(&temporary).exists());
    assert!(std::fs::read_to_string(input)?.contains("Scope evidence"));
    Ok(())
}

fn git_fixture(root: &Path, args: &[&str]) -> anyhow::Result<String> {
    cards::git::run(root, args)
}

#[test]
fn provider_historical_resolution_retains_revision_when_working_file_is_missing()
-> anyhow::Result<()> {
    let (directory, _project, _card) = fixture()?;
    let root = directory.path();
    git_fixture(root, &["init", "-q"])?;
    std::fs::create_dir(root.join("docs"))?;
    std::fs::write(root.join("docs/context.org"), "* Context\nHistory\n")?;
    git_fixture(root, &["add", "docs/context.org"])?;
    git_fixture(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-qm",
            "C149 context",
        ],
    )?;
    let revision = git_fixture(root, &["rev-parse", "HEAD"])?;
    std::fs::remove_file(root.join("docs/context.org"))?;
    let project = Project::new(root, None)?;
    let mut backend = CardFilesystem::new(project);
    let resolved = backend.resolve(
        "cards:C149",
        &format!("file-rev:{}:docs/context.org", revision.trim()),
    )?;
    assert_eq!(resolved["revision"], revision.trim());
    assert_eq!(
        resolved["uri"],
        format!("file:{}", root.join("docs/context.org").display())
    );
    Ok(())
}

#[test]
fn related_commit_matching_uses_exact_card_id_boundaries() -> anyhow::Result<()> {
    let (directory, _project, _card) = fixture()?;
    let root = directory.path();
    git_fixture(root, &["init", "-q"])?;
    for (name, subject) in [
        ("first", "C149 implement fixture"),
        ("second", "C1490 unrelated fixture"),
    ] {
        std::fs::write(root.join(name), name)?;
        git_fixture(root, &["add", name])?;
        git_fixture(
            root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-qm",
                subject,
            ],
        )?;
    }
    let project = Project::new(root, None)?;
    let rows = cards::related::query(&project, cards::model::CardId(149), "commits")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["subject"], "C149 implement fixture");
    assert_eq!(rows[0]["source"], "message");
    Ok(())
}

/// Run explicitly with C_TEST_CONTROL naming a retained Rust c executable.
/// The baseline is a test oracle; the Rust binary never invokes it at runtime.
#[test]
#[ignore = "requires a retained Rust control via C_TEST_CONTROL"]
fn retained_control_packet_and_provider_output_parity() -> anyhow::Result<()> {
    let control = std::env::var_os("C_TEST_CONTROL")
        .ok_or_else(|| anyhow::anyhow!("set C_TEST_CONTROL to a retained c executable"))?;
    let (_directory, project, card) = fixture()?;
    let lane = project.notes.join("main");
    std::fs::create_dir_all(lane.join("active"))?;
    std::fs::create_dir_all(lane.join("next"))?;
    std::fs::write(
        lane.join("index.org"),
        "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane\n:ADDED: [2026-10-04 Sun]\n:LANE: main\n:SCHEDULING_SCHEMA: 1\n:END:\n",
    )?;
    let base = card.document.text.clone();
    let mut cases = vec![
        vec!["show-brief".to_owned(), "149".into(), "--print".into()],
        vec![
            "show-brief".to_owned(),
            "149".into(),
            "--no-links".into(),
            "--print".into(),
        ],
        vec![
            "peek".to_owned(),
            "id:org:context".into(),
            "--from".into(),
            card.path.to_string_lossy().into_owned(),
            "--print".into(),
        ],
    ];
    for args in [
        vec!["fs", "read", "cards:C149"],
        vec!["fs", "list", "cards:waiting/"],
        vec!["fs", "resolve", "cards:C149", "id:org:context"],
    ] {
        cases.push(args.into_iter().map(str::to_owned).collect());
    }
    for long in [false, true] {
        let text = if long {
            base.clone() + &"\n".repeat(60)
        } else {
            base.clone()
        };
        std::fs::write(&card.path, text)?;
        for args in &cases {
            let run = |executable: &std::ffi::OsStr| -> anyhow::Result<std::process::Output> {
                Ok(std::process::Command::new(executable)
                    .arg("--root")
                    .arg(&project.root)
                    .args(args)
                    .current_dir(&project.root)
                    .output()?)
            };
            let expected = run(&control)?;
            let actual = run(std::ffi::OsStr::new(env!("CARGO_BIN_EXE_c")))?;
            assert!(
                expected.status.success(),
                "control {args:?}: {}",
                String::from_utf8_lossy(&expected.stderr)
            );
            assert!(
                actual.status.success(),
                "candidate {args:?}: {}",
                String::from_utf8_lossy(&actual.stderr)
            );
            if args[0] == "fs" {
                let expected: serde_json::Value = serde_json::from_slice(&expected.stdout)?;
                let actual: serde_json::Value = serde_json::from_slice(&actual.stdout)?;
                assert_eq!(actual, expected, "long={long}, {args:?}");
            } else {
                assert_eq!(actual.stdout, expected.stdout, "long={long}, {args:?}");
            }
        }
    }
    Ok(())
}

#[test]
fn rich_brief_references_link_present_files_live_and_pin_missing_ones() -> anyhow::Result<()> {
    let (directory, _project, card) = fixture()?;
    let root = directory.path();
    git_fixture(root, &["init", "-q"])?;
    let report = root.join("report.org");
    std::fs::write(
        &report,
        "* Finding\n:PROPERTIES:\n:ID: org:report\n:END:\nEvidence\n",
    )?;
    let gone = root.join("gone.org");
    std::fs::write(&gone, "* Gone\n")?;
    git_fixture(root, &["add", "report.org", "gone.org"])?;
    git_fixture(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-qm",
            "Report",
        ],
    )?;
    let revision = git_fixture(root, &["rev-parse", "--short", "HEAD"])?;
    std::fs::remove_file(&gone)?;
    let text = card.document.text.replace(
        "Old text",
        "Old text [[file:../../report.org][Report]] [[file:../../gone.org][Gone]] \
         [[file:../C149/index.org][Card]]",
    ) + &"\n".repeat(60);
    std::fs::write(&card.path, text)?;
    let project = Project::new(root, None)?;
    let card = load_card(&card.path)?;
    let output = packet::brief(
        &project,
        &[card],
        BriefOptions {
            pretty: true,
            expand: false,
            ..BriefOptions::default()
        },
    )?;
    let references = output.text.split("** References:").nth(1).unwrap();
    assert!(references.contains(&format!("- [[file:{}][Report]]", report.display())));
    assert!(references.contains(&format!(
        "- [[file-rev:{}:{}][Gone]]",
        revision.trim(),
        gone.display()
    )));
    assert!(references.contains(&format!(
        "- [[file:{}][Card]]",
        project.notes.join("C149/index.org").display()
    )));
    Ok(())
}

#[test]
fn brief_scheduling_uses_typed_blocker_states_without_selection_noise() -> anyhow::Result<()> {
    let (_directory, project, mut card) = fixture()?;
    card.priority = cards::model::Priority::A;
    card.selected = true;
    card.selected_by = vec![cards::model::CardId(154)];
    card.unmet_labels = vec![(
        cards::model::CardId(150),
        cards::model::Lifecycle::Todo.to_string(),
    )];
    let output = packet::brief(&project, &[card], BriefOptions::default())?;
    assert!(output.text.contains("- Priority :: [#A]"));
    assert!(
        output
            .text
            .contains("- Blocked by :: C150 (TODO), manual hold: reason not recorded")
    );
    assert!(!output.text.contains("Selected ::"));
    Ok(())
}

#[test]
fn notes_ids_resolve_without_scanning_oversized_project_trees() -> anyhow::Result<()> {
    let (_directory, project, card) = fixture()?;
    let data = project.root.join("data");
    std::fs::create_dir(&data)?;
    for index in 0..cards::provider::MAX_ENTRIES {
        std::fs::write(data.join(format!("{index}.txt")), "")?;
    }
    let mut backend = CardFilesystem::new(project.clone());
    assert_eq!(
        backend.resolve("cards:C149", "id:org:context")?,
        json!({"uri":format!("file:{}", card.path.display()),"target":{"id":"org:context"}})
    );
    // Ambiguity inside notes must fail even though an unrelated scan would
    // exceed its budget as well.
    std::fs::write(
        project.notes.join("duplicate.org"),
        "* Duplicate\n:PROPERTIES:\n:ID: org:context\n:END:\n",
    )?;
    assert!(
        backend
            .resolve("cards:C149", "id:org:context")
            .unwrap_err()
            .to_string()
            .contains("ambiguous")
    );
    std::fs::remove_file(project.notes.join("duplicate.org"))?;
    assert!(
        backend
            .resolve("cards:C149", "id:org:missing")
            .unwrap_err()
            .to_string()
            .contains("source limit")
    );
    std::fs::remove_dir_all(data)?;
    std::fs::write(
        project.root.join("guide.org"),
        "* Guide\n:PROPERTIES:\n:ID: org:guide\n:END:\n",
    )?;
    assert_eq!(
        backend.resolve("cards:C149", "id:org:guide")?["uri"],
        format!("file:{}", project.root.join("guide.org").display())
    );
    Ok(())
}
