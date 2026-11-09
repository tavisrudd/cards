//! Rename a lane from the primary checkout in one locked, journaled operation.
//!
//! A lane name lives in three places: the `notes/<lane>/` directory, the
//! `:LANE:` property of each of its cards' metadata drawers (and of the lane
//! files' own metadata), and the lane fields of the coordination store.
//! Every step is idempotent and moves records from one name to the other, so
//! an interrupted rename completes by repeating the steps toward the new name
//! (`--recover`) or rolls back by repeating them toward the old one (the same
//! command with the names swapped). A journal in the Git common directory
//! blocks every other command until one of those finishes.
use crate::{
    allocator, coordination,
    lifecycle::{self, lock_directory},
    model::meta_properties,
    org::{self, OrgDocument},
    project::{NotesMode, Project, resolve},
    provenance::AgentContext,
    scheduling, store,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

const SCHEMA: &str = "c-lane-rename-v1";
const JOURNAL: &str = "c-lane-rename.json";

/// Durable record of a rename in progress. Card and lane-file names are
/// relative to the notes store and the lane directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    schema: String,
    notes: PathBuf,
    old: String,
    new: String,
    cards: Vec<String>,
    lane_files: Vec<String>,
}

pub struct Request<'a> {
    pub old: &'a str,
    pub new: &'a str,
    pub dry_run: bool,
    pub recover: bool,
}

fn journal_path(project: &Project) -> Result<Option<PathBuf>> {
    Ok(coordination::backend_repo(project)?.map(|repo| repo.common.join(JOURNAL)))
}

fn read_journal(path: &Path) -> Result<Journal> {
    let journal: Journal = serde_json::from_str(&fs::read_to_string(path)?)
        .with_context(|| format!("invalid lane rename journal: {}", path.display()))?;
    if journal.schema != SCHEMA {
        bail!("unsupported lane rename journal: {}", path.display());
    }
    Ok(journal)
}

/// Refuse every command while a rename is unfinished.
pub fn assert_clean(project: &Project) -> Result<()> {
    let Some(path) = journal_path(project)? else {
        return Ok(());
    };
    if path.is_file() {
        let journal = read_journal(&path)?;
        bail!(
            "interrupted lane rename {old} → {new}: {}; from the primary checkout run c lanes rename {old} {new} --recover to finish it, or c lanes rename {new} {old} --recover to roll it back",
            path.display(),
            old = journal.old,
            new = journal.new,
        );
    }
    Ok(())
}

pub fn run(
    project: &Project,
    request: &Request,
    context: Option<&AgentContext>,
    note: Option<&str>,
) -> Result<String> {
    if request.recover {
        if request.dry_run {
            bail!("--dry-run conflicts with --recover");
        }
        return recover(project, request.old, request.new, context, note);
    }
    validate_names(request.old, request.new)?;
    coordination::primary_only(project)?;
    if request.dry_run {
        let plan = preflight(project, request.old, request.new)?;
        return Ok(plan.render(project, "dry run; nothing changed"));
    }
    coordination::guard(project, &[], &[], true)?;
    let context = context.context("lane rename requires caller context")?;
    context.validate()?;
    let journal_file =
        journal_path(project)?.context("lane rename requires a Git-backed notes store")?;
    let held = coordination::lock(project)?;
    let _locks = lane_locks(project, request.old, request.new)?;
    // Validate again under the locks every writer of these records takes.
    let plan = preflight(project, request.old, request.new)?;
    let journal = Journal {
        schema: SCHEMA.into(),
        notes: project.notes.clone(),
        old: request.old.into(),
        new: request.new.into(),
        cards: plan.cards.clone(),
        lane_files: plan.lane_files.clone(),
    };
    store::atomic_text(&journal_file, &serde_json::to_string_pretty(&journal)?)?;
    if let Err(error) = apply(project, &journal, &held, request.new, context, note) {
        // Ordinary failures roll back so the lane keeps its old name.
        return match apply(project, &journal, &held, request.old, context, note)
            .and_then(|()| finish(&journal_file))
        {
            Ok(()) => Err(error.context(format!("lane rename {} → {} rolled back", request.old, request.new))),
            Err(rollback) => Err(error.context(format!(
                "rollback failed ({rollback:#}); journal kept at {}; run c lanes rename {} {} --recover",
                journal_file.display(),
                request.old,
                request.new
            ))),
        };
    }
    finish(&journal_file)?;
    Ok(plan.render(project, "renamed"))
}

fn recover(
    project: &Project,
    from: &str,
    to: &str,
    context: Option<&AgentContext>,
    note: Option<&str>,
) -> Result<String> {
    coordination::primary_only(project)?;
    coordination::guard(project, &[], &[], true)?;
    let journal_file =
        journal_path(project)?.context("lane rename requires a Git-backed notes store")?;
    if !journal_file.is_file() {
        bail!("no interrupted lane rename to recover");
    }
    let journal = read_journal(&journal_file)?;
    let forward = journal.old == from && journal.new == to;
    if !forward && !(journal.old == to && journal.new == from) {
        bail!(
            "the interrupted rename is {old} → {new}; recover it with c lanes rename {old} {new} --recover or roll it back with c lanes rename {new} {old} --recover",
            old = journal.old,
            new = journal.new
        );
    }
    if resolve(&journal.notes)? != project.notes {
        bail!(
            "lane rename journal belongs to notes store {}; run recovery from its project",
            journal.notes.display()
        );
    }
    let context = context.context("lane rename requires caller context")?;
    context.validate()?;
    let held = coordination::lock(project)?;
    let _locks = lane_locks(project, &journal.old, &journal.new)?;
    apply(project, &journal, &held, to, context, note)?;
    finish(&journal_file)?;
    Ok(format!(
        "* Lane rename :: {from} → {to} ({})\n- Directory :: {}",
        if forward { "recovered" } else { "rolled back" },
        project.notes.join(to).display()
    ))
}

/// Both lane-path locks, in a fixed order.
fn lane_locks(project: &Project, old: &str, new: &str) -> Result<Vec<store::Lock>> {
    let common = &coordination::backend_repo(project)?
        .context("lane rename requires a Git-backed notes store")?
        .common;
    let mut paths = [
        store::lane_paths_in(common, &project.notes.join(old))?.0,
        store::lane_paths_in(common, &project.notes.join(new))?.0,
    ];
    paths.sort();
    paths
        .iter()
        .map(|path| store::lock_file(path, true))
        .collect()
}

fn finish(journal: &Path) -> Result<()> {
    fs::remove_file(journal)?;
    File::open(journal.parent().context("journal parent")?)?.sync_all()?;
    Ok(())
}

/// Move every recorded name to `to`. Each step skips records already there,
/// so the same call completes a forward rename or a rollback.
fn apply(
    project: &Project,
    journal: &Journal,
    held: &store::Lock,
    to: &str,
    context: &AgentContext,
    note: Option<&str>,
) -> Result<()> {
    let from = if to == journal.new {
        &journal.old
    } else {
        &journal.new
    };
    for name in &journal.cards {
        let path = project.notes.join(name).join("index.org");
        let locks = lock_directory(project, &path)?;
        org::modify(&path, &locks, |doc| {
            set_lane(doc, from, to).with_context(|| path.display().to_string())
        })?;
    }
    let source = project.notes.join(from);
    let target = project.notes.join(to);
    let directory = match (source.is_dir(), target.exists() || target.is_symlink()) {
        (true, false) => &source,
        (false, true) if target.is_dir() => &target,
        _ => bail!(
            "lane rename needs exactly one of {} and {}",
            source.display(),
            target.display()
        ),
    };
    for name in &journal.lane_files {
        let path = directory.join(name);
        let locks = lock_directory(project, &path)?;
        org::modify(&path, &locks, |doc| {
            if set_lane(doc, from, to).with_context(|| path.display().to_string())?
                && name == "index.org"
                && let Some(id) = meta_properties(doc)?.get("ID").cloned()
            {
                lifecycle::log(
                    doc,
                    &id,
                    &format!("- Lane name {from} → {to}"),
                    context,
                    note,
                    false,
                    chrono::Local::now().naive_local(),
                )?;
            }
            Ok(())
        })?;
    }
    if directory == &source {
        fs::rename(&source, &target)?;
        File::open(&project.notes)?.sync_all()?;
    }
    let data = coordination::snapshot(project)?.context("coordination store missing")?;
    let mut probe = data.clone();
    if coordination::rename_lane_records(&mut probe, from, to)?.total() > 0 {
        coordination::update_locked(
            project,
            held,
            &format!("Rename lane {from} to {to}"),
            |data| coordination::rename_lane_records(data, from, to),
        )?;
    }
    Ok(())
}

/// Replace the metadata `:LANE:` value `from` with `to`, keeping the rest of
/// the line. Returns whether it changed; a value already `to` is unchanged.
fn set_lane(doc: &mut OrgDocument, from: &str, to: &str) -> Result<bool> {
    let Some(range) = lane_range(doc)? else {
        bail!("metadata has no LANE property");
    };
    let value = doc.text[range.clone()].to_owned();
    if value == to {
        return Ok(false);
    }
    if value != from {
        bail!("metadata names lane {value}, not {from}");
    }
    doc.replace(range, to)?;
    Ok(true)
}

/// The `:LANE:` value range in the level-1 metadata heading, if any.
fn lane_range(doc: &OrgDocument) -> Result<Option<std::ops::Range<usize>>> {
    let Some(meta) = doc
        .headings
        .iter()
        .find(|h| h.level == 1 && doc.name(h) == "meta")
    else {
        return Ok(None);
    };
    doc.property_value_range(meta, "LANE")
}

fn lane_value(path: &Path) -> Result<Option<String>> {
    let text = fs::read_to_string(path)?;
    let doc = OrgDocument::parse(text).with_context(|| path.display().to_string())?;
    Ok(lane_range(&doc)?.map(|range| doc.text[range].to_owned()))
}

/// What a rename would change, validated against the current store.
struct Plan {
    old: String,
    new: String,
    cards: Vec<String>,
    lane_files: Vec<String>,
    active: usize,
    next: usize,
    entries: usize,
    records: coordination::LaneRecords,
    assigned: Vec<(String, String)>,
    mentions: usize,
    mention_files: usize,
}

/// Argument checks that need no store; distinct names also keep the two
/// lane locks distinct.
fn validate_names(old: &str, new: &str) -> Result<()> {
    if old == new {
        bail!("the new lane name equals the old one");
    }
    if !allocator::valid_lane(new) {
        bail!("invalid lane name {new}: use lowercase letters, digits and internal hyphens");
    }
    Ok(())
}

fn preflight(project: &Project, old: &str, new: &str) -> Result<Plan> {
    validate_names(old, new)?;
    if !lifecycle::lane_names(project)?
        .iter()
        .any(|name| name == old)
    {
        bail!(
            "no lane {old} in {}; a lane has index.org, active/ and next/",
            project.notes.display()
        );
    }
    let source = project.notes.join(old);
    let target = project.notes.join(new);
    if source.is_symlink() {
        bail!("lane {old} is a symlink; rename its target instead");
    }
    if target.exists() || target.is_symlink() {
        bail!("{} already exists", target.display());
    }
    let common = &coordination::backend_repo(project)?
        .context("lane rename requires a Git-backed notes store")?
        .common;
    for lane in [old, new] {
        let journal = store::lane_paths_in(common, &project.notes.join(lane))?.1;
        if journal.is_file() {
            bail!(
                "interrupted lane update for {lane}: {}; run c repair --lane {lane} from the primary checkout first",
                journal.display()
            );
        }
        if scheduling::journal_pending(project, lane)? {
            bail!(
                "interrupted scheduling migration for {lane}; run c --lane {lane} migrate-scheduling --recover first"
            );
        }
    }
    assert_clean(project)?;
    let data = coordination::snapshot(project)?.context(
        "coordination not migrated; run c worktree init in the primary checkout before renaming a lane",
    )?;
    let mut probe = data.clone();
    if coordination::rename_lane_records(&mut probe, new, old)?.total() > 0 {
        bail!("the coordination store already has records for lane {new}");
    }
    let records = coordination::rename_lane_records(&mut probe, old, new)?;
    let mut assigned = Vec::new();
    if project.mode == NotesMode::CheckoutLocal {
        for (cid, owner) in data["owners"].as_object().context("coordination owners")? {
            if owner["lane"] == old && owner["phase"] == "assigned" {
                assigned.push((
                    cid.clone(),
                    owner["worktree"].as_str().unwrap_or("").to_owned(),
                ));
            }
        }
    }

    let mut cards = Vec::new();
    for entry in fs::read_dir(&project.notes)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path().join("index.org");
        if !(name.len() > 1
            && name.starts_with('C')
            && name[1..].bytes().all(|b| b.is_ascii_digit()))
            || !path.is_file()
        {
            continue;
        }
        let lane = lane_value(&path).with_context(|| {
            format!(
                "cannot read the lane of {}; fix the card before renaming",
                path.display()
            )
        })?;
        match lane.as_deref() {
            Some(lane) if lane == old => {
                if entry.path().is_symlink() || path.is_symlink() {
                    bail!(
                        "{} is an alias; lane rename edits only real card files",
                        path.display()
                    );
                }
                cards.push(name);
            }
            Some(lane) if lane == new => bail!("{} already names lane {new}", path.display()),
            _ => {}
        }
    }
    cards.sort_by_key(|name| name[1..].parse::<u64>().unwrap_or(u64::MAX));

    let mut lane_files = Vec::new();
    let mut entries = 0;
    for entry in fs::read_dir(&source)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        entries += 1;
        if !name.ends_with(".org") || !entry.file_type()?.is_file() {
            continue;
        }
        match lane_value(&path)?.as_deref() {
            Some(lane) if lane == old => lane_files.push(name),
            Some(lane) => bail!("{} names lane {lane}, not {old}", path.display()),
            None => {}
        }
    }
    lane_files.sort();
    let links = lifecycle::lane_links(&source)?;
    let active = links.values().filter(|state| *state == "active").count();
    let next = links.len() - active;
    for id in links.keys() {
        if !cards.contains(&id.to_string()) {
            bail!(
                "{id} has a status link in {old} but no card of that lane in primary; integrate or fix it first"
            );
        }
    }
    for name in ["active", "next"] {
        entries += fs::read_dir(source.join(name))?.count();
    }
    let (mentions, mention_files) = count_mentions(&project.notes, old)?;
    Ok(Plan {
        old: old.into(),
        new: new.into(),
        cards,
        lane_files,
        active,
        next,
        entries,
        records,
        assigned,
        mentions,
        mention_files,
    })
}

/// Mentions of the lane directory in Org prose (`notes/OLD/` and the
/// card-relative `../OLD/`), which the rename leaves for the author.
fn count_mentions(notes: &Path, old: &str) -> Result<(usize, usize)> {
    let patterns = [format!("notes/{old}/"), format!("../{old}/")];
    let mut mentions = 0;
    let mut files = 0;
    let mut pending = vec![notes.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                if entry.file_name() != ".git" {
                    pending.push(path);
                }
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "org") {
                let text = fs::read_to_string(&path).unwrap_or_default();
                let count: usize = patterns
                    .iter()
                    .map(|p| text.matches(p.as_str()).count())
                    .sum();
                if count > 0 {
                    mentions += count;
                    files += 1;
                }
            }
        }
    }
    Ok((mentions, files))
}

impl Plan {
    fn render(&self, project: &Project, outcome: &str) -> String {
        let mut rows = vec![
            format!("* Lane rename :: {} → {} ({outcome})", self.old, self.new),
            format!(
                "- Directory :: {} → {} ({} entries, {} active and {} next links)",
                project.notes.join(&self.old).display(),
                project.notes.join(&self.new).display(),
                self.entries,
                self.active,
                self.next
            ),
            format!("- Card metadata :: {} cards", self.cards.len()),
            format!(
                "- Lane metadata :: {}",
                if self.lane_files.is_empty() {
                    "none".to_owned()
                } else {
                    self.lane_files.join(", ")
                }
            ),
            format!(
                "- Coordination records :: {} allocations, {} owners, {} owner history",
                self.records.allocations, self.records.owners, self.records.history
            ),
            format!(
                "- Prose mentions not rewritten :: {} in {} files (notes/{}/ or ../{}/)",
                self.mentions, self.mention_files, self.old, self.old
            ),
        ];
        for (cid, worktree) in &self.assigned {
            rows.push(format!(
                "- Assigned checkout keeps {} until rebased :: {cid} at {worktree}",
                self.old
            ));
        }
        rows.push(
            "- Commit :: c does not stage; commit the lane move and card metadata in notes".into(),
        );
        rows.join("\n")
    }
}
