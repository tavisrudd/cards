//! Optional coordinator tmux titles follow explicit card clocks.
//!
//! This adapter runs after durable Org edits. A missing or disappearing tmux
//! server, failed query or timeout never changes the clock command's result.
use crate::{
    model::{CardId, compact_card_ids, meta_properties},
    org::OrgDocument,
    project::Project,
    provenance::AgentContext,
};
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const TMUX_TIMEOUT: Duration = Duration::from_secs(2);
const OUTPUT_LIMIT: u64 = 64 * 1024;

pub fn clock_window_title(ids: &[CardId]) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let mut title = compact_card_ids(ids);
    if title.len() > 10 {
        let unique: std::collections::BTreeSet<_> = ids.iter().copied().collect();
        title = format!("{}+{}", unique.first()?, unique.len() - 1);
    }
    (title.len() <= 10).then_some(title)
}

pub fn update_clock_window(project: &Project, context: &AgentContext) {
    if !context.coordinator {
        return;
    }
    let environment = std::env::vars().collect();
    update_clock_window_with_environment(project, context, &environment);
}

pub fn update_clock_window_with_environment(
    project: &Project,
    context: &AgentContext,
    environment: &BTreeMap<String, String>,
) {
    if !context.coordinator {
        return;
    }
    let Some(pane) = environment
        .get("TMUX_PANE")
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    if environment.get("TMUX").is_none_or(|value| value.is_empty()) {
        return;
    }
    // Presentation failures are deliberately isolated from the committed edit.
    let _ = update_window(project, context, environment, pane);
}

fn update_window(
    project: &Project,
    context: &AgentContext,
    environment: &BTreeMap<String, String>,
    pane: &str,
) -> Result<()> {
    let name = tmux(
        environment,
        &["display-message", "-t", pane, "-p", "#{window_name}"],
    )?;
    if !eligible_window(&name) {
        return Ok(());
    }
    let clocks = session_clocks(project, context)?;
    let saved = tmux(
        environment,
        &[
            "show-options",
            "-w",
            "-t",
            pane,
            "-v",
            "@c-clock-original-name",
        ],
    )
    .unwrap_or_default();
    if let Some(title) = clock_window_title(&clocks) {
        if matches!(name.as_str(), "claude" | "codex") {
            let _ = tmux(
                environment,
                &[
                    "set-option",
                    "-w",
                    "-t",
                    pane,
                    "@c-clock-original-name",
                    &name,
                ],
            );
        }
        if title != name {
            let _ = tmux(environment, &["rename-window", "-t", pane, &title]);
        }
    } else if clocks.is_empty() && matches!(saved.as_str(), "claude" | "codex") {
        let _ = tmux(environment, &["rename-window", "-t", pane, &saved]);
        let _ = tmux(
            environment,
            &["set-option", "-wu", "-t", pane, "@c-clock-original-name"],
        );
    }
    Ok(())
}

fn eligible_window(name: &str) -> bool {
    if matches!(name, "claude" | "codex") {
        return true;
    }
    // Match only the adapter's own short forms; unrelated user window names
    // must never be changed because a card was clocked.
    name.split(',').enumerate().all(|(index, part)| {
        if index > 0 && part.contains('+') {
            return false;
        }
        let Some(number) = part.strip_prefix('C') else {
            return false;
        };
        let mut pieces = number.split(['-', '+']);
        let valid_number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let Some(first) = pieces.next() else {
            return false;
        };
        valid_number(first) && pieces.next().is_none_or(valid_number) && pieces.next().is_none()
    })
}

fn session_clocks(project: &Project, context: &AgentContext) -> Result<Vec<CardId>> {
    let session = context.clock_session();
    let mut cards = Vec::new();
    for entry in fs::read_dir(&project.notes)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with('C')
            || name.len() < 2
            || !name[1..].bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let path = entry.path().join("index.org");
        if !path.is_file() {
            continue;
        }
        let document = OrgDocument::parse(fs::read_to_string(path)?)?;
        if meta_properties(&document)?.get("CLOCK_SESSION_ID") == Some(&session) {
            cards.push(name.parse()?);
        }
    }
    Ok(cards)
}

/// Read output concurrently so a full pipe cannot prevent enforcing the
/// timeout. Limit collected bytes since tmux queries need only one short line.
fn tmux(environment: &BTreeMap<String, String>, arguments: &[&str]) -> Result<String> {
    let mut child = Command::new("tmux")
        .args(arguments)
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("launch optional tmux adapter")?;
    let stdout = child.stdout.take().context("tmux stdout")?;
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(OUTPUT_LIMIT)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = sender.send(result);
    });
    let deadline = Instant::now() + TMUX_TIMEOUT;
    let mut expired = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            expired = true;
            // SAFETY: process_group(0) made this live child's positive PID its
            // process-group ID. Only that group is killed, then the child is
            // reaped; no memory or raw pointers are involved.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    if expired {
        // The process group is dead; dropping the collector's handle also
        // keeps an escaped descendant holding stdout from blocking this CLI.
        drop(reader);
        bail!("tmux query exceeded its two-second deadline");
    }
    let bytes = match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(bytes) => bytes?,
        Err(_) => {
            // SAFETY: the same owned process group may still contain child
            // processes holding its stdout after the leader has exited.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            drop(reader);
            bail!("tmux output exceeded its two-second deadline");
        }
    };
    reader
        .join()
        .map_err(|_| anyhow::anyhow!("tmux output collector failed"))?;
    if !status.success() {
        bail!("optional tmux command failed");
    }
    Ok(String::from_utf8(bytes)?.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, path::PathBuf};

    struct Fixture {
        _directory: tempfile::TempDir,
        project: Project,
        environment: BTreeMap<String, String>,
        binary: PathBuf,
        log: PathBuf,
    }

    impl Fixture {
        fn new(window: &str, saved: &str) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            fs::write(root.join("AGENTS.md"), "Fixture\n").unwrap();
            fs::create_dir(root.join("notes")).unwrap();
            let bin = root.join("bin");
            fs::create_dir(&bin).unwrap();
            let binary = bin.join("tmux");
            let log = root.join("tmux.log");
            let environment = BTreeMap::from([
                (
                    "PATH".into(),
                    format!(
                        "{}:{}",
                        bin.display(),
                        std::env::var("PATH").unwrap_or_default()
                    ),
                ),
                ("TMUX".into(), "fixture-server,1,0".into()),
                ("TMUX_PANE".into(), "%42".into()),
                ("C_CLOCK_TEST_WINDOW".into(), window.into()),
                ("C_CLOCK_TEST_SAVED".into(), saved.into()),
                (
                    "C_CLOCK_TEST_LOG".into(),
                    log.to_string_lossy().into_owned(),
                ),
            ]);
            let project = Project::new(root, None).unwrap();
            let fixture = Self {
                _directory: directory,
                project,
                environment,
                binary,
                log,
            };
            fixture.write_shim(
                "\
#!/bin/sh
printf '%s\\n' \"$*\" >> \"$C_CLOCK_TEST_LOG\"
case \"$1\" in
    display-message) printf '%s\\n' \"$C_CLOCK_TEST_WINDOW\" ;;
    show-options) printf '%s\\n' \"$C_CLOCK_TEST_SAVED\" ;;
esac
",
            );
            fixture
        }

        fn write_shim(&self, body: &str) {
            fs::write(&self.binary, body).unwrap();
            fs::set_permissions(&self.binary, fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn card(&self, id: u64, session: Option<&str>) {
            let directory = self.project.notes.join(format!("C{id}"));
            fs::create_dir_all(&directory).unwrap();
            let owner = session
                .map(|session| format!(":CLOCK_SESSION_ID: {session}\n"))
                .unwrap_or_default();
            fs::write(
                directory.join("index.org"),
                format!("* COMMENT meta\n:PROPERTIES:\n{owner}:END:\n* Task\n"),
            )
            .unwrap();
        }

        fn commands(&self) -> String {
            fs::read_to_string(&self.log).unwrap_or_default()
        }

        fn update(&self, context: &AgentContext) {
            update_clock_window_with_environment(&self.project, context, &self.environment);
        }
    }

    fn context() -> AgentContext {
        AgentContext {
            session_id: Some("observed-session".into()),
            agent: "test-agent".into(),
            harness: Some("codex".into()),
            model: None,
            effort: None,
            observed_at: None,
            source: None,
            agent_id: None,
            coordinator: true,
            user: None,
            turn_id: None,
            msg_idx: None,
        }
    }

    #[test]
    fn compact_ranges_and_short_window_titles_are_stable() {
        assert_eq!(
            compact_card_ids(&[CardId(5), CardId(2), CardId(1), CardId(3), CardId(2)]),
            "C1-3,C5"
        );
        assert_eq!(
            clock_window_title(&[CardId(125), CardId(126)]).as_deref(),
            Some("C125-126")
        );
        assert_eq!(
            clock_window_title(&[CardId(125), CardId(200), CardId(350)]).as_deref(),
            Some("C125+2")
        );
        assert_eq!(clock_window_title(&[]), None);
        assert_eq!(clock_window_title(&[CardId(u64::MAX)]), None);
        assert_eq!(
            compact_card_ids(&[CardId(u64::MAX - 1), CardId(u64::MAX)]),
            format!("C{}-{}", u64::MAX - 1, u64::MAX)
        );
    }

    #[test]
    fn coordinator_saves_original_title_and_uses_only_its_session_clocks() {
        let fixture = Fixture::new("codex", "");
        fixture.card(125, Some("observed-session"));
        fixture.card(126, Some("observed-session"));
        fixture.card(127, Some("other-session"));
        fixture.update(&context());
        let commands = fixture.commands();
        assert!(commands.contains("display-message -t %42 -p #{window_name}"));
        assert!(commands.contains("set-option -w -t %42 @c-clock-original-name codex"));
        assert!(commands.contains("rename-window -t %42 C125-126"));
        assert!(!commands.contains("C127"));
    }

    #[test]
    fn ending_the_last_clock_restores_and_clears_saved_name() {
        let fixture = Fixture::new("C125", "claude");
        fixture.card(125, None);
        fixture.update(&context());
        let commands = fixture.commands();
        assert!(commands.contains("rename-window -t %42 claude"));
        assert!(commands.contains("set-option -wu -t %42 @c-clock-original-name"));
    }

    #[test]
    fn unrelated_windows_subagents_and_missing_tmux_context_are_untouched() {
        let fixture = Fixture::new("editor", "");
        fixture.card(125, Some("observed-session"));
        fixture.update(&context());
        assert!(!fixture.commands().contains("rename-window"));
        assert!(!fixture.commands().contains("show-options"));
        let fixture = Fixture::new("codex", "");
        let mut subagent = context();
        subagent.coordinator = false;
        fixture.update(&subagent);
        assert!(fixture.commands().is_empty());
        let mut environment = fixture.environment.clone();
        environment.remove("TMUX");
        update_clock_window_with_environment(&fixture.project, &context(), &environment);
        assert!(fixture.commands().is_empty());
        assert!(!eligible_window("C1,C2+3"));
        assert!(!eligible_window("C1+2-3"));
        assert!(eligible_window("C1-3,C5"));
    }

    #[test]
    fn already_correct_titles_are_not_renamed_or_resaved() {
        let fixture = Fixture::new("C125", "codex");
        fixture.card(125, Some("observed-session"));
        fixture.update(&context());
        assert!(!fixture.commands().contains("rename-window"));
        assert!(!fixture.commands().contains("set-option"));
    }

    #[test]
    fn failed_tmux_and_timeout_are_best_effort_and_leave_org_bytes_intact() {
        let fixture = Fixture::new("codex", "");
        fixture.card(125, Some("observed-session"));
        let card = fixture.project.notes.join("C125/index.org");
        let before = fs::read(&card).unwrap();
        fixture.write_shim("#!/bin/sh\nexit 1\n");
        fixture.update(&context());
        assert_eq!(fs::read(&card).unwrap(), before);
        fixture.write_shim("#!/bin/sh\nsleep 10\n");
        let start = Instant::now();
        fixture.update(&context());
        assert!(start.elapsed() < Duration::from_secs(4));
        assert_eq!(fs::read(&card).unwrap(), before);
    }
}
