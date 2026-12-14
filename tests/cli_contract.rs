//! Native executable acceptance tests. Fixtures do not depend on Python or an
//! installed viewer, and mutations remain confined to temporary directories.

mod common;

use anyhow::{Context, Result};
use cards::org::OrgDocument;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
    notes: PathBuf,
}

impl Fixture {
    fn new(notes_name: &str) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("application");
        let notes = root.join(notes_name);
        fs::create_dir_all(notes.join("main/active"))?;
        fs::create_dir_all(notes.join("main/next"))?;
        fs::write(root.join("AGENTS.md"), "Native CLI fixture\n")?;
        if notes_name != "notes" {
            fs::write(
                root.join(".c.toml"),
                format!("[notes]\npath = \"{notes_name}\"\nmode = \"checkout-local\"\n"),
            )?;
        }
        fs::write(
            notes.join("main/index.org"),
            common::lane_index("main", "* Main\n"),
        )?;
        fs::write(notes.join("main/sequence.org"), "* Sequence\n")?;
        fs::write(notes.join("main/archive-log.org"), "* Archive\n")?;
        let fixture = Self {
            directory,
            root,
            notes,
        };
        fixture.card(149, "Fixture", "")?;
        Ok(fixture)
    }

    fn card(&self, id: u64, title: &str, properties: &str) -> Result<()> {
        let directory = self.notes.join(format!("C{id}"));
        fs::create_dir_all(&directory)?;
        fs::write(
            directory.join("index.org"),
            format!(
                "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C{id}\n:LANE: main\n:TODO_STATE: TODO\n:MODE: CONTRACT\n:ID: org:meta-{id}\n:ADDED: [2026-10-04 Sun]\n{properties}:END:\n#+title: C{id} — {title}\n#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED\n* Context\n:PROPERTIES:\n:ID: org:context-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nContext evidence\n* Scope and gate\n:PROPERTIES:\n:ID: org:scope-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\nFixture only\n* TODO Task\n:PROPERTIES:\n:ID: org:task-{id}\n:ADDED: [2026-10-04 Sun]\n:END:\n"
            ),
        )?;
        std::os::unix::fs::symlink(
            format!("../../C{id}"),
            self.notes.join(format!("main/next/C{id}")),
        )?;
        Ok(())
    }

    fn scheduled_group(&self) -> Result<()> {
        fs::write(
            self.notes.join("main/index.org"),
            common::lane_index(
                "main",
                "* Main\n:PROPERTIES:\n:ID: org:main\n:ADDED: [2026-10-04 Sun]\n:END:\n",
            ),
        )?;
        let path = self.notes.join("C149/index.org");
        fs::write(
            &path,
            fs::read_to_string(&path)?.replace(":TODO_STATE: TODO", ":TODO_STATE: NEXT"),
        )?;
        self.card(150, "Group child", ":GROUPS: C149\n")
    }

    fn command(&self) -> Command {
        native_command(&self.root, self.directory.path())
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        Ok(self.command().args(arguments).output()?)
    }
}

fn native_command(cwd: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_c"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("USER", "fixture-human")
        .env("TERM", "xterm-256color")
        .current_dir(cwd);
    command
}

fn successful(output: Output) -> Result<String> {
    anyhow::ensure!(
        output.status.success(),
        "command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn json(output: Output) -> Result<Value> {
    Ok(serde_json::from_str(&successful(output)?)?)
}

/// Install an executable script without this process ever holding a writable
/// descriptor for it. Test threads fork concurrently; a child forked while
/// such a descriptor is open keeps the file "busy" until it execs, and
/// executing the script then fails with ETXTBSY. `install` writes the final
/// file in its own process, which has exited before the script is used.
fn install_script(path: &Path, body: &str) -> Result<()> {
    let staged = path.with_file_name(format!(
        "{}.staged",
        path.file_name().context("script name")?.to_string_lossy()
    ));
    fs::write(&staged, body)?;
    let status = Command::new("install")
        .args(["-m", "755"])
        .arg(&staged)
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "install {} failed", path.display());
    fs::remove_file(staged)?;
    Ok(())
}

#[test]
fn standalone_stamp_and_todo_do_not_require_a_notes_project() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("research.org");
    fs::write(
        &path,
        "#+TODO: TODO STARTED | DONE\n* TODO Experiment\nEvidence\n",
    )?;
    successful(
        native_command(directory.path(), directory.path())
            .args(["stamp", "research.org"])
            .output()?,
    )?;
    let document = OrgDocument::parse(fs::read_to_string(&path)?)?;
    let heading = document.headings.first().context("stamped heading")?;
    let properties = document.properties(heading)?;
    let id = properties.get("ID").context("stamped ID")?;
    assert!(properties.contains_key("ADDED"));
    successful(
        native_command(directory.path(), directory.path())
            .args(["todo", "research.org", id, "STARTED"])
            .output()?,
    )?;
    assert!(fs::read_to_string(path)?.contains("* STARTED Experiment"));
    assert!(!directory.path().join("notes").exists());
    Ok(())
}

#[test]
fn raw_full_reads_keep_file_handoff_in_every_build() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    let bin = fixture.directory.path().join("bin");
    fs::create_dir(&bin)?;
    let arguments = fixture.directory.path().join("viewer-arguments");
    let viewer = bin.join("pere");
    install_script(
        &viewer,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$VIEWER_ARGUMENTS\"\nprintf 'Full card body\\n'\n",
    )?;
    successful(
        fixture
            .command()
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH")?),
            )
            .env("VIEWER_ARGUMENTS", &arguments)
            .args(["show-full", "149", "--print"])
            .output()?,
    )?;
    let arguments = fs::read_to_string(arguments)?;
    assert!(
        arguments.contains("/C149/index.org\n--plain\n"),
        "{arguments}"
    );
    assert!(!arguments.contains("--frontend-fd"));
    Ok(())
}

#[test]
fn human_mutation_receipts_never_launch_the_viewer() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    let bin = fixture.directory.path().join("bin");
    fs::create_dir(&bin)?;
    let marker = fixture.directory.path().join("viewer-launched");
    let viewer = bin.join("pere");
    install_script(&viewer, "#!/bin/sh\ntouch \"$VIEWER_MARKER\"\nexit 98\n")?;
    for arguments in [
        vec!["--pretty", "set", "149", "next"],
        vec!["--pretty", "clock-in", "149"],
        vec!["--pretty", "clock-out", "149"],
    ] {
        successful(
            fixture
                .command()
                .env(
                    "PATH",
                    format!("{}:{}", bin.display(), std::env::var("PATH")?),
                )
                .env("VIEWER_MARKER", &marker)
                .args(arguments)
                .output()?,
        )?;
        assert!(!marker.exists(), "mutation launched pere");
    }
    Ok(())
}

#[test]
#[cfg(feature = "socket-viewer")]
fn command_listing_driver() -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::FromRawFd;
    use std::os::unix::net::UnixStream;
    let Some(fd) = std::env::var_os("VIEWER_FD") else {
        return Ok(());
    };
    // SAFETY: the launcher explicitly transfers this socket to its child.
    let mut socket = unsafe { UnixStream::from_raw_fd(fd.to_str().unwrap().parse()?) };
    socket.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    let mut reader = BufReader::new(socket.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let initialized: Value = serde_json::from_str(&line)?;
    let uri = std::env::var("VIEWER_RESOURCE")?;
    let initial = &initialized["params"]["initial_resource"];
    assert_eq!(initial["uri"], uri);
    assert!(initial["text"].as_str().unwrap().contains("Fixture"));
    assert!(initial["revision"].as_str().unwrap().starts_with("sha256:"));
    assert!(initial.get("origin").is_none());
    writeln!(
        socket,
        "{}",
        serde_json::json!({"jsonrpc":"2.0","id":initialized["id"],"result":{}})
    )?;
    for recursive in [false, true] {
        writeln!(
            socket,
            "{}",
            serde_json::json!({"jsonrpc":"2.0","id":"pere:list","method":"fs.list","params":{"provider":"cards","uri":"cards:","recursive":recursive}})
        )?;
        line.clear();
        reader.read_line(&mut line)?;
        let reply: Value = serde_json::from_str(&line)?;
        assert_eq!(
            reply["result"]["entries"],
            serde_json::json!([{"uri":uri}]),
            "{line}"
        );
    }
    fs::write(std::env::var_os("VIEWER_URI").unwrap(), uri)?;
    Ok(())
}

#[test]
#[cfg(feature = "socket-viewer")]
fn socket_viewer_receives_project_named_generated_uris() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    fixture.card(150, "Second", "")?;
    let bin = fixture.directory.path().join("bin");
    fs::create_dir(&bin)?;
    let recorded = fixture.directory.path().join("viewer-uri");
    // The viewer child checks listings from the real interactive command path.
    install_script(
        &bin.join("pere"),
        &format!(
            "#!/bin/sh\nexport VIEWER_FD=\"$2\" VIEWER_RESOURCE=\"$3\"\nexec '{}' --exact command_listing_driver --nocapture\n",
            std::env::current_exe()?
                .to_string_lossy()
                .replace('\'', "'\\''")
        ),
    )?;
    // Only the interactive TUI (a terminal, no --pretty/--print) uses the
    // socket, so generated names are observed through a pseudo-terminal.
    for (arguments, expected) in [
        (vec!["next"], "cards:application/next.org"),
        (vec!["149"], "cards:application/C149.org"),
        (vec!["149", "150"], "cards:application/C149-C150.org"),
    ] {
        let _ = fs::remove_file(&recorded);
        let mut command = fixture.command();
        command
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH")?),
            )
            .env("VIEWER_URI", &recorded)
            .args(&arguments);
        let output = terminal_command(command)?;
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        assert_eq!(
            fs::read_to_string(&recorded)?.trim(),
            expected,
            "{arguments:?}"
        );
    }
    Ok(())
}

#[test]
fn static_output_never_uses_the_socket_viewer() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    let bin = fixture.directory.path().join("bin");
    fs::create_dir(&bin)?;
    let recorded = fixture.directory.path().join("viewer-args");
    // Record every viewer invocation's arguments, then exit successfully.
    install_script(
        &bin.join("pere"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$VIEWER_ARGS\"\ncat > /dev/null\n",
    )?;
    let run = |arguments: &[&str], terminal: bool| -> Result<String> {
        let _ = fs::remove_file(&recorded);
        let mut command = fixture.command();
        command
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH")?),
            )
            .env("VIEWER_ARGS", &recorded)
            .args(arguments);
        let output = if terminal {
            terminal_command(command)?
        } else {
            command.output()?
        };
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        Ok(fs::read_to_string(&recorded).unwrap_or_default())
    };
    for terminal in [false, true] {
        for arguments in [
            &["--print", "next"][..],
            &["--print", "149"],
            &["--print", "149", "members"],
            &["show-brief", "149", "--json"],
        ] {
            let calls = run(arguments, terminal)?;
            assert!(calls.is_empty(), "{arguments:?} launched pere: {calls}");
        }
        for arguments in [&["--pretty", "next"][..], &["--pretty", "149"]] {
            let calls = run(arguments, terminal)?;
            assert!(
                calls.starts_with("- --cwd ") && calls.contains("--pretty"),
                "{arguments:?} did not use the stdin render: {calls}"
            );
            assert!(
                !calls.contains("--frontend-fd") && !calls.contains("cards:"),
                "{arguments:?} used the socket viewer: {calls}"
            );
        }
        let calls = run(&["--pretty", "show-full", "149"], terminal)?;
        assert!(
            calls.starts_with("- --cwd ") && !calls.contains("cards:"),
            "show-full --pretty used the socket viewer: {calls}"
        );
    }
    Ok(())
}

#[test]
fn explicit_go_retains_a_relocated_notes_directory() -> Result<()> {
    let fixture = Fixture::new("task-notes")?;
    let text = successful(fixture.run(&["--print", "go", "149"])?)?;
    assert!(text.contains("C149"));
    assert!(text.contains("Context evidence"));
    assert!(!fixture.root.join("notes").exists());
    Ok(())
}

#[test]
fn brief_header_names_the_card_lane() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    for args in [&["149", "--plain"][..], &["show-brief", "149", "--plain"]] {
        let text = successful(fixture.run(args)?)?;
        let header = text.lines().next().unwrap_or_default();
        assert!(header.starts_with("* C149 | main | todo |"), "{header}");
    }
    Ok(())
}

#[test]
fn json_packets_expose_records_without_runtime_engine_fields() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    let record = json(fixture.run(&["show-brief", "149", "--json"])?)?;
    let card = &record;
    assert_eq!(card["id"], "C149");
    assert_eq!(card["todo"], "TODO");
    assert_eq!(card["state"], "todo");
    assert!(card["active"].is_boolean());
    for field in ["document", "activity", "unmet_states", "routing_cache"] {
        assert!(card.get(field).is_none(), "runtime field leaked: {field}");
    }
    Ok(())
}

#[test]
#[ignore = "development parity oracle; set C_TEST_CONTROL to retained Rust c"]
fn json_packets_match_the_retained_cli() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    fixture.scheduled_group()?;
    let control = std::env::var_os("C_TEST_CONTROL").context("C_TEST_CONTROL")?;
    for arguments in [
        vec!["show-brief", "149", "--json"],
        vec!["149", "groups", "--json"],
        vec!["149", "members", "--json"],
    ] {
        let expected = Command::new(&control)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", fixture.directory.path())
            .env("USER", "fixture-human")
            .args(&arguments)
            .current_dir(&fixture.root)
            .output()?;
        assert_eq!(
            json(fixture.run(&arguments)?)?,
            json(expected)?,
            "{arguments:?}"
        );
    }
    Ok(())
}

fn initialize_git(root: &Path) -> Result<()> {
    for arguments in [
        vec!["init", "-q"],
        vec!["config", "user.name", "Fixture"],
        vec!["config", "user.email", "fixture@example.invalid"],
        vec!["config", "commit.gpgsign", "false"],
        vec!["add", "."],
        vec!["commit", "-qm", "Fixture baseline"],
    ] {
        successful(
            Command::new("git")
                .current_dir(root)
                .args(arguments)
                .output()?,
        )?;
    }
    Ok(())
}

/// Attach a fresh shared store with `c worktree init`, then reserve every ID
/// up to its existing fixture cards so allocation continues after them.
fn adopt_shared_store(project: &cards::project::Project, store: &Path, ids: &[u64]) -> Result<()> {
    let hidden = store.with_file_name("hidden-cards");
    fs::create_dir(&hidden)?;
    for id in ids {
        fs::rename(store.join(format!("C{id}")), hidden.join(format!("C{id}")))?;
    }
    cards::coordination::initialize(project)?;
    let last = *ids.iter().max().context("fixture card IDs")?;
    cards::allocator::reserve(project, last, "main", "fixture cards")?;
    for id in ids {
        fs::rename(hidden.join(format!("C{id}")), store.join(format!("C{id}")))?;
    }
    fs::remove_dir(&hidden)?;
    Ok(())
}

#[test]
fn cross_root_go_checks_caller_before_packets_and_preserves_completion_routes() -> Result<()> {
    use cards::{coordination, git, project::Project};
    for shared in [false, true] {
        let fixture = Fixture::new("task-notes")?;
        fixture.card(150, "Other card", "")?;
        fs::write(
            fixture.notes.join("main/archive-log.org"),
            "* COMMENT meta\n:PROPERTIES:\n:ID: org:archive\n:ADDED: [2026-10-04 Sun]\n:END:\n* Archive\n:PROPERTIES:\n:ID: org:archive-body\n:ADDED: [2026-10-04 Sun]\n:END:\n",
        )?;
        let store = if shared {
            let store = fixture.directory.path().join("notes store");
            fs::rename(&fixture.notes, &store)?;
            std::os::unix::fs::symlink(&store, &fixture.notes)?;
            fs::write(
                fixture.root.join(".c.toml"),
                "[project]\nid=\"fixture\"\n[notes]\npath=\"task-notes\"\nmode=\"shared\"\n",
            )?;
            initialize_git(&store)?;
            store
        } else {
            fixture.root.clone()
        };
        initialize_git(&fixture.root)?;
        let project = Project::new(&fixture.root, None)?;
        if shared {
            adopt_shared_store(&project, &store, &[149, 150])?;
        } else {
            common::publish_coordination(&fixture.root, 151);
        }
        let task = fixture.directory.path().join("task");
        git::run(
            &fixture.root,
            &[
                "worktree",
                "add",
                "-qb",
                "task-C149",
                task.to_str().unwrap(),
            ],
        )?;
        let route = |cwd: &Path, root: &Path, id: &str| -> Result<Output> {
            Ok(native_command(cwd, fixture.directory.path())
                .args(["--root", root.to_str().unwrap(), "--print", "go", id])
                .output()?)
        };
        let unassigned = route(&task, &fixture.root, "149")?;
        assert!(!unassigned.status.success());
        assert!(String::from_utf8_lossy(&unassigned.stderr).contains("unassigned worktree"));
        coordination::assign(&project, "C149", &task)?;
        let subdir = task.join("subdir");
        fs::create_dir(&subdir)?;
        let alias = fixture.directory.path().join("alias");
        std::os::unix::fs::symlink(&task, &alias)?;
        let before_ref = git::run(&store, &["show-ref"])?;
        let before_card = fs::read(fixture.notes.join("C149/index.org"))?;
        for cwd in [&task, &subdir, &alias] {
            for id in ["149", "C150"] {
                let denied = route(cwd, &fixture.root, id)?;
                assert!(!denied.status.success());
                let error = String::from_utf8_lossy(&denied.stderr);
                assert!(
                    error.contains("cross-root dispatch") && error.contains("owns C149"),
                    "{error}"
                );
                assert!(denied.stdout.is_empty());
            }
        }
        assert_eq!(before_ref, git::run(&store, &["show-ref"])?);
        assert_eq!(before_card, fs::read(fixture.notes.join("C149/index.org"))?);
        assert!(successful(route(&subdir, &alias, "149")?)?.contains("Continue C149"));
        assert!(successful(route(&fixture.root, &task, "149")?)?.contains("Continue C149"));
        let bin = fixture.directory.path().join("viewer-bin");
        fs::create_dir(&bin)?;
        install_script(&bin.join("pere"), "#!/bin/sh\ncat \"$1\"\n")?;
        for command in ["show-brief", "show-full"] {
            let text = successful(
                native_command(&subdir, fixture.directory.path())
                    .env(
                        "PATH",
                        format!("{}:{}", bin.display(), std::env::var("PATH")?),
                    )
                    .args([
                        "--root",
                        fixture.root.to_str().unwrap(),
                        "--print",
                        command,
                        "150",
                    ])
                    .output()?,
            )?;
            assert!(text.contains("C150"));
        }
        // Finish the assigned task before recording successful completion.
        successful(
            native_command(&task, fixture.directory.path())
                .args(["todo", "task-notes/C149/index.org", "org:task-149", "DONE"])
                .output()?,
        )?;
        // Terminal callers stop before reading the selected project's graph.
        successful(
            native_command(&task, fixture.directory.path())
                .args(["--print", "set", "149", "done", "--note", "Fixture result"])
                .output()?,
        )?;
        let stop = || -> Result<()> {
            let text = successful(route(&subdir, &fixture.root, "150")?)?;
            assert!(text.contains("no next dispatch here"), "{text}");
            assert!(!text.contains("C150"));
            Ok(())
        };
        stop()?;
        if shared {
            git::run(&store, &["add", "."])?;
            git::run(&store, &["commit", "-qm", "Notes result"])?;
        } else {
            git::run(&task, &["add", "task-notes/C149/index.org"])?;
            git::run(&task, &["commit", "-qm", "Card result"])?;
        }
        let receipt = coordination::receipt(&project, "C149", "complete", None, shared, None)?;
        stop()?;
        if shared {
            coordination::receipt(&project, "C149", "integrate", None, true, None)?;
        } else {
            git::run(
                &fixture.root,
                &["cherry-pick", receipt["commit"].as_str().unwrap()],
            )?;
            let head = git::run(&fixture.root, &["rev-parse", "HEAD"])?;
            coordination::receipt(
                &project,
                "C149",
                "integrate",
                Some(head.trim()),
                false,
                None,
            )?;
        }
        stop()?;
    }
    Ok(())
}

#[test]
fn explicit_go_reads_cards_from_a_separate_notes_repository() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    let separate_notes = fixture.directory.path().join("notes store");
    fs::rename(&fixture.notes, &separate_notes)?;
    std::os::unix::fs::symlink(&separate_notes, &fixture.notes)?;
    fs::write(
        fixture.root.join(".c.toml"),
        "[project]\nid = \"fixture\"\n[notes]\npath = \"notes\"\nmode = \"shared\"\n",
    )?;
    initialize_git(&separate_notes)?;
    initialize_git(&fixture.root)?;
    let text = successful(fixture.run(&["--print", "go", "149"])?)?;
    assert!(text.contains("C149"));
    assert!(text.contains("Context evidence"));
    Ok(())
}

/// A terminal descriptor is sufficient for the CLI's viewer decision. The
/// output is tiny; retaining the master until the child exits avoids a hangup.
fn terminal_command(mut command: Command) -> Result<Output> {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::process::Stdio;
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: both result pointers are valid, optional termios/name/window
    // arguments are null, and successful descriptors get exactly one owner.
    // Mutable null settings match macOS and coerce to Linux's const pointers.
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: openpty succeeded, returning two distinct owned descriptors.
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    // SAFETY: the slave descriptor has not been owned or closed elsewhere.
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    let output = command.stdout(Stdio::from(slave)).output()?;
    drop(master);
    Ok(output)
}

#[test]
fn failed_check_uses_a_terminal_viewer_but_keeps_failure_status() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    // Deliberately unstamped lane headings make this a failing check.
    let bin = fixture.directory.path().join("viewer bin");
    fs::create_dir(&bin)?;
    let marker = fixture.directory.path().join("check-viewed");
    let viewer = bin.join("pere");
    install_script(&viewer, "#!/bin/sh\ntouch \"$VIEWER_MARKER\"\nexit 42\n")?;
    let mut command = fixture.command();
    command
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH")?),
        )
        .env("VIEWER_MARKER", &marker)
        .arg("check");
    let output = terminal_command(command)?;
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("FAIL"));
    assert!(
        marker.exists(),
        "terminal check did not launch diagnostic viewer"
    );
    fs::remove_file(&marker)?;
    let mut command = fixture.command();
    command
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH")?),
        )
        .env("VIEWER_MARKER", &marker)
        .args(["--print", "check"]);
    let output = terminal_command(command)?;
    assert_eq!(output.status.code(), Some(1));
    assert!(!marker.exists(), "explicit print launched pere");
    Ok(())
}

#[test]
fn scheduled_json_members_expose_typed_graph_annotations() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    fixture.scheduled_group()?;
    let members = json(fixture.run(&["149", "members", "--json"])?)?;
    let members = members.as_array().context("member records")?;
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["id"], "C150");
    assert_eq!(members[0]["groups"], serde_json::json!(["C149"]));
    assert_eq!(members[0]["selected_by"], serde_json::json!(["C149"]));
    assert_eq!(members[0]["ready"], true);
    assert!(members[0].get("document").is_none());
    Ok(())
}

#[test]
fn bare_go_requires_a_subject_and_does_not_dispatch_work() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    let output = fixture.run(&["go"])?;
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("CARD_ID"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Dispatch"));
    Ok(())
}

#[test]
fn malformed_new_card_fields_fail_before_permanent_reservation() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    initialize_git(&fixture.root)?;
    common::publish_coordination(&fixture.root, 150);
    let card_before = fs::read(fixture.notes.join("C149/index.org"))?;
    for fields in [
        ["new", "Invalid\nheading", "--origin", "Human request"],
        ["new", "Valid title", "--origin", "Invalid\nproperty"],
    ] {
        let output = fixture.run(&fields)?;
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("must be one line"));
        assert_eq!(
            successful(fixture.run(&["allocator", "peek"])?)?.trim(),
            "C150"
        );
        assert_eq!(fs::read(fixture.notes.join("C149/index.org"))?, card_before);
    }
    Ok(())
}

// C185: help never discovers a project or resolves caller provenance.
#[test]
fn every_command_help_has_intent_and_example_without_a_project() -> Result<()> {
    use clap::CommandFactory;
    let directory = tempfile::tempdir()?;
    let cli = cards::cli::Cli::command();
    let top = successful(
        native_command(directory.path(), directory.path())
            .arg("--help")
            .output()?,
    )?;
    assert!(top.contains("--plain"));
    assert!(top.contains("Work loop:"));
    assert!(!top.contains("--verbose"));
    for command in cli.get_subcommands().filter(|c| c.get_name() != "help") {
        let name = command.get_name();
        let help = successful(
            native_command(directory.path(), directory.path())
                .args(["help", name])
                .output()?,
        )?;
        assert!(help.contains("Example: c "), "{name}: {help}");
        assert!(command.get_about().is_some(), "{name}");
        if name != "allocator" {
            let direct = successful(
                native_command(directory.path(), directory.path())
                    .args([name, "--help"])
                    .output()?,
            )?;
            assert_eq!(help, direct, "{name}");
        }
    }
    let next = successful(
        native_command(directory.path(), directory.path())
            .args(["help", "next"])
            .output()?,
    )?;
    assert!(next.contains("Example: c next"));
    let removed = native_command(directory.path(), directory.path())
        .args(["--verbose", "list"])
        .output()?;
    assert_eq!(removed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&removed.stderr).contains("unexpected argument '--verbose'"));
    Ok(())
}

#[test]
fn check_without_lanes_and_missing_required_files_names_the_fix() -> Result<()> {
    let fixture = Fixture::new("notes")?;
    let lane = fixture.notes.join("main");
    let mut doc = OrgDocument::parse(fs::read_to_string(lane.join("index.org"))?)?;
    doc.stamp(None, chrono::Local::now().naive_local())?;
    fs::write(lane.join("index.org"), doc.text)?;
    fs::remove_file(lane.join("archive-log.org"))?;
    let output = fixture.run(&["--print", "check"])?;
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("notes/main/archive-log.org"), "{error}");
    assert!(error.contains("restore it"), "{error}");
    // No lane and no cards must not produce a misleading empty PASS.
    fs::remove_dir_all(fixture.notes.join("C149"))?;
    fs::remove_dir_all(&lane)?;
    let output = fixture.run(&["--print", "check"])?;
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("no lanes found in"), "{error}");
    assert!(error.contains("/notes"), "{error}");
    assert!(
        error.contains(
            "create a lane with c init, or one with index.org, active/, next/ and archive-log.org"
        ),
        "{error}"
    );
    Ok(())
}

#[test]
fn invalid_status_entries_warn_without_blocking_overviews_or_new_go() -> Result<()> {
    for kind in ["wrong", "dangling", "file"] {
        let fixture = Fixture::new("notes")?;
        fixture.card(150, "Healthy", "")?;
        for name in ["index.org", "sequence.org", "archive-log.org"] {
            let path = fixture.notes.join("main").join(name);
            let mut doc = OrgDocument::parse(fs::read_to_string(&path)?)?;
            doc.stamp(None, chrono::Local::now().naive_local())?;
            fs::write(path, doc.text)?;
        }
        initialize_git(&fixture.root)?;
        common::publish_coordination(&fixture.root, 151);
        let link = fixture.notes.join("main/next/C149");
        fs::remove_file(&link)?;
        match kind {
            "wrong" => std::os::unix::fs::symlink("../../C150", &link)?,
            "dangling" => std::os::unix::fs::symlink("../../C999", &link)?,
            _ => fs::write(&link, "not a link")?,
        }
        let before = fs::read(fixture.notes.join("C149/index.org"))?;
        for args in [&[][..], &["list"][..], &["status"][..], &["next"][..]] {
            let output = fixture.run(args)?;
            assert!(output.status.success(), "{kind}: {:?}", output);
            let stderr = String::from_utf8(output.stderr)?;
            let diagnostic = if kind == "file" {
                "status entry is not a symlink"
            } else {
                "wrong status target"
            };
            assert!(stderr.contains(diagnostic), "{stderr}");
            assert!(
                stderr.contains("~/application/notes/main/next/C149"),
                "{stderr}"
            );
            let stdout = String::from_utf8(output.stdout)?;
            assert!(stdout.contains("C149 Fixture"), "{stdout}");
            assert!(stdout.contains("C150 Healthy"), "{stdout}");
            assert!(!stdout.contains(diagnostic), "{stdout}");
        }
        assert_eq!(before, fs::read(fixture.notes.join("C149/index.org"))?);
        let check = fixture.run(&["check", "--print"])?;
        assert_eq!(check.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&check.stderr).contains("bad status link"),
            "{:?}",
            check
        );
        assert!(successful(fixture.run(&["go", "149"])?)?.contains("C149"));
        assert!(successful(fixture.run(&["new", "Independent task"])?)?.contains("C151 created"));
        assert!(fixture.notes.join("C151/index.org").is_file());
    }
    Ok(())
}
