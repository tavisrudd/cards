//! Stable CLI JSON records independent of the engine's runtime caches.

use crate::model::{Card, CardId, Lifecycle, Priority};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

#[derive(Serialize)]
pub struct CardRecord<'a> {
    id: CardId,
    org_id: &'a str,
    todo: Lifecycle,
    title: &'a str,
    summary: &'a str,
    lane: &'a str,
    mode: &'a str,
    path: &'a Path,
    created: Option<&'a str>,
    priority: Priority,
    deps: &'a [CardId],
    groups: &'a [CardId],
    waiting_reason: Option<&'a str>,
    tags: &'a [String],
}

impl<'a> From<&'a Card> for CardRecord<'a> {
    fn from(card: &'a Card) -> Self {
        Self {
            id: card.id,
            org_id: &card.org_id,
            todo: card.todo,
            title: &card.title,
            summary: &card.summary,
            lane: &card.lane,
            mode: &card.mode,
            path: &card.path,
            created: card.created.as_deref(),
            priority: card.priority,
            deps: &card.deps,
            groups: &card.groups,
            waiting_reason: card.waiting_reason.as_deref(),
            tags: &card.tags,
        }
    }
}

#[derive(Serialize)]
pub struct SchedulingRecord<'a> {
    sequence_position: Option<usize>,
    selected: bool,
    selected_by: &'a [CardId],
    unmet: &'a [CardId],
    ready: bool,
    blocked: bool,
    members: &'a [CardId],
}

impl<'a> From<&'a Card> for SchedulingRecord<'a> {
    fn from(card: &'a Card) -> Self {
        Self {
            sequence_position: card.sequence_position,
            selected: card.selected,
            selected_by: &card.selected_by,
            unmet: &card.unmet,
            ready: card.ready,
            blocked: card.blocked,
            members: &card.members,
        }
    }
}

#[derive(Serialize)]
pub struct ScheduledCardRecord<'a> {
    #[serde(flatten)]
    card: CardRecord<'a>,
    #[serde(flatten)]
    scheduling: SchedulingRecord<'a>,
}

impl<'a> From<&'a Card> for ScheduledCardRecord<'a> {
    fn from(card: &'a Card) -> Self {
        Self {
            card: card.into(),
            scheduling: card.into(),
        }
    }
}

#[derive(Serialize)]
pub struct BriefRecord<'a> {
    #[serde(flatten)]
    pub card: CardRecord<'a>,
    #[serde(flatten)]
    pub annotations: Option<SchedulingRecord<'a>>,
    pub state: &'static str,
    pub active: bool,
    pub routing: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduling: Option<String>,
}
