//! Dense command-scoped prerequisite and group graph.
use crate::{
    model::{Card, CardId, Lifecycle, Priority, meta_properties, read_card},
    org::OrgDocument,
    project::Project,
    store,
};
use anyhow::{Context, Result, bail};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
/// What kind of defect a snapshot problem records.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// The card file could not be read or parsed; the card is absent from
    /// the graph.
    Unreadable,
    /// The card parsed, but some heading lacks ID or ADDED.
    Unstamped,
    /// A DEPENDS_ON or GROUPS reference violates the graph contract.
    Reference,
    /// Prerequisites and group membership form a completion cycle.
    Cycle,
    /// A DEPENDS_ON or GROUPS value is not a unique canonical ID list; the
    /// card reads the valid IDs and a deps/groups edit rewrites the value.
    Property,
}

impl ProblemKind {
    /// Graph problems are recomputed whenever the graph changes; load
    /// problems belong to the files read for the snapshot.
    pub fn is_graph(self) -> bool {
        matches!(self, Self::Reference | Self::Cycle | Self::Property)
    }
}

/// One defect found while building a tolerant snapshot. Read commands show
/// these; `c check` and edits touching the involved cards reject them.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Problem {
    pub card: CardId,
    pub path: PathBuf,
    pub lane: Option<String>,
    pub kind: ProblemKind,
    pub message: String,
    pub fix: String,
    pub involves: Vec<CardId>,
}

impl Problem {
    /// Stable identity used to tell a pre-existing problem from one an edit
    /// introduced. Cycle text depends on traversal order, so cycles compare
    /// by their member set.
    fn key(&self) -> String {
        if self.kind == ProblemKind::Cycle {
            let mut ids = self.involves.clone();
            ids.sort();
            format!("cycle {}", join(&ids))
        } else {
            self.message.clone()
        }
    }
    /// One line naming the card file, the defect and its repair.
    pub fn line(&self) -> String {
        format!(
            "{}: {}; fix: {}",
            self.path.display(),
            self.message,
            self.fix
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub cards: Vec<Card>,
    pub index: HashMap<CardId, usize>,
    pub reverse_members: Vec<Vec<usize>>,
    /// Load and graph problems, ordered by card then discovery.
    pub problems: Vec<Problem>,
}
impl Graph {
    /// Strict graph: any reference or cycle problem is an error.
    pub fn new(cards: Vec<Card>) -> Result<Self> {
        let graph = Self::tolerant(cards, Vec::new())?;
        graph.ensure_valid()?;
        Ok(graph)
    }
    /// Tolerant graph: problems are recorded rather than raised. Missing or
    /// unreadable prerequisites count as unmet; missing groups select nothing.
    pub fn tolerant(mut cards: Vec<Card>, load_problems: Vec<Problem>) -> Result<Self> {
        cards.sort_by_key(|c| c.id);
        let index: HashMap<_, _> = cards.iter().enumerate().map(|(i, c)| (c.id, i)).collect();
        if index.len() != cards.len() {
            bail!("duplicate card ID in graph snapshot");
        }
        let mut graph = Self {
            reverse_members: vec![Vec::new(); cards.len()],
            cards,
            index,
            problems: load_problems,
        };
        graph.analyse();
        graph.annotate();
        Ok(graph)
    }
    pub fn get(&self, id: CardId) -> Result<&Card> {
        if let Some(i) = self.index.get(&id) {
            return Ok(&self.cards[*i]);
        }
        if let Some(problem) = self.unreadable(id) {
            bail!("{}: {}", problem.path.display(), problem.message);
        }
        bail!("unknown card: {id}")
    }
    /// A card that a mutation may edit: present and fully stamped.
    pub fn editable(&self, id: CardId) -> Result<&Card> {
        let card = self.get(id)?;
        if let Some(problem) = self
            .problems
            .iter()
            .find(|p| p.card == id && p.kind == ProblemKind::Unstamped)
        {
            bail!(
                "{}: {}; run c stamp {} before editing",
                problem.path.display(),
                problem.message,
                problem.path.display()
            );
        }
        Ok(card)
    }
    pub fn get_mut(&mut self, id: CardId) -> Result<&mut Card> {
        let i = *self
            .index
            .get(&id)
            .ok_or_else(|| anyhow::anyhow!("unknown card: {id}"))?;
        Ok(&mut self.cards[i])
    }
    pub fn member_indices(&self, id: CardId) -> Result<&[usize]> {
        let i = *self.index.get(&id).context("unknown group")?;
        Ok(&self.reverse_members[i])
    }
    fn unreadable(&self, id: CardId) -> Option<&Problem> {
        self.problems
            .iter()
            .find(|p| p.card == id && p.kind == ProblemKind::Unreadable)
    }
    /// Problems recorded against one card (as subject or participant).
    pub fn card_problems(&self, id: CardId) -> impl Iterator<Item = &Problem> {
        self.problems
            .iter()
            .filter(move |p| p.card == id || p.involves.contains(&id))
    }
    /// Recompute graph problems and require none.
    pub fn validate(&mut self) -> Result<()> {
        self.analyse();
        self.ensure_valid()
    }
    /// Strict gate for `c check` and migration: fail naming every problem.
    pub fn ensure_valid(&self) -> Result<()> {
        match self.problems.as_slice() {
            [] => Ok(()),
            [one] => bail!("{}", one.line()),
            many => bail!(
                "{} card problems:\n- {}",
                many.len(),
                many.iter()
                    .map(Problem::line)
                    .collect::<Vec<_>>()
                    .join("\n- ")
            ),
        }
    }
    /// Validate a proposed post-edit graph. An edit is rejected when it
    /// introduces any graph problem, or leaves problems involving an edited
    /// card without clearing any of them. Clearing one of several problems
    /// is a partial repair and is accepted, so each printed fix works on its
    /// own. Problems elsewhere that the edit neither causes nor touches are
    /// not the edit's concern, so repairs stay possible in a damaged project.
    pub fn check_edit(&self, after: &mut Graph, edited: &[CardId]) -> Result<()> {
        after.analyse();
        let touches =
            |p: &Problem| edited.contains(&p.card) || p.involves.iter().any(|c| edited.contains(c));
        let before: HashSet<String> = self
            .problems
            .iter()
            .filter(|p| p.kind.is_graph())
            .map(Problem::key)
            .collect();
        let touched_before = self
            .problems
            .iter()
            .filter(|p| p.kind.is_graph() && touches(p))
            .map(Problem::key)
            .collect::<HashSet<_>>();
        let touched_after = after
            .problems
            .iter()
            .filter(|p| p.kind.is_graph() && touches(p))
            .map(Problem::key)
            .collect::<HashSet<_>>();
        let repairs =
            touched_after.len() < touched_before.len() && touched_after.is_subset(&touched_before);
        let rejected = after
            .problems
            .iter()
            .filter(|p| {
                p.kind.is_graph() && (!before.contains(&p.key()) || (touches(p) && !repairs))
            })
            .map(|p| format!("{}; fix: {}", p.message, p.fix))
            .collect::<Vec<_>>();
        if !rejected.is_empty() {
            bail!("{}", rejected.join("\n- "));
        }
        Ok(())
    }

    fn analyse(&mut self) {
        self.problems.retain(|p| !p.kind.is_graph());
        self.rebuild_membership();
        let mut found = self.property_problems();
        found.extend(self.reference_problems());
        found.extend(self.cycle_problems());
        self.problems.extend(found);
        self.problems.sort_by_key(|p| p.card);
    }

    fn graph_problem(
        &self,
        card: &Card,
        kind: ProblemKind,
        message: String,
        fix: String,
        involves: Vec<CardId>,
    ) -> Problem {
        Problem {
            card: card.id,
            path: card.path.clone(),
            lane: Some(card.lane.clone()),
            kind,
            message,
            fix,
            involves,
        }
    }

    /// Malformed DEPENDS_ON/GROUPS values. The repair is a deps/groups edit,
    /// which always rewrites the whole property canonically: removing the
    /// junk tokens, or re-adding the respelled IDs when there is no junk.
    fn property_problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for c in &self.cards {
            for m in &c.malformed {
                let verb = if m.key == "GROUPS" { "groups" } else { "deps" };
                let read = match m.key {
                    "GROUPS" => &c.groups,
                    _ => &c.deps,
                };
                let read = if read.is_empty() {
                    "none".to_owned()
                } else {
                    join(read)
                };
                let fix = if m.invalid.is_empty() {
                    let ids = m
                        .respelled
                        .iter()
                        .map(|id| id.0.to_string())
                        .collect::<Vec<_>>();
                    format!("c {} {verb} add {}", c.id.0, ids.join(" "))
                } else {
                    let separator = if m.invalid.iter().any(|w| w.starts_with('-')) {
                        "-- "
                    } else {
                        ""
                    };
                    let words = m.invalid.iter().map(|w| shell_word(w)).collect::<Vec<_>>();
                    format!("c {} {verb} remove {separator}{}", c.id.0, words.join(" "))
                };
                problems.push(self.graph_problem(
                    c,
                    ProblemKind::Property,
                    format!(
                        "{}: {} \"{}\" is not a unique canonical ID list (read as {read})",
                        c.id, m.key, m.raw
                    ),
                    fix,
                    vec![c.id],
                ));
            }
        }
        problems
    }

    fn reference_problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for c in &self.cards {
            for (key, verb, targets) in [("deps", "deps", &c.deps), ("groups", "groups", &c.groups)]
            {
                let mut seen = HashSet::new();
                for target in targets {
                    let remove = format!("c {} {verb} remove {}", c.id.0, target.0);
                    let mut report = |message: String, fix: String, involves: Vec<CardId>| {
                        problems.push(self.graph_problem(
                            c,
                            ProblemKind::Reference,
                            message,
                            fix,
                            involves,
                        ))
                    };
                    if !seen.insert(*target) {
                        report(
                            format!("{}: duplicate {key} references", c.id),
                            remove.clone(),
                            vec![c.id],
                        );
                        continue;
                    }
                    if c.id == *target {
                        report(
                            format!("{}: cannot reference itself in {key}", c.id),
                            remove,
                            vec![c.id],
                        );
                        continue;
                    }
                    let Some(target_i) = self.index.get(target).copied() else {
                        if self.unreadable(*target).is_none() {
                            report(
                                format!(
                                    "{}: missing {key} card {target}; correct or remove the reference",
                                    c.id
                                ),
                                remove,
                                vec![c.id],
                            );
                        }
                        // An unreadable target is reported against its own
                        // file; repairing that file resolves this reference.
                        continue;
                    };
                    if key == "groups" {
                        let group = &self.cards[target_i];
                        if !group.groups.is_empty() {
                            report(
                                format!("{}: nested containers are not supported ({target})", c.id),
                                format!("{remove}, or remove {target} from its own groups"),
                                vec![c.id, *target],
                            );
                        }
                        if !c.todo.terminal() && group.todo == Lifecycle::Done {
                            report(
                                format!(
                                    "{}: open member of closed container {target}; reopen container or remove membership",
                                    c.id
                                ),
                                format!(
                                    "{remove}, or c set {} started --reopen --note REASON",
                                    target.0
                                ),
                                vec![c.id, *target],
                            );
                        }
                    }
                }
            }
        }
        problems
    }

    /// Membership edges to existing, distinct groups only; reference
    /// problems cover the rest.
    fn rebuild_membership(&mut self) {
        self.reverse_members.iter_mut().for_each(Vec::clear);
        for (member, card) in self.cards.iter().enumerate() {
            let mut seen = HashSet::new();
            for group in &card.groups {
                if let Some(g) = self.index.get(group)
                    && *g != member
                    && seen.insert(*g)
                {
                    self.reverse_members[*g].push(member);
                }
            }
        }
        for members in &mut self.reverse_members {
            members.sort_by_key(|i| (self.cards[*i].priority, self.cards[*i].id));
        }
    }

    fn edges(&self, node: usize) -> Vec<usize> {
        let c = &self.cards[node];
        c.deps
            .iter()
            .filter_map(|d| self.index.get(d).copied())
            .filter(|t| *t != node)
            .chain(self.reverse_members[node].iter().copied())
            .collect()
    }

    /// Group completion depends on all members, so membership edges must join
    /// explicit prerequisites in the same cycle check. The explicit stack
    /// avoids process-stack exhaustion on a deeply chained project. Every
    /// back edge is reported, so a tolerant snapshot lists each cycle once.
    fn cycle_problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        let mut keys = HashSet::new();
        let mut colors = vec![0u8; self.cards.len()];
        for root in 0..self.cards.len() {
            if colors[root] != 0 {
                continue;
            }
            let mut stack = vec![(root, self.edges(root), 0usize)];
            colors[root] = 1;
            while let Some((node, edges, pos)) = stack.last_mut() {
                if *pos == edges.len() {
                    colors[*node] = 2;
                    stack.pop();
                    continue;
                }
                let target = edges[*pos];
                *pos += 1;
                match colors[target] {
                    1 => {
                        let first = stack.iter().position(|(n, _, _)| *n == target).unwrap();
                        let mut ids: Vec<_> = stack[first..]
                            .iter()
                            .map(|(n, _, _)| self.cards[*n].id)
                            .collect();
                        let mut sorted = ids.clone();
                        sorted.sort();
                        if keys.insert(sorted) {
                            let owner = &self.cards[stack[first].0];
                            ids.push(self.cards[target].id);
                            let text = ids
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(" -> ");
                            ids.pop();
                            problems.push(self.graph_problem(
                                owner,
                                ProblemKind::Cycle,
                                format!("completion dependency cycle: {text}"),
                                "remove one prerequisite or group membership in the cycle".into(),
                                ids,
                            ));
                        }
                    }
                    0 => {
                        colors[target] = 1;
                        let next = self.edges(target);
                        stack.push((target, next, 0));
                    }
                    _ => {}
                }
            }
        }
        problems
    }

    fn state(&self, id: CardId) -> Option<Lifecycle> {
        self.index.get(&id).map(|i| self.cards[*i].todo)
    }
    /// State shown for a referenced card: its lifecycle, or why it has none.
    fn reference_label(&self, id: CardId) -> String {
        match self.state(id) {
            Some(state) => state.to_string(),
            None if self.unreadable(id).is_some() => "unreadable".into(),
            None => "missing".into(),
        }
    }

    pub fn annotate(&mut self) {
        for i in 0..self.cards.len() {
            let sources = self.cards[i]
                .groups
                .iter()
                .filter(|g| {
                    self.get(**g).is_ok_and(|group| {
                        matches!(group.todo, Lifecycle::Next | Lifecycle::Started)
                            || (group.todo == Lifecycle::Todo
                                && group.sequence_position.is_some()
                                && !group.parked())
                    })
                })
                .copied()
                .collect::<Vec<_>>();
            let unmet = self.cards[i]
                .deps
                .iter()
                .filter(|g| self.state(**g) != Some(Lifecycle::Done))
                .copied()
                .collect::<Vec<_>>();
            let members = self.reverse_members[i]
                .iter()
                .map(|j| self.cards[*j].id)
                .collect();
            let unmet_labels = unmet
                .iter()
                .map(|id| (*id, self.reference_label(*id)))
                .collect();
            let c = &mut self.cards[i];
            c.selected = !c.todo.terminal()
                && (matches!(c.todo, Lifecycle::Next | Lifecycle::Started)
                    || c.sequence_position.is_some()
                    || !sources.is_empty());
            c.ready = c.selected
                && matches!(c.todo, Lifecycle::Todo | Lifecycle::Next)
                && unmet.is_empty();
            c.blocked = c.selected && (!unmet.is_empty() || c.todo == Lifecycle::Waiting);
            c.selected_by = sources;
            c.unmet = unmet;
            c.unmet_labels = unmet_labels;
            c.members = members;
        }
    }
    pub fn ensure_start(&self, id: CardId) -> Result<()> {
        let c = self.get(id)?;
        if c.todo == Lifecycle::Waiting {
            bail!("{id} is WAITING; release its hold with c set {id} next or todo first");
        }
        let unmet = c
            .deps
            .iter()
            .filter(|g| self.state(**g) != Some(Lifecycle::Done))
            .map(|g| format!("{g} ({})", self.reference_label(*g)))
            .collect::<Vec<_>>();
        if !unmet.is_empty() {
            bail!(
                "{id} is blocked by {}; prerequisites must be DONE",
                unmet.join(", ")
            );
        }
        Ok(())
    }
    pub fn ensure_transition(&self, id: CardId, state: Lifecycle) -> Result<()> {
        let c = self.get(id)?;
        if c.todo.terminal() && !state.terminal() {
            for g in &c.groups {
                if self.state(*g).is_some_and(Lifecycle::terminal) {
                    bail!(
                        "{id}: reopen container {g} or remove membership before reopening this member"
                    );
                }
            }
        }
        if state == Lifecycle::Started {
            self.ensure_start(id)?;
        }
        if state == Lifecycle::Done {
            let open = c
                .members
                .iter()
                .filter(|m| !self.cards[self.index[m]].todo.terminal())
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            if !open.is_empty() {
                bail!("{id} has unfinished members: {}", open.join(", "));
            }
        }
        let mut updated = self.clone();
        updated.get_mut(id)?.todo = state;
        self.check_edit(&mut updated, &[id])
    }
    pub fn detail(&self, id: CardId) -> Result<String> {
        let c = self.get(id)?;
        let mut lines = Vec::new();
        if c.priority != Priority::B {
            lines.push(format!("- Priority :: [#{}]", c.priority));
        }
        if c.sequence_position.is_some() {
            lines.push("- Selected by :: sequence.org".into());
        }
        if !c.deps.is_empty() {
            lines.push(format!("- Prerequisites :: {}", join(&c.deps)));
        }
        if !c.groups.is_empty() {
            lines.push(format!("- Groups :: {}", join(&c.groups)));
        }
        let mut blockers = c
            .unmet
            .iter()
            .map(|d| format!("{d} ({})", self.reference_label(*d)))
            .collect::<Vec<_>>();
        if c.todo == Lifecycle::Waiting {
            blockers.push(format!(
                "manual hold: {}",
                c.waiting_reason.as_deref().unwrap_or("reason not recorded")
            ));
        }
        if !blockers.is_empty() {
            lines.push(format!("- Blocked by :: {}", blockers.join(", ")));
        }
        lines.extend(
            self.problem_notes(id)
                .iter()
                .map(|note| format!("- Problem :: {note}")),
        );
        Ok(lines.join("\n"))
    }
    /// One short line per problem a single-card view should show for `id`:
    /// its own and shared problems, plus each unreadable card it references
    /// (recorded against that card's file, so absent from `card_problems`).
    pub fn problem_notes(&self, id: CardId) -> Vec<String> {
        let mut notes = self
            .card_problems(id)
            .map(|p| format!("{}; fix: {}", p.message, p.fix))
            .collect::<Vec<_>>();
        if let Some(i) = self.index.get(&id) {
            let c = &self.cards[*i];
            for (role, verb, targets) in [
                ("prerequisite", "deps", &c.deps),
                ("group", "groups", &c.groups),
            ] {
                for target in targets {
                    if self.unreadable(*target).is_some() {
                        notes.push(format!(
                            "{id}: {role} {target} is unreadable; fix: repair {target} (see c check) or c {} {verb} remove {}",
                            id.0, target.0
                        ));
                    }
                }
            }
        }
        notes
    }
    pub fn row_summary(&self, id: CardId, parent: Option<CardId>, pretty: bool) -> Result<String> {
        let c = self.get(id)?;
        let mut fields = Vec::new();
        if c.sequence_position.is_some() {
            fields.push("via sequence.org".into());
        }
        let sources = c
            .selected_by
            .iter()
            .filter(|g| c.selected && Some(**g) != parent)
            .copied()
            .collect::<Vec<_>>();
        if !sources.is_empty() {
            let labels = sources
                .iter()
                .map(|id| {
                    if pretty {
                        let group = self.get(*id)?;
                        Ok(format!("[[file:{}][{id}]]", group.path.display()))
                    } else {
                        Ok(id.to_string())
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            fields.push(format!("via {}", labels.join(", ")));
        }
        let other = c
            .groups
            .iter()
            .filter(|g| !c.selected || !c.selected_by.contains(g))
            .copied()
            .collect::<Vec<_>>();
        if !other.is_empty() {
            fields.push(format!("groups: {}", join(&other)));
        }
        if !c.unmet.is_empty() && !c.todo.terminal() {
            fields.push(format!(
                "blocked: {}",
                c.unmet
                    .iter()
                    .map(|d| format!("{d} ({})", self.reference_label(*d)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        } else if !c.deps.is_empty() {
            fields.push(format!("deps: {}", join(&c.deps)));
        }
        if c.todo == Lifecycle::Waiting {
            fields.push(format!(
                "waiting: {}",
                c.waiting_reason
                    .as_deref()
                    .unwrap_or("reason not recorded")
                    .lines()
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        let priority = if c.priority != Priority::B {
            format!(" [#{}]", c.priority)
        } else {
            String::new()
        };
        Ok(priority
            + &if fields.is_empty() {
                String::new()
            } else {
                format!(" ({})", fields.join("; "))
            })
    }
}
fn join(ids: &[CardId]) -> String {
    ids.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
/// Quote a raw property token for a copyable fix command.
fn shell_word(word: &str) -> String {
    if word
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-.,:/=+@%".contains(&b))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}
pub fn enabled_lane(lane: &Path) -> Result<bool> {
    let path = lane.join("index.org");
    if !path.is_file() {
        return Ok(false);
    }
    let doc = fs::read_to_string(&path)
        .map_err(anyhow::Error::from)
        .and_then(OrgDocument::parse)
        .with_context(|| path.display().to_string())?;
    // Older lane entries can be plain authored Org without a metadata drawer.
    // Missing opt-in remains legacy; only an actual declaration activates or
    // rejects a scheduling schema. Card metadata itself stays strict.
    let mut metadata = doc.headings.iter().filter(|heading| {
        heading.level == 1 && ["meta", "COMMENT meta"].contains(&doc.title(heading))
    });
    let Some(meta) = metadata.next() else {
        return Ok(false);
    };
    if metadata.next().is_some() {
        bail!("{}: ambiguous lane metadata", lane.display());
    }
    if doc.drawer(meta, "PROPERTIES")?.is_none() {
        return Ok(false);
    }
    let props = doc.properties(meta)?;
    match props.get("SCHEDULING_SCHEMA").map(String::as_str) {
        None => Ok(false),
        Some("1") => Ok(true),
        Some(v) => bail!("unsupported SCHEDULING_SCHEMA: {v}"),
    }
}
/// Legacy sequences remain active. Migrated lanes opt in explicitly, so
/// sequences retained by migration never silently become dispatch sources.
pub fn active_sequence(lane: &Path) -> Result<bool> {
    if !enabled_lane(lane)? {
        return Ok(true);
    }
    let doc = OrgDocument::parse(fs::read_to_string(lane.join("index.org"))?)?;
    let props = meta_properties(&doc)?;
    match props.get("SEQUENCE_MODE").map(String::as_str) {
        None | Some("context") => Ok(false),
        Some("active") => Ok(true),
        Some(value) => bail!("{}: unsupported SEQUENCE_MODE: {value}", lane.display()),
    }
}

/// Check the authored forward plan without inferring any dependency edges.
pub fn validate_sequence(project: &Project, lane: &str, graph: &Graph) -> Result<()> {
    for id in crate::lifecycle::sequence_ids(&project.notes.join(lane), true)? {
        let c = graph.get(id)?;
        if c.lane != lane
            || !matches!(
                c.todo,
                Lifecycle::Todo | Lifecycle::Next | Lifecycle::Waiting
            )
        {
            bail!("{id}: active sequence requires a TODO/NEXT/WAITING card in lane {lane}");
        }
    }
    Ok(())
}

pub fn sequence_mode(
    project: &Project,
    lane: &str,
    graph: &Graph,
    enabled: Option<bool>,
    context: Option<&crate::provenance::AgentContext>,
) -> Result<String> {
    let lane_path = project.notes.join(lane);
    if let Some(active) = enabled {
        crate::coordination::guard(project, &[], &[], true)?;
        crate::coordination::primary_only(project)?;
        if !enabled_lane(&lane_path)? {
            bail!("{lane}: migrate scheduling before configuring a combined sequence");
        }
        let _lane = store::lane_lock(&lane_path)?;
        if active {
            graph.ensure_valid()?;
            validate_sequence(project, lane, graph)?;
        }
        let path = lane_path.join("index.org");
        if path.is_symlink() || path.canonicalize()? != path {
            bail!("sequence mode cannot write aliased lane paths");
        }
        let context = context.context("sequence mode edit requires caller context")?;
        context.validate()?;
        let locks = crate::lifecycle::lock_directory(project, &path)?;
        crate::org::modify(&path, &locks, |doc| {
            let props = meta_properties(doc)?;
            let mode = if active { "active" } else { "context" };
            if props.get("SEQUENCE_MODE").map(String::as_str) == Some(mode) {
                return Ok(());
            }
            let id = props.get("ID").context("lane metadata lacks ID")?;
            doc.put(id, "SEQUENCE_MODE", Some(mode))?;
            crate::lifecycle::log(
                doc,
                id,
                &format!("- Sequence mode → {mode}"),
                context,
                None,
                false,
                chrono::Local::now().naive_local(),
            )
        })?;
    }
    let mode = if active_sequence(&lane_path)? {
        "active"
    } else {
        "context"
    };
    Ok(format!(
        "* Sequence :: {lane}\n- Mode :: {mode}\n- Source :: {}",
        lane_path.join("sequence.org").display()
    ))
}

/// The per-store graph lock: readers hold it shared so they run in parallel
/// and never observe a half-applied multi-file mutation; mutations hold it
/// exclusive. flock gives no writer preference, so readers must stay short.
pub fn lock(project: &Project, exclusive: bool) -> Result<store::Lock> {
    let base = scheduling_directory(project)?;
    store::lock_file(
        &base.join(format!("{}.lock", store::stable_key(&project.notes)?)),
        exclusive,
    )
}
fn scheduling_directory(project: &Project) -> Result<std::path::PathBuf> {
    Ok(project.notes_repo()?.map_or_else(
        || project.notes.join(".c-scheduling"),
        |repo| repo.common.join("c-scheduling"),
    ))
}
fn journal(project: &Project, lane: &str) -> Result<std::path::PathBuf> {
    Ok(scheduling_directory(project)?.join(format!(
        "{}.json",
        store::stable_key(&project.notes.join(lane))?
    )))
}
pub fn assert_clean(project: &Project) -> Result<()> {
    for e in fs::read_dir(&project.notes)? {
        let e = e?;
        if e.path().join("index.org").is_file()
            && journal(project, &e.file_name().to_string_lossy())?.is_file()
        {
            bail!(
                "{}: interrupted scheduling migration; run c --lane {} migrate-scheduling --recover from primary",
                e.file_name().to_string_lossy(),
                e.file_name().to_string_lossy()
            );
        }
    }
    Ok(())
}
/// Tolerant command snapshot. Unreadable cards, stray card directories,
/// unstamped headings and invalid references become `Graph::problems`
/// instead of failing every read; `c check` and edits apply strictness.
pub fn snapshot(project: &Project) -> Result<Graph> {
    assert_clean(project)?;
    for _ in 0..3 {
        let before = stamps(&project.notes)?;
        let result = capture_graph(project, &before);
        let after = stamps(&project.notes)?;
        if before == after {
            return result;
        }
    }
    bail!("card graph changed while reading; retry after concurrent edits settle")
}

type FileGeneration = (u64, i64, i64, i64, i64);
/// Card sources keyed by `index.org` path; `None` marks a card directory
/// without one.
type SourceGenerations = BTreeMap<PathBuf, Option<FileGeneration>>;

fn card_directory_id(name: &str) -> Option<CardId> {
    if name.len() < 2 || !name.starts_with('C') || !name[1..].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    name.parse().ok()
}

fn capture_graph(project: &Project, sources: &SourceGenerations) -> Result<Graph> {
    let mut lanes = HashMap::new();
    let mut cards = Vec::with_capacity(sources.len());
    let mut problems = Vec::new();
    for (path, generation) in sources {
        let name = path
            .parent()
            .and_then(Path::file_name)
            .context("missing source directory")?
            .to_string_lossy();
        let Some(id) = card_directory_id(&name) else {
            continue;
        };
        let load_problem = |kind, message: String, fix: String| Problem {
            card: id,
            path: path.clone(),
            lane: None,
            kind,
            message,
            fix,
            involves: vec![id],
        };
        if generation.is_none() {
            problems.push(load_problem(
                ProblemKind::Unreadable,
                "card directory has no index.org".into(),
                format!("restore {} or remove the stray directory", path.display()),
            ));
            continue;
        }
        let (mut card, unstamped) = match read_card(path) {
            Ok(loaded) => loaded,
            Err(error) => {
                problems.push(load_problem(
                    ProblemKind::Unreadable,
                    format!("{error:#}"),
                    "repair the file by hand, then run c check".into(),
                ));
                continue;
            }
        };
        if let Some(first) = unstamped.first() {
            let more = match unstamped.len() {
                1 => String::new(),
                n => format!(" (and {} more)", n - 1),
            };
            let mut problem = load_problem(
                ProblemKind::Unstamped,
                format!("heading lacks ID or ADDED: {first}{more}"),
                format!("c stamp {}", path.display()),
            );
            problem.lane = Some(card.lane.clone());
            problems.push(problem);
        }
        if !lanes.contains_key(&card.lane) {
            let lane = project.notes.join(&card.lane);
            let scheduled = enabled_lane(&lane)?;
            let sequence = if scheduled && active_sequence(&lane)? {
                crate::lifecycle::sequence_ids(&lane, false)?
                    .into_iter()
                    .enumerate()
                    .map(|(position, id)| (id, position))
                    .rev()
                    .collect::<HashMap<_, _>>()
            } else {
                HashMap::new()
            };
            lanes.insert(card.lane.clone(), (scheduled, sequence));
        }
        let (scheduled, sequence) = &lanes[&card.lane];
        card.scheduling = *scheduled;
        if matches!(
            card.todo,
            Lifecycle::Todo | Lifecycle::Next | Lifecycle::Waiting
        ) {
            card.sequence_position = sequence.get(&card.id).copied();
        }
        cards.push(card);
    }
    Graph::tolerant(cards, problems)
}

fn stamps(notes: &Path) -> Result<SourceGenerations> {
    use std::os::unix::fs::MetadataExt;
    let mut out = BTreeMap::new();
    for e in fs::read_dir(notes)? {
        let e = e?;
        if !e.path().is_dir() {
            continue;
        }
        let path = e.path().join("index.org");
        if card_directory_id(&e.file_name().to_string_lossy()).is_none() && path.is_file() {
            let sequence = e.path().join("sequence.org");
            let generation = match fs::metadata(&sequence) {
                Ok(m) => Some((
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec(),
                )),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            out.insert(sequence, generation);
        }
        if path.is_file() {
            let m = fs::metadata(&path)?;
            out.insert(
                path,
                Some((
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec(),
                )),
            );
        } else if card_directory_id(&e.file_name().to_string_lossy()).is_some()
            && !fs::read_dir(e.path())?.filter_map(|e| e.ok()).any(|e| {
                let n = e.file_name();
                let n = n.to_string_lossy();
                n.starts_with("index--") && n.ends_with(".md")
            })
        {
            // A stray card directory is a per-card problem, not a fatal one.
            out.insert(path, None);
        }
    }
    Ok(out)
}
use std::collections::BTreeMap;

pub fn property_edit(
    project: &Project,
    graph: &Graph,
    id: CardId,
    key: &str,
    value: &str,
    context: &crate::provenance::AgentContext,
    note: Option<&str>,
) -> Result<()> {
    crate::coordination::guard(project, &[id.to_string()], &[], false)?;
    let card = graph.editable(id)?;
    if card.path.is_symlink() || card.path.canonicalize()? != card.path {
        bail!("scheduling mutations cannot write aliased card paths");
    }
    let mut changed = graph.clone();
    let targets = if key == "CARD_PRIORITY" {
        Vec::new()
    } else {
        value
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<Vec<CardId>>>()?
    };
    if key != "CARD_PRIORITY"
        && value
            .split_whitespace()
            .zip(&targets)
            .any(|(word, id)| id.0 == 0 || word != id.to_string())
    {
        bail!("{id}: {key} requires unique canonical C IDs");
    }
    // Removing references repairs a card, so it needs neither a migrated
    // lane nor an open card; anything else does.
    let current = match key {
        "DEPENDS_ON" => &card.deps,
        "GROUPS" => &card.groups,
        _ => &Vec::new(),
    };
    let removal_only = key != "CARD_PRIORITY" && targets.iter().all(|t| current.contains(t));
    if !card.scheduling && !removal_only {
        bail!(
            "{}: migrate scheduling before editing graph properties",
            card.lane
        );
    }
    match key {
        "CARD_PRIORITY" => changed.get_mut(id)?.priority = value.parse()?,
        "DEPENDS_ON" => changed.get_mut(id)?.deps = targets,
        "GROUPS" => changed.get_mut(id)?.groups = targets,
        _ => bail!("unsupported scheduling property: {key}"),
    }
    // The canonical rewrite replaces any malformed stored value.
    changed.get_mut(id)?.malformed.retain(|m| m.key != key);
    graph.check_edit(&mut changed, &[id])?;
    validate_project_references(project, &changed)?;
    validate_property_change(graph, &changed, id, key, removal_only)?;
    let lock_directory = crate::lifecycle::lock_directory(project, &card.path)?;
    crate::org::modify(&card.path, &lock_directory, |document| {
        if document.text != card.document.text {
            bail!(
                "{}: card changed after scheduling preflight; retry",
                card.path.display()
            );
        }
        let old = document
            .properties(&document.find(&card.org_id)?)?
            .get(key)
            .cloned();
        let new = if value.is_empty() { None } else { Some(value) };
        if old.as_deref() != new {
            document.put(&card.org_id, key, new)?;
            crate::lifecycle::log(
                document,
                &card.org_id,
                &format!(
                    "- {key} {} → {}",
                    old.as_deref().unwrap_or("(none)"),
                    new.unwrap_or("(none)")
                ),
                context,
                note,
                false,
                chrono::Local::now().naive_local(),
            )?;
        }
        Ok(())
    })
}

fn validate_property_change(
    before: &Graph,
    after: &Graph,
    id: CardId,
    key: &str,
    removal_only: bool,
) -> Result<()> {
    let old = before.get(id)?;
    let new = after.get(id)?;
    if key == "DEPENDS_ON" {
        if old.todo.terminal() && !removal_only {
            bail!("cannot change prerequisites on a closed card");
        }
        if old.todo == Lifecycle::Started {
            after.ensure_start(id)?;
        }
    }
    if key == "GROUPS" {
        for group in new
            .groups
            .iter()
            .filter(|group| !old.groups.contains(group))
        {
            let target = after.get(*group)?;
            if !target.scheduling {
                bail!("{group}: migrate its lane before selecting through this group");
            }
            if target.todo.terminal() && !old.todo.terminal() {
                bail!("cannot add open {id} to closed container {group}");
            }
        }
    }
    Ok(())
}

pub fn validate_project_references(project: &Project, graph: &Graph) -> Result<()> {
    if !project.mode.is_shared() {
        return Ok(());
    }
    let state = crate::coordination::snapshot(project)?;
    let owners = state.as_ref().and_then(|state| state["owners"].as_object());
    for card in &graph.cards {
        let source = owners
            .and_then(|owners| owners.get(&card.id.to_string()))
            .and_then(|owner| owner["project"].as_str())
            .unwrap_or(&project.project_id);
        for target in card.deps.iter().chain(&card.groups) {
            let destination = owners
                .and_then(|owners| owners.get(&target.to_string()))
                .and_then(|owner| owner["project"].as_str())
                .unwrap_or(source);
            if source != destination {
                bail!(
                    "{}: cross-application reference to {target} is not supported",
                    card.id
                );
            }
        }
    }
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
struct MigrationJournal {
    lane: String,
    cards: Vec<String>,
    files: BTreeMap<String, String>,
}

struct MigrationPlan {
    staged: Vec<(std::path::PathBuf, String)>,
    before: BTreeMap<String, String>,
}

pub fn recover(project: &Project, lane: &str) -> Result<String> {
    crate::coordination::primary_only(project)?;
    let path = journal(project, lane)?;
    if !path.is_file() {
        return Ok("- No interrupted scheduling migration".into());
    }
    let receipt: MigrationJournal = serde_json::from_str(&fs::read_to_string(&path)?)?;
    let lane_path = project.notes.join(lane);
    if receipt.lane != lane_path.canonicalize()?.to_string_lossy() {
        bail!("scheduling recovery lane binding mismatch");
    }
    for name in receipt.files.keys() {
        let destination = Path::new(name);
        let card_allowed = destination
            .file_name()
            .is_some_and(|name| name == "index.org")
            && destination.parent().and_then(Path::parent) == Some(project.notes.as_path())
            && destination
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| receipt.cards.iter().any(|card| name == card.as_str()));
        if !(destination == lane_path.join("index.org") || card_allowed)
            || destination.is_symlink()
            || destination.canonicalize()? != destination
        {
            bail!("invalid scheduling recovery destination");
        }
    }
    for (name, text) in &receipt.files {
        store::atomic_text(Path::new(name), text)?;
    }
    fs::remove_file(path)?;
    Ok("- Restored pre-migration scheduling state; rerun the preview".into())
}

pub fn migrate(
    project: &Project,
    lane: &str,
    graph: &Graph,
    apply: bool,
    recovery: bool,
    context: Option<&crate::provenance::AgentContext>,
) -> Result<String> {
    crate::coordination::primary_only(project)?;
    if apply && recovery {
        bail!("--apply conflicts with --recover");
    }
    if recovery {
        return recover(project, lane);
    }
    assert_clean(project)?;
    let lane_path = project.notes.join(lane);
    if enabled_lane(&lane_path)? {
        return Ok(format!(
            "* Migration :: {lane}\n- Scheduling schema 1 already applied; no changes"
        ));
    }
    validate_project_references(project, graph)?;
    crate::lifecycle::check(project, graph, Some(lane))?;
    let sequence = crate::lifecycle::sequence_ids(&lane_path, true)?;
    let chosen = sequence
        .iter()
        .filter(|id| graph.get(**id).is_ok_and(|c| c.todo == Lifecycle::Todo))
        .copied()
        .collect::<Vec<_>>();
    let held = sequence
        .iter()
        .filter(|id| graph.get(**id).is_ok_and(|c| c.todo == Lifecycle::Waiting))
        .copied()
        .collect::<Vec<_>>();
    let report = format!(
        "* Migration :: {lane}\n- Select as NEXT: {}\n- Preserve WAITING holds: {}\n- Other TODO cards remain backlog; default priority B\n- Preserve the complete sequence.org as authored context; infer no dependencies\n",
        if chosen.is_empty() {
            "none".into()
        } else {
            join(&chosen)
        },
        if held.is_empty() {
            "none".into()
        } else {
            join(&held)
        }
    );
    if !apply {
        return Ok(report + "- Preview only; use --apply to convert this lane");
    }
    let context = context.context("migration apply requires caller context")?;
    let plan = stage_migration(project, lane, graph, &chosen, context)?;
    let receipt = MigrationJournal {
        lane: lane_path.canonicalize()?.to_string_lossy().into_owned(),
        cards: chosen.iter().map(ToString::to_string).collect(),
        files: plan.before,
    };
    let journal_path = journal(project, lane)?;
    fs::create_dir_all(
        journal_path
            .parent()
            .context("missing migration directory")?,
    )?;
    store::atomic_text(&journal_path, &serde_json::to_string(&receipt)?)?;
    let result = publish_migration(project, &plan.staged, &receipt.files);
    if let Err(error) = result {
        recover(project, lane)?;
        return Err(error);
    }
    fs::remove_file(journal_path)?;
    Ok(report + "- Applied scheduling schema 1")
}

fn stage_migration(
    project: &Project,
    lane: &str,
    graph: &Graph,
    chosen: &[CardId],
    context: &crate::provenance::AgentContext,
) -> Result<MigrationPlan> {
    let mut staged = Vec::with_capacity(chosen.len() + 1);
    let mut before = BTreeMap::new();
    for id in chosen {
        let card = graph.get(*id)?;
        let mut document = card.document.clone();
        crate::lifecycle::transition(
            &mut document,
            &card.org_id,
            "NEXT",
            context,
            None,
            true,
            chrono::Local::now().naive_local(),
        )?;
        before.insert(
            card.path.to_string_lossy().into_owned(),
            card.document.text.clone(),
        );
        staged.push((card.path.clone(), document.text));
    }
    let path = project.notes.join(lane).join("index.org");
    let text = fs::read_to_string(&path)?;
    let mut document = OrgDocument::parse(text.clone())?;
    let id = meta_properties(&document)?
        .get("ID")
        .context("lane metadata lacks ID")?
        .clone();
    document.put(&id, "SCHEDULING_SCHEMA", Some("1"))?;
    crate::lifecycle::log(
        &mut document,
        &id,
        "- Scheduling schema → 1; sequence retained as context",
        context,
        None,
        false,
        chrono::Local::now().naive_local(),
    )?;
    before.insert(path.to_string_lossy().into_owned(), text);
    // Activation must be the final published file.
    staged.push((path, document.text));
    for (path, _) in &staged {
        if path.is_symlink() || path.canonicalize()? != *path {
            bail!("migration cannot write aliased card/lane paths");
        }
    }
    Ok(MigrationPlan { staged, before })
}

fn publish_migration(
    project: &Project,
    staged: &[(std::path::PathBuf, String)],
    before: &BTreeMap<String, String>,
) -> Result<()> {
    for (path, text) in staged {
        let expected = &before[&path.to_string_lossy().into_owned()];
        crate::org::modify(
            path,
            &crate::lifecycle::lock_directory(project, path)?,
            |document| {
                if &document.text != expected {
                    bail!("{}: changed after migration preview", path.display());
                }
                *document = OrgDocument::parse(text.clone())?;
                Ok(())
            },
        )?;
    }
    let graph = capture_graph(project, &stamps(&project.notes)?)?;
    graph.ensure_valid()?;
    validate_project_references(project, &graph)?;
    Ok(())
}
