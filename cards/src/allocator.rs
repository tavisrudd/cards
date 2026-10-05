//! Permanent contiguous ID reservations with Python-compatible ledger validation.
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
pub fn validate(state: &Value) -> Result<()> {
    if state["schema"] != SCHEMA {
        bail!("state must use schema {SCHEMA}")
    }
    let allocations = state["allocations"]
        .as_array()
        .filter(|a| !a.is_empty())
        .context("state must contain at least the legacy bootstrap allocation")?;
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
    let _lock = store::lock_file(lock, true)?;
    let mut state: Value = serde_json::from_str(&fs::read_to_string(state_path)?)?;
    let result = record(&mut state, count, lane, purpose)?;
    store::atomic_text(state_path, &(serde_json::to_string_pretty(&state)? + "\n"))?;
    Ok(result)
}
pub fn read(project: &Project) -> Result<Value> {
    if let Some(state) = coordination::snapshot(project)? {
        return Ok(state["allocator"].clone());
    }
    let path = project.notes.join("codex-task-id-allocations.json");
    let lock = project
        .notes_repo()?
        .map(|r| r.common.join("codex-task-id-allocations.lock"))
        .unwrap_or_else(|| path.with_extension("lock"));
    let _lock = store::lock_file(&lock, false)?;
    let state = serde_json::from_str(&fs::read_to_string(path)?)?;
    validate(&state)?;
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
    let ledger = project.notes.join("codex-task-id-allocations.json");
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
    let result = reserve_legacy(
        &ledger,
        &repo.common.join("codex-task-id-allocations.lock"),
        count,
        lane,
        purpose,
    )?;
    if commit_legacy {
        repo.run(&[
            "commit",
            "--only",
            "-m",
            &format!(
                "Reserve {} for {lane}",
                display_range(
                    result["first"].as_u64().unwrap(),
                    result["last"].as_u64().unwrap()
                )
            ),
            "--",
            &relative,
        ])?;
    }
    Ok(result)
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
    let final_state: Value = serde_json::from_str(&fs::read_to_string(state)?)?;
    validate(&final_state)?;
    if next != 19 || final_state["next_id"] != 19 {
        bail!("concurrent reservation count mismatch")
    }
    Ok(())
}
