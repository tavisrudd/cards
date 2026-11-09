//! Permanent contiguous ID reservations with persistent ledger validation.
//! Migrated stores publish reservations on the coordination orphan branch;
//! legacy creation optionally commits only the ledger, preserving staged work.
use crate::{
    coordination,
    project::{NotesMode, Project},
    store,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{fs, path::Path};
pub const SCHEMA: &str = "codex-task-id-allocations-v1";
/// Optional ledger field written by `c worktree init`. Older readers ignore
/// unknown top-level fields, so a marked ledger still validates everywhere.
pub const MIGRATED_FIELD: &str = "migrated_to";
pub const MIGRATED_TARGET: &str = "_meta_c_state";
pub const MIGRATED_MISSING: &str = "coordination migrated to _meta_c_state, which is missing here; fetch _meta_c_state or allocate from the primary checkout";
pub const LEDGER: &str = "codex-task-id-allocations.json";

/// True when the legacy ledger has been retired in favour of `_meta_c_state`.
pub fn migrated(state: &Value) -> bool {
    !state[MIGRATED_FIELD].is_null()
}

/// Highest `C<number>` directory directly under the notes store.
pub fn max_card(notes: &Path) -> Result<Option<u64>> {
    let mut max = None;
    let entries = match fs::read_dir(notes) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix('C'))
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok())
        else {
            continue;
        };
        if entry.path().is_dir() {
            max = max.max(Some(id));
        }
    }
    Ok(max)
}

/// Refuse allocation state whose next ID does not exceed every existing card
/// directory (which include the protected synthetic examples).
pub fn ensure_ahead(notes: &Path, state: &Value, source: &str) -> Result<()> {
    let next = state["next_id"].as_u64().context("ledger lacks next ID")?;
    if let Some(max) = max_card(notes)?
        && max >= next
    {
        bail!(
            "{source} is stale: next ID C{next} is not above existing card C{max}; \
             if this checkout lacks _meta_c_state, fetch _meta_c_state or allocate from the primary checkout"
        )
    }
    Ok(())
}

/// Every allocation guard that must hold before a reservation is published.
pub fn ensure_allocatable(notes: &Path, state: &Value, count: u64, source: &str) -> Result<()> {
    if migrated(state) {
        bail!("{MIGRATED_MISSING}")
    }
    let first = state["next_id"].as_u64().context("ledger lacks next ID")?;
    for id in first..first.saturating_add(count) {
        if notes.join(format!("C{id}")).exists() {
            bail!(
                "card directory C{id} already exists; refusing to reserve it from the {source}; \
                 if this checkout lacks _meta_c_state, fetch _meta_c_state or allocate from the primary checkout"
            )
        }
    }
    ensure_ahead(notes, state, source)
}
pub fn valid_lane(lane: &str) -> bool {
    !lane.is_empty()
        && lane
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && lane
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
/// Allocator state for a project that has issued no IDs: `c init` publishes
/// it so the first reservation is C1.
pub fn empty_state() -> Value {
    json!({"schema": SCHEMA, "next_id": 1, "allocations": []})
}
/// Validate allocator state. Allocations must be contiguous from C1; an empty
/// list is valid only while `next_id` is 1, so any state that has issued an
/// ID keeps its receipts.
pub fn validate(state: &Value) -> Result<()> {
    if state["schema"] != SCHEMA {
        bail!("state must use schema {SCHEMA}")
    }
    let allocations = state["allocations"]
        .as_array()
        .context("state must contain an allocations list")?;
    if allocations.is_empty() && state["next_id"].as_u64() != Some(1) {
        bail!("state must contain at least the legacy bootstrap allocation")
    }
    let mut first = 1u64;
    for (index, item) in allocations.iter().enumerate() {
        let object = item.as_object().context("allocation is not an object")?;
        if object.len() != 7
            || [
                "sequence", "kind", "first", "last", "count", "lane", "purpose",
            ]
            .iter()
            .any(|k| !object.contains_key(*k))
        {
            bail!("allocation {} has invalid fields", index + 1)
        }
        let count = item["count"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("invalid count")?;
        let last = first
            .checked_add(count - 1)
            .context("allocation overflow")?;
        if item["sequence"].as_u64() != Some((index + 1) as u64)
            || item["first"].as_u64() != Some(first)
            || item["last"].as_u64() != Some(last)
        {
            bail!("allocation {} is noncontiguous or malformed", index + 1)
        }
        if !matches!(
            item["kind"].as_str(),
            Some("legacy-bootstrap" | "reservation")
        ) {
            bail!("invalid allocation kind")
        }
        if !item["lane"].as_str().is_some_and(valid_lane) {
            bail!("invalid allocation lane")
        }
        if !item["purpose"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        {
            bail!("empty allocation purpose")
        }
        first = last.checked_add(1).context("allocation overflow")?;
    }
    if state["next_id"].as_u64() != Some(first) {
        bail!("next_id must be {first}")
    }
    if let Some(target) = state.get(MIGRATED_FIELD)
        && target != MIGRATED_TARGET
    {
        bail!("{MIGRATED_FIELD} must be {MIGRATED_TARGET}")
    }
    Ok(())
}
pub fn record(state: &mut Value, count: u64, lane: &str, purpose: &str) -> Result<Value> {
    let purpose = purpose.split_whitespace().collect::<Vec<_>>().join(" ");
    if count == 0 {
        bail!("count must be positive")
    }
    if !valid_lane(lane) {
        bail!("lane must contain lowercase letters, digits, or internal hyphens")
    }
    if purpose.is_empty() || purpose.chars().count() > 240 {
        bail!("purpose must contain 1 to 240 normalized characters")
    }
    validate(state)?;
    let first = state["next_id"].as_u64().unwrap();
    let last = first
        .checked_add(count - 1)
        .context("allocation overflow")?;
    let allocation = json!({
        "sequence": state["allocations"].as_array().unwrap().len() + 1,
        "kind": "reservation",
        "first": first,
        "last": last,
        "count": count,
        "lane": lane,
        "purpose": purpose,
    });
    state["allocations"]
        .as_array_mut()
        .unwrap()
        .push(allocation.clone());
    state["next_id"] = json!(last.checked_add(1).context("allocation overflow")?);
    validate(state)?;
    Ok(allocation)
}
pub fn reserve_legacy(
    state_path: &Path,
    lock: &Path,
    count: u64,
    lane: &str,
    purpose: &str,
) -> Result<Value> {
    reserve_legacy_with(
        state_path,
        lock,
        count,
        lane,
        purpose,
        |state| {
            ensure_allocatable(
                state_path.parent().context("ledger has no directory")?,
                state,
                count,
                "allocation ledger",
            )
        },
        |_| Ok(()),
    )
}
/// Reserve under the allocator lock. `guard` sees the state before recording;
/// `publish` runs after the ledger write while the lock is still held, and a
/// publish failure restores the ledger's before-image.
pub fn reserve_legacy_with(
    state_path: &Path,
    lock: &Path,
    count: u64,
    lane: &str,
    purpose: &str,
    guard: impl FnOnce(&Value) -> Result<()>,
    publish: impl FnOnce(&Value) -> Result<()>,
) -> Result<Value> {
    let _lock = store::lock_file(lock, true)?;
    let before = fs::read_to_string(state_path)?;
    let mut state: Value = serde_json::from_str(&before)?;
    validate(&state)?;
    guard(&state)?;
    let result = record(&mut state, count, lane, purpose)?;
    store::atomic_text(state_path, &(serde_json::to_string_pretty(&state)? + "\n"))?;
    if let Err(error) = publish(&result) {
        store::atomic_text(state_path, &before)
            .context("restore allocation ledger after failed publication")?;
        return Err(error);
    }
    Ok(result)
}
/// Validate the authoritative allocation state for `c check`. A retired
/// (migrated) ledger is not authoritative; allocation refuses it instead.
pub fn check(project: &Project) -> Result<()> {
    if let Some(state) = coordination::snapshot(project)? {
        return ensure_ahead(
            &project.notes,
            &state["allocator"],
            "_meta_c_state allocator",
        );
    }
    let path = project.notes.join(LEDGER);
    if !path.is_file() {
        return Ok(());
    }
    let state = read_ledger(project, &path)?;
    if migrated(&state) {
        return Ok(());
    }
    ensure_ahead(&project.notes, &state, "allocation ledger")
}
fn read_ledger(project: &Project, path: &Path) -> Result<Value> {
    let lock = project
        .notes_repo()?
        .map(|r| r.common.join("codex-task-id-allocations.lock"))
        .unwrap_or_else(|| path.with_extension("lock"));
    let _lock = store::lock_file(&lock, false)?;
    let state = serde_json::from_str(&fs::read_to_string(path)?)?;
    validate(&state)?;
    Ok(state)
}
pub fn read(project: &Project) -> Result<Value> {
    if let Some(state) = coordination::snapshot(project)? {
        ensure_ahead(
            &project.notes,
            &state["allocator"],
            "_meta_c_state allocator",
        )?;
        return Ok(state["allocator"].clone());
    }
    let state = read_ledger(project, &project.notes.join(LEDGER))?;
    if migrated(&state) {
        bail!("{MIGRATED_MISSING}")
    }
    ensure_ahead(&project.notes, &state, "allocation ledger")?;
    Ok(state)
}
pub fn reserve(
    project: &Project,
    count: u64,
    lane: &str,
    purpose: &str,
    commit_legacy: bool,
) -> Result<Value> {
    coordination::primary_only(project)?;
    project.mutation_ready()?;
    if coordination::snapshot(project)?.is_some() {
        return coordination::reserve(project, count, lane, purpose);
    }
    if project.mode == NotesMode::Shared {
        bail!("shared coordination not initialized; run c worktree init")
    }
    let repo = project
        .notes_repo()?
        .context("project has no C allocation ledger or Git repository")?;
    let ledger = project.notes.join(LEDGER);
    let relative = ledger.strip_prefix(&repo.root)?.to_string_lossy();
    let _commit_lock = if commit_legacy {
        Some(store::lock_file(
            &repo.common.join("c-allocate-commit.lock"),
            true,
        )?)
    } else {
        None
    };
    if commit_legacy {
        if !repo
            .run(&["status", "--porcelain", "--", &relative])?
            .trim()
            .is_empty()
        {
            bail!("allocation ledger is dirty; commit or resolve it first")
        }
        if repo
            .try_run(&["cat-file", "-e", &format!("HEAD:{relative}")])?
            .is_none()
        {
            bail!("allocation ledger must be tracked and committed")
        }
    }
    reserve_legacy_with(
        &ledger,
        &repo.common.join("codex-task-id-allocations.lock"),
        count,
        lane,
        purpose,
        |state| {
            // `c worktree init` holds this lock while it migrates; a reserve
            // that waited for it must not issue IDs from the retired ledger.
            if coordination::snapshot(project)?.is_some() {
                bail!(
                    "coordination migrated to _meta_c_state while this reservation waited; retry the command"
                )
            }
            ensure_allocatable(&project.notes, state, count, "allocation ledger")
        },
        |result| {
            if !commit_legacy {
                return Ok(());
            }
            let message = format!(
                "Reserve {} for {lane}",
                display_range(
                    result["first"]
                        .as_u64()
                        .context("reservation lacks first ID")?,
                    result["last"]
                        .as_u64()
                        .context("reservation lacks last ID")?
                )
            );
            commit_only(repo, &relative, &message)
                .context("commit allocation ledger; the reservation was rolled back")
        },
    )
}
/// Commit one ledger path without signing or hooks, like the orphan write.
pub fn commit_only(repo: &crate::git::GitRepo, relative: &str, message: &str) -> Result<()> {
    repo.run(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--no-verify",
        "--only",
        "-m",
        message,
        "--",
        relative,
    ])?;
    Ok(())
}
/// Mark a tracked legacy ledger as migrated and commit only that file, so
/// checkouts without `_meta_c_state` refuse it. Idempotent; a failed commit
/// restores the ledger. Callers hold the allocator locks.
pub fn mark_migrated(repo: &crate::git::GitRepo, ledger: &Path) -> Result<bool> {
    if !ledger.is_file() {
        return Ok(false);
    }
    let relative = ledger.strip_prefix(&repo.root)?.to_string_lossy();
    let before = fs::read_to_string(ledger)?;
    let mut state: Value = serde_json::from_str(&before)?;
    validate(&state)?;
    if migrated(&state) {
        return Ok(false);
    }
    if repo
        .try_run(&["cat-file", "-e", &format!("HEAD:{relative}")])?
        .is_none()
    {
        // An untracked ledger never reaches another checkout.
        return Ok(false);
    }
    if !repo
        .run(&["status", "--porcelain", "--", &relative])?
        .trim()
        .is_empty()
    {
        bail!("commit the legacy allocation ledger, then rerun c worktree init to mark it migrated")
    }
    state[MIGRATED_FIELD] = json!(MIGRATED_TARGET);
    validate(&state)?;
    store::atomic_text(ledger, &(serde_json::to_string_pretty(&state)? + "\n"))?;
    if let Err(error) = commit_only(
        repo,
        &relative,
        "Mark allocation ledger migrated to _meta_c_state",
    ) {
        store::atomic_text(ledger, &before)
            .context("restore allocation ledger after failed migration mark")?;
        return Err(error.context("commit migrated allocation ledger marker"));
    }
    Ok(true)
}
pub fn display_range(first: u64, last: u64) -> String {
    if first == last {
        format!("C{first}")
    } else {
        format!("C{first}-C{last}")
    }
}
pub fn self_test() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let state = temp.path().join("state.json");
    let lock = temp.path().join("state.lock");
    store::atomic_text(
        &state,
        &serde_json::to_string(&json!({
            "schema": SCHEMA,
            "next_id": 2,
            "allocations": [{
                "sequence": 1,
                "kind": "legacy-bootstrap",
                "first": 1,
                "last": 1,
                "count": 1,
                "lane": "legacy",
                "purpose": "test bootstrap",
            }],
        }))?,
    )?;
    let mut handles = Vec::new();
    for (index, count) in [1, 3, 2, 4, 1, 2, 3, 1].into_iter().enumerate() {
        let s = state.clone();
        let l = lock.clone();
        handles.push(std::thread::spawn(move || {
            reserve_legacy(&s, &l, count, "test", &format!("worker {index}"))
        }));
    }
    let mut ranges = Vec::new();
    for h in handles {
        let item = h
            .join()
            .map_err(|_| anyhow::anyhow!("allocator worker failed"))??;
        ranges.push((
            item["first"].as_u64().unwrap(),
            item["last"].as_u64().unwrap(),
        ));
    }
    ranges.sort();
    let mut next = 2;
    for (first, last) in ranges {
        if first != next {
            bail!("concurrent reservation gap")
        }
        next = last + 1;
    }
    let final_state: Value = serde_json::from_str(&fs::read_to_string(&state)?)?;
    validate(&final_state)?;
    if next != 19 || final_state["next_id"] != 19 {
        bail!("concurrent reservation count mismatch")
    }
    // A card directory at or beyond next_id means the ledger is stale.
    for (id, message) in [(19, "already exists"), (24, "is stale")] {
        let card = temp.path().join(format!("C{id}"));
        fs::create_dir(&card)?;
        match reserve_legacy(&state, &lock, 1, "test", "stale") {
            Err(error) if error.to_string().contains(message) => {}
            _ => bail!("stale ledger reserved an existing card ID"),
        }
        fs::remove_dir(card)?;
    }
    let mut retired = final_state;
    retired[MIGRATED_FIELD] = json!(MIGRATED_TARGET);
    store::atomic_text(&state, &serde_json::to_string(&retired)?)?;
    match reserve_legacy(&state, &lock, 1, "test", "retired") {
        Err(error) if error.to_string() == MIGRATED_MISSING => {}
        _ => bail!("migrated ledger accepted a reservation"),
    }
    // A fresh state issues C1 first; an empty list that skipped IDs is invalid.
    let mut fresh = empty_state();
    if record(&mut fresh, 1, "test", "first")?["first"] != 1 {
        bail!("fresh allocator state did not issue C1")
    }
    let mut skipped = empty_state();
    skipped["next_id"] = json!(5);
    if validate(&skipped).is_ok() {
        bail!("empty allocator state accepted a skipped next ID")
    }
    Ok(())
}
