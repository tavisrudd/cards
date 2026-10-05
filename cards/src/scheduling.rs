//! Dense command-scoped prerequisite and group graph.
use crate::{
    model::{Card, CardId, Lifecycle, Priority, load_card, meta_properties},
    org::OrgDocument,
    project::Project,
    store,
};
use anyhow::{Context, Result, bail};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};
#[derive(Clone, Debug)]
pub struct Graph {
    pub cards: Vec<Card>,
    pub index: HashMap<CardId, usize>,
    pub reverse_members: Vec<Vec<usize>>,
}
impl Graph {
    pub fn new(mut cards: Vec<Card>) -> Result<Self> {
        cards.sort_by_key(|c| c.id);
        let index: HashMap<_, _> = cards.iter().enumerate().map(|(i, c)| (c.id, i)).collect();
        if index.len() != cards.len() {
            bail!("duplicate card ID in graph snapshot");
        }
        let mut graph = Self {
            reverse_members: vec![Vec::new(); cards.len()],
            cards,
            index,
        };
        graph.validate()?;
        graph.annotate();
        Ok(graph)
    }
    pub fn get(&self, id: CardId) -> Result<&Card> {
        self.index
            .get(&id)
            .map(|i| &self.cards[*i])
            .ok_or_else(|| anyhow::anyhow!("unknown card: {id}"))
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
    pub fn validate(&mut self) -> Result<()> {
        self.validate_references()?;
        self.rebuild_membership();
        self.validate_completion_cycles()
    }

    fn validate_references(&self) -> Result<()> {
        for c in &self.cards {
            for (key, targets) in [("deps", &c.deps), ("groups", &c.groups)] {
                let mut seen = HashSet::new();
                for target in targets {
                    if !seen.insert(*target) {
                        bail!("{}: duplicate {key} references", c.id);
                    }
                    let target_i = *self.index.get(target).ok_or_else(|| {
                        anyhow::anyhow!(
                            "{}: missing {key} card {target}; correct or remove the reference",
                            c.id
                        )
                    })?;
                    if c.id == *target {
                        bail!("{}: cannot reference itself in {key}", c.id);
                    }
                    if key == "groups" {
                        let group = &self.cards[target_i];
                        if !group.groups.is_empty() {
                            bail!("{}: nested containers are not supported ({target})", c.id);
                        }
                        if !c.todo.terminal() && group.todo == Lifecycle::Done {
                            bail!(
                                "{}: open member of closed container {target}; reopen container or remove membership",
                                c.id
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn rebuild_membership(&mut self) {
        self.reverse_members.iter_mut().for_each(Vec::clear);
        for (member, card) in self.cards.iter().enumerate() {
            for group in &card.groups {
                self.reverse_members[self.index[group]].push(member);
            }
        }
        for members in &mut self.reverse_members {
            members.sort_by_key(|i| (self.cards[*i].priority, self.cards[*i].id));
        }
    }

    /// Group completion depends on all members, so membership edges must join
    /// explicit prerequisites in the same cycle check. The explicit stack
    /// avoids process-stack exhaustion on a deeply chained project.
    fn validate_completion_cycles(&self) -> Result<()> {
        let mut colors = vec![0u8; self.cards.len()];
        for root in 0..self.cards.len() {
            if colors[root] != 0 {
                continue;
            }
            let mut stack = vec![(root, 0usize)];
            colors[root] = 1;
            while let Some((node, pos)) = stack.last_mut() {
                let c = &self.cards[*node];
                let edges = c.deps.len() + self.reverse_members[*node].len();
                if *pos == edges {
                    colors[*node] = 2;
                    stack.pop();
                    continue;
                }
                let target = if *pos < c.deps.len() {
                    self.index[&c.deps[*pos]]
                } else {
                    self.reverse_members[*node][*pos - c.deps.len()]
                };
                *pos += 1;
                match colors[target] {
                    1 => {
                        let first = stack.iter().position(|(n, _)| *n == target).unwrap();
                        let mut ids: Vec<_> = stack[first..]
                            .iter()
                            .map(|(n, _)| self.cards[*n].id.to_string())
                            .collect();
                        ids.push(self.cards[target].id.to_string());
                        bail!("completion dependency cycle: {}", ids.join(" -> "));
                    }
                    0 => {
                        colors[target] = 1;
                        stack.push((target, 0));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
    pub fn annotate(&mut self) {
        for i in 0..self.cards.len() {
            let sources = self.cards[i]
                .groups
                .iter()
                .filter(|g| {
                    matches!(
                        self.cards[self.index[g]].todo,
                        Lifecycle::Next | Lifecycle::Started
                    )
                })
                .copied()
                .collect::<Vec<_>>();
            let unmet = self.cards[i]
                .deps
                .iter()
                .filter(|g| self.cards[self.index[g]].todo != Lifecycle::Done)
                .copied()
                .collect::<Vec<_>>();
            let members = self.reverse_members[i]
                .iter()
                .map(|j| self.cards[*j].id)
                .collect();
            let unmet_states = unmet
                .iter()
                .map(|id| (*id, self.cards[self.index[id]].todo))
                .collect();
            let c = &mut self.cards[i];
            c.selected = !c.todo.terminal()
                && (matches!(c.todo, Lifecycle::Next | Lifecycle::Started) || !sources.is_empty());
            c.ready = c.selected
                && matches!(c.todo, Lifecycle::Todo | Lifecycle::Next)
                && unmet.is_empty();
            c.blocked = c.selected && (!unmet.is_empty() || c.todo == Lifecycle::Waiting);
            c.selected_by = sources;
            c.unmet = unmet;
            c.unmet_states = unmet_states;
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
            .filter(|g| self.cards[self.index[g]].todo != Lifecycle::Done)
            .map(|g| format!("{g} ({})", self.cards[self.index[g]].todo))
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
                if self.get(*g)?.todo.terminal() {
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
        updated.validate()
    }
    pub fn detail(&self, id: CardId) -> Result<String> {
        let c = self.get(id)?;
        let mut lines = Vec::new();
        if c.priority != Priority::B {
            lines.push(format!("- Priority :: [#{}]", c.priority));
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
            .map(|d| format!("{d} ({})", self.cards[self.index[d]].todo))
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
        Ok(lines.join("\n"))
    }
    pub fn row_summary(&self, id: CardId, parent: Option<CardId>) -> Result<String> {
        let c = self.get(id)?;
        let mut fields = Vec::new();
        let sources = c
            .selected_by
            .iter()
            .filter(|g| c.selected && Some(**g) != parent)
            .copied()
            .collect::<Vec<_>>();
        if !sources.is_empty() {
            fields.push(format!("via {}", join(&sources)));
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
                    .map(|d| format!("{d} ({})", self.cards[self.index[d]].todo))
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
                format!(" [{}]", fields.join("; "))
            })
    }
}
fn join(ids: &[CardId]) -> String {
    ids.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
pub fn enabled_lane(lane: &Path) -> Result<bool> {
    let path = lane.join("index.org");
    if !path.is_file() {
        return Ok(false);
    }
    let doc = OrgDocument::parse(fs::read_to_string(path)?)?;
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
pub fn lock(project: &Project) -> Result<store::Lock> {
    let base = scheduling_directory(project)?;
    store::lock_file(
        &base.join(format!("{}.lock", store::stable_key(&project.notes)?)),
        true,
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
type SourceGenerations = BTreeMap<std::path::PathBuf, FileGeneration>;

fn capture_graph(project: &Project, sources: &SourceGenerations) -> Result<Graph> {
    let mut lanes = HashMap::new();
    let mut cards = Vec::with_capacity(sources.len());
    for path in sources.keys() {
        let name = path
            .parent()
            .and_then(Path::file_name)
            .context("missing source directory")?
            .to_string_lossy();
        if name.len() < 2
            || !name.starts_with('C')
            || !name[1..].bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let mut card = load_card(path)?;
        let scheduled = match lanes.get(&card.lane) {
            Some(scheduled) => *scheduled,
            None => {
                let scheduled = enabled_lane(&project.notes.join(&card.lane))?;
                lanes.insert(card.lane.clone(), scheduled);
                scheduled
            }
        };
        card.scheduling = scheduled;
        cards.push(card);
    }
    Graph::new(cards)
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
        if path.is_file() {
            let m = fs::metadata(&path)?;
            out.insert(
                path,
                (
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec(),
                ),
            );
        } else {
            let name = e.file_name();
            let s = name.to_string_lossy();
            if s.len() > 1
                && s.starts_with('C')
                && s[1..].bytes().all(|b| b.is_ascii_digit())
                && !fs::read_dir(e.path())?.filter_map(|e| e.ok()).any(|e| {
                    let n = e.file_name();
                    let n = n.to_string_lossy();
                    n.starts_with("index--") && n.ends_with(".md")
                })
            {
                bail!("missing card: {}", path.display());
            }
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
    let card = graph.get(id)?;
    if card.path.is_symlink() || card.path.canonicalize()? != card.path {
        bail!("scheduling mutations cannot write aliased card paths");
    }
    if !card.scheduling {
        bail!(
            "{}: migrate scheduling before editing graph properties",
            card.lane
        );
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
    match key {
        "CARD_PRIORITY" => changed.get_mut(id)?.priority = value.parse()?,
        "DEPENDS_ON" => changed.get_mut(id)?.deps = targets,
        "GROUPS" => changed.get_mut(id)?.groups = targets,
        _ => bail!("unsupported scheduling property: {key}"),
    }
    changed.validate()?;
    validate_project_references(project, &changed)?;
    validate_property_change(graph, &changed, id, key)?;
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

fn validate_property_change(before: &Graph, after: &Graph, id: CardId, key: &str) -> Result<()> {
    let old = before.get(id)?;
    let new = after.get(id)?;
    if key == "DEPENDS_ON" {
        if old.todo.terminal() {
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
    validate_project_references(project, &graph)?;
    Ok(())
}
