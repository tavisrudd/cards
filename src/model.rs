//! Command-scoped immutable card snapshots.
use crate::{
    activity::{self, Activity},
    org::{Heading, OrgDocument},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct CardId(pub u64);
impl fmt::Display for CardId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "C{}", self.0)
    }
}
impl FromStr for CardId {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let v = s
            .strip_prefix('C')
            .or_else(|| s.strip_prefix('c'))
            .unwrap_or(s);
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
            bail!("invalid card ID: {s}");
        }
        Ok(Self(v.parse()?))
    }
}
impl Serialize for CardId {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}
impl<'de> Deserialize<'de> for CardId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Lifecycle {
    Todo,
    Next,
    Started,
    Waiting,
    Done,
    Cancelled,
}
impl Lifecycle {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Next => "next",
            Self::Started => "started",
            Self::Waiting => "waiting",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }
}
impl fmt::Display for Lifecycle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Todo => "TODO",
            Self::Next => "NEXT",
            Self::Started => "STARTED",
            Self::Waiting => "WAITING",
            Self::Done => "DONE",
            Self::Cancelled => "CANCELLED",
        })
    }
}
impl FromStr for Lifecycle {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_uppercase().as_str() {
            "TODO" => Ok(Self::Todo),
            "NEXT" => Ok(Self::Next),
            "STARTED" | "ACTIVE" => Ok(Self::Started),
            "WAITING" => Ok(Self::Waiting),
            "DONE" => Ok(Self::Done),
            "CANCELLED" => Ok(Self::Cancelled),
            _ => bail!("invalid card state: {s}"),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Priority {
    A,
    #[default]
    B,
    C,
}
impl fmt::Display for Priority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
        })
    }
}
impl FromStr for Priority {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "A" => Ok(Self::A),
            "B" => Ok(Self::B),
            "C" => Ok(Self::C),
            _ => bail!("CARD_PRIORITY must be A, B or C"),
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Card {
    pub id: CardId,
    pub org_id: String,
    pub todo: Lifecycle,
    pub title: String,
    pub summary: String,
    pub lane: String,
    pub mode: String,
    pub path: PathBuf,
    pub created: Option<String>,
    pub priority: Priority,
    pub deps: Vec<CardId>,
    pub groups: Vec<CardId>,
    pub waiting_reason: Option<String>,
    /// Org file tags from `#+filetags:`.
    pub tags: Vec<String>,
    #[serde(skip)]
    pub document: OrgDocument,
    pub activity: Activity,
    /// The latest recorded transition to DONE or CANCELLED.
    #[serde(skip)]
    pub closed: Option<chrono::NaiveDateTime>,
    /// Zero-based position in an explicitly active lane sequence.
    pub sequence_position: Option<usize>,
    pub selected: bool,
    pub selected_by: Vec<CardId>,
    pub unmet: Vec<CardId>,
    /// Each unmet prerequisite with its state, or "missing"/"unreadable".
    #[serde(skip)]
    pub unmet_labels: Vec<(CardId, String)>,
    /// Graph-property values that were read leniently; see `Graph` problems.
    #[serde(skip)]
    pub malformed: Vec<MalformedProperty>,
    /// Problem lines ("message; fix: command") attached for single-card
    /// views; empty unless a command fills them from the snapshot.
    #[serde(skip)]
    pub problems: Vec<String>,
    pub members: Vec<CardId>,
    pub ready: bool,
    pub blocked: bool,
    pub routing: Option<serde_json::Value>,
}
pub const PARKED_TAG: &str = "parked";
impl Card {
    /// Parked cards keep their TODO state; open ones are listed apart from
    /// eligible work and never offered as the next card.
    pub fn parked(&self) -> bool {
        matches!(
            self.todo,
            Lifecycle::Todo | Lifecycle::Next | Lifecycle::Waiting
        ) && self.tags.iter().any(|t| t == PARKED_TAG)
    }
}
/// A DEPENDS_ON or GROUPS value that is not a unique canonical ID list. The
/// card keeps the IDs that could be read; the graph reports this as a
/// problem until a deps/groups edit rewrites the property canonically.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MalformedProperty {
    pub key: &'static str,
    /// The stored value, verbatim.
    pub raw: String,
    /// Tokens that are not card IDs at all (or C0); they are ignored.
    pub invalid: Vec<String>,
    /// IDs that were read but spelled non-canonically or repeated.
    pub respelled: Vec<CardId>,
}

/// Read an ID-list property leniently: every token that names a card (in any
/// spelling `CardId` accepts) counts once, junk is ignored, and anything
/// other than a unique canonical list is returned as `MalformedProperty`.
pub fn reference_tokens(s: &str, key: &'static str) -> (Vec<CardId>, Option<MalformedProperty>) {
    let mut out = Vec::new();
    let mut invalid = Vec::new();
    let mut respelled = Vec::new();
    let mut seen = HashSet::new();
    for word in s.split_whitespace() {
        match word.parse::<CardId>() {
            Ok(cid) if cid.0 != 0 => {
                let first = seen.insert(cid);
                if (!first || word != cid.to_string()) && !respelled.contains(&cid) {
                    respelled.push(cid);
                }
                if first {
                    out.push(cid);
                }
            }
            _ => {
                if !invalid.iter().any(|w| w == word) {
                    invalid.push(word.to_owned());
                }
            }
        }
    }
    let malformed = (!invalid.is_empty() || !respelled.is_empty()).then(|| MalformedProperty {
        key,
        raw: s.trim().to_owned(),
        invalid,
        respelled,
    });
    (out, malformed)
}
pub fn meta_properties(doc: &OrgDocument) -> Result<BTreeMap<String, String>> {
    let h = doc
        .headings
        .iter()
        .find(|h| h.level == 1 && doc.name(h) == "meta")
        .ok_or_else(|| anyhow::anyhow!("missing * COMMENT meta or * meta"))?;
    if doc.drawer(h, "PROPERTIES")?.is_none() {
        bail!("metadata heading has no properties");
    }
    doc.properties(h)
}
/// Parse one card strictly. Every error names the card file.
pub fn parse_card(path: &Path, text: String) -> Result<Card> {
    parse_card_lenient(path, text)
        .and_then(|(card, unstamped)| reject_unstamped(card, &unstamped))
        .with_context(|| path.display().to_string())
}

fn reject_unstamped(card: Card, unstamped: &[String]) -> Result<Card> {
    if let Some(title) = unstamped.first() {
        bail!("heading lacks ID or ADDED: {title}; run c stamp");
    }
    Ok(card)
}

/// Parse a card without requiring every heading to carry ID and ADDED.
/// Returns the titles of unstamped headings so a tolerant snapshot can
/// report them. Errors do not name the path; callers must add it.
fn parse_card_lenient(path: &Path, text: String) -> Result<(Card, Vec<String>)> {
    let document = OrgDocument::parse(text)?;
    let unstamped = unstamped_headings(&document)?;
    let props = meta_properties(&document)?;
    let id: CardId = path
        .parent()
        .and_then(Path::file_name)
        .context("card directory missing")?
        .to_string_lossy()
        .parse()?;
    if props.get("CARD_ID") != Some(&id.to_string())
        || props.get("LANE").is_none_or(|v| v.is_empty())
    {
        bail!("bad card properties");
    }
    let identity = card_identity(&document, &props, id)?;
    let waiting_reason = if identity.todo == Lifecycle::Waiting {
        recorded_hold(&document, &identity.org_id)?
    } else {
        None
    };
    let activity = activity::activity(&document)?;
    let closed = if matches!(identity.todo, Lifecycle::Done | Lifecycle::Cancelled) {
        activity::card_closed_time(&document)?
    } else {
        None
    };
    let (deps, malformed_deps) = reference_tokens(
        props.get("DEPENDS_ON").map_or("", String::as_str),
        "DEPENDS_ON",
    );
    let (groups, malformed_groups) =
        reference_tokens(props.get("GROUPS").map_or("", String::as_str), "GROUPS");
    Ok((
        Card {
            id,
            org_id: identity.org_id,
            todo: identity.todo,
            title: identity.title,
            summary: context_summary(&document, &identity.context),
            lane: props["LANE"].clone(),
            mode: props.get("MODE").cloned().unwrap_or_default(),
            path: path.to_owned(),
            created: identity.created,
            priority: props
                .get("CARD_PRIORITY")
                .map_or(Ok(Priority::B), |v| v.parse())?,
            deps,
            groups,
            waiting_reason,
            tags: document
                .file_tags()?
                .into_iter()
                .flat_map(|(_, tags)| tags)
                .fold(Vec::new(), |mut all, tag| {
                    if !all.contains(&tag) {
                        all.push(tag);
                    }
                    all
                }),
            document,
            activity,
            closed,
            sequence_position: None,
            selected: false,
            selected_by: Vec::new(),
            unmet: Vec::new(),
            unmet_labels: Vec::new(),
            malformed: malformed_deps.into_iter().chain(malformed_groups).collect(),
            problems: Vec::new(),
            members: Vec::new(),
            ready: false,
            blocked: false,
            routing: None,
        },
        unstamped,
    ))
}

fn unstamped_headings(document: &OrgDocument) -> Result<Vec<String>> {
    if document.headings.is_empty() {
        bail!("no Org headings");
    }
    let mut unstamped = Vec::new();
    for h in &document.headings {
        let p = document.properties(h)?;
        if p.get("ID").is_none_or(|v| v.is_empty()) || p.get("ADDED").is_none_or(|v| v.is_empty()) {
            unstamped.push(document.title(h).to_owned());
        }
    }
    Ok(unstamped)
}

struct CardIdentity {
    todo: Lifecycle,
    title: String,
    org_id: String,
    created: Option<String>,
    context: Heading,
}

fn card_identity(
    document: &OrgDocument,
    props: &BTreeMap<String, String>,
    id: CardId,
) -> Result<CardIdentity> {
    let (todo, title, org_id, created, context) = if let Some(state) = props.get("TODO_STATE") {
        if !["TODO", "NEXT", "STARTED", "WAITING", "DONE", "CANCELLED"].contains(&state.as_str()) {
            bail!("bad card TODO_STATE");
        }
        let title = document
            .lines
            .iter()
            .map(|r| &document.text[r.clone()])
            .find_map(|l| {
                l.trim()
                    .split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("#+title"))
                    .map(|(_, v)| v.trim().to_owned())
            })
            .context("card needs a title")?;
        let title = strip_card_title(&title, id);
        let context = document
            .headings
            .iter()
            .find(|h| h.level == 1 && !h.commented && document.name(h) == "Context")
            .context("card needs Context")?
            .clone();
        (
            state.parse()?,
            title,
            props.get("ID").context("metadata needs ID")?.clone(),
            props.get("ADDED").cloned(),
            context,
        )
    } else {
        let mut found = None;
        for h in &document.headings {
            if h.level != 1 {
                continue;
            }
            let title = document.title(h);
            let words: Vec<_> = title.splitn(4, ' ').collect();
            if words.len() == 4
                && words[1] == id.to_string()
                && ["—", "-"].contains(&words[2])
                && let Ok(state) = words[0].parse::<Lifecycle>()
            {
                let p = document.properties(h)?;
                found = Some((
                    state,
                    words[3].to_owned(),
                    p.get("ID").context("missing heading ID")?.clone(),
                    p.get("ADDED").cloned(),
                    h.clone(),
                ));
                break;
            }
        }
        found.context("bad card heading")?
    };
    Ok(CardIdentity {
        todo,
        title,
        org_id,
        created,
        context,
    })
}

fn strip_card_title(title: &str, id: CardId) -> String {
    let prefix = id.to_string();
    let Some(rest) = title.strip_prefix(&prefix) else {
        return title.into();
    };
    let rest = rest.trim_start();
    match rest.strip_prefix('—').or_else(|| rest.strip_prefix('-')) {
        Some(rest) => rest.trim_start().into(),
        None => title.into(),
    }
}

fn context_summary(document: &OrgDocument, context: &Heading) -> String {
    let mut summary = String::new();
    let mut drawer = false;
    for i in context.start + 1..context.end {
        let s = document.line(i).trim();
        if s.starts_with(':') && s.ends_with(':') {
            drawer = !s.eq_ignore_ascii_case(":END:");
            continue;
        }
        if !drawer && !s.is_empty() {
            if !summary.is_empty() {
                summary.push(' ');
            }
            summary.push_str(s);
        }
    }
    summary
}

fn recorded_hold(document: &OrgDocument, org_id: &str) -> Result<Option<String>> {
    let mut waiting_reason = None;
    let h = document.find(org_id)?;
    if let Some(r) = document.drawer(&h, "LOGBOOK")? {
        let mut waiting = false;
        for i in r.start + 1..r.end - 1 {
            let s = document.line(i).trim_end();
            if s.starts_with("- ") {
                waiting = s.starts_with("- Card state ") && s.contains(" → WAITING ");
                if waiting {
                    waiting_reason = None;
                }
            } else if waiting && let Some(note) = s.trim().strip_prefix("Note: ") {
                waiting_reason = Some(note.into());
            }
        }
    }
    Ok(waiting_reason)
}
/// Load one card strictly, including report activity. Every error names the
/// card file.
pub fn load_card(path: &Path) -> Result<Card> {
    read_card(path)
        .and_then(|(card, unstamped)| reject_unstamped(card, &unstamped))
        .with_context(|| path.display().to_string())
}

/// Load one card for a tolerant snapshot: unstamped headings are returned
/// rather than rejected. Errors do not name the card path; the caller records
/// it beside the message.
pub fn read_card(path: &Path) -> Result<(Card, Vec<String>)> {
    let (mut card, unstamped) = parse_card_lenient(path, std::fs::read_to_string(path)?)?;
    let mut reports: Vec<_> = std::fs::read_dir(path.parent().context("missing card directory")?)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with("report--") && n.ends_with(".org")
        })
        .collect();
    reports.sort_by_key(|e| e.file_name());
    for e in reports {
        let report = e.path();
        let document = std::fs::read_to_string(&report)
            .map_err(anyhow::Error::from)
            .and_then(OrgDocument::parse)
            .and_then(|document| activity::activity(&document))
            .with_context(|| format!("report {}", report.display()))?;
        card.activity.merge(document);
    }
    Ok((card, unstamped))
}
pub fn expand_card_ids(values: &[String]) -> Result<Vec<CardId>> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for value in values {
        if let Some((a, b)) = value.split_once('-') {
            let a: CardId = a.parse()?;
            let b: CardId = b.parse()?;
            if b < a {
                bail!("descending card range: {value}");
            }
            for i in a.0..=b.0 {
                if seen.insert(CardId(i)) {
                    result.push(CardId(i));
                }
            }
        } else {
            let cid = value.parse()?;
            if seen.insert(cid) {
                result.push(cid);
            }
        }
    }
    Ok(result)
}

/// Compress a card set into stable receipt ranges such as `C1-3,C5`.
pub fn compact_card_ids(ids: &[CardId]) -> String {
    let numbers: std::collections::BTreeSet<_> = ids.iter().map(|id| id.0).collect();
    let mut ranges = Vec::<(u64, u64)>::new();
    for number in numbers {
        if let Some((_, last)) = ranges.last_mut()
            && last.checked_add(1) == Some(number)
        {
            *last = number;
        } else {
            ranges.push((number, number));
        }
    }
    ranges
        .into_iter()
        .map(|(first, last)| {
            if first == last {
                format!("C{first}")
            } else {
                format!("C{first}-{last}")
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}
