//! Recorded work only; filesystem modification times never imply activity.
use crate::org::OrgDocument;
use anyhow::Result;
use chrono::{Duration, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

static CLOCK_ENTRY: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^\s*CLOCK:\s*(\[\d{4}-\d{2}-\d{2} [^\]\n]+\])(?:--(\[\d{4}-\d{2}-\d{2} [^\]\n]+\]))?(?:\s*=>\s*\d+:\d+)?\s*$")
        .expect("valid clock pattern")
});
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Activity {
    pub clocked_in: bool,
    pub last_work: Option<NaiveDateTime>,
}
impl Activity {
    pub fn active(&self, now: NaiveDateTime) -> bool {
        self.clocked_in
            || self.last_work.is_some_and(|t| {
                let d = now - t;
                d >= Duration::zero() && d <= Duration::days(1)
            })
    }
    pub fn merge(&mut self, other: Self) {
        self.clocked_in |= other.clocked_in;
        self.last_work = self.last_work.max(other.last_work);
    }
}
pub fn timestamp(s: &str) -> Option<NaiveDateTime> {
    let s = s.strip_prefix('[')?.strip_suffix(']')?;
    let mut words = s.split_whitespace();
    let written_date = words.next()?;
    if written_date.len() != 10 {
        return None;
    }
    let date = NaiveDate::parse_from_str(written_date, "%Y-%m-%d").ok()?;
    words.next()?; // The written weekday is descriptive; it does not affect parsing.
    let written_time = words.next()?;
    if written_time.len() != 5 {
        return None;
    }
    let time = chrono::NaiveTime::parse_from_str(written_time, "%H:%M").ok()?;
    if words.next().is_some() {
        return None;
    }
    Some(date.and_time(time))
}
pub fn creation_date(s: Option<&str>) -> String {
    let Some(s) = s else { return "unknown".into() };
    if let Some(t) = timestamp(s) {
        return t.format("<%Y-%m-%d %a %H:%M>").to_string();
    }
    let Some(body) = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return "unknown".into();
    };
    let words: Vec<_> = body.split_whitespace().collect();
    if words.len() == 2
        && words[0].len() == 10
        && let Ok(t) = NaiveDate::parse_from_str(words[0], "%Y-%m-%d")
    {
        return t.format("<%Y-%m-%d %a>").to_string();
    }
    "unknown".into()
}
fn first_stamp(text: &str) -> Option<&str> {
    let start = text.find('[')?;
    let end = text[start..].find(']')? + start;
    Some(&text[start..=end])
}

fn last_stamp(text: &str) -> Option<&str> {
    let end = text.rfind(']')?;
    let start = text[..end].rfind('[')?;
    Some(&text[start..=end])
}

fn work_event(line: &str) -> bool {
    if line.starts_with("- Card state ") || line.starts_with("- State ") {
        return true;
    }
    ["- Clock-in", "- Clock-out"].iter().any(|prefix| {
        line.strip_prefix(prefix).is_some_and(|rest| {
            rest.chars()
                .next()
                .is_none_or(|next| !next.is_alphanumeric() && next != '_')
        })
    })
}
pub fn activity(doc: &OrgDocument) -> Result<Activity> {
    let mut work = Activity::default();
    let mut clock_locations = CLOCK_ENTRY.capture_locations();
    for h in &doc.headings {
        for name in ["CLOCK", "LOGBOOK"] {
            if let Some(r) = doc.drawer(h, name)? {
                for i in r.start + 1..r.end - 1 {
                    let s = doc.line(i).trim();
                    if s.starts_with("CLOCK:")
                        && CLOCK_ENTRY.captures_read(&mut clock_locations, s).is_some()
                    {
                        let (start, end) = clock_locations
                            .get(1)
                            .expect("clock pattern always has a start");
                        if let Some(start) = timestamp(&s[start..end]) {
                            let end = clock_locations
                                .get(2)
                                .and_then(|(start, end)| timestamp(&s[start..end]));
                            work.clocked_in |= clock_locations.get(2).is_none();
                            work.last_work = work.last_work.max(Some(end.unwrap_or(start)));
                        }
                    } else if name == "LOGBOOK"
                        && work_event(s)
                        && let Some(t) = last_stamp(s).and_then(timestamp)
                    {
                        work.last_work = work.last_work.max(Some(t));
                    }
                }
            }
        }
    }
    Ok(work)
}
/// Meta LOGBOOK lifecycle transitions to STARTED, DONE or CANCELLED.
fn lifecycle_events(doc: &OrgDocument) -> Result<Vec<(NaiveDateTime, String)>> {
    let mut events = Vec::new();
    for h in &doc.headings {
        if !["meta", "COMMENT meta"].contains(&doc.title(h)) {
            continue;
        }
        if let Some(r) = doc.drawer(h, "LOGBOOK")? {
            for i in r.start + 1..r.end - 1 {
                let s = doc.line(i).trim();
                if let Some(event) = lifecycle_event(s) {
                    events.push(event);
                }
            }
        }
    }
    events.sort();
    Ok(events)
}
/// The latest transition to DONE or CANCELLED, if any was recorded.
pub fn card_closed_time(doc: &OrgDocument) -> Result<Option<NaiveDateTime>> {
    Ok(lifecycle_events(doc)?
        .into_iter()
        .filter(|(_, state)| state == "DONE" || state == "CANCELLED")
        .map(|(t, _)| t)
        .max())
}
pub fn card_start_time(doc: &OrgDocument) -> Result<Option<NaiveDateTime>> {
    let events = lifecycle_events(doc)?;
    let mut start = None;
    let mut closed = false;
    for (t, state) in events {
        if state == "DONE" || state == "CANCELLED" {
            closed = true;
        } else if start.is_none() || closed {
            start = Some(t);
            closed = false;
        }
    }
    Ok(start)
}

fn lifecycle_event(line: &str) -> Option<(NaiveDateTime, String)> {
    line.strip_prefix("- Card state ")?;
    let (_, tail) = line.split_once(" → ")?;
    let state = tail.split_whitespace().next()?;
    if !["STARTED", "DONE", "CANCELLED"].contains(&state) {
        return None;
    }
    Some((timestamp(first_stamp(tail)?)?, state.to_owned()))
}
pub fn inactivity_age(last: Option<NaiveDateTime>, now: NaiveDateTime) -> String {
    let Some(t) = last else {
        return "unknown".into();
    };
    let m = (now - t).num_minutes().max(0);
    format!("{}d {}h {}m", m / 1440, m % 1440 / 60, m % 60)
}
