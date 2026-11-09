//! Delegate Org presentation to pere while keeping receipts and JSON direct.
use crate::{display, model::Card, packet::PacketOutput, project::Project};
use anyhow::{Result, bail};
use std::{io::IsTerminal, path::PathBuf};
use {
    crate::packet,
    anyhow::Context,
    std::{
        io::Write,
        process::{Command, Stdio},
    },
};
#[derive(Debug, Clone)]
pub struct OutputOptions {
    pub command: String,
    pub pretty: bool,
    pub print: bool,
    pub json: bool,
    pub cwd: PathBuf,
    pub members_count: Option<usize>,
    pub stale_count: Option<usize>,
    /// Render options of an overview command, so the socket viewer can serve
    /// it live instead of as a frozen packet.
    pub overview: Option<crate::overview::OverviewOptions>,
}
impl OutputOptions {
    pub fn rich(&self) -> bool {
        !self.print && !self.json && (self.pretty || std::io::stdout().is_terminal())
    }
}
pub(crate) fn viewer() -> Result<PathBuf> {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    for directory in std::env::split_paths(&paths) {
        let candidate = directory.join("pere");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    bail!("pere unavailable; install peregrine from https://github.com/tavisrudd/peregrine")
}
fn source_context(packet: &PacketOutput) -> Result<Option<(tempfile::TempDir, PathBuf)>> {
    if packet.sources.len() != 1 {
        return Ok(None);
    }
    let source = packet.sources.first().unwrap();
    if source.revision.is_some() {
        return Ok(None);
    }
    let dir = tempfile::Builder::new()
        .prefix("c-source-context-")
        .tempdir()?;
    let path = dir.path().join("context.json");
    std::fs::write(
        &path,
        serde_json::to_vec(
            &serde_json::json!({"version":1,"document":source.path.canonicalize()?}),
        )?,
    )?;
    Ok(Some((dir, path)))
}
fn run_input(command: &mut Command, text: &str, capture: bool) -> Result<(i32, Vec<u8>)> {
    command.stdin(Stdio::piped());
    if capture {
        command.stdout(Stdio::piped());
    }
    let mut child = command.spawn().context("launch pere")?;
    let input = display::text(text);
    let write = child
        .stdin
        .take()
        .context("viewer stdin")?
        .write_all(input.as_bytes());
    let output = child.wait_with_output()?;
    if output.status.success() {
        write?;
    }
    Ok((output.status.code().unwrap_or(1), output.stdout))
}
pub(crate) fn trim_banner(bytes: &[u8]) -> &[u8] {
    let mut offset = 0;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        let mut at = 0;
        let mut empty = true;
        while at < line.len() {
            if line[at] == 0x1b && line.get(at + 1) == Some(&b'[') {
                at += 2;
                while at < line.len() && !((0x40..=0x7e).contains(&line[at])) {
                    at += 1;
                }
                if at < line.len() {
                    at += 1;
                }
            } else if line[at].is_ascii_whitespace() {
                at += 1;
            } else {
                empty = false;
                break;
            }
        }
        if !empty {
            break;
        }
        offset += line.len();
    }
    &bytes[offset..]
}
pub fn emit(project: &Project, options: &OutputOptions, packet: PacketOutput) -> Result<i32> {
    #[cfg(not(feature = "socket-viewer"))]
    let _ = project;
    let direct = options.print
        || options.json
        || !options.rich()
        || !matches!(
            options.command.as_str(),
            "show-brief"
                | "peek"
                | "status"
                | "list"
                | "next"
                | "stale"
                | "priority"
                | "deps"
                | "members"
                | "related"
                | "go"
                | "check"
        )
        || options.members_count.is_some_and(|n| n <= 1)
        || options.stale_count == Some(0);
    if direct {
        print!("{}", display::text(&packet.text));
        if !packet.text.ends_with('\n') {
            println!();
        }
        return Ok(0);
    }
    if packet.text.is_empty() {
        return Ok(0);
    }
    let static_pretty =
        options.pretty || (options.command == "members" && std::io::stdout().is_terminal());
    // Only the interactive TUI uses the socket viewer; static renders go
    // through pere's stdin like --print goes direct.
    #[cfg(feature = "socket-viewer")]
    if !static_pretty {
        return super::output_socket::packet(project, options, packet);
    }
    {
        let mut command = Command::new(viewer()?);
        command.arg("-").arg("--cwd").arg(&options.cwd);
        if static_pretty {
            command.args(["--name", "", "--pretty"]);
            if std::io::stdout().is_terminal() {
                command.env("CLICOLOR_FORCE", "1");
            }
        } else {
            command.arg("--name").arg(format!(
                "*c {}*",
                if options.command == "next" {
                    "status"
                } else {
                    &options.command
                }
            ));
        }
        let context = source_context(&packet)?;
        if let Some((_, path)) = &context {
            command.arg("--source-context").arg(path);
        }
        let (code, bytes) = run_input(&mut command, &packet.text, static_pretty)?;
        if static_pretty {
            std::io::stdout().write_all(trim_banner(&bytes))?;
        }
        Ok(code)
    }
}
pub fn full(
    project: &Project,
    cards: &[Card],
    pretty: bool,
    print: bool,
    tokens: usize,
) -> Result<i32> {
    let binary = viewer()?;
    if pretty {
        let packet = PacketOutput {
            text: cards
                .iter()
                .map(|card| packet::pretty_full(project, card))
                .collect::<Result<Vec<_>>>()?
                .join("\n\n")
                + "\n",
            sources: cards
                .iter()
                .map(|c| {
                    Ok(packet::SourceOrigin {
                        path: c.path.canonicalize()?,
                        revision: None,
                    })
                })
                .collect::<Result<_>>()?,
        };
        let context = source_context(&packet)?;
        let mut command = Command::new(binary);
        command
            .arg("-")
            .arg("--cwd")
            .arg(&project.root)
            .args(["--name", "", "--pretty"]);
        if std::io::stdout().is_terminal() {
            command.env("CLICOLOR_FORCE", "1");
        }
        if let Some((_, path)) = &context {
            command.arg("--source-context").arg(path);
        }
        let (code, bytes) = run_input(&mut command, &packet.text, true)?;
        std::io::stdout().write_all(trim_banner(&bytes))?;
        return Ok(code);
    }
    if !print && std::io::stdout().is_terminal() {
        let status = Command::new(binary)
            .args(cards.iter().map(|c| &c.path))
            .status()?;
        return Ok(status.code().unwrap_or(1));
    }
    for card in cards {
        let result = Command::new(&binary)
            .arg(&card.path)
            .arg("--plain")
            .output()?;
        if !result.status.success() {
            std::io::stderr().write_all(&result.stderr)?;
            return Ok(result.status.code().unwrap_or(1));
        }
        let text = packet::plain_full(card, &String::from_utf8(result.stdout)?, tokens)?;
        print!("{}\n\n", display::text(&text));
    }
    Ok(0)
}
