use cards::{
    allocator, coordination, git,
    project::{NotesMode, Project},
    store,
};
use serde_json::json;
use std::{fs, path::Path};

mod common;

/// A committed checkout-local project with card C1 and `_meta_c_state`.
fn init(root: &Path) {
    init_repository(root);
    // C1 exists, so _meta_c_state issues C2 next.
    common::publish_coordination(root, 2);
}
/// The same project without coordination, for shared-store fixtures.
fn init_repository(root: &Path) {
    fs::create_dir_all(root.join("notes/main/active")).unwrap();
    fs::create_dir_all(root.join("notes/main/next")).unwrap();
    fs::write(root.join("AGENTS.md"), "Fixture").unwrap();
    git::run(root, &["init", "-q"]).unwrap();
    git::run(root, &["config", "user.name", "Test"]).unwrap();
    git::run(root, &["config", "user.email", "test@example.invalid"]).unwrap();
    git::run(root, &["config", "commit.gpgsign", "false"]).unwrap();
    fs::create_dir(root.join("notes/C1")).unwrap();
    fs::write(root.join("notes/C1/index.org"),"* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C1\n:LANE: main\n:TODO_STATE: TODO\n:END:\n* Context\n").unwrap();
    git::run(root, &["add", "."]).unwrap();
    git::run(root, &["commit", "-qm", "Base"]).unwrap();
}
#[test]
fn allocation_does_not_change_checkout_or_index() {
    let t = tempfile::tempdir().unwrap();
    init(t.path());
    let p = Project::new(t.path(), None).unwrap();
    // Reservations publish only _meta_c_state: HEAD and the index stay.
    let head = git::run(t.path(), &["rev-parse", "HEAD"]).unwrap();
    fs::write(t.path().join("staged"), "leave me").unwrap();
    git::run(t.path(), &["add", "staged"]).unwrap();
    let index = fs::read(t.path().join(".git/index")).unwrap();
    let a = allocator::reserve(&p, 2, "main", "native test").unwrap();
    assert_eq!(a["first"], 2);
    assert_eq!(a["last"], 3);
    assert_eq!(allocator::read(&p).unwrap()["next_id"], 4);
    assert_eq!(head, git::run(t.path(), &["rev-parse", "HEAD"]).unwrap());
    assert_eq!(index, fs::read(t.path().join(".git/index")).unwrap());
    assert!(
        git::run(t.path(), &["status", "--porcelain", "--", "notes"])
            .unwrap()
            .is_empty()
    );
}
#[test]
fn concurrent_reservations_are_contiguous() {
    allocator::self_test().unwrap();
}
#[test]
fn unassigned_and_cross_card_mutations_fail() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let p = Project::new(&root, None).unwrap();
    let wt = t.path().join("task");
    git::run(
        &root,
        &["worktree", "add", "-qb", "task-C1", wt.to_str().unwrap()],
    )
    .unwrap();
    let task = Project::new(&wt, None).unwrap();
    assert!(coordination::ownership(&task).is_err());
    coordination::assign(&p, "C1", &wt).unwrap();
    assert_eq!(
        coordination::ownership(&task).unwrap().unwrap()["card"],
        "C1"
    );
    assert!(coordination::guard(&task, &["C2".into()], &[], false).is_err());
    assert!(
        coordination::guard(
            &task,
            &["C1".into()],
            &[wt.join("notes/C1/index.org")],
            false
        )
        .is_ok()
    );
    assert!(coordination::guard(&task, &["C1".into()], &[], true).is_err());
}

#[test]
fn assign_to_detached_worktree_names_the_cause() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let p = Project::new(&root, None).unwrap();
    let wt = t.path().join("task");
    git::run(
        &root,
        &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
    )
    .unwrap();
    let err = coordination::assign(&p, "C1", &wt).unwrap_err().to_string();
    assert!(err.contains("HEAD is detached"), "{err}");
}

#[test]
fn reassign_keeps_the_old_checkout_and_routes_to_fresh_worktree() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    let old = t.path().join("old-task");
    git::run(
        &root,
        &["worktree", "add", "-qb", "task-C1", old.to_str().unwrap()],
    )
    .unwrap();
    coordination::assign(&project, "C1", &old).unwrap();
    let old_head = git::run(&old, &["rev-parse", "HEAD"]).unwrap();
    fs::write(old.join("draft.txt"), "preserve this draft").unwrap();
    let old_status = git::run(&old, &["status", "--porcelain"]).unwrap();

    let replacement = t.path().join("replay-task");
    git::run(
        &root,
        &[
            "worktree",
            "add",
            "-qb",
            "task-C1-replay",
            replacement.to_str().unwrap(),
        ],
    )
    .unwrap();
    assert!(coordination::reassign(&project, "C1", &old).is_err());
    let owner = coordination::reassign(&project, "C1", &replacement).unwrap();
    assert_eq!(owner["branch"], "task-C1-replay");
    assert_eq!(owner["worktree"], replacement.to_string_lossy().as_ref());
    assert_eq!(owner["phase"], "assigned");
    assert_eq!(owner["history"][0]["branch"], "task-C1");
    assert_eq!(
        owner["history"][0]["worktree"],
        old.to_string_lossy().as_ref()
    );
    assert_eq!(git::run(&old, &["rev-parse", "HEAD"]).unwrap(), old_head);
    assert_eq!(
        git::run(&old, &["status", "--porcelain"]).unwrap(),
        old_status
    );
    assert_eq!(
        fs::read_to_string(old.join("draft.txt")).unwrap(),
        "preserve this draft"
    );
}

#[test]
fn reassign_releases_the_old_worktree_for_another_card() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    assert_eq!(
        allocator::reserve(&project, 1, "main", "second card").unwrap()["first"],
        2
    );
    fs::create_dir(root.join("notes/C2")).unwrap();
    fs::write(
        root.join("notes/C2/index.org"),
        "* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C2\n:LANE: main\n:TODO_STATE: TODO\n:END:\n* Context\n",
    )
    .unwrap();
    git::run(&root, &["add", "notes/C2"]).unwrap();
    git::run(&root, &["commit", "-qm", "C2"]).unwrap();
    let old = t.path().join("old-task");
    git::run(
        &root,
        &["worktree", "add", "-qb", "task-C1", old.to_str().unwrap()],
    )
    .unwrap();
    coordination::assign(&project, "C1", &old).unwrap();
    let replacement = t.path().join("replay-task");
    git::run(
        &root,
        &[
            "worktree",
            "add",
            "-qb",
            "task-C1-replay",
            replacement.to_str().unwrap(),
        ],
    )
    .unwrap();
    coordination::reassign(&project, "C1", &replacement).unwrap();
    // C1 still holds its current worktree and both of its branches.
    git::run(&replacement, &["switch", "-qc", "task-C2-replay"]).unwrap();
    assert!(coordination::assign(&project, "C2", &replacement).is_err());
    // The worktree C1 left behind is free for another card on a fresh branch.
    git::run(&old, &["switch", "-qc", "task-C2"]).unwrap();
    let owner = coordination::assign(&project, "C2", &old).unwrap();
    assert_eq!(owner["branch"], "task-C2");
    assert_eq!(owner["worktree"], old.to_string_lossy().as_ref());
}

#[test]
fn reassign_rejects_terminal_card_without_completion_receipt() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    let old = t.path().join("old-task");
    git::run(
        &root,
        &["worktree", "add", "-qb", "task-C1", old.to_str().unwrap()],
    )
    .unwrap();
    coordination::assign(&project, "C1", &old).unwrap();
    let file = old.join("notes/C1/index.org");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace(":TODO_STATE: TODO", ":TODO_STATE: CANCELLED");
    fs::write(file, text).unwrap();
    let replacement = t.path().join("replay-task");
    git::run(
        &root,
        &[
            "worktree",
            "add",
            "-qb",
            "task-C1-replay",
            replacement.to_str().unwrap(),
        ],
    )
    .unwrap();
    assert!(
        coordination::reassign(&project, "C1", &replacement)
            .unwrap_err()
            .to_string()
            .contains("terminal cards")
    );
}

#[test]
fn shared_transaction_rolls_back_and_recovers() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("application");
    fs::create_dir(&root).unwrap();
    init_repository(&root);
    let notes = t.path().join("notes");
    fs::rename(root.join("notes"), &notes).unwrap();
    git::run(&notes, &["init", "-q"]).unwrap();
    std::os::unix::fs::symlink(&notes, root.join("notes")).unwrap();
    fs::write(
        root.join(".c.toml"),
        "[project]\nid='fixture'\n[notes]\nmode='shared'\n",
    )
    .unwrap();
    let p = Project::new(&root, None).unwrap();
    assert_eq!(p.mode, NotesMode::Shared);
    let lane = notes.join("main");
    let card = notes.join("C1/index.org");
    let before = fs::read_to_string(&card).unwrap();
    let result: anyhow::Result<()> = store::transaction(&p, &lane, &card, || {
        store::atomic_text(&card, "bad")?;
        anyhow::bail!("rollback")
    });
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(&card).unwrap(), before);
    assert!(!store::recover(&lane).unwrap());
    let journal = store::lane_paths(&lane).unwrap().1;
    let receipt = json!({
        "lane": lane.to_string_lossy(),
        "files": {card.to_string_lossy().to_string(): before},
        "links": {},
    });
    store::atomic_text(&journal, &serde_json::to_string(&receipt).unwrap()).unwrap();
    store::atomic_text(&card, "interrupted").unwrap();
    assert!(store::assert_clean(&lane).is_err());
    assert!(store::recover(&lane).unwrap());
    assert_eq!(fs::read_to_string(card).unwrap(), before);
}
#[test]
fn config_override_paths_and_attachment_binding() {
    let t = tempfile::tempdir().unwrap();
    init(t.path());
    let p = Project::discover(t.path(), true, None).unwrap();
    assert_eq!(p.notes, t.path().join("notes"));
    let alternative = t.path().join("other");
    fs::create_dir(&alternative).unwrap();
    fs::write(t.path().join(".c.toml"), "[notes]\npath='other'\n").unwrap();
    let p = Project::new(t.path(), None).unwrap();
    assert_eq!(p.notes, alternative);
    fs::write(
        t.path().join(".git/c-notes-binding.json"),
        serde_json::to_string(&json!({"project":"different","location":["",""]})).unwrap(),
    )
    .unwrap();
    assert!(Project::new(t.path(), None).is_err());
}
#[test]
fn invalid_allocator_state_and_journal_destinations_are_rejected() {
    let t = tempfile::tempdir().unwrap();
    init(t.path());
    let mut state = allocator::read(&Project::new(t.path(), None).unwrap()).unwrap();
    state["next_id"] = json!(999);
    assert!(allocator::validate(&state).is_err());
    let lane = t.path().join("notes/main");
    let (_, journal) = store::lane_paths(&lane).unwrap();
    let receipt = json!({
        "lane": lane.to_string_lossy(),
        "files": {t.path().join("AGENTS.md").to_string_lossy().to_string(): "damage"},
        "links": {},
    });
    store::atomic_text(&journal, &serde_json::to_string(&receipt).unwrap()).unwrap();
    assert!(store::recover(&lane).is_err());
    assert_eq!(
        fs::read_to_string(t.path().join("AGENTS.md")).unwrap(),
        "Fixture"
    );
}

#[test]
fn completion_and_integration_pin_terminal_card_commit() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    let wt = t.path().join("task");
    git::run(
        &root,
        &["worktree", "add", "-qb", "task-C1", wt.to_str().unwrap()],
    )
    .unwrap();
    coordination::assign(&project, "C1", &wt).unwrap();
    assert!(coordination::receipt(&project, "C1", "complete", None, false, None).is_err());
    let file = wt.join("notes/C1/index.org");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace(":TODO_STATE: TODO", ":TODO_STATE: DONE");
    fs::write(file, text).unwrap();
    git::run(&wt, &["add", "notes/C1/index.org"]).unwrap();
    git::run(&wt, &["commit", "-qm", "Complete C1"]).unwrap();
    let completed = coordination::receipt(&project, "C1", "complete", None, false, None).unwrap();
    assert_eq!(completed["phase"], "completed");
    assert!(coordination::receipt(&project, "C1", "integrate", Some("HEAD"), false, None).is_err());
    git::run(&root, &["merge", "--ff-only", "task-C1"]).unwrap();
    let integrated =
        coordination::receipt(&project, "C1", "integrate", Some("HEAD"), false, None).unwrap();
    assert_eq!(integrated["phase"], "integrated");
    assert_eq!(integrated["integrated_commit"], completed["commit"]);
}

#[test]
fn landed_work_with_a_deleted_branch_integrates_without_completion() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    let wt = t.path().join("task");
    git::run(
        &root,
        &["worktree", "add", "-qb", "task-C1", wt.to_str().unwrap()],
    )
    .unwrap();
    coordination::assign(&project, "C1", &wt).unwrap();
    let file = wt.join("notes/C1/index.org");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace(":TODO_STATE: TODO", ":TODO_STATE: DONE");
    fs::write(file, text).unwrap();
    git::run(&wt, &["add", "notes/C1/index.org"]).unwrap();
    git::run(&wt, &["commit", "-qm", "Complete C1"]).unwrap();
    // While the branch exists, integration still needs a completion receipt.
    git::run(&root, &["merge", "--ff-only", "task-C1"]).unwrap();
    assert!(coordination::receipt(&project, "C1", "integrate", Some("HEAD"), false, None).is_err());
    git::run(&root, &["worktree", "remove", wt.to_str().unwrap()]).unwrap();
    git::run(&root, &["branch", "-D", "task-C1"]).unwrap();
    let integrated =
        coordination::receipt(&project, "C1", "integrate", Some("HEAD"), false, None).unwrap();
    assert_eq!(integrated["phase"], "integrated");
}

#[test]
fn nested_git_notes_require_shared_mode() {
    let t = tempfile::tempdir().unwrap();
    init(t.path());
    git::run(&t.path().join("notes"), &["init", "-q"]).unwrap();
    let project = Project::new(t.path(), None).unwrap();
    assert_eq!(project.mode, NotesMode::UnconfiguredShared);
    assert!(project.mutation_ready().is_err());
    fs::write(t.path().join(".c.toml"), "[notes]\nmode='checkout-local'\n").unwrap();
    assert!(Project::new(t.path(), None).is_err());
}

#[test]
fn bounded_git_query_reaps_stalled_helpers() {
    let temp = tempfile::tempdir().unwrap();
    init(temp.path());
    let started = std::time::Instant::now();
    let error = git::command_timeout(
        temp.path(),
        &["-c", "alias.stall=!sleep 5", "stall"],
        None,
        std::time::Duration::from_millis(30),
    )
    .unwrap_err();
    assert!(error.to_string().contains("deadline"));
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    let output = git::command_timeout(
        temp.path(),
        &["rev-parse", "HEAD"],
        None,
        std::time::Duration::from_secs(1),
    )
    .unwrap();
    assert!(output.status.success());
}

#[test]
fn detached_file_edits_do_not_require_notes() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("report.org"), "* Heading\n").unwrap();
    let project = Project::for_file_edits(temp.path()).unwrap();
    assert!(project.code_repo().unwrap().is_none());
    let owner =
        coordination::guard(&project, &[], &[temp.path().join("report.org")], false).unwrap();
    assert!(owner.is_none());
}

#[test]
fn pinned_sources_share_one_query_deadline() {
    let temp = tempfile::tempdir().unwrap();
    init(temp.path());
    let project = Project::new(temp.path(), None).unwrap();
    let source = temp.path().join("AGENTS.md");
    let filename = Path::new("AGENTS.md");
    let expired = std::time::Instant::now() - std::time::Duration::from_secs(1);
    assert!(
        project
            .pinned_source_deadline(&source, filename, "HEAD", expired)
            .is_err()
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    let (path, text) = project
        .pinned_source_deadline(&source, filename, "HEAD", deadline)
        .unwrap();
    assert_eq!(path, source);
    assert_eq!(text, "Fixture");
}

#[test]
fn literal_done_metadata_cannot_complete_a_todo_branch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    let worktree = temp.path().join("task");
    git::run(
        &root,
        &[
            "worktree",
            "add",
            "-qb",
            "task-C1",
            worktree.to_str().unwrap(),
        ],
    )
    .unwrap();
    coordination::assign(&project, "C1", &worktree).unwrap();
    let path = worktree.join("notes/C1/index.org");
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str("\n#+begin_example\n* COMMENT meta\n:PROPERTIES:\n:TODO_STATE: DONE\n:END:\n#+end_example\n");
    fs::write(path, text).unwrap();
    git::run(&worktree, &["add", "notes/C1/index.org"]).unwrap();
    git::run(
        &worktree,
        &["commit", "-qm", "Document terminal state example"],
    )
    .unwrap();
    let before = coordination::snapshot(&project).unwrap().unwrap();
    assert!(coordination::receipt(&project, "C1", "complete", None, false, None).is_err());
    assert_eq!(coordination::snapshot(&project).unwrap().unwrap(), before);
    assert_eq!(before["owners"]["C1"]["phase"], "assigned");
}

#[test]
fn typed_ownership_preserves_future_extension_fields() {
    let original = json!({"branch":"task-C1", "worktree":"/tmp/task", "phase":"assigned",
        "project":"fixture", "future_receipt":{"version":3}, "base_commits":null});
    let owner: coordination::OwnershipRecord = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(owner.phase, coordination::Phase::Assigned);
    assert_eq!(serde_json::to_value(owner).unwrap(), original);
}

#[test]
fn rebase_baseline_accepts_receipts_in_the_assignment_second() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    // The fixture's default branch may not be named main.
    git::run(&root, &["update-ref", "refs/heads/main", "HEAD"]).unwrap();
    let worktree = temp.path().join("task");
    git::run(
        &root,
        &[
            "worktree",
            "add",
            "-qb",
            "task-C1",
            worktree.to_str().unwrap(),
        ],
    )
    .unwrap();
    fs::write(worktree.join("prepared"), "Before assignment").unwrap();
    git::run(&worktree, &["add", "prepared"]).unwrap();
    git::run(&worktree, &["commit", "-qm", "Prepare task"]).unwrap();
    let owner = coordination::assign(&project, "C1", &worktree).unwrap();
    assert_eq!(owner["base_commits"], 1);
    fs::write(worktree.join("implementation"), "After assignment").unwrap();
    git::run(&worktree, &["add", "implementation"]).unwrap();
    git::run(&worktree, &["commit", "-qm", "Implement task"]).unwrap();
    fs::write(root.join("other-work"), "Advance main").unwrap();
    git::run(&root, &["add", "other-work"]).unwrap();
    git::run(&root, &["commit", "-qm", "Advance main"]).unwrap();
    git::run(&root, &["update-ref", "refs/heads/main", "HEAD"]).unwrap();
    let timestamp = 1_700_000_000.0;
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(&worktree)
        .args(["rebase", "refs/heads/main"])
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metrics = coordination::branch_metrics(
        &project,
        "task-C1",
        Some(timestamp + 3600.0),
        owner["base"].as_str(),
        Some(timestamp),
        Some(timestamp + 0.75),
        Some(1),
    )
    .unwrap();
    assert_eq!(metrics["since_start"], 1);
    assert_eq!(metrics["age_hours"], 1.0);
    assert_eq!(metrics["commits"], 2);
    assert_eq!(metrics["behind"], 0);
}

/// Shared allocation must preserve staged work in both repositories and keep
/// the allocator exclusively in notes Git, as the retired Python suite checked.
#[test]
fn shared_allocation_is_notes_owned_and_preserves_both_indexes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("application");
    fs::create_dir(&root).unwrap();
    init_repository(&root);
    let notes = temp.path().join("shared-notes");
    fs::rename(root.join("notes"), &notes).unwrap();
    // A fresh shared store: c worktree init starts its allocator at C1.
    fs::remove_dir_all(notes.join("C1")).unwrap();
    fs::write(
        notes.join("main/index.org"),
        common::lane_index("main", "* Main\n"),
    )
    .unwrap();
    git::run(&notes, &["init", "-q"]).unwrap();
    git::run(&notes, &["config", "user.name", "Test"]).unwrap();
    git::run(&notes, &["config", "user.email", "test@example.invalid"]).unwrap();
    git::run(&notes, &["config", "commit.gpgsign", "false"]).unwrap();
    git::run(&notes, &["add", "."]).unwrap();
    git::run(&notes, &["commit", "-qm", "Notes bootstrap"]).unwrap();
    fs::write(
        root.join(".c.toml"),
        "[project]\nid='fixture'\n[notes]\npath='../shared-notes'\nmode='shared'\n",
    )
    .unwrap();
    for repository in [&root, &notes] {
        fs::write(repository.join("unrelated"), "staged user work").unwrap();
        git::run(repository, &["add", "unrelated"]).unwrap();
    }
    let staged = [&root, &notes]
        .map(|repository| git::run(repository, &["diff", "--cached", "--", "unrelated"]).unwrap());
    let project = Project::new(&root, None).unwrap();
    coordination::initialize(&project).unwrap();
    let heads =
        [&root, &notes].map(|repository| git::run(repository, &["rev-parse", "HEAD"]).unwrap());
    let reservation = allocator::reserve(&project, 1, "main", "native fixture").unwrap();
    assert_eq!(reservation["first"], 1);
    let state = coordination::snapshot(&project).unwrap().unwrap();
    assert_eq!(state["allocator"]["next_id"], 2);
    assert_eq!(state["schema"], "c-coordination-v2");
    assert!(git::run(&notes, &["rev-parse", "--verify", coordination::REF]).is_ok());
    assert!(git::run(&root, &["rev-parse", "--verify", coordination::REF]).is_err());
    for (index, repository) in [&root, &notes].into_iter().enumerate() {
        assert_eq!(
            git::run(repository, &["diff", "--cached", "--", "unrelated"]).unwrap(),
            staged[index]
        );
        assert_eq!(
            git::run(repository, &["rev-parse", "HEAD"]).unwrap(),
            heads[index]
        );
    }
    // A second application project attaches to the same store and allocator.
    let second = temp.path().join("second-application");
    fs::create_dir(&second).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Test"],
        &["config", "user.email", "test@example.invalid"],
        &["config", "commit.gpgsign", "false"],
        &["commit", "-q", "--allow-empty", "-m", "Second base"],
    ] {
        git::run(&second, args).unwrap();
    }
    fs::write(
        second.join(".c.toml"),
        "[project]\nid='second'\n[notes]\npath='../shared-notes'\nmode='shared'\n",
    )
    .unwrap();
    let attached = Project::new(&second, None).unwrap();
    coordination::initialize(&attached).unwrap();
    let state = coordination::snapshot(&attached).unwrap().unwrap();
    assert_eq!(state["schema"], "c-coordination-v2");
    assert_eq!(state["allocator"]["next_id"], 2);
    assert!(state["projects"].get("fixture").is_some());
    assert!(state["projects"].get("second").is_some());
    assert!(second.join(".git/c-notes-binding.json").is_file());
    assert_eq!(
        allocator::reserve(&attached, 1, "main", "second project").unwrap()["first"],
        2
    );
}
#[test]
fn release_frees_the_worktree_of_an_open_card_after_its_work_landed() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("primary");
    fs::create_dir(&root).unwrap();
    init(&root);
    let project = Project::new(&root, None).unwrap();
    let wt = t.path().join("task");
    git::run(
        &root,
        &["worktree", "add", "-qb", "task-C1", wt.to_str().unwrap()],
    )
    .unwrap();
    coordination::assign(&project, "C1", &wt).unwrap();
    fs::write(wt.join("work.txt"), "partial").unwrap();
    git::run(&wt, &["add", "work.txt"]).unwrap();
    git::run(&wt, &["commit", "-qm", "Partial C1"]).unwrap();
    let release = |commit: Option<&str>, note: Option<&str>| {
        coordination::receipt(&project, "C1", "release", commit, false, note)
    };
    // The note and landed work are both required; complete still needs DONE.
    assert!(release(Some("HEAD"), None).is_err());
    assert!(release(None, Some("parked")).is_err());
    assert!(
        release(Some("HEAD"), Some("parked")).is_err(),
        "unlanded work"
    );
    assert!(coordination::receipt(&project, "C1", "complete", None, false, Some("n")).is_err());
    git::run(&root, &["merge", "--ff-only", "task-C1"]).unwrap();
    let released = release(Some("HEAD"), Some("parked, work landed")).unwrap();
    assert_eq!(released["phase"], "released");
    assert_eq!(released["release_note"], "parked, work landed");
    // The released card no longer routes as awaiting integration.
    let routes = coordination::routes(&project, &[]).unwrap();
    assert!(!routes.contains_key("C1"));
    // The worktree and the card can take a fresh branch; history keeps the old owner.
    git::run(&wt, &["switch", "-qc", "task-C1-b"]).unwrap();
    let again = coordination::assign(&project, "C1", &wt).unwrap();
    assert_eq!(again["phase"], "assigned");
    assert_eq!(again["history"][0]["phase"], "released");
    assert!(release(Some("HEAD"), Some("again")).is_ok());
    // The old branch name cannot be reused.
    git::run(&wt, &["switch", "-q", "task-C1"]).unwrap();
    assert!(coordination::assign(&project, "C1", &wt).is_err());
}
