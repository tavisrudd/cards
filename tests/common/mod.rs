//! Fixture helpers shared by the contract tests. Each test crate uses a
//! subset, so unused helpers are expected in any one of them.
#![allow(dead_code)]

use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// The `* COMMENT meta` heading every lane entry carries: it declares the
/// scheduling lane format and gives the lane a unique Org ID.
pub fn lane_meta(lane: &str) -> String {
    format!(
        "* COMMENT meta\n:PROPERTIES:\n:ID: org:lane-meta-{lane}\n:ADDED: [2026-10-04 Sun]\n:SCHEDULING_SCHEMA: 1\n:END:\n"
    )
}

/// A lane entry: `body` followed by the lane metadata heading.
pub fn lane_index(lane: &str, body: &str) -> String {
    let separator = if body.is_empty() || body.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{body}{separator}{}", lane_meta(lane))
}

/// A lane entry whose `sequence.org` is an active dispatch plan.
pub fn active_sequence_lane_index(lane: &str, body: &str) -> String {
    lane_index(lane, body).replace(
        ":SCHEDULING_SCHEMA: 1\n",
        ":SCHEDULING_SCHEMA: 1\n:SEQUENCE_MODE: active\n",
    )
}

/// Allocator state whose next ID is `next_id`; earlier IDs are covered by a
/// single bootstrap allocation, as in stores that predate reservations.
pub fn allocator_state(next_id: u64) -> Value {
    let allocations = if next_id > 1 {
        json!([{
            "sequence": 1,
            "kind": "legacy-bootstrap",
            "first": 1,
            "last": next_id - 1,
            "count": next_id - 1,
            "lane": "main",
            "purpose": "fixture bootstrap",
        }])
    } else {
        json!([])
    };
    json!({
        "schema": "codex-task-id-allocations-v1",
        "next_id": next_id,
        "allocations": allocations,
    })
}

/// Publish checkout-local `_meta_c_state` coordination in the Git repository
/// at `root`, as `c init` would, with the next ID set to `next_id`.
pub fn publish_coordination(root: &Path, next_id: u64) {
    let data = json!({
        "schema": "c-coordination-v1",
        "allocator": allocator_state(next_id),
        "owners": {},
    });
    let blob = git_input(
        root,
        &["hash-object", "-w", "--stdin"],
        &(serde_json::to_string_pretty(&data).unwrap() + "\n"),
    );
    let tree = git_input(
        root,
        &["mktree"],
        &format!("100644 blob {blob}\tcoordination.json\n"),
    );
    let commit = git_input(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &tree,
        ],
        "Initialize C coordination\n",
    );
    git_input(
        root,
        &["update-ref", "refs/heads/_meta_c_state", &commit],
        "",
    );
}

fn git_input(root: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("launch git");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
