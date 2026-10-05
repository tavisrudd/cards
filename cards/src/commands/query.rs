//! Card inspection handlers. Rendering stays separate from project mutation.
use super::card_record::{BriefRecord, ScheduledCardRecord};

use crate::{
    Result,
    command_context::CommandContext,
    coordination,
    model::{self, Card, CardId, Priority},
    packet::{self, BriefOptions, PacketOutput},
    scheduling,
};
use anyhow::{Context, bail};
use serde_json::Value;
use std::path::Path;

pub fn selected_cards(context: &CommandContext, subjects: &[String]) -> Result<Vec<Card>> {
    model::expand_card_ids(subjects)?
        .into_iter()
        .map(|id| {
            let path = context.project.notes.join(id.to_string()).join("index.org");
            if !path.is_file() {
                // The snapshot names a stray card directory's path.
                context.graph()?.get(id)?;
                bail!("unknown card: {id}");
            }
            // Reading tolerates unstamped headings; the views report them.
            let (card, _) = model::read_card(&path).with_context(|| path.display().to_string())?;
            validate_lane(context, &card)?;
            Ok(card)
        })
        .collect()
}

fn validate_lane(context: &CommandContext, card: &Card) -> Result<()> {
    if let Some(lane) = &context.arguments.lane
        && card.lane != *lane
    {
        bail!("{} belongs to {}", card.id, card.lane);
    }
    Ok(())
}

pub fn brief(
    context: &CommandContext,
    subjects: &[String],
    options: BriefOptions,
    json: bool,
) -> Result<PacketOutput> {
    let mut cards = selected_cards(context, subjects)?;
    for card in &mut cards {
        if scheduling::enabled_lane(&context.project.notes.join(&card.lane))? {
            *card = context.card(card.id)?.clone();
        }
        // Problems come from the snapshot in every lane, so an agent reading
        // only its card learns of a broken reference and its repair.
        card.problems = context.graph()?.problem_notes(card.id);
    }
    let routes = coordination::routes(&context.project, &cards)?;
    for card in &mut cards {
        card.routing = routes.get(&card.id.to_string()).cloned();
    }
    if json {
        let now = chrono::Local::now().naive_local();
        let records = cards
            .iter()
            .map(|card| {
                Ok(BriefRecord {
                    card: card.into(),
                    annotations: card.scheduling.then(|| card.into()),
                    state: packet::lifecycle_label(&context.project, card)?,
                    active: card.todo == crate::model::Lifecycle::Started
                        && card.activity.active(now),
                    routing: card.routing.as_ref(),
                    scheduling: if card.scheduling {
                        Some(context.graph()?.detail(card.id)?)
                    } else {
                        None
                    },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let value = if cards.len() == 1 {
            serde_json::to_value(&records[0])?
        } else {
            serde_json::to_value(&records)?
        };
        return json_packet(&value);
    }
    packet::brief(&context.project, &cards, options)
}

pub fn peek(
    context: &CommandContext,
    targets: &[String],
    source: Option<&Path>,
    tokens: usize,
    pretty: bool,
) -> Result<PacketOutput> {
    let fallback = std::env::current_dir()?.join(".c-peek");
    packet::peek(
        &context.project,
        targets,
        source.unwrap_or(&fallback),
        tokens,
        pretty,
    )
}

pub fn scheduling_detail(
    context: &CommandContext,
    id: CardId,
    action: &str,
    json: bool,
) -> Result<PacketOutput> {
    let card = context.card(id)?;
    if json {
        return json_packet(&serde_json::to_value(ScheduledCardRecord::from(card))?);
    }
    Ok(text_packet(format!(
        "* {id} {action}\n{}",
        context.graph()?.detail(id)?
    )))
}

pub fn members(
    context: &CommandContext,
    id: CardId,
    table: bool,
    limit: usize,
    json: bool,
    pretty: bool,
) -> Result<(PacketOutput, usize)> {
    let graph = context.graph()?;
    context.card(id)?;
    let indices = graph.member_indices(id)?;
    let pretty = pretty && indices.len() > 1;
    if json {
        let cards = indices
            .iter()
            .map(|index| ScheduledCardRecord::from(&graph.cards[*index]))
            .collect::<Vec<_>>();
        return Ok((json_packet(&serde_json::to_value(cards)?)?, indices.len()));
    }
    let mut rows = vec![format!("* {id} members :: {}", indices.len())];
    if indices.is_empty() {
        rows.push("- No members".into());
    }
    if table {
        rows.extend([
            "| Card | State | Priority | Title | Blocked by |".into(),
            "|------+-------+----------+-------+------------|".into(),
        ]);
    }
    for index in indices.iter().take(limit) {
        let card = &graph.cards[*index];
        let label = if pretty {
            format!("[[file:{}][{}]]", card.path.display(), card.id)
        } else {
            card.id.to_string()
        };
        let mut blockers = card
            .unmet_labels
            .iter()
            .map(|(id, label)| format!("{id} ({label})"))
            .collect::<Vec<_>>();
        if card.todo == crate::model::Lifecycle::Waiting {
            blockers.push(format!(
                "manual hold: {}",
                card.waiting_reason
                    .as_deref()
                    .unwrap_or("reason not recorded")
            ));
        }
        let blockers = blockers.join(", ");
        if table {
            rows.push(format!(
                "| {label} | {} | {} | {} | {blockers} |",
                card.todo,
                card.priority,
                card.title.replace('|', "\\vert{}")
            ));
        } else {
            let priority = if card.priority == Priority::B {
                String::new()
            } else {
                format!(" [#{}]", card.priority)
            };
            let hold = if blockers.is_empty() {
                String::new()
            } else {
                format!(" blocked by {blockers}")
            };
            rows.push(format!(
                "- {label} {} :: {}{priority}{hold}",
                card.title, card.todo
            ));
        }
    }
    if indices.len() > limit {
        rows.push(format!(
            "- ... ({} more; increase --limit)",
            indices.len() - limit
        ));
    }
    Ok((text_packet(rows.join("\n")), indices.len()))
}

pub fn route(context: &CommandContext, id: CardId) -> Result<PacketOutput> {
    let graph = context.graph()?;
    let routes = coordination::routes(&context.project, &graph.cards)?;
    let mut rows = match graph.get(id) {
        Ok(card) => {
            validate_lane(context, card)?;
            let activity = if card.activity.active(chrono::Local::now().naive_local()) {
                "active"
            } else {
                "inactive"
            };
            vec![format!(
                "* {id} | {} | {} | {activity}",
                card.lane,
                card.todo.label()
            )]
        }
        Err(error) => {
            if !routes.contains_key(&id.to_string()) {
                return Err(error);
            }
            vec![format!("* {id} | awaiting integration")]
        }
    };
    if let Some(route) = routes.get(&id.to_string()) {
        rows.extend(coordination::route_lines(&context.project, route)?);
    }
    Ok(text_packet(rows.join("\n")))
}

pub fn text_packet(text: String) -> PacketOutput {
    PacketOutput {
        text,
        ..Default::default()
    }
}

pub fn json_packet(value: &Value) -> Result<PacketOutput> {
    Ok(text_packet(serde_json::to_string_pretty(value)?))
}
