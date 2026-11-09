//! Permanent contiguous ID reservations. Allocator state lives in the
//! `_meta_c_state` coordination branch; this module validates it and records
//! reservations, and the coordination module publishes them.
use crate::{coordination, project::Project};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{fs, path::Path};
pub const SCHEMA: &str = "codex-task-id-allocations-v1";
const SOURCE: &str = "_meta_c_state allocator";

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
pub fn ensure_ahead(notes: &Path, state: &Value) -> Result<()> {
    let next = state["next_id"]
        .as_u64()
        .context("allocator state lacks next ID")?;
    if let Some(max) = max_card(notes)?
        && max >= next
    {
        bail!(
            "{SOURCE} is stale: next ID C{next} is not above existing card C{max}; \
             fetch the latest _meta_c_state or allocate from the primary checkout"
        )
    }
    Ok(())
}

/// Every allocation guard that must hold before a reservation is published.
pub fn ensure_allocatable(notes: &Path, state: &Value, count: u64) -> Result<()> {
    let first = state["next_id"]
        .as_u64()
        .context("allocator state lacks next ID")?;
    for id in first..first.saturating_add(count) {
        if notes.join(format!("C{id}")).exists() {
            bail!(
                "card directory C{id} already exists; refusing to reserve it from the {SOURCE}; \
                 fetch the latest _meta_c_state or allocate from the primary checkout"
            )
        }
    }
    ensure_ahead(notes, state)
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
/// ID keeps its receipts. A `legacy-bootstrap` allocation records IDs issued
/// before the store kept per-reservation receipts and stays valid data.
pub fn validate(state: &Value) -> Result<()> {
    if state["schema"] != SCHEMA {
        bail!("state must use schema {SCHEMA}")
    }
    let allocations = state["allocations"]
        .as_array()
        .context("state must contain an allocations list")?;
    if allocations.is_empty() && state["next_id"].as_u64() != Some(1) {
        bail!("state that has issued IDs must keep their allocations")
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
/// Validate the allocator state for `c check`. A project without
/// `_meta_c_state` stays readable; allocation reports how to create it.
pub fn check(project: &Project) -> Result<()> {
    match coordination::snapshot(project)? {
        Some(state) => ensure_ahead(&project.notes, &state["allocator"]),
        None => Ok(()),
    }
}
/// The current allocator state, which must exist on `_meta_c_state`.
pub fn read(project: &Project) -> Result<Value> {
    let state = coordination::require(project)?;
    ensure_ahead(&project.notes, &state["allocator"])?;
    Ok(state["allocator"].clone())
}
pub fn reserve(project: &Project, count: u64, lane: &str, purpose: &str) -> Result<Value> {
    coordination::reserve(project, count, lane, purpose)
}
pub fn display_range(first: u64, last: u64) -> String {
    if first == last {
        format!("C{first}")
    } else {
        format!("C{first}-C{last}")
    }
}
/// Exercise the real reservation path in a scratch repository: concurrent
/// reservations under the coordination lock and compare-and-swap publish,
/// the stale-state guards, and allocator-state validation.
pub fn self_test() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for args in [
        &["init", "--quiet"][..],
        &["config", "user.name", "c allocator self-test"],
        &["config", "user.email", "self-test@localhost"],
        &["config", "commit.gpgsign", "false"],
    ] {
        crate::git::run(root, args).context("prepare self-test repository")?;
    }
    fs::create_dir(root.join("notes"))?;
    coordination::publish_fresh(&Project::new(root, None)?)?;
    let mut handles = Vec::new();
    for (index, count) in [1, 3, 2, 4, 1, 2, 3, 1].into_iter().enumerate() {
        let root = root.to_path_buf();
        handles.push(std::thread::spawn(move || -> Result<Value> {
            let project = Project::new(&root, None)?;
            let held = coordination::lock(&project)?;
            coordination::reserve_locked(&project, &held, count, "test", &format!("worker {index}"))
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
    let mut next = 1;
    for (first, last) in ranges {
        if first != next {
            bail!("concurrent reservation gap")
        }
        next = last + 1;
    }
    let project = Project::new(root, None)?;
    let final_state = read(&project)?;
    validate(&final_state)?;
    if next != 18 || final_state["next_id"] != 18 {
        bail!("concurrent reservation count mismatch")
    }
    // A card directory at or beyond next_id means the state is stale.
    for (id, message) in [(18, "already exists"), (23, "is stale")] {
        let card = project.notes.join(format!("C{id}"));
        fs::create_dir(&card)?;
        let held = coordination::lock(&project)?;
        match coordination::reserve_locked(&project, &held, 1, "test", "stale") {
            Err(error) if error.to_string().contains(message) => {}
            _ => bail!("stale allocator state reserved an existing card ID"),
        }
        fs::remove_dir(card)?;
    }
    if read(&project)?["next_id"] != 18 {
        bail!("a refused reservation changed the allocator state")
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
    // Stores that predate per-reservation receipts open with a bootstrap range.
    let mut bootstrapped = json!({
        "schema": SCHEMA,
        "next_id": 4,
        "allocations": [{
            "sequence": 1, "kind": "legacy-bootstrap", "first": 1, "last": 3,
            "count": 3, "lane": "main", "purpose": "bootstrap",
        }],
    });
    if record(&mut bootstrapped, 1, "test", "after bootstrap")?["first"] != 4 {
        bail!("bootstrap allocation state did not continue after its range")
    }
    Ok(())
}
