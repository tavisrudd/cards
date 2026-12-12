//! Lane overviews capture inputs before rendering a stable, non-overlapping view.
use crate::{
    activity, coordination,
    model::{Card, CardId, Lifecycle},
    packet,
    project::{Project, resolve},
    scheduling::{self, Graph},
};
use anyhow::{Context, Result, bail};
use chrono::{Local, NaiveDateTime};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewKind {
    List,
    Status,
    Stale,
    Lanes,
}
#[derive(Clone, Debug)]
pub struct OverviewOptions {
    pub kind: OverviewKind,
    pub lane: Option<String>,
    pub state: String,
    pub limit: Option<usize>,
    pub pretty: bool,
    /// Rendered for the interactive pere TUI rather than a static view.
    pub tui: bool,
    pub now: Option<NaiveDateTime>,
}
impl Default for OverviewOptions {
    fn default() -> Self {
        Self {
            kind: OverviewKind::Status,
            lane: None,
            state: "all".into(),
            limit: None,
            pretty: false,
            tui: false,
            now: None,
        }
    }
}
impl OverviewOptions {
    fn limit(&self) -> usize {
        self.limit.unwrap_or(match self.kind {
            OverviewKind::Status => 5,
            OverviewKind::List if self.pretty => 2000,
            _ => 20,
        })
    }
    fn now(&self) -> NaiveDateTime {
        self.now.unwrap_or_else(|| Local::now().naive_local())
    }
}

#[derive(Clone, Debug)]
struct Section {
    label: &'static str,
    cards: Vec<CardId>,
}
#[derive(Clone, Debug, Default)]
struct Sequence {
    lines: Vec<String>,
    entries: Vec<(usize, CardId)>,
}
struct LaneSnapshot {
    name: String,
    path: PathBuf,
    active_sequence: bool,
    sequence: Sequence,
    sequence_exists: bool,
    pending: HashSet<CardId>,
}

pub fn lane_names(project: &Project) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(&project.notes)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir()
            && path.join("index.org").is_file()
            && path.join("active").is_dir()
            && path.join("next").is_dir()
        {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    let lead = if names.iter().any(|n| n == "main") {
        Some("main".to_owned())
    } else {
        project_name(project)?
    };
    if let Some(lead) = lead
        && let Some(at) = names.iter().position(|n| *n == lead)
    {
        let name = names.remove(at);
        names.insert(0, name);
    }
    Ok(names)
}

/// The project's name for lane ordering: the primary checkout's directory,
/// so a linked worktree still names its repository.
fn project_name(project: &Project) -> Result<Option<String>> {
    let dir = project
        .code_repo()?
        .map_or(project.root.as_path(), |repo| repo.primary.as_path());
    Ok(dir.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// Filesystem, Git and graph discovery finish before any row formatting.
/// Snapshot problems follow the views so one bad card never hides the rest.
/// Preferred paragraph width for TUI list views; pere caps fill-column at
/// its viewport. A Local Variables block belongs near the end of the file;
/// a trailing COMMENT heading keeps it hidden.
pub const LIST_FILL_COLUMN: usize = 120;

pub fn render(project: &Project, graph: &Graph, options: &OverviewOptions) -> Result<String> {
    let views = render_views(project, graph, options)?;
    let problems = render_problems(graph, options);
    let text = match (views.is_empty(), problems.is_empty()) {
        (_, true) => views,
        (true, false) => problems,
        (false, false) => format!("{views}\n\n{problems}"),
    };
    Ok(if options.kind == OverviewKind::List && options.tui {
        let separator = if text.ends_with('\n') { "" } else { "\n" };
        format!(
            "{text}{separator}* COMMENT local variables\n# Local Variables:\n# fill-column: {LIST_FILL_COLUMN}\n# End:\n"
        )
    } else {
        text
    })
}

/// Problems visible in this view: those of the selected lane, plus cards
/// whose lane is unknown because they could not be read.
fn render_problems(graph: &Graph, options: &OverviewOptions) -> String {
    let problems: Vec<_> = graph
        .problems
        .iter()
        .filter(|p| {
            options
                .lane
                .as_ref()
                .is_none_or(|lane| p.lane.as_ref().is_none_or(|l| l == lane))
        })
        .collect();
    if problems.is_empty() {
        return String::new();
    }
    let mut rows = vec![format!("* Problems :: {}", problems.len())];
    for problem in problems {
        let path = if options.pretty {
            format!(
                "[[file:{}][{}]]",
                problem.path.display(),
                problem.path.display()
            )
        } else {
            problem.path.display().to_string()
        };
        rows.push(format!("- {} :: {}", problem.card, problem.message));
        rows.push(format!("  - Path :: {path}"));
        rows.push(format!("  - Fix :: {}", problem.fix));
    }
    rows.join("\n")
}

fn render_views(project: &Project, graph: &Graph, options: &OverviewOptions) -> Result<String> {
    let now = options.now();
    if options.kind == OverviewKind::Status
        && let Some(owner) = coordination::ownership(project)?
    {
        return render_owned(project, graph, options, &owner, now);
    }
    // Without --lane every lane renders under its own heading.
    let mut names = if let Some(name) = &options.lane {
        vec![name.clone()]
    } else {
        lane_names(project)?
    };
    let mut lanes = Vec::with_capacity(names.len());
    for name in names.drain(..) {
        let path = project.notes.join(&name);
        if !path.join("index.org").is_file() {
            bail!("no lane entry: {}", path.join("index.org").display());
        }
        scheduling::ensure_lane(&path)?;
        let active_sequence = scheduling::active_sequence(&path)?;
        let mut sequence = capture_sequence(&path.join("sequence.org"), active_sequence)?;
        drop_parked(&mut sequence, graph);
        prepare_sequence_links(
            &mut sequence,
            &path.join("sequence.org"),
            graph,
            options.pretty,
        )?;
        let pending = capture_pending(&path)?;
        let sequence_exists = path.join("sequence.org").is_file();
        lanes.push(LaneSnapshot {
            name,
            path,
            active_sequence,
            sequence,
            sequence_exists,
            pending,
        });
    }
    if options.kind == OverviewKind::Stale {
        return render_stale(graph, &lanes, options, now);
    }
    let routes = coordination::routes(project, &graph.cards)?;
    let mut output = Vec::with_capacity(lanes.len() + 1);
    for lane in &lanes {
        output.push(render_lane(project, graph, lane, &routes, options, now)?);
    }
    if options.kind == OverviewKind::Status {
        let visible = routes.iter().filter(|(_, item)| {
            options
                .lane
                .as_ref()
                .is_none_or(|lane| item["lane"].as_str() == Some(lane))
        });
        let branch = render_branch_work(project, visible)?;
        if !branch.is_empty() {
            output.push(branch);
        }
    }
    Ok(output.join("\n\n"))
}

/// Render an overview from a fresh card snapshot, as its command would now.
/// Live provider views re-run this on every read.
pub fn render_current(project: &Project, options: &OverviewOptions) -> Result<String> {
    if options.kind == OverviewKind::Status
        && let Some(text) = render_focused(project, options)?
    {
        return Ok(text);
    }
    render(project, &scheduling::snapshot(project)?, options)
}

/// A task checkout whose assignment is completed, integrated or released
/// sees only its return-to-primary route, never the branch-local queue.
pub fn render_focused(project: &Project, options: &OverviewOptions) -> Result<Option<String>> {
    let Some(owner) = coordination::ownership(project)? else {
        return Ok(None);
    };
    if owner["phase"] == "assigned" {
        return Ok(None);
    }
    Ok(Some(render_owned(
        project,
        &Graph::default(),
        options,
        &owner,
        options.now(),
    )?))
}

pub fn stale_count(graph: &Graph, lane: Option<&str>, now: NaiveDateTime) -> usize {
    graph
        .cards
        .iter()
        .filter(|card| {
            lane.is_none_or(|lane| card.lane == lane)
                && card.todo == Lifecycle::Started
                && !card.activity.active(now)
        })
        .count()
}

fn lane_sections(graph: &Graph, lane: &LaneSnapshot, now: NaiveDateTime) -> Vec<Section> {
    let cards: Vec<_> = graph.cards.iter().filter(|c| c.lane == lane.name).collect();
    let active = |c: &&&Card| c.todo == Lifecycle::Started && c.activity.active(now);
    let parked: HashSet<CardId> = cards.iter().filter(|c| c.parked()).map(|c| c.id).collect();
    let mut sections = vec![Section {
        label: "active",
        cards: cards.iter().filter(active).map(|c| c.id).collect(),
    }];
    for label in ["selected", "ready", "blocked"] {
        let members = cards
            .iter()
            .filter(|c| {
                !parked.contains(&c.id)
                    && match label {
                        "selected" => c.selected,
                        "ready" => c.ready,
                        _ => c.blocked,
                    }
            })
            .map(|c| c.id)
            .collect();
        sections.push(Section {
            label,
            cards: members,
        });
    }
    for (label, state) in [
        ("next", Lifecycle::Next),
        ("started", Lifecycle::Started),
        ("stale", Lifecycle::Started),
        ("waiting", Lifecycle::Waiting),
        ("todo", Lifecycle::Todo),
        ("parked", Lifecycle::Todo),
        ("done", Lifecycle::Done),
        ("cancelled", Lifecycle::Cancelled),
    ] {
        let members = cards
            .iter()
            .filter(|c| {
                if label == "parked" {
                    return c.parked();
                }
                c.todo == state
                    && !(parked.contains(&c.id) && matches!(label, "next" | "waiting" | "todo"))
                    && (label != "stale" || !c.activity.active(now))
                    && (!matches!(label, "next" | "todo") || lane.pending.contains(&c.id))
            })
            .map(|c| c.id)
            .collect();
        sections.push(Section {
            label,
            cards: members,
        });
    }
    for section in &mut sections {
        if matches!(section.label, "done" | "cancelled") {
            // Closed work reads by recency: newest closeout first, then
            // cards without a recorded closeout by CID.
            section.cards.sort_by_key(|id| {
                let c = &graph.cards[graph.index[id]];
                (c.closed.is_none(), std::cmp::Reverse(c.closed), c.id)
            });
            continue;
        }
        section.cards.sort_by_key(|id| {
            let c = &graph.cards[graph.index[id]];
            let position = c.sequence_position.or_else(|| {
                c.selected_by
                    .iter()
                    .filter_map(|group| {
                        let group = &graph.cards[graph.index[group]];
                        (group.lane == lane.name)
                            .then_some(group.sequence_position)
                            .flatten()
                    })
                    .min()
            });
            (position.unwrap_or(usize::MAX), c.priority, c.id)
        });
    }
    sections
}

fn consolidate(sections: Vec<Section>) -> Vec<Section> {
    let pending = sections
        .iter()
        .find(|s| s.label == "selected")
        .or_else(|| sections.iter().find(|s| s.label == "next"));
    let started: HashSet<_> = sections
        .iter()
        .find(|s| s.label == "started")
        .map(|s| s.cards.iter().copied().collect())
        .unwrap_or_default();
    let pending: Vec<_> = pending
        .map(|s| {
            s.cards
                .iter()
                .copied()
                .filter(|id| !started.contains(id))
                .collect()
        })
        .unwrap_or_default();
    let pending_ids: HashSet<_> = pending.iter().copied().collect();
    sections
        .into_iter()
        .filter(|s| {
            !matches!(
                s.label,
                "selected" | "ready" | "blocked" | "active" | "stale"
            )
        })
        .map(|mut section| {
            if section.label == "next" {
                section.cards = pending.clone();
            } else {
                section.cards.retain(|id| !pending_ids.contains(id));
            }
            section
        })
        .collect()
}

fn render_lane(
    project: &Project,
    graph: &Graph,
    lane: &LaneSnapshot,
    routes: &BTreeMap<String, Value>,
    options: &OverviewOptions,
    now: NaiveDateTime,
) -> Result<String> {
    let sections = select_sections(graph, lane, options, now)?;
    let ids: HashMap<_, _> = sections
        .iter()
        .filter(|s| !s.cards.is_empty())
        .map(|s| {
            (
                s.label,
                section_id(
                    project,
                    &lane.name,
                    if options.kind == OverviewKind::List {
                        "list"
                    } else {
                        "status"
                    },
                    s.label,
                ),
            )
        })
        .collect();
    let sequenced_id = section_id(
        project,
        &lane.name,
        if options.kind == OverviewKind::List {
            "list"
        } else {
            "status"
        },
        "sequenced",
    );
    let selected: HashSet<_> = if options.state == "sequenced" {
        lane.sequence.entries.iter().map(|(_, id)| *id).collect()
    } else {
        sections
            .iter()
            .flat_map(|s| s.cards.iter().copied())
            .collect()
    };
    let counts = lane_counts(lane, &sections, &ids, &sequenced_id, options);
    let mut rows = vec![format!(
        "* {} ::{}{}",
        lane.name,
        if options.kind == OverviewKind::List {
            format!(" cards:{}", selected.len())
        } else {
            String::new()
        },
        if counts.is_empty() {
            String::new()
        } else {
            format!(" {}", counts.join(" "))
        }
    )];
    if options.kind == OverviewKind::Lanes {
        return Ok(rows.join("\n"));
    }
    for section in sections
        .iter()
        .filter(|s| matches!(s.label, "started" | "active"))
    {
        render_section(
            &mut rows,
            graph,
            section,
            options,
            routes,
            SectionStyle {
                id: ids.get(section.label).map(String::as_str),
                level: 2,
            },
            now,
        )?;
    }
    render_lane_context(&mut rows, lane, graph, options, &sequenced_id)?;
    for section in sections
        .iter()
        .filter(|s| !matches!(s.label, "started" | "active"))
    {
        render_section(
            &mut rows,
            graph,
            section,
            options,
            routes,
            SectionStyle {
                id: ids.get(section.label).map(String::as_str),
                level: 2,
            },
            now,
        )?;
    }
    if options.kind == OverviewKind::List {
        let branch = render_branch_work(
            project,
            routes.iter().filter(|(cid, item)| {
                item["lane"] == lane.name
                    && (options.state == "all"
                        || cid.parse::<CardId>().is_ok_and(|id| selected.contains(&id)))
            }),
        )?;
        if !branch.is_empty() {
            rows.push(branch);
        }
    }
    Ok(rows.join("\n"))
}

struct SectionStyle<'a> {
    id: Option<&'a str>,
    level: usize,
}

fn render_section(
    rows: &mut Vec<String>,
    graph: &Graph,
    section: &Section,
    options: &OverviewOptions,
    routes: &BTreeMap<String, Value>,
    style: SectionStyle<'_>,
    now: NaiveDateTime,
) -> Result<()> {
    let SectionStyle { id, level } = style;
    if section.cards.is_empty() {
        return Ok(());
    }
    rows.push(format!(
        "{} {} {}",
        "*".repeat(level),
        section.label,
        section.cards.len()
    ));
    if options.pretty
        && let Some(id) = id
    {
        push_id(rows, id);
    }
    if section.label == "started" {
        for (label, active) in [("active", true), ("stale", false)] {
            let child = Section {
                label,
                cards: section
                    .cards
                    .iter()
                    .copied()
                    .filter(|id| graph.cards[graph.index[id]].activity.active(now) == active)
                    .collect(),
            };
            let child_id = id.map(|id| {
                format!(
                    "org:{}",
                    uuid::Uuid::new_v5(
                        &uuid::Uuid::NAMESPACE_URL,
                        format!("{id}/{label}").as_bytes()
                    )
                )
            });
            render_section(
                rows,
                graph,
                &child,
                options,
                routes,
                SectionStyle {
                    id: child_id.as_deref(),
                    level: level + 1,
                },
                now,
            )?;
        }
        return Ok(());
    }
    let shown = &section.cards[..section.cards.len().min(options.limit())];
    let shown_ids: HashSet<_> = shown.iter().copied().collect();
    let parents: HashMap<_, _> = shown
        .iter()
        .map(|id| {
            let parent = if matches!(section.label, "next" | "active" | "stale")
                && graph.cards[graph.index[id]].sequence_position.is_none()
            {
                graph.cards[graph.index[id]]
                    .selected_by
                    .iter()
                    .copied()
                    .filter(|p| shown_ids.contains(p))
                    .min_by_key(|p| {
                        (
                            graph.cards[graph.index[p]]
                                .sequence_position
                                .unwrap_or(usize::MAX),
                            *p,
                        )
                    })
            } else {
                None
            };
            (*id, parent)
        })
        .collect();
    for root in shown.iter().filter(|id| parents[id].is_none()) {
        render_card_row(rows, graph, *root, None, options, routes)?;
        for child in shown.iter().filter(|id| parents[id] == Some(*root)) {
            render_card_row(rows, graph, *child, Some(*root), options, routes)?;
        }
    }
    if section.cards.len() > options.limit() {
        rows.push(format!(
            "- ... ({} more; increase --limit)",
            section.cards.len() - options.limit()
        ));
    }
    Ok(())
}

fn render_card_row(
    rows: &mut Vec<String>,
    graph: &Graph,
    id: CardId,
    parent: Option<CardId>,
    options: &OverviewOptions,
    routes: &BTreeMap<String, Value>,
) -> Result<()> {
    let card = graph.get(id)?;
    let indent = if parent.is_some() { "  " } else { "" };
    let mut summary = graph.row_summary(id, parent, options.pretty)?;
    if graph.card_problems(id).next().is_some() {
        summary.push_str(" [problem: see Problems]");
    }
    rows.push(format!(
        "{indent}- {} {}{summary}",
        card_label(card, options.pretty),
        card.title
    ));
    if let Some(route) = routes.get(&id.to_string()) {
        let path = route["worktree"].as_str().context("route worktree")?;
        let target = if options.pretty {
            format!("[[file:{path}][{path}]]")
        } else {
            path.to_owned()
        };
        let pending = if route["awaiting_integration"] == true {
            " (awaiting integration)"
        } else {
            ""
        };
        let metrics = if route["branch_metrics"].is_object() {
            format!(
                " ({})",
                coordination::branch_summary(&route["branch_metrics"])
            )
        } else {
            String::new()
        };
        rows.push(format!(
            "{indent}  - Worktree :: {}{metrics} at {target}{pending}",
            route["branch"].as_str().unwrap_or("")
        ));
    }
    Ok(())
}

fn card_label(card: &Card, pretty: bool) -> String {
    if pretty {
        format!("[[file:{}][{}]]", card.path.display(), card.id)
    } else {
        card.id.to_string()
    }
}
fn push_id(rows: &mut Vec<String>, id: &str) {
    rows.extend([":PROPERTIES:".into(), format!(":ID: {id}"), ":END:".into()]);
}
const URI_COMPONENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
fn section_id(project: &Project, lane: &str, view: &str, label: &str) -> String {
    let uri = format!(
        "file://{}",
        project
            .notes
            .to_string_lossy()
            .split('/')
            .map(|p| percent_encoding::utf8_percent_encode(p, URI_COMPONENT).to_string())
            .collect::<Vec<_>>()
            .join("/")
    );
    format!(
        "org:{}",
        uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_URL,
            format!("{uri}/{lane}/{view}/{label}").as_bytes()
        )
    )
}

fn render_branch_work<'a>(
    project: &Project,
    routes: impl Iterator<Item = (&'a String, &'a Value)>,
) -> Result<String> {
    let mut rows = Vec::new();
    for (cid, item) in routes {
        rows.push(format!("- {cid}"));
        rows.extend(coordination::route_lines(project, item)?);
    }
    if rows.is_empty() {
        return Ok(String::new());
    }
    rows.insert(0, "** Branch work".into());
    Ok(rows.join("\n"))
}

fn sequence_header(lane: &LaneSnapshot) -> String {
    let link = format!(
        "[[file:{}][sequence.org]]",
        lane.path.join("sequence.org").display()
    );
    if !lane.active_sequence {
        format!("** Context :: {link} (authored context)")
    } else {
        format!("** sequenced {} :: {link}", lane.sequence.entries.len())
    }
}
fn card_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bC[0-9]+\b").expect("constant card regex"))
}
fn capture_sequence(path: &Path, strict: bool) -> Result<Sequence> {
    if !path.is_file() {
        return Ok(Sequence::default());
    }
    let text = fs::read_to_string(path)?;
    let mut lines = Vec::new();
    let mut hidden = None;
    for section in packet::sections(&text, false)? {
        if hidden.is_some_and(|level| section.level > level) {
            continue;
        }
        hidden = if section.hidden {
            Some(section.level)
        } else {
            None
        };
        if hidden.is_some() {
            continue;
        }
        if !section.title.is_empty() {
            lines.push(format!("{} {}", "*".repeat(section.level), section.title));
        }
        lines.extend(section.body);
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let mut block = None;
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for (row, line) in lines.iter().enumerate() {
        if let Some(kind) = &block {
            if line.trim().eq_ignore_ascii_case(&format!("#+end_{kind}")) {
                block = None;
            }
            continue;
        }
        if let Some(kind) = begin_block(line) {
            block = Some(kind);
            continue;
        }
        if line.starts_with("- ")
            && let Some(found) = card_regex().find(line)
        {
            let id = found.as_str().parse()?;
            if strict && !seen.insert(id) {
                bail!(
                    "duplicate C ID in sequence: {}; keep one sequence entry per card",
                    path.display()
                )
            }
            entries.push((row, id));
        }
    }
    Ok(Sequence { lines, entries })
}
fn begin_block(line: &str) -> Option<String> {
    line.trim()
        .to_ascii_lowercase()
        .strip_prefix("#+begin_")
        .and_then(|s| s.split_whitespace().next())
        .map(str::to_owned)
}
fn render_sequence(
    lane: &LaneSnapshot,
    graph: &Graph,
    pretty: bool,
    limit: Option<usize>,
) -> Result<Vec<String>> {
    let sequence = &lane.sequence;
    if sequence.entries.is_empty()
        && !sequence
            .lines
            .iter()
            .any(|l| !l.trim().is_empty() && !l.starts_with('*'))
    {
        return Ok(Vec::new());
    }
    let shown = sequence.entries.len().min(limit.unwrap_or(usize::MAX));
    let mut cutoff = sequence
        .entries
        .get(shown)
        .map(|x| x.0)
        .unwrap_or(sequence.lines.len());
    if shown > 0 && shown < sequence.entries.len() {
        let last = sequence.entries[shown - 1].0;
        let parent = sequence.lines[..last]
            .iter()
            .enumerate()
            .rev()
            .find_map(|(_, line)| heading_level(line));
        if let Some(level) = parent
            && let Some(next) = sequence
                .lines
                .iter()
                .enumerate()
                .skip(last + 1)
                .take_while(|(i, _)| *i < cutoff)
                .find(|(_, line)| heading_level(line).is_some_and(|n| n <= level))
        {
            cutoff = next.0;
        }
    }
    let rows_by_index: HashMap<_, _> = sequence.entries[..shown]
        .iter()
        .enumerate()
        .map(|(pos, (row, id))| (*row, (pos + 1, *id)))
        .collect();
    let mut rows = vec![sequence_header(lane)];
    let mut block = None;
    let mut continuation = 0;
    for (index, source) in sequence.lines[..cutoff].iter().enumerate() {
        if let Some(kind) = &block {
            rows.push(source.clone());
            if source.trim().eq_ignore_ascii_case(&format!("#+end_{kind}")) {
                block = None;
            }
            continue;
        }
        if let Some(kind) = begin_block(source) {
            block = Some(kind);
            rows.push(source.clone());
            continue;
        }
        let mut line = source.clone();
        if let Some((position, id)) = rows_by_index.get(&index) {
            let mut body = line.get(2..).unwrap_or("").to_owned();
            if pretty
                && body.starts_with(&id.to_string())
                && let Ok(card) = graph.get(*id)
            {
                body = card_label(card, true) + &body[id.to_string().len()..];
            }
            let marker = format!("{position}. ");
            continuation = marker.len() - 2;
            line = marker + &body;
        } else if heading_level(&line).is_some() {
            line = "**".to_owned() + &line;
            continuation = 0;
        } else if line.starts_with([' ', '\t']) && continuation > 0 {
            line = " ".repeat(continuation) + &line;
        } else if !line.is_empty() {
            continuation = 0;
        }
        rows.push(line);
    }
    if shown < sequence.entries.len() {
        while rows.last().is_some_and(|l| l.trim().is_empty()) {
            rows.pop();
        }
        rows.push("...".into());
    }
    Ok(rows)
}
fn heading_level(line: &str) -> Option<usize> {
    let n = line.bytes().take_while(|b| *b == b'*').count();
    (n > 0 && line.as_bytes().get(n) == Some(&b' ')).then_some(n)
}
fn sequence_links(
    line: &str,
    source: &Path,
    graph: &Graph,
    card: Option<CardId>,
) -> Result<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let regex = RE.get_or_init(|| {
        Regex::new(r"\[\[([^\]\n]+)\](?:\[([^\]\n]*)\])?\]").expect("constant link regex")
    });
    let mut out = String::new();
    let mut end = 0;
    for captures in regex.captures_iter(line) {
        let found = captures.get(0).unwrap();
        out.push_str(&line[end..found.start()]);
        let target = &captures[1];
        let label = captures.get(2).map(|m| m.as_str());
        let replacement = if let Some(card) = card.filter(|id| {
            label == Some(id.to_string().as_str())
                || card_regex()
                    .find(target)
                    .is_some_and(|m| m.as_str() == id.to_string())
        }) {
            if let Ok(data) = graph.get(card) {
                Some(format!(
                    "[[file:{}][{}]]",
                    data.path.display(),
                    label.unwrap_or(&card.to_string())
                ))
            } else {
                None
            }
        } else {
            None
        };
        if let Some(text) = replacement {
            out.push_str(&text)
        } else if let Some(file) = target.strip_prefix("file:") {
            let (path, jump) = file
                .split_once("::")
                .map(|(p, j)| (p, format!("::{j}")))
                .unwrap_or((file, String::new()));
            if path.is_empty() {
                out.push_str(found.as_str())
            } else {
                let absolute = resolve(
                    &source
                        .parent()
                        .context("sequence parent")?
                        .join(crate::project::expand_home(Path::new(path))),
                )?;
                out.push_str(&format!(
                    "[[file:{}{jump}]{}]",
                    absolute.display(),
                    label.map(|l| format!("[{l}]")).unwrap_or_default()
                ));
            }
        } else {
            out.push_str(found.as_str())
        }
        end = found.end();
    }
    out.push_str(&line[end..]);
    Ok(out)
}

fn render_stale(
    graph: &Graph,
    lanes: &[LaneSnapshot],
    options: &OverviewOptions,
    now: NaiveDateTime,
) -> Result<String> {
    let mut output = Vec::new();
    for lane in lanes {
        let mut cards: Vec<_> = graph
            .cards
            .iter()
            .filter(|c| {
                c.lane == lane.name && c.todo == Lifecycle::Started && !c.activity.active(now)
            })
            .collect();
        cards.sort_by_key(|c| (c.activity.last_work.is_none(), c.activity.last_work, c.id));
        let mut rows = vec![format!("* {} :: stale:{}", lane.name, cards.len())];
        for card in cards.iter().take(options.limit()) {
            let when = card
                .activity
                .last_work
                .map(|d| d.format("<%Y-%m-%d %a %H:%M>").to_string())
                .unwrap_or_else(|| "unknown".into());
            rows.push(format!(
                "- {} {}\n  - Last work :: {when}\n  - Created :: {}\n  - Inactive :: {}",
                card_label(card, options.pretty),
                card.title,
                activity::creation_date(card.created.as_deref()),
                activity::inactivity_age(card.activity.last_work, now)
            ));
        }
        if cards.len() > options.limit() {
            rows.push(format!(
                "** omitted\n- {} cards; increase --limit",
                cards.len() - options.limit()
            ));
        }
        output.push(rows.join("\n"));
    }
    Ok(output.join("\n\n"))
}

fn render_owned(
    project: &Project,
    graph: &Graph,
    options: &OverviewOptions,
    owner: &Value,
    now: NaiveDateTime,
) -> Result<String> {
    let cid: CardId = owner["card"].as_str().context("owned card")?.parse()?;
    let name = owner["lane"].as_str().context("owner lane")?;
    let primary = &project.code_repo()?.context("code Git")?.primary;
    if options.lane.as_ref().is_some_and(|l| l != name) {
        bail!(
            "{cid} belongs to {name}; return to {} for another lane",
            primary.display()
        )
    }
    let card = graph.get(cid).ok();
    if owner["phase"] != "assigned" || card.is_some_and(|c| c.todo.terminal()) {
        let label = if card.is_some_and(|c| c.todo == Lifecycle::Cancelled) {
            "cancelled"
        } else {
            "complete"
        };
        return Ok(format!(
            "* {name} :: {cid} {label}/{}\n- Return to primary :: {}; no next dispatch here",
            owner["phase"].as_str().unwrap_or(""),
            primary.display()
        ));
    }
    let card = card.with_context(|| {
        format!(
            "assigned card {cid} is missing; return to {}",
            primary.display()
        )
    })?;
    let label = if card.selected && card.todo != Lifecycle::Started {
        "next"
    } else {
        card.todo.label()
    };
    let section = Section {
        label,
        cards: vec![cid],
    };
    let id = section_id(project, name, "status", label);
    let mut route = owner.clone();
    route["branch_metrics"] = coordination::route_metrics(project, &cid.to_string(), owner, None)?;
    route["awaiting_integration"] = Value::Bool(false);
    let routes = BTreeMap::from([(cid.to_string(), route)]);
    let counts = if options.pretty {
        format!(" [[id:{id}][{label}:1]]")
    } else {
        String::new()
    };
    let mut rows = vec![format!("* {name} :: assigned:{cid}{counts}")];
    render_section(
        &mut rows,
        graph,
        &section,
        options,
        &routes,
        SectionStyle {
            id: Some(&id),
            level: 2,
        },
        now,
    )?;
    rows.push(render_branch_work(project, routes.iter())?);
    Ok(rows.join("\n"))
}

fn capture_pending(lane: &Path) -> Result<HashSet<CardId>> {
    let mut pending = HashSet::new();
    for entry in fs::read_dir(lane.join("next"))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !coordination::valid_cid(name) {
            continue;
        }
        let path = entry.path();
        let validation = (|| -> Result<()> {
            if !path.is_symlink() {
                bail!("status entry is not a symlink: {}", path.display());
            }
            let declared = path
                .parent()
                .context("status parent")?
                .join(fs::read_link(&path)?);
            let target = resolve(&declared)?;
            let expected = resolve(&lane.parent().context("lane parent")?.join(name))?;
            if target != expected {
                bail!(
                    "wrong status target: {}; expected {}",
                    path.display(),
                    expected.display()
                );
            }
            Ok(())
        })();
        if let Err(error) = validation {
            eprintln!("c: {}", crate::display::text(&format!("{error:#}")));
        }
        // Membership is keyed by CID; rendering always reads the canonical
        // graph card, never content through a malformed status entry.
        pending.insert(name.parse()?);
    }
    Ok(pending)
}

/// Parked cards are not eligible work: their rows and indented continuation
/// lines leave the sequence view and its count.
fn drop_parked(sequence: &mut Sequence, graph: &Graph) {
    let mut skip = HashSet::new();
    for (row, id) in &sequence.entries {
        if graph.get(*id).is_ok_and(Card::parked) {
            skip.insert(*row);
            let mut next = row + 1;
            while sequence
                .lines
                .get(next)
                .is_some_and(|l| l.starts_with([' ', '\t']))
            {
                skip.insert(next);
                next += 1;
            }
        }
    }
    if skip.is_empty() {
        return;
    }
    let mut remap = HashMap::new();
    let mut lines = Vec::new();
    for (index, line) in sequence.lines.drain(..).enumerate() {
        if !skip.contains(&index) {
            remap.insert(index, lines.len());
            lines.push(line);
        }
    }
    sequence.entries = sequence
        .entries
        .iter()
        .filter_map(|(row, id)| remap.get(row).map(|row| (*row, *id)))
        .collect();
    sequence.lines = lines;
}

/// Resolve authored links once during capture, never from the row-rendering loop.
fn prepare_sequence_links(
    sequence: &mut Sequence,
    source: &Path,
    graph: &Graph,
    pretty: bool,
) -> Result<()> {
    let cards: HashMap<_, _> = sequence.entries.iter().copied().collect();
    let mut block = None;
    for (index, line) in sequence.lines.iter_mut().enumerate() {
        if let Some(kind) = &block {
            if line.trim().eq_ignore_ascii_case(&format!("#+end_{kind}")) {
                block = None;
            }
            continue;
        }
        if let Some(kind) = begin_block(line) {
            block = Some(kind);
            continue;
        }
        *line = if pretty {
            sequence_links(line, source, graph, cards.get(&index).copied())?
        } else {
            packet::plain_links(line)
        };
    }
    Ok(())
}

fn select_sections(
    graph: &Graph,
    lane: &LaneSnapshot,
    options: &OverviewOptions,
    now: NaiveDateTime,
) -> Result<Vec<Section>> {
    let raw = lane_sections(graph, lane, now);
    let mut sections = if options.kind == OverviewKind::Lanes {
        // Counts omit the parked group while nothing is parked.
        raw.into_iter()
            .filter(|s| s.label != "parked" || !s.cards.is_empty())
            .collect()
    } else if options.kind == OverviewKind::List && options.state != "all" {
        if options.state == "sequenced" {
            if !lane.active_sequence {
                bail!(
                    "{}: sequence is authored context; use c sequence enable or --state selected/ready",
                    lane.name
                );
            }
            Vec::new()
        } else {
            vec![
                raw.into_iter()
                    .find(|s| s.label == options.state)
                    .with_context(|| format!("{}: unknown state {}", lane.name, options.state))?,
            ]
        }
    } else {
        consolidate(raw)
    };
    if options.kind == OverviewKind::Status {
        sections.retain(|s| !matches!(s.label, "done" | "cancelled"));
    }
    Ok(sections)
}
fn lane_counts(
    lane: &LaneSnapshot,
    sections: &[Section],
    ids: &HashMap<&str, String>,
    sequenced_id: &str,
    options: &OverviewOptions,
) -> Vec<String> {
    let mut counts = Vec::new();
    if options.kind != OverviewKind::List || options.pretty {
        for section in sections {
            if section.cards.is_empty() && options.kind != OverviewKind::Lanes {
                continue;
            }
            let text = format!("{}:{}", section.label, section.cards.len());
            counts.push(if options.pretty && options.kind != OverviewKind::Lanes {
                format!("[[id:{}][{text}]]", ids[section.label])
            } else {
                text
            });
        }
    }
    let show_sequence_count = lane.active_sequence
        && (options.kind == OverviewKind::Lanes || !lane.sequence.entries.is_empty())
        && (options.kind != OverviewKind::List || options.pretty);
    if show_sequence_count {
        let text = format!("sequenced:{}", lane.sequence.entries.len());
        counts.push(if options.pretty {
            format!("[[id:{sequenced_id}][{text}]]")
        } else {
            text
        });
    }
    counts
}
fn render_lane_context(
    rows: &mut Vec<String>,
    lane: &LaneSnapshot,
    graph: &Graph,
    options: &OverviewOptions,
    sequenced_id: &str,
) -> Result<()> {
    if options.kind == OverviewKind::Status && lane.sequence_exists {
        rows.push(sequence_header(lane));
        if options.pretty && lane.active_sequence {
            push_id(rows, sequenced_id);
        }
        let sequence = render_sequence(lane, graph, options.pretty, Some(options.limit()))?;
        rows.extend(sequence.into_iter().skip(1));
    } else if options.kind == OverviewKind::List {
        let sequence = render_sequence(lane, graph, options.pretty, None)?;
        if !sequence.is_empty() {
            rows.extend(sequence.into_iter().enumerate().flat_map(|(i, line)| {
                if i == 0 && options.pretty {
                    vec![
                        line,
                        ":PROPERTIES:".into(),
                        format!(":ID: {sequenced_id}"),
                        ":END:".into(),
                    ]
                } else {
                    vec![line]
                }
            }));
        }
    }
    Ok(())
}
