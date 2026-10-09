//! Mutation orchestration and concise command receipts.
//! Domain modules own the actual Org edit and transaction invariants.

use super::query::text_packet;
use crate::{
    Result, allocator,
    cli::EditAction,
    command_context::CommandContext,
    coordination, lifecycle,
    model::{CardId, Lifecycle, Priority},
    packet::PacketOutput,
    scheduling,
};
use anyhow::{Context, bail};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub fn create(
    context: &CommandContext,
    title: &str,
    origin: Option<&str>,
    purpose: Option<&str>,
    priority: Option<&str>,
) -> Result<PacketOutput> {
    let identity = context.identity()?;
    let origin = match origin {
        Some(origin) => origin,
        None if identity.user.is_some() => "User request",
        None => bail!("--origin is required for agent callers"),
    };
    // Validate before reservation: allocating an ID is durable shared state.
    if [title, origin, &identity.agent]
        .iter()
        .any(|field| field.contains(['\r', '\n']))
    {
        bail!("card fields must be one line");
    }
    let (lane, _) = lifecycle::lane_from(&context.project, context.arguments.lane.as_deref())?;
    if priority.is_some() && !scheduling::enabled_lane(&context.project.notes.join(&lane))? {
        bail!("migrate scheduling before creating cards with --priority");
    }
    let priority = priority.map(str::parse::<Priority>).transpose()?;
    coordination::guard(&context.project, &[], &[], true)?;
    let reservation =
        allocator::reserve(&context.project, 1, &lane, purpose.unwrap_or(title), true)?;
    let number = reservation["first"]
        .as_u64()
        .context("reservation lacks first ID")?;
    let id = CardId(number);
    lifecycle::create_card(
        &context.project,
        &lane,
        id,
        title,
        origin,
        identity,
        priority,
    )?;
    Ok(text_packet(format!("- {id} created")))
}

pub fn set(
    context: &CommandContext,
    id: CardId,
    state: &str,
    reopen: bool,
) -> Result<PacketOutput> {
    context.editable_card(id)?;
    lifecycle::set_state(
        &context.project,
        context.graph()?,
        id,
        state.parse::<Lifecycle>()?,
        context.identity()?,
        context.arguments.context.note.as_deref(),
        reopen,
    )?;
    Ok(text_packet(
        if context.graph()?.get(id)?.todo == state.parse::<Lifecycle>()? {
            format!("- {id} already {state}")
        } else {
            format!("- {id} → {state}")
        },
    ))
}

pub fn park(context: &CommandContext, id: CardId, add: bool) -> Result<PacketOutput> {
    context.editable_card(id)?;
    let changed = lifecycle::park(
        &context.project,
        context.graph()?,
        id,
        add,
        context.identity()?,
        context.arguments.context.note.as_deref(),
    )?;
    Ok(text_packet(match (changed, add) {
        (true, true) => format!("- {id} parked"),
        (true, false) => format!("- {id} unparked"),
        (false, true) => format!("- {id} already parked"),
        (false, false) => format!("- {id} not parked"),
    }))
}

pub fn clocks(context: &CommandContext, ids: &[CardId], action: &str) -> Result<PacketOutput> {
    lifecycle::clock_many(
        &context.project,
        context.graph()?,
        ids,
        action,
        context.identity()?,
        context.arguments.context.note.as_deref(),
        context.arguments.lane.as_deref(),
    )?;
    crate::clock_window::update_clock_window_with_environment(
        &context.project,
        context.identity()?,
        context.environment(),
    );
    Ok(text_packet(format!(
        "- {} {action}",
        crate::model::compact_card_ids(ids)
    )))
}

pub fn heading_state(
    context: &CommandContext,
    file: &Path,
    id: &str,
    state: &str,
) -> Result<PacketOutput> {
    let path = target_path(context, file);
    let final_state = lifecycle::todo(
        &context.project,
        &path,
        id,
        state,
        context.identity()?,
        context.arguments.context.note.as_deref(),
    )?;
    Ok(text_packet(format!(
        "- {} {final_state}",
        crate::org::normalize_id(id)
    )))
}

pub fn stamp(
    context: &CommandContext,
    files: &[PathBuf],
    clock_id: Option<&str>,
) -> Result<PacketOutput> {
    let paths = files
        .iter()
        .map(|file| target_path(context, file))
        .collect::<Vec<_>>();
    coordination::guard(&context.project, &[], &paths, false)?;
    let mut receipts = Vec::with_capacity(paths.len());
    for path in paths {
        let count = lifecycle::stamp(&context.project, &path, clock_id)?;
        receipts.push(format!("- {}: stamped {count} headings", path.display()));
    }
    Ok(text_packet(receipts.join("\n")))
}

pub fn priority(context: &CommandContext, id: CardId, value: &str) -> Result<()> {
    context.card(id)?;
    scheduling::property_edit(
        &context.project,
        context.graph()?,
        id,
        "CARD_PRIORITY",
        value,
        context.identity()?,
        context.arguments.context.note.as_deref(),
    )
}

pub fn references(
    context: &CommandContext,
    id: CardId,
    key: &str,
    action: &EditAction,
    references: &[String],
) -> Result<()> {
    if references.is_empty() {
        bail!("add/remove requires at least one card ID");
    }
    let card = context.card(id)?;
    // A malformed stored value may hold tokens that are not card IDs;
    // `remove` names them verbatim to drop them.
    let junk = card
        .malformed
        .iter()
        .filter(|m| m.key == key)
        .flat_map(|m| m.invalid.iter())
        .collect::<BTreeSet<_>>();
    let mut targets = BTreeSet::new();
    let mut dropped = BTreeSet::new();
    for subject in references {
        let parsed = subject.parse::<CardId>().ok().filter(|id| id.0 != 0);
        let fresh = match parsed {
            Some(target) => targets.insert(target),
            None if matches!(action, EditAction::Remove) && junk.contains(subject) => {
                dropped.insert(subject)
            }
            None if matches!(action, EditAction::Remove) && !junk.is_empty() => bail!(
                "{id}: {key} has no token {subject}; remove one of: {}",
                junk.iter()
                    .map(|w| w.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            None => bail!("invalid card ID: {subject}"),
        };
        if !fresh {
            bail!("duplicate references in edit");
        }
    }
    // Removing a missing or unreadable reference is the repair, so only
    // additions must name a readable card.
    if matches!(action, EditAction::Add) {
        for target in &targets {
            context.graph()?.get(*target)?;
        }
    }
    let current = match key {
        "DEPENDS_ON" => &card.deps,
        "GROUPS" => &card.groups,
        _ => bail!("unsupported reference property: {key}"),
    };
    let mut values = current.iter().copied().collect::<BTreeSet<_>>();
    match action {
        EditAction::Add => values.extend(targets),
        EditAction::Remove => values.retain(|id| !targets.contains(id)),
    }
    let value = values
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    scheduling::property_edit(
        &context.project,
        context.graph()?,
        id,
        key,
        &value,
        context.identity()?,
        context.arguments.context.note.as_deref(),
    )
}

fn target_path(context: &CommandContext, path: &Path) -> PathBuf {
    if context.arguments.root.is_some() && !path.is_absolute() {
        context.project.root.join(path)
    } else {
        path.to_path_buf()
    }
}
