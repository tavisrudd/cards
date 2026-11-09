//! `c init`: bootstrap a fresh Git repository into a working card project.
//!
//! Initialization creates a scheduling-enabled lane under `notes/`, a starter
//! `AGENTS.md` when none exists, and fresh `_meta_c_state` coordination whose
//! first reservation is C1. It never touches the index or the checked-out
//! branch: the new files are left for the user to review and commit, and the
//! only Git write is the orphan coordination ref. Every precondition is checked
//! before the first write; a later failure removes what was created.
use crate::{allocator, coordination, git::GitRepo, org::OrgDocument, project::Project};
use anyhow::{Context, Result, bail};
use chrono::{Local, NaiveDateTime};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub const DEFAULT_LANE: &str = "main";
const KEEP: &str = "# Keep the queue directory in Git when it has no card symlinks.\n";

/// What `c init` created, for the receipt.
pub struct Outcome {
    pub root: PathBuf,
    pub lane: String,
    pub agents_created: bool,
}

/// Initialize the repository containing `start`.
pub fn run(start: &Path, lane: &str) -> Result<Outcome> {
    let root = preflight(start, lane)?;
    let now = Local::now().naive_local();
    let lane_files = lane_files(lane, now)?;
    let want_agents = !root.join("AGENTS.md").exists();
    let mut created = Created::default();
    if let Err(error) = write_project(&root, lane, &lane_files, want_agents, &mut created) {
        created.rollback(&root);
        return Err(error);
    }
    Ok(Outcome {
        root,
        lane: lane.to_owned(),
        agents_created: created.agents,
    })
}

/// Refuse anything but the primary checkout of a Git repository with no
/// notes store, configuration or coordination; returns the repository root.
fn preflight(start: &Path, lane: &str) -> Result<PathBuf> {
    if !allocator::valid_lane(lane) {
        bail!("lane must contain lowercase letters, digits, or internal hyphens")
    }
    let repo = GitRepo::discover(start)?
        .context("c init requires a Git work tree; run git init first, then c init in its root")?;
    if repo.root != repo.primary {
        bail!(
            "c init must run in the primary checkout, not a linked worktree: cd {}",
            repo.primary.display()
        )
    }
    let root = repo.root.clone();
    for existing in ["notes", ".c.toml"] {
        if fs::symlink_metadata(root.join(existing)).is_ok() {
            bail!(
                "{} already exists; c init only bootstraps a repository without a notes store",
                root.join(existing).display()
            )
        }
    }
    let agents = root.join("AGENTS.md");
    if fs::symlink_metadata(&agents).is_ok() && !agents.is_file() {
        bail!("{} exists but is not a regular file", agents.display())
    }
    if repo
        .try_run(&["rev-parse", "--verify", "--quiet", coordination::REF])?
        .is_some()
    {
        bail!(
            "{} already exists; this repository already has C coordination",
            coordination::REF
        )
    }
    Ok(root)
}

/// Stamped lane entry and archive text, built before anything is written.
struct LaneFiles {
    index: String,
    archive: String,
}

fn lane_files(lane: &str, now: NaiveDateTime) -> Result<LaneFiles> {
    Ok(LaneFiles {
        index: stamped(&lane_index(lane), now)?,
        archive: stamped(&lane_archive(lane), now)?,
    })
}

fn stamped(text: &str, now: NaiveDateTime) -> Result<String> {
    let mut document = OrgDocument::parse(text)?;
    document.stamp(None, now)?;
    Ok(document.text)
}

fn lane_index(lane: &str) -> String {
    format!(
        "\
#+title: {lane} lane

* Lane

Cards live at =notes/C<ID>/index.org=. =next/C<ID>= links open TODO, NEXT
and WAITING work; =active/C<ID>= links STARTED work. Change state only with
=c set=; DONE and CANCELLED cards have no status link.

This lane uses card-owned scheduling (SCHEDULING_SCHEMA=1): priority,
prerequisites and groups belong to each card. =archive-log.org= receives one
completion line from each =c set ID done --note RESULT=.

* Routing

Use =c next= to inspect started and ready work, read a card with =c ID=, then
start it with =c set ID started=.

* COMMENT meta
:PROPERTIES:
:LANE: {lane}
:KIND: lane-entry
:SCHEDULING_SCHEMA: 1
:END:
"
    )
}

fn lane_archive(lane: &str) -> String {
    format!(
        "\
#+title: {lane} lane archive log

* Completions

=c set <ID> done --note ...= appends one short dated completion entry here.
* COMMENT meta
:PROPERTIES:
:LANE: {lane}
:KIND: lane-archive
:END:
"
    )
}

const AGENTS_STARTER: &str = "\
# Agent guide

This project tracks work as Org cards managed by the `c` CLI. Cards live at
`notes/C<ID>/index.org`; run `c --help` for every command.

## Work loop

1. `c next` shows started work and the ready queue.
2. `c ID` reads a card; review its scope and gate before starting.
3. `c set ID started` starts the card.
4. Work its open task headings in order and keep notes under them; close a
   task heading with `c todo FILE ORG-ID DONE`.
5. `c set ID done --note RESULT` closes the card with its result.

Record new or unrelated work with `c new TITLE --origin TEXT` instead of
expanding the current card. Run `c check` before committing card or lane files.
";

/// Paths this run created, so a failure removes only its own writes.
#[derive(Default)]
struct Created {
    notes: bool,
    agents: bool,
}

impl Created {
    fn rollback(&self, root: &Path) {
        if self.notes {
            let _ = fs::remove_dir_all(root.join("notes"));
        }
        if self.agents {
            let _ = fs::remove_file(root.join("AGENTS.md"));
        }
    }
}

fn write_project(
    root: &Path,
    lane: &str,
    files: &LaneFiles,
    want_agents: bool,
    created: &mut Created,
) -> Result<()> {
    let notes = root.join("notes");
    // create_dir (not create_dir_all) fails if another process got there first.
    fs::create_dir(&notes).with_context(|| format!("creating {}", notes.display()))?;
    created.notes = true;
    let lane_dir = notes.join(lane);
    for directory in [&lane_dir, &lane_dir.join("active"), &lane_dir.join("next")] {
        fs::create_dir(directory).with_context(|| format!("creating {}", directory.display()))?;
    }
    for (path, text) in [
        (lane_dir.join("index.org"), files.index.as_str()),
        (lane_dir.join("archive-log.org"), files.archive.as_str()),
        (lane_dir.join("active/.gitignore"), KEEP),
        (lane_dir.join("next/.gitignore"), KEEP),
    ] {
        create_file(&path, text)?;
    }
    if want_agents {
        create_file(&root.join("AGENTS.md"), AGENTS_STARTER)?;
        created.agents = true;
    }
    let project = Project::new(root, None)?;
    coordination::initialize_fresh(&project).context("initializing _meta_c_state")
}

fn create_file(path: &Path, text: &str) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    file.write_all(text.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

/// The receipt printed after a successful initialization.
pub fn receipt(outcome: &Outcome) -> String {
    let mut lines = vec![
        format!("Initialized c in {}", outcome.root.display()),
        format!(
            "- notes/{}/: scheduling-enabled lane (index.org, archive-log.org, active/, next/)",
            outcome.lane
        ),
        format!(
            "- {}: allocator state; the first card is C1",
            coordination::REF.trim_start_matches("refs/heads/")
        ),
    ];
    if outcome.agents_created {
        lines.push("- AGENTS.md: starter agent guide with the c work loop".into());
    } else {
        lines.push(
            "- AGENTS.md exists and was left unchanged; consider adding the c work loop (see c --help)"
                .into(),
        );
    }
    lines.push(
        "Next: review and commit AGENTS.md and notes/, then c new TITLE --origin TEXT".into(),
    );
    lines.join("\n")
}
