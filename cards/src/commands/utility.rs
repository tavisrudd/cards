//! Coordination, allocator, and provider commands with direct receipts.

use super::query::{json_packet, text_packet};
use crate::{
    Result, allocator,
    cli::{FsAction, WorktreeAction},
    command_context::CommandContext,
    coordination, lifecycle,
    packet::PacketOutput,
    project::NotesMode,
    provider::CardFilesystem,
    provider_fuse, provider_socket, store,
};
use anyhow::{Context, bail};
use serde_json::{Value, json};
use std::path::Path;

pub fn allocate(context: &CommandContext, count: u64, purpose: &str) -> Result<PacketOutput> {
    coordination::guard(&context.project, &[], &[], true)?;
    let (lane, _) = lifecycle::lane_from(&context.project, context.arguments.lane.as_deref())?;
    let reservation = allocator::reserve(&context.project, count, &lane, purpose, true)?;
    let first = reservation["first"]
        .as_u64()
        .context("reservation lacks first ID")?;
    let last = reservation["last"]
        .as_u64()
        .context("reservation lacks last ID")?;
    let suffix = if count > 1 {
        format!("-C{last}")
    } else {
        String::new()
    };
    Ok(text_packet(format!(
        "- RESERVED C{first}{suffix} (ledger committed)"
    )))
}

pub fn worktree(
    context: &CommandContext,
    action: &WorktreeAction,
    subject: Option<&str>,
    path: Option<&Path>,
    commit: Option<&str>,
    notes_only: bool,
    note: Option<&str>,
) -> Result<PacketOutput> {
    match action {
        WorktreeAction::List => {
            let state =
                coordination::snapshot(&context.project)?.unwrap_or_else(|| json!({"owners": {}}));
            json_packet(&state)
        }
        WorktreeAction::Init => {
            coordination::initialize(&context.project)?;
            Ok(text_packet(
                "- Shared coordination initialized on _meta_c_state".into(),
            ))
        }
        _ => {
            let id = subject
                .context("worktree operation requires a card ID")?
                .parse::<crate::model::CardId>()?
                .to_string();
            coordination::guard(&context.project, &[], &[], true)?;
            let receipt = match action {
                WorktreeAction::Assign => coordination::assign(
                    &context.project,
                    &id,
                    path.context("assignment requires --path")?,
                )?,
                WorktreeAction::Reassign => coordination::reassign(
                    &context.project,
                    &id,
                    path.context("reassignment requires --path")?,
                )?,
                WorktreeAction::Complete => coordination::receipt(
                    &context.project,
                    &id,
                    "complete",
                    commit,
                    notes_only,
                    note,
                )?,
                WorktreeAction::Integrate => coordination::receipt(
                    &context.project,
                    &id,
                    "integrate",
                    commit,
                    notes_only,
                    note,
                )?,
                WorktreeAction::Release => coordination::receipt(
                    &context.project,
                    &id,
                    "release",
                    commit,
                    notes_only,
                    note,
                )?,
                WorktreeAction::Init | WorktreeAction::List => unreachable!(),
            };
            Ok(text_packet(format!(
                "- {id}: {} on {} at {}",
                required_text(&receipt, "phase")?,
                required_text(&receipt, "branch")?,
                required_text(&receipt, "worktree")?,
            )))
        }
    }
}

fn required_text<'a>(record: &'a Value, key: &str) -> Result<&'a str> {
    record[key]
        .as_str()
        .with_context(|| format!("coordination receipt lacks {key}"))
}

pub fn repair(context: &CommandContext) -> Result<PacketOutput> {
    coordination::primary_only(&context.project)?;
    let (_, lane) = lifecycle::lane_from(&context.project, context.arguments.lane.as_deref())?;
    let message = if store::recover(&lane)? {
        "restored"
    } else {
        "has no pending journal"
    };
    let mode = if context.project.mode == NotesMode::Shared {
        "Shared lane"
    } else {
        "Lane"
    };
    Ok(text_packet(format!("- {mode} {message}")))
}

pub enum ProviderOutcome {
    Receipt(PacketOutput),
    Exit(i32),
}

pub fn provider(
    context: &CommandContext,
    action: &FsAction,
    resources: &[String],
    viewer: &str,
    revision: Option<&str>,
) -> Result<ProviderOutcome> {
    let mut backend = CardFilesystem::new(context.project.clone());
    match action {
        FsAction::View => {
            let code = provider_socket::launch_viewer(backend, resources.to_vec(), viewer)?;
            return Ok(ProviderOutcome::Exit(code));
        }
        FsAction::Mount => {
            if resources.len() != 1 {
                bail!("mount requires one existing mountpoint");
            }
            provider_fuse::mount(backend, Path::new(&resources[0]))?;
            return Ok(ProviderOutcome::Exit(0));
        }
        _ => {}
    }
    let expected = if matches!(action, FsAction::Resolve) {
        2
    } else {
        1
    };
    if resources.len() != expected {
        bail!("read/list need one URI; resolve needs URI and target");
    }
    let receipt = match action {
        FsAction::Read => backend.read(&resources[0], revision, false)?,
        FsAction::List => json!({"entries": backend.entries(&resources[0], false)?}),
        FsAction::Resolve => backend.resolve(&resources[0], &resources[1])?,
        FsAction::View | FsAction::Mount => unreachable!(),
    };
    Ok(ProviderOutcome::Receipt(json_packet(&receipt)?))
}
