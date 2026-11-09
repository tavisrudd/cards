//! Git-backed coordination shared by all application checkouts.
//!
//! Every write holds the common-directory lock and publishes a new orphan
//! commit using compare-and-swap. Existing JSON extension fields are preserved
//! so future extensions and older coordination receipts remain compatible.
use crate::{
    allocator,
    git::GitRepo,
    project::{NotesMode, Project, resolve},
    store,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
pub const REF: &str = "refs/heads/_meta_c_state";
pub const FILE: &str = "coordination.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Assigned,
    Completed,
    Integrated,
    /// Branch work landed while the card stays open; the worktree is free again.
    Released,
}
impl Phase {
    fn read(owner: &Value) -> Result<Self> {
        match owner["phase"].as_str() {
            Some("assigned") => Ok(Self::Assigned),
            Some("completed") => Ok(Self::Completed),
            Some("integrated") => Ok(Self::Integrated),
            Some("released") => Ok(Self::Released),
            _ => bail!("invalid ownership phase"),
        }
    }
}

/// Typed mandatory identity; extension fields survive round trips unchanged.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OwnershipRecord {
    pub branch: String,
    pub worktree: PathBuf,
    pub phase: Phase,
    #[serde(flatten)]
    pub extensions: std::collections::BTreeMap<String, Value>,
}
impl OwnershipRecord {
    fn read(value: &Value) -> Result<Self> {
        let record: Self =
            serde_json::from_value(value.clone()).context("invalid ownership record")?;
        if record.branch.is_empty() || !record.worktree.is_absolute() {
            bail!("ownership requires a branch and absolute worktree path");
        }
        Ok(record)
    }
    fn project(&self) -> Option<&str> {
        self.extensions.get("project").and_then(Value::as_str)
    }
}

#[derive(Debug, Deserialize)]
struct CompletionEvidence {
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    notes_commit: Option<String>,
    #[serde(default)]
    notes_path: Option<String>,
    #[serde(default)]
    notes_only: bool,
}
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}
fn backend(project: &Project) -> Result<&GitRepo> {
    if project.mode.is_shared() {
        project.notes_repo()?
    } else {
        project.code_repo()?
    }
    .context("coordination requires a Git project")
}
pub fn primary_only(project: &Project) -> Result<&GitRepo> {
    let repo = project
        .code_repo()?
        .context("coordination requires a Git project")?;
    let caller = GitRepo::discover(&std::env::current_dir()?)?;
    if repo.root != repo.primary || caller.is_some_and(|r| r.root != r.primary) {
        bail!(
            "shared coordination requires the primary checkout: cd {}",
            repo.primary.display()
        )
    }
    Ok(repo)
}
pub fn snapshot(project: &Project) -> Result<Option<Value>> {
    let repo = if project.mode.is_shared() {
        project.notes_repo()?
    } else {
        project.code_repo()?
    };
    let Some(repo) = repo else { return Ok(None) };
    let Some(tip) = repo.try_run(&["rev-parse", "--verify", REF])? else {
        return Ok(None);
    };
    let data: Value =
        serde_json::from_str(&repo.run(&["show", &format!("{}:{FILE}", tip.trim())])?)?;
    if !matches!(
        data["schema"].as_str(),
        Some("c-coordination-v1" | "c-coordination-v2")
    ) || !data["owners"].is_object()
    {
        bail!("invalid coordination schema")
    }
    if data["schema"] == "c-coordination-v2" {
        if !project.mode.is_shared() || data["notes_prefix"] != project.prefix()? {
            bail!("coordination store mismatch; one notes store per Git repository is supported")
        }
        if let Some(code) = project.code_repo()? {
            if let Some(bound) = data["projects"].get(&project.project_id)
                && bound != &json!(code.common.to_string_lossy())
            {
                bail!("project identity is already bound to another application Git repository")
            }
            let binding = code.common.join("c-notes-binding.json");
            if binding.is_file() {
                let b: Value = serde_json::from_str(&fs::read_to_string(binding)?)?;
                if b["store"] != data["store_id"] {
                    bail!("registered notes store identity mismatch")
                }
            }
        }
    } else if project.mode == NotesMode::Shared {
        bail!(
            "shared notes need explicit coordination initialization; existing checkout-local coordination cannot be reused"
        )
    }
    allocator::validate(&data["allocator"])?;
    let mut paths = std::collections::HashSet::new();
    let mut branches = std::collections::HashSet::new();
    for (cid, item) in owners(&data)? {
        if !valid_cid(cid) {
            bail!("invalid coordination owner");
        }
        let owner = OwnershipRecord::read(item)
            .with_context(|| format!("invalid ownership record: {cid}"))?;
        // A worktree is unique among assigned owners; completed and integrated
        // receipts may name a checkout that later moved to a fresh branch.
        if (owner.phase == Phase::Assigned && !paths.insert(owner.worktree.clone()))
            || !branches.insert((owner.project().map(str::to_owned), owner.branch.clone()))
        {
            bail!("duplicate coordination branch/worktree allocation");
        }
    }
    Ok(Some(data))
}
pub fn valid_cid(cid: &str) -> bool {
    cid.strip_prefix('C')
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
}
fn write(project: &Project, data: &Value, message: &str) -> Result<()> {
    let repo = backend(project)?;
    let previous = repo
        .try_run(&["rev-parse", "--verify", REF])?
        .map(|s| s.trim().to_owned());
    let blob = repo.run_input(
        &["hash-object", "-w", "--stdin"],
        (serde_json::to_string_pretty(data)? + "\n").as_bytes(),
    )?;
    let tree = repo.run_input(
        &["mktree"],
        format!("100644 blob {}\t{FILE}\n", blob.trim()).as_bytes(),
    )?;
    let mut args = vec!["-c", "commit.gpgsign=false", "commit-tree", tree.trim()];
    if let Some(p) = &previous {
        args.extend(["-p", p]);
    }
    let commit = repo.run_input(&args, format!("{message}\n").as_bytes())?;
    let zero = "0".repeat(commit.trim().len());
    repo.run(&[
        "update-ref",
        REF,
        commit.trim(),
        previous.as_deref().unwrap_or(&zero),
    ])?;
    Ok(())
}
pub fn update<T>(
    project: &Project,
    message: &str,
    change: impl FnOnce(&mut Value) -> Result<T>,
) -> Result<T> {
    primary_only(project)?;
    project.mutation_ready()?;
    let held = lock(project)?;
    update_locked(project, &held, message, change)
}
/// The coordination write lock. Hold it across a multi-step operation that
/// must see no other store write, then publish with `update_locked`.
pub fn lock(project: &Project) -> Result<store::Lock> {
    store::lock_file(&backend(project)?.common.join("c-coordination.lock"), true)
}
/// `update` for a caller that already holds `lock`.
pub fn update_locked<T>(
    project: &Project,
    _held: &store::Lock,
    message: &str,
    change: impl FnOnce(&mut Value) -> Result<T>,
) -> Result<T> {
    let mut data=snapshot(project)?.context("coordination not migrated; upgrade all checkout tools, then run c worktree init in primary")?;
    let result = change(&mut data)?;
    write(project, &data, message)?;
    Ok(result)
}
/// Lane-name records in a coordination snapshot: allocator receipts, current
/// owners and owner history.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LaneRecords {
    pub allocations: usize,
    pub owners: usize,
    pub history: usize,
}
impl LaneRecords {
    pub fn total(self) -> usize {
        self.allocations + self.owners + self.history
    }
}
/// Rename every lane field equal to `from`; returns how many changed. Other
/// fields, including worktree paths and purposes that mention the name, stay.
pub fn rename_lane_records(data: &mut Value, from: &str, to: &str) -> Result<LaneRecords> {
    let mut counts = LaneRecords::default();
    let rename = |record: &mut Value| -> bool {
        if record["lane"] == from {
            record["lane"] = json!(to);
            true
        } else {
            false
        }
    };
    for allocation in data["allocator"]["allocations"]
        .as_array_mut()
        .context("coordination allocations must be an array")?
    {
        counts.allocations += usize::from(rename(allocation));
    }
    for owner in data["owners"]
        .as_object_mut()
        .context("coordination owners must be an object")?
        .values_mut()
    {
        counts.owners += usize::from(rename(owner));
        if let Some(history) = owner.get_mut("history").and_then(Value::as_array_mut) {
            for record in history {
                counts.history += usize::from(rename(record));
            }
        }
    }
    Ok(counts)
}
pub(crate) fn backend_repo(project: &Project) -> Result<Option<&GitRepo>> {
    if project.mode.is_shared() {
        project.notes_repo()
    } else {
        project.code_repo()
    }
}
pub fn initialize(project: &Project) -> Result<()> {
    let code = primary_only(project)?;
    project.mutation_ready()?;
    let repo = backend(project)?;
    let _cli = store::lock_file(&repo.common.join("c-allocate-commit.lock"), true)?;
    let _allocator = store::lock_file(&repo.common.join("codex-task-id-allocations.lock"), true)?;
    let _coord = store::lock_file(&repo.common.join("c-coordination.lock"), true)?;
    let ledger = project.notes.join(allocator::LEDGER);
    let mut data = if let Some(mut data) = snapshot(project)? {
        if project.mode == NotesMode::Shared && data["projects"].get(&project.project_id).is_none()
        {
            data["projects"][&project.project_id] = json!(code.common.to_string_lossy());
            write(project, &data, "Attach application project to notes store")?;
        }
        data
    } else {
        let relative = ledger.strip_prefix(&repo.root)?.to_string_lossy();
        if !repo
            .run(&["status", "--porcelain", "--", &relative])?
            .trim()
            .is_empty()
        {
            bail!("commit the legacy allocation ledger before migration")
        }
        let committed = repo.try_run(&["show", &format!("HEAD:{relative}")])?;
        if committed.as_deref() != Some(fs::read_to_string(&ledger)?.as_str()) {
            bail!("allocation ledger must be tracked and committed in the notes repository")
        }
        let allocator: Value =
            serde_json::from_str(committed.as_deref().context("legacy ledger missing")?)?;
        allocator::validate(&allocator)?;
        if allocator::migrated(&allocator) {
            // Never seed a second orphan branch from a retired ledger.
            bail!("{}", allocator::MIGRATED_MISSING)
        }
        allocator::ensure_ahead(&project.notes, &allocator, "allocation ledger")?;
        let mut data = json!({"schema":"c-coordination-v1","allocator":allocator,"owners":{}});
        if project.mode == NotesMode::Shared {
            data["schema"] = json!("c-coordination-v2");
            data["store_id"] = json!(uuid::Uuid::new_v4().to_string());
            data["notes_prefix"] = json!(project.prefix()?);
            data["projects"] = json!({project.project_id.clone():code.common.to_string_lossy()});
        }
        write(
            project,
            &data,
            "Initialize shared C coordination from legacy ledger",
        )?;
        data
    };
    // Idempotent: also retires the stale ledger of an already-migrated repo.
    allocator::mark_migrated(repo, &ledger)?;
    if project.mode == NotesMode::Shared {
        store::atomic_text(
            &code.common.join("c-notes-binding.json"),
            &serde_json::to_string(&json!({
                "project": project.project_id,
                "store": data["store_id"].take(),
                "location": [repo.common.to_string_lossy(), project.prefix()?],
            }))?,
        )?;
    }
    Ok(())
}
/// Publish fresh checkout-local coordination with no allocations, for a
/// project that never had a legacy ledger (`c init`).
pub fn initialize_fresh(project: &Project) -> Result<()> {
    primary_only(project)?;
    if project.mode != NotesMode::CheckoutLocal {
        bail!("fresh coordination supports checkout-local notes only")
    }
    let _coord = lock(project)?;
    if snapshot(project)?.is_some() {
        bail!("{REF} already exists; this repository already has C coordination")
    }
    let data = json!({
        "schema": "c-coordination-v1",
        "allocator": allocator::empty_state(),
        "owners": {},
    });
    write(project, &data, "Initialize C coordination")
}
pub fn reserve(project: &Project, count: u64, lane: &str, purpose: &str) -> Result<Value> {
    update(project, &format!("Reserve {count} C IDs for {lane}"), |d| {
        allocator::ensure_allocatable(
            &project.notes,
            &d["allocator"],
            count,
            "_meta_c_state allocator",
        )?;
        allocator::record(&mut d["allocator"], count, lane, purpose)
    })
}
pub fn ownership(project: &Project) -> Result<Option<Value>> {
    let Some(repo) = project.code_repo()? else {
        return Ok(None);
    };
    if repo.root == repo.primary {
        return Ok(None);
    }
    let branch = repo
        .try_run(&["symbolic-ref", "--quiet", "--short", "HEAD"])?
        .unwrap_or_default();
    let data = snapshot(project)?.unwrap_or_else(|| json!({"owners":{}}));
    let mut matches = Vec::new();
    for (cid, item) in owners(&data)? {
        if resolve(Path::new(owner_text(item, "worktree")?))? == repo.root
            && item["branch"] == branch.trim()
            && (!project.mode.is_shared() || item["project"] == project.project_id)
        {
            let mut item = item.clone();
            item["card"] = json!(cid);
            matches.push(item);
        }
    }
    if matches.len() != 1 {
        bail!(
            "unassigned worktree {}; return to {} and use c worktree assign CID PATH",
            repo.root.display(),
            repo.primary.display()
        )
    }
    Ok(matches.pop())
}
pub fn guard(
    project: &Project,
    card_ids: &[String],
    files: &[PathBuf],
    shared: bool,
) -> Result<Option<Value>> {
    // stamp/todo can edit native Org outside a card project. A detached edit
    // still cannot escape a task checkout by passing another root.
    if !files.is_empty()
        && !project.root.join("notes").exists()
        && !project.root.join(".c.toml").exists()
    {
        if GitRepo::discover(&std::env::current_dir()?)?
            .is_some_and(|caller| caller.root != caller.primary)
        {
            bail!("cross-root mutation from a task worktree is forbidden");
        }
        return Ok(None);
    }
    project.mutation_ready()?;
    let repo = project.code_repo()?;
    let caller = GitRepo::discover(&std::env::current_dir()?)?;
    if let Some(caller) = caller
        && caller.root != caller.primary
        && repo.is_none_or(|r| r.root != caller.root)
    {
        bail!(
            "cross-root mutation from {} is forbidden; return to {}",
            caller.root.display(),
            caller.primary.display()
        )
    }
    let data = snapshot(project)?;
    if project.mode == NotesMode::Shared {
        let r = repo.context("shared code repo")?;
        if data.is_none()
            || !r.common.join("c-notes-binding.json").is_file()
            || data.as_ref().context("shared coordination missing")?["projects"]
                .get(&project.project_id)
                .is_none()
        {
            bail!(
                "shared store not attached; run c worktree init from the primary application checkout"
            )
        }
    }
    let Some(owner) = ownership(project)? else {
        if project.mode == NotesMode::Shared {
            for (cid, item) in owners(data.as_ref().context("shared coordination missing")?)? {
                if !matches!(Phase::read(item)?, Phase::Integrated | Phase::Released)
                    && (card_ids.contains(cid)
                        || files.iter().any(|p| {
                            resolve(p).is_ok_and(|p| p.starts_with(project.notes.join(cid)))
                        }))
                {
                    bail!(
                        "{cid} belongs to {} at {}; mutate it from its assigned checkout",
                        owner_text(item, "branch")?,
                        owner_text(item, "worktree")?
                    )
                }
            }
        }
        return Ok(None);
    };
    let cid = owner_text(&owner, "card")?;
    if shared {
        bail!(
            "{cid} worktree cannot write shared state; return to {}",
            repo.context("application Git repository missing")?
                .primary
                .display()
        )
    }
    if Phase::read(&owner)? != Phase::Assigned {
        bail!(
            "{cid} is {}; return to primary for integration",
            owner["phase"]
        )
    }
    if card_ids.iter().any(|c| c != cid) {
        bail!("worktree owns {cid} only; return to primary for another card")
    }
    let expected = project.notes.join(cid);
    let folder = resolve(&expected)?;
    if folder != expected || !folder.starts_with(&project.notes) {
        bail!("assigned card directory must not alias another path")
    }
    for path in files {
        if !resolve(path)?.starts_with(&folder) {
            bail!("worktree owns {cid} only; cannot mutate {}", path.display())
        }
    }
    Ok(Some(owner))
}
fn properties(text: &str) -> Result<std::collections::BTreeMap<String, String>> {
    let document = crate::org::OrgDocument::parse(text.to_owned())?;
    crate::model::meta_properties(&document)
}

fn start_time(text: &str) -> Option<f64> {
    let doc = crate::org::OrgDocument::parse(text.to_owned()).ok()?;
    crate::activity::card_start_time(&doc)
        .ok()??
        .and_local_timezone(chrono::Local)
        .single()
        .map(|d| d.timestamp() as f64)
}
pub fn assign(project: &Project, cid: &str, worktree: &Path) -> Result<Value> {
    register(project, cid, worktree, false)
}

pub fn reassign(project: &Project, cid: &str, worktree: &Path) -> Result<Value> {
    register(project, cid, worktree, true)
}

fn register(project: &Project, cid: &str, worktree: &Path, reassign: bool) -> Result<Value> {
    let repo = primary_only(project)?;
    let target = resolve(worktree)?;
    let other = GitRepo::discover(&target)?
        .context("assignment needs a linked worktree in this Git repository")?;
    if other.root != target || other.common != repo.common || target == repo.primary {
        bail!("assignment needs a linked worktree in this Git repository")
    }
    let branch = other
        .try_run(&["symbolic-ref", "--quiet", "--short", "HEAD"])?
        .context("assignment needs a task branch checked out in the worktree; HEAD is detached")?
        .trim()
        .to_owned();
    let target_project = Project::new(&target, None)?;
    if project.mode == NotesMode::Shared {
        target_project.mutation_ready()?;
        if target_project.mode != NotesMode::Shared
            || target_project.notes != project.notes
            || target_project.project_id != project.project_id
        {
            bail!("target worktree must attach the registered shared notes store and project")
        }
    }
    let card = target_project.notes.join(cid).join("index.org");
    if !card.is_file() {
        bail!("{cid} contract must exist in the target checkout before assignment")
    }
    let text = fs::read_to_string(&card)?;
    let props = properties(&text)?;
    let started = start_time(&text).or_else(|| {
        fs::read_to_string(project.notes.join(cid).join("index.org"))
            .ok()
            .and_then(|s| start_time(&s))
    });
    let verb = if reassign { "Reassign" } else { "Assign" };
    update(project, &format!("{verb} {cid} to {branch}"), |data| {
        let previous = data["owners"].get(cid).cloned();
        if let Some(owner) = &previous {
            // A released card (open, branch work landed) may take a fresh
            // branch with plain assign; its old owner moves into history.
            let released = Phase::read(owner)? == Phase::Released;
            if !reassign && !released {
                bail!(
                    "card, branch or worktree already allocated; use a fresh task branch/worktree"
                )
            }
            if !released && Phase::read(owner)? != Phase::Assigned {
                bail!("only an assigned card can be reassigned")
            }
            if project.mode == NotesMode::Shared
                && owner["project"].as_str() != Some(project.project_id.as_str())
            {
                bail!("card ownership belongs to another application project")
            }
            let prior_root = PathBuf::from(owner["worktree"].as_str().context("owner worktree")?);
            let primary_card = project.notes.join(cid).join("index.org");
            let prior_card = if project.mode == NotesMode::Shared {
                primary_card.clone()
            } else {
                prior_root
                    .join(project.notes.strip_prefix(&project.root)?)
                    .join(cid)
                    .join("index.org")
            };
            let live_card = if prior_card.is_file() {
                prior_card
            } else if primary_card.is_file() {
                primary_card
            } else {
                card.clone()
            };
            let live_props = properties(&fs::read_to_string(live_card)?)?;
            if matches!(
                live_props.get("TODO_STATE").map(String::as_str),
                Some("DONE" | "CANCELLED")
            ) {
                bail!("terminal cards cannot be reassigned")
            }
            if owner["branch"] == branch
                || (!released && owner["worktree"] == target.to_string_lossy().as_ref())
            {
                bail!("reassignment requires a fresh branch and linked worktree")
            }
        } else if reassign {
            bail!("no existing assignment for {cid}")
        }
        // Branches stay fresh per card in every phase. A worktree is held only
        // while its owner is still assigned, so a long-lived checkout can move
        // to a fresh branch once every earlier owner is completed or integrated.
        let target_path = target.to_string_lossy();
        let mut conflict = false;
        for i in owners(data)?.values() {
            // An unreadable phase is treated as still assigned.
            let live = !matches!(
                Phase::read(i),
                Ok(Phase::Completed | Phase::Integrated | Phase::Released)
            );
            let records = std::iter::once(i).chain(
                i["history"]
                    .as_array()
                    .map(|history| history.iter())
                    .into_iter()
                    .flatten(),
            );
            if live && i["worktree"] == target_path.as_ref() {
                conflict = true;
            }
            // History keeps every branch fresh, but a reassigned owner no
            // longer holds the worktrees it left.
            for old in records {
                if old["branch"] == branch
                    && old["project"].as_str().unwrap_or("") == project.project_id
                {
                    conflict = true;
                }
            }
        }
        if conflict {
            bail!("card, branch or worktree already allocated; use a fresh task branch/worktree")
        }
        let base = repo.run(&["rev-parse", &format!("refs/heads/{branch}")])?;
        // Unknown while primary is detached; never assume a branch name.
        let ahead = match repo.primary_branch()? {
            Some(primary) => repo
                .try_run(&[
                    "rev-list",
                    "--count",
                    &format!("refs/heads/{primary}..refs/heads/{branch}"),
                ])?
                .and_then(|s| s.trim().parse::<u64>().ok()),
            None => None,
        };
        let mut item = json!({
            "branch": branch,
            "worktree": target.to_string_lossy(),
            "phase": Phase::Assigned,
            "lane": props.get("LANE").context("missing card lane")?,
            "base": base.trim(),
            "assigned_at": now(),
            "started_at": started,
            "base_commits": ahead,
        });
        if project.mode == NotesMode::Shared {
            if project.notes.join(cid).is_symlink() {
                bail!("assigned card directory must not alias another path")
            }
            item["project"] = json!(project.project_id);
            item["code_common"] = json!(repo.common.to_string_lossy());
        }
        if let Some(mut old) = previous {
            let mut history = old["history"].as_array().cloned().unwrap_or_default();
            if let Some(object) = old.as_object_mut() {
                object.remove("history");
            }
            history.push(old);
            item["history"] = json!(history);
        }
        data["owners"][cid] = item.clone();
        Ok(item)
    })
}
pub fn branch_card(project: &Project, cid: &str, owner: &Value) -> Result<Option<String>> {
    let (repo, spec) = if project.mode == NotesMode::Shared {
        let r = project
            .notes_repo()?
            .context("notes Git repository missing")?;
        (
            r,
            format!(
                "HEAD:{}",
                project
                    .notes
                    .join(cid)
                    .join("index.org")
                    .strip_prefix(&r.root)?
                    .display()
            ),
        )
    } else {
        let r = project.code_repo()?.context("code Git")?;
        (
            r,
            format!(
                "refs/heads/{}:{}",
                owner["branch"].as_str().context("branch")?,
                project
                    .notes
                    .join(cid)
                    .join("index.org")
                    .strip_prefix(&project.root)?
                    .display()
            ),
        )
    };
    match repo.try_run(&["show", &spec])? {
        Some(text) => Ok(properties(&text)?.remove("TODO_STATE")),
        None => Ok(None),
    }
}
fn terminal(state: Option<&str>) -> bool {
    matches!(state, Some("DONE" | "CANCELLED"))
}
/// Record a durable outcome without switching branches or modifying either index.
/// Shared stores pin notes and implementation evidence independently.
pub fn receipt(
    project: &Project,
    cid: &str,
    action: &str,
    commit: Option<&str>,
    notes_only: bool,
    note: Option<&str>,
) -> Result<Value> {
    let action = ReceiptAction::parse(action)?;
    update(project, &format!("{} {cid}", action.title()), |data| {
        let item = data["owners"]
            .get_mut(cid)
            .context("no ownership registration")?;
        match project.mode {
            NotesMode::Shared => {
                if item["project"] != project.project_id {
                    bail!("card ownership belongs to another application project");
                }
                match action {
                    ReceiptAction::Complete => complete_shared(project, cid, item, notes_only)?,
                    ReceiptAction::Integrate => integrate_shared(project, item, commit)?,
                    ReceiptAction::Release => release(project, cid, item, commit, note)?,
                }
            }
            _ => {
                if notes_only {
                    bail!("--notes-only applies only to shared-notes completion");
                }
                match action {
                    ReceiptAction::Complete => complete_local(project, cid, item)?,
                    ReceiptAction::Integrate => integrate_local(project, cid, item, commit)?,
                    ReceiptAction::Release => release(project, cid, item, commit, note)?,
                }
            }
        }
        Ok(item.clone())
    })
}

#[derive(Clone, Copy)]
enum ReceiptAction {
    Complete,
    Integrate,
    Release,
}
impl ReceiptAction {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "complete" => Ok(Self::Complete),
            "integrate" => Ok(Self::Integrate),
            "release" => Ok(Self::Release),
            _ => bail!("unknown worktree receipt action: {value}"),
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Complete => "Complete",
            Self::Integrate => "Integrate",
            Self::Release => "Release",
        }
    }
}

fn owner_text<'a>(owner: &'a Value, key: &str) -> Result<&'a str> {
    owner[key]
        .as_str()
        .with_context(|| format!("ownership receipt lacks {key}"))
}

fn require_phase(owner: &Value, phase: Phase, message: &str) -> Result<()> {
    if Phase::read(owner)? != phase {
        bail!("{message}");
    }
    Ok(())
}

fn terminal_document(text: &str) -> Result<bool> {
    Ok(terminal(
        properties(text)?.get("TODO_STATE").map(String::as_str),
    ))
}

fn complete_local(project: &Project, cid: &str, owner: &mut Value) -> Result<()> {
    require_phase(
        owner,
        Phase::Assigned,
        "completion requires assigned branch with committed DONE or CANCELLED card",
    )?;
    if !terminal(branch_card(project, cid, owner)?.as_deref()) {
        bail!("completion requires assigned branch with committed DONE or CANCELLED card");
    }
    let code = project.code_repo()?.context("code Git")?;
    let commit = code.run(&[
        "rev-parse",
        "--verify",
        &format!("refs/heads/{}^{{commit}}", owner_text(owner, "branch")?),
    ])?;
    owner["phase"] = json!(Phase::Completed);
    owner["commit"] = json!(commit.trim());
    Ok(())
}

/// Free the worktree of an open card whose branch work already landed on
/// primary. Terminal cards use complete and integrate instead.
fn release(
    project: &Project,
    cid: &str,
    owner: &mut Value,
    commit: Option<&str>,
    note: Option<&str>,
) -> Result<()> {
    require_phase(owner, Phase::Assigned, "release requires assigned work")?;
    if terminal(branch_card(project, cid, owner)?.as_deref()) {
        bail!("{cid} is DONE or CANCELLED; use worktree complete and integrate");
    }
    let note = note
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .context("release requires --note stating why the card stays open")?;
    let code = project.code_repo()?.context("code Git")?;
    let sha = integration_commit(code, commit)?;
    let branch = owner_text(owner, "branch")?;
    if code
        .try_run(&[
            "merge-base",
            "--is-ancestor",
            &format!("refs/heads/{branch}"),
            &sha,
        ])?
        .is_none()
        && code
            .try_run(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ])?
            .is_some()
    {
        bail!("release requires the branch work to be contained in --commit");
    }
    owner["phase"] = json!(Phase::Released);
    owner["released_commit"] = json!(sha);
    owner["release_note"] = json!(note);
    owner["released_at"] = json!(now());
    Ok(())
}

fn integrate_local(
    project: &Project,
    cid: &str,
    owner: &mut Value,
    commit: Option<&str>,
) -> Result<()> {
    let code = project.code_repo()?.context("code Git")?;
    // Landed work whose task branch was deleted never got a completion
    // receipt; the integration commit's terminal card is the evidence.
    let branch_gone = Phase::read(owner)? == Phase::Assigned
        && code
            .try_run(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{}", owner_text(owner, "branch")?),
            ])?
            .is_none();
    if !branch_gone {
        require_phase(
            owner,
            Phase::Completed,
            "integration requires completion receipt and --commit",
        )?;
    }
    let sha = integration_commit(code, commit)?;
    let path = project.notes.join(cid).join("index.org");
    let source = code.run(&[
        "show",
        &format!("{sha}:{}", path.strip_prefix(&project.root)?.display()),
    ])?;
    if !terminal_document(&source)? {
        bail!("integration commit must contain the completed card");
    }
    owner["phase"] = json!(Phase::Integrated);
    owner["integrated_commit"] = json!(sha);
    Ok(())
}

fn complete_shared(
    project: &Project,
    cid: &str,
    owner: &mut Value,
    notes_only: bool,
) -> Result<()> {
    require_phase(owner, Phase::Assigned, "completion requires assigned work")?;
    let notes = project.notes_repo()?.context("notes Git")?;
    let code = project.code_repo()?.context("code Git")?;
    let path = project.notes.join(cid).join("index.org");
    let relative = path.strip_prefix(&notes.root)?.to_string_lossy();
    let source = notes
        .try_run(&["show", &format!("HEAD:{relative}")])?
        .context("completion requires a committed DONE or CANCELLED card in notes Git")?;
    if !terminal_document(&source)? {
        bail!("completion requires a committed DONE or CANCELLED card in notes Git");
    }
    if !notes
        .run(&[
            "status",
            "--porcelain",
            "--",
            &project.notes.join(cid).to_string_lossy(),
        ])?
        .trim()
        .is_empty()
    {
        bail!("commit all completion evidence in the notes card directory");
    }
    let sha = code.run(&[
        "rev-parse",
        "--verify",
        &format!("refs/heads/{}^{{commit}}", owner_text(owner, "branch")?),
    ])?;
    if !notes_only && owner["base"] == sha.trim() {
        bail!("completion requires an implementation commit or explicit --notes-only");
    }
    owner["phase"] = json!(Phase::Completed);
    owner["notes_commit"] = json!(notes.run(&["rev-parse", "HEAD"])?.trim());
    owner["notes_path"] = json!(relative);
    owner["notes_repository"] = json!(notes.root.to_string_lossy());
    owner["notes_only"] = json!(notes_only);
    if !notes_only {
        owner["commit"] = json!(sha.trim());
    }
    Ok(())
}

fn integrate_shared(project: &Project, owner: &mut Value, commit: Option<&str>) -> Result<()> {
    require_phase(
        owner,
        Phase::Completed,
        "integration requires completion receipt",
    )?;
    let evidence: CompletionEvidence =
        serde_json::from_value(owner.clone()).context("invalid completion evidence")?;
    let notes = project.notes_repo()?.context("notes Git")?;
    let code = project.code_repo()?.context("code Git")?;
    let spec = format!(
        "{}:{}",
        evidence
            .notes_commit
            .as_deref()
            .context("completion receipt lacks notes_commit")?,
        evidence
            .notes_path
            .as_deref()
            .context("completion receipt lacks notes_path")?
    );
    let pinned_text = notes
        .try_run(&["show", &spec])?
        .context("pinned notes completion evidence is unavailable")?;
    if !terminal_document(&pinned_text)? {
        bail!("pinned notes completion evidence is unavailable");
    }
    if evidence.notes_only {
        if commit.is_some() {
            bail!("notes-only integration does not take a code commit");
        }
        owner["integrated_notes_commit"] = owner["notes_commit"].clone();
    } else {
        let sha = integration_commit(code, commit)?;
        if code
            .try_run(&[
                "merge-base",
                "--is-ancestor",
                evidence
                    .commit
                    .as_deref()
                    .context("completion receipt lacks implementation commit")?,
                &sha,
            ])?
            .is_none()
        {
            bail!("integration commit must include the completed implementation commit");
        }
        owner["integrated_commit"] = json!(sha);
    }
    owner["phase"] = json!(Phase::Integrated);
    Ok(())
}

fn integration_commit(repo: &GitRepo, commit: Option<&str>) -> Result<String> {
    let commit = commit.context("integration requires --commit")?;
    let sha = repo
        .run(&["rev-parse", &format!("{commit}^{{commit}}")])?
        .trim()
        .to_owned();
    if repo
        .try_run(&["merge-base", "--is-ancestor", &sha, "HEAD"])?
        .is_none()
    {
        bail!("integration commit must be reachable from primary HEAD")
    }
    Ok(sha)
}

pub fn branch_metrics(
    project: &Project,
    branch: &str,
    at: Option<f64>,
    start: Option<&str>,
    started_at: Option<f64>,
    assigned_at: Option<f64>,
    base_commits: Option<u64>,
) -> Result<Value> {
    let mut result = json!({"commits":null,"behind":null,"age_hours":null,"since_start":null});
    let repo = project
        .code_repo()?
        .context("branch metrics require application Git")?;
    // Divergence is measured against the branch the primary checkout has
    // checked out; a detached primary leaves commits/behind unknown.
    let primary = repo.primary_branch()?;
    let main = match &primary {
        Some(name) => {
            result["primary"] = json!(name);
            repo.try_run(&[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{name}^{{commit}}"),
            ])?
        }
        None => None,
    };
    let Some(tip) = repo.try_run(&[
        "rev-parse",
        "--verify",
        &format!("refs/heads/{branch}^{{commit}}"),
    ])?
    else {
        return Ok(result);
    };
    let head = tip.trim();
    let log = repo
        .try_run(&[
            "reflog",
            "show",
            "--date=unix",
            "--format=%H%x09%gD%x09%gs",
            &format!("refs/heads/{branch}"),
        ])?
        .unwrap_or_default();
    let records: Vec<_> = log
        .lines()
        .filter_map(|line| {
            let parts: Vec<_> = line.splitn(3, '\t').collect();
            if parts.len() != 3 {
                return None;
            }
            let timestamp = parts[1]
                .rsplit_once("@{")?
                .1
                .strip_suffix('}')?
                .parse::<f64>()
                .ok()?;
            Some((parts[0], timestamp, parts[2]))
        })
        .collect();
    let mut start = start.map(str::to_owned);
    let mut assigned = assigned_at;
    let mut baseline = base_commits;
    let mut offset = 0;
    if start.is_none() {
        for (sha, when, message) in &records {
            if message.starts_with("branch: Created from ") {
                start = Some((*sha).to_owned());
                assigned = Some(*when);
                baseline = Some(0);
            }
        }
    }
    if let Some(assigned) = assigned {
        for (sha, when, message) in &records {
            // Reflog receipts have whole-second resolution; assignment receipts
            // retain fractions. An event in the assignment second is eligible.
            if *when >= assigned.trunc()
                && message.starts_with("rebase (finish): ")
                && let Some((_, onto)) = message.rsplit_once(" onto ")
            {
                if let Some(base) = &start
                    && repo
                        .try_run(&["merge-base", "--is-ancestor", sha, base])?
                        .is_some()
                {
                    continue;
                }
                start = baseline.map(|_| onto.to_owned());
                offset = baseline.unwrap_or(0);
                break;
            }
        }
    }
    if let Some(start) = start
        && repo
            .try_run(&["merge-base", "--is-ancestor", &start, head])?
            .is_some()
        && let Some(count) = repo
            .try_run(&["rev-list", "--count", &format!("{start}..{head}")])?
            .and_then(|s| s.trim().parse::<u64>().ok())
    {
        result["since_start"] = json!(count.saturating_sub(offset));
    }
    if let Some(started) = started_at {
        result["age_hours"] = json!(((at.unwrap_or_else(now) - started) / 3600.).max(0.));
    }
    if let Some(main) = main
        && let Some(counts) = repo.try_run(&[
            "rev-list",
            "--left-right",
            "--count",
            &format!("{}...{head}", main.trim()),
        ])?
    {
        let mut c = counts
            .split_whitespace()
            .filter_map(|s| s.parse::<u64>().ok());
        if let (Some(behind), Some(commits)) = (c.next(), c.next()) {
            result["behind"] = json!(behind);
            result["commits"] = json!(commits);
        }
    }
    Ok(result)
}
pub fn route_metrics(
    project: &Project,
    cid: &str,
    owner: &Value,
    at: Option<f64>,
) -> Result<Value> {
    let mut started = owner["started_at"].as_f64();
    if started.is_none() {
        let mut paths = Vec::new();
        if project.mode != NotesMode::Shared {
            paths.push(
                PathBuf::from(owner["worktree"].as_str().context("owner worktree")?).join(
                    project
                        .notes
                        .join(cid)
                        .join("index.org")
                        .strip_prefix(&project.root)?,
                ),
            );
        }
        paths.push(project.notes.join(cid).join("index.org"));
        for path in paths {
            if let Ok(text) = fs::read_to_string(path) {
                started = start_time(&text);
                if started.is_some() {
                    break;
                }
            }
        }
        if started.is_none() && project.mode != NotesMode::Shared {
            let relative = project
                .notes
                .join(cid)
                .join("index.org")
                .strip_prefix(&project.root)?
                .to_string_lossy()
                .into_owned();
            if let Some(text) = project
                .code_repo()?
                .context("application Git repository missing")?
                .try_run(&[
                    "show",
                    &format!("refs/heads/{}:{relative}", owner_text(owner, "branch")?),
                ])?
            {
                started = start_time(&text)
            }
        }
    }
    branch_metrics(
        project,
        owner["branch"].as_str().context("owner branch")?,
        at,
        owner["base"].as_str(),
        started,
        owner["assigned_at"].as_f64(),
        owner["base_commits"].as_u64(),
    )
}
pub fn branch_summary(metrics: &Value) -> String {
    let commits = metrics["commits"]
        .as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "unknown".into());
    let behind = metrics["behind"]
        .as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "unknown".into());
    let since = metrics["since_start"]
        .as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "unknown".into());
    let age = metrics["age_hours"]
        .as_f64()
        .map(|n| format!("{n:.1}h since started"))
        .unwrap_or_else(|| "start time unknown".into());
    let primary = metrics["primary"].as_str().unwrap_or("primary");
    format!(
        "{commits} {} ahead {primary}, {age}, {behind} behind {primary}, {since} {} since start",
        if commits == "1" { "commit" } else { "commits" },
        if since == "1" { "commit" } else { "commits" }
    )
}
pub fn route_lines(project: &Project, item: &Value) -> Result<Vec<String>> {
    let metrics = if item["branch_metrics"].is_object() {
        item["branch_metrics"].clone()
    } else {
        route_metrics(project, item["card"].as_str().unwrap_or(""), item, None)?
    };
    Ok(vec![
        format!(
            "  - Branch :: {} ({})",
            item["branch"].as_str().unwrap_or(""),
            branch_summary(&metrics)
        ),
        format!(
            "  - Worktree :: {}",
            item["worktree"].as_str().unwrap_or("")
        ),
        format!(
            "  - Integration :: {}",
            if item["awaiting_integration"] == true {
                "awaiting integration"
            } else {
                item["phase"].as_str().unwrap_or("")
            }
        ),
    ])
}

pub fn routes(
    project: &Project,
    cards: &[crate::model::Card],
) -> Result<std::collections::BTreeMap<String, Value>> {
    let data = snapshot(project)?.unwrap_or_else(|| json!({"owners":{}}));
    let local_cards: std::collections::HashMap<_, _> =
        cards.iter().map(|card| (card.id, card)).collect();
    let mut out = std::collections::BTreeMap::new();
    for (cid, item) in owners(&data)? {
        if project.mode.is_shared() && item["project"] != project.project_id {
            continue;
        }
        if matches!(Phase::read(item)?, Phase::Integrated | Phase::Released) {
            continue;
        }
        let pending = Phase::read(item)? == Phase::Completed
            || terminal(branch_card(project, cid, item)?.as_deref());
        let local = local_cards
            .get(&cid.parse::<crate::model::CardId>()?)
            .copied();
        if pending || local.is_some_and(|card| card.todo == crate::model::Lifecycle::Started) {
            let mut item = item.clone();
            item["card"] = json!(cid);
            item["awaiting_integration"] = json!(pending);
            item["branch_metrics"] = route_metrics(project, cid, &item, None)?;
            out.insert(cid.clone(), item);
        }
    }
    Ok(out)
}

/// An ownership-checked explicit route, with the checkout that owns its packet.
pub struct DispatchTarget {
    pub card: Option<String>,
    pub message: String,
    pub packet_root: PathBuf,
}

/// An explicit target must not erase a task caller's ownership boundary.
/// This is read-only: inspection commands and mutation preflight are separate.
pub fn dispatch_caller(
    project: &Project,
    caller_directory: &Path,
) -> Result<Option<DispatchTarget>> {
    let Some(caller) = GitRepo::discover(caller_directory)? else {
        return Ok(None);
    };
    if caller.root == caller.primary
        || project
            .code_repo()?
            .is_some_and(|target| target.root == caller.root)
    {
        return Ok(None);
    }
    // Resolve the caller's own attachment, never the target's notes override.
    let caller_project = Project::discover(caller_directory, false, None).with_context(|| {
        format!(
            "cannot resolve task caller {}; return to {}",
            caller.root.display(),
            caller.primary.display()
        )
    })?;
    let owner = ownership(&caller_project)?.context("task caller ownership")?;
    let cid = owner_text(&owner, "card")?;
    let card = if Phase::read(&owner)? == Phase::Assigned {
        Some(crate::model::read_card(&caller_project.notes.join(cid).join("index.org"))?.0)
    } else {
        None
    };
    if Phase::read(&owner)? != Phase::Assigned || card.as_ref().is_some_and(|c| c.todo.terminal()) {
        return Ok(Some(stopped_dispatch(
            &caller_project,
            cid,
            card.as_ref()
                .is_some_and(|c| c.todo == crate::model::Lifecycle::Cancelled),
        )?));
    }
    bail!(
        "cross-root dispatch from {} is forbidden; worktree owns {cid}; return to {}",
        caller.root.display(),
        caller.primary.display()
    )
}

fn stopped_dispatch(project: &Project, cid: &str, cancelled: bool) -> Result<DispatchTarget> {
    let primary = &project.code_repo()?.context("code Git")?.primary;
    let label = if cancelled { "cancelled" } else { "complete" };
    Ok(DispatchTarget {
        card: None,
        message: format!(
            "{cid} {label}/awaiting integration; return to {}; no next dispatch here",
            primary.display()
        ),
        packet_root: project.root.clone(),
    })
}

pub fn dispatch_target(
    project: &Project,
    graph: &crate::scheduling::Graph,
    requested: &str,
    _lane: Option<&str>,
) -> Result<DispatchTarget> {
    if requested.is_empty() {
        bail!("c go requires a card ID; use c next to inspect work");
    }
    let cid: crate::model::CardId = requested.parse()?;
    if let Some(owner) = ownership(project)? {
        return dispatch_owned(project, graph, cid, &owner);
    }
    let data = snapshot(project)?.unwrap_or_else(|| json!({"owners": {}}));
    let assignment = data["owners"].get(cid.to_string());
    match graph.get(cid) {
        Ok(card) if card.todo.terminal() => Ok(DispatchTarget {
            card: None,
            message: format!(
                "{cid} is {}; inspect its result rather than starting it",
                card.todo.label()
            ),
            packet_root: project.root.clone(),
        }),
        Ok(_) => dispatch_primary(project, cid, assignment),
        Err(_) if assignment.is_some() => dispatch_primary(project, cid, assignment),
        Err(_) => bail!("unknown card: {cid}"),
    }
}

fn dispatch_owned(
    project: &Project,
    graph: &crate::scheduling::Graph,
    requested: crate::model::CardId,
    owner: &Value,
) -> Result<DispatchTarget> {
    let cid = owner_text(owner, "card")?;
    let primary = &project.code_repo()?.context("code Git")?.primary;
    if requested.to_string() != cid {
        bail!(
            "worktree owns {cid}; return to {} to dispatch another card",
            primary.display()
        );
    }
    let card = if Phase::read(owner)? == Phase::Assigned {
        Some(graph.get(requested)?)
    } else {
        None
    };
    if Phase::read(owner)? != Phase::Assigned || card.is_some_and(|card| card.todo.terminal()) {
        return stopped_dispatch(
            project,
            cid,
            card.is_some_and(|card| card.todo == crate::model::Lifecycle::Cancelled),
        );
    }
    Ok(DispatchTarget {
        card: Some(cid.to_owned()),
        message: format!(
            "Continue {cid} on {} at {}",
            owner_text(owner, "branch")?,
            owner_text(owner, "worktree")?
        ),
        packet_root: project.root.clone(),
    })
}

fn dispatch_primary(
    project: &Project,
    cid: crate::model::CardId,
    assignment: Option<&Value>,
) -> Result<DispatchTarget> {
    let assignment = match assignment {
        Some(owner) if !matches!(Phase::read(owner)?, Phase::Integrated | Phase::Released) => {
            Some(owner)
        }
        _ => None,
    };
    let Some(owner) = assignment else {
        return Ok(DispatchTarget {
            card: Some(cid.to_string()),
            message: format!("Selected {cid}; read its scope and gate before starting"),
            packet_root: project.root.clone(),
        });
    };
    if project.mode == NotesMode::Shared && owner["project"] != project.project_id {
        return Ok(DispatchTarget {
            card: None,
            message: format!(
                "{cid} belongs to application {}; select that application explicitly",
                owner_text(owner, "project")?
            ),
            packet_root: project.root.clone(),
        });
    }
    let branch = owner_text(owner, "branch")?;
    let worktree = owner_text(owner, "worktree")?;
    let pending = Phase::read(owner)? == Phase::Completed
        || terminal(branch_card(project, &cid.to_string(), owner)?.as_deref());
    Ok(DispatchTarget {
        card: (!pending).then(|| cid.to_string()),
        message: if pending {
            format!("{cid} awaiting integration from {branch} at {worktree}")
        } else {
            format!("Continue {cid} on {branch} at {worktree}")
        },
        packet_root: PathBuf::from(worktree),
    })
}

fn owners(data: &Value) -> Result<&serde_json::Map<String, Value>> {
    data["owners"]
        .as_object()
        .context("coordination owners must be an object")
}
