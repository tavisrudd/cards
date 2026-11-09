//! Lifecycle mutations own transactions; presentation only consumes their receipts.
use crate::{
    coordination,
    model::{CardId, Lifecycle, Priority},
    org::{self, OrgDocument},
    project::Project,
    provenance::AgentContext,
    scheduling::{self, Graph},
    store,
};
use anyhow::{Context, Result, bail};
use chrono::{Local, NaiveDateTime};
use std::{
    fs,
    path::{Path, PathBuf},
};
/// State-change notes are written unprefixed, as Org writes them, so a note
/// must not be readable as a drawer marker, block delimiter or clock line.
pub fn validate_note(note: Option<&str>) -> Result<()> {
    let Some(note) = note else {
        return Ok(());
    };
    if note.chars().any(char::is_control) {
        bail!("--note must be one line without control characters");
    }
    let trimmed = note.trim();
    let lower = trimmed.to_ascii_lowercase();
    let drawer = trimmed.len() > 2
        && trimmed.starts_with(':')
        && trimmed.ends_with(':')
        && trimmed[1..trimmed.len() - 1]
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    let block = ["#+begin_", "#+end_", "#+begin:", "#+end:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix));
    if drawer || block || lower.starts_with("clock:") {
        bail!("--note cannot be an Org drawer marker, block delimiter or CLOCK line: {trimmed}");
    }
    Ok(())
}
/// Every value serialized by a mutation is checked before its first write.
pub fn validate_inputs(note: Option<&str>, context: &AgentContext) -> Result<()> {
    validate_note(note)?;
    context.validate()
}
/// Level-1 card headings that the packet and parser own; they never carry a
/// TODO keyword.
const STRUCTURAL_HEADINGS: [&str; 2] = ["Context", "Scope and gate"];
/// The structural heading title when `id` names one in a card file.
pub fn structural_heading(doc: &OrgDocument, id: &str) -> Result<Option<String>> {
    let h = doc.find(id)?;
    if h.level != 1 {
        return Ok(None);
    }
    let card = doc.headings.iter().any(|m| {
        m.level == 1
            && doc.name(m) == "meta"
            && doc
                .properties(m)
                .is_ok_and(|props| props.contains_key("CARD_ID"))
    });
    if !card {
        return Ok(None);
    }
    let bare = doc.name(&h);
    Ok(STRUCTURAL_HEADINGS.contains(&bare).then(|| bare.to_owned()))
}
pub fn log(
    doc: &mut OrgDocument,
    id: &str,
    event: &str,
    context: &AgentContext,
    note: Option<&str>,
    state: bool,
    now: NaiveDateTime,
) -> Result<()> {
    validate_inputs(note, context)?;
    let mut lines = vec![format!(
        "{event} {}{}",
        now.format("[%Y-%m-%d %a %H:%M]"),
        if state { " \\\\" } else { "" }
    )];
    if let Some(n) = note.filter(|n| !n.is_empty()) {
        lines.push(format!("  {}{n}", if state { "" } else { "Note: " }));
    }
    lines.extend(context.log_lines());
    doc.append_drawer(id, "LOGBOOK", &lines.join("\n"))
}
pub fn transition(
    doc: &mut OrgDocument,
    id: &str,
    todo: &str,
    context: &AgentContext,
    note: Option<&str>,
    card: bool,
    now: NaiveDateTime,
) -> Result<String> {
    validate_inputs(note, context)?;
    let h = doc.find(id)?;
    let props = doc.properties(&h)?;
    if card && props.contains_key("TODO_STATE") {
        if h.level != 1 || !h.commented || doc.name(&h) != "meta" {
            bail!("card state belongs on * COMMENT meta");
        }
        let state: Lifecycle = todo.parse()?;
        if todo != state.to_string() {
            bail!("invalid card state: {todo}");
        }
        let old = &props["TODO_STATE"];
        if old != todo {
            doc.put(id, "TODO_STATE", Some(todo))?;
            log(
                doc,
                id,
                &format!("- Card state {old} → {todo}"),
                context,
                note,
                false,
                now,
            )?;
        }
        return Ok(todo.into());
    }
    if props.contains_key("TODO_STATE") || doc.name(&h) == "meta" {
        bail!("use c set to change card metadata state");
    }
    if let Some(title) = structural_heading(doc, id)? {
        bail!("{title} is a structural card heading, not a task; c todo refuses it");
    }
    let (states, done) = doc.keywords()?;
    if !states.contains(todo) {
        bail!("unknown TODO state: {todo}");
    }
    let title = doc.title(&h);
    let (first, rest) = title.split_once(' ').unwrap_or((title, ""));
    let old = if states.contains(first) { first } else { "" };
    if old == todo {
        return Ok(old.into());
    }
    if done.contains(todo) {
        let body = if h.start + 1 < h.end {
            &doc.text[doc.lines[h.start + 1].start..doc.lines[h.end - 1].end]
        } else {
            ""
        };
        let repeating =
            regex::Regex::new(r"[<\[]\d{4}-\d{2}-\d{2}[^>\]\n]* (?:\+\+?|\.\+)\d+[hdwmy]")?;
        if repeating.is_match(body) {
            bail!("repeating Org tasks require a recurrence-aware transition");
        }
    }
    let old = old.to_owned();
    let next = format!(
        "{} {todo} {}{}",
        "*".repeat(h.level),
        if old.is_empty() { title } else { rest },
        doc.eol
    );
    doc.replace(doc.lines[h.start].clone(), &next)?;
    log(
        doc,
        id,
        &format!("- State \"{todo}\"       from \"{old}\""),
        context,
        note,
        true,
        now,
    )?;
    Ok(todo.into())
}
pub fn clock_document(
    doc: &mut OrgDocument,
    id: &str,
    action: &str,
    context: &AgentContext,
    note: Option<&str>,
    now: NaiveDateTime,
) -> Result<()> {
    validate_inputs(note, context)?;
    let h = doc.find(id)?;
    let props = doc.properties(&h)?;
    let session = context.clock_session();
    if props.get("CLOCK_SESSION_ID").is_some_and(|s| s != &session) {
        bail!("clock belongs to another session");
    }
    let mut opened = Vec::new();
    if let Some(r) = doc.drawer(&h, "CLOCK")? {
        for i in r.start + 1..r.end - 1 {
            let s = doc.line(i).trim_end();
            if let Some(stamp) = s.strip_prefix("CLOCK: ")
                && let Some(t) = crate::activity::timestamp(stamp.trim())
            {
                opened.push((i, stamp.trim().to_owned(), t));
            }
        }
    }
    if opened.len() > 1 {
        bail!("multiple open clocks for heading");
    }
    if action == "clock-in" {
        if !opened.is_empty() {
            bail!("clock already open for heading");
        }
        doc.append_drawer(
            id,
            "CLOCK",
            &format!("CLOCK: {}", now.format("[%Y-%m-%d %a %H:%M]")),
        )?;
        doc.put(id, "CLOCK_SESSION_ID", Some(&session))?;
        log(doc, id, "- Clock-in", context, note, false, now)?;
    } else if action == "clock-out" {
        let (i, stamp, start) = opened.first().context("no open clock for heading")?;
        if props.get("CLOCK_SESSION_ID") != Some(&session) {
            bail!("clock belongs to another session");
        }
        let minutes = (now - *start).num_minutes().max(0);
        let line = format!(
            "CLOCK: {stamp}--{} => {}:{:02}{}",
            now.format("[%Y-%m-%d %a %H:%M]"),
            minutes / 60,
            minutes % 60,
            doc.eol
        );
        doc.replace(doc.lines[*i].clone(), &line)?;
        doc.put(id, "CLOCK_SESSION_ID", None)?;
        log(doc, id, "- Clock-out", context, note, false, now)?;
    } else {
        bail!("unknown Org clock action: {action}");
    }
    Ok(())
}
pub fn lock_directory(project: &Project, path: &Path) -> Result<PathBuf> {
    if let Some(repo) = project.notes_repo()?
        && path.starts_with(&repo.root)
    {
        return Ok(repo.common.join("c-org-locks"));
    }
    if let Some(repo) = project.code_repo()? {
        return Ok(repo.common.join("c-org-locks"));
    }
    Ok(std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".cache")
        })
        .join("c/locks"))
}
pub fn todo(
    project: &Project,
    path: &Path,
    id: &str,
    state: &str,
    context: &AgentContext,
    note: Option<&str>,
) -> Result<String> {
    validate_inputs(note, context)?;
    coordination::guard(project, &[], &[path.to_owned()], false)?;
    let locks = lock_directory(project, path)?;
    let id = org::normalize_id(id);
    org::modify(path, &locks, |doc| {
        if let Some(title) = structural_heading(doc, &id)? {
            bail!(
                "{title} is a structural card heading, not a task; c todo refuses it: {}",
                path.display()
            );
        }
        transition(
            doc,
            &id,
            state,
            context,
            note,
            false,
            Local::now().naive_local(),
        )
    })
}
pub fn stamp(project: &Project, path: &Path, clock_id: Option<&str>) -> Result<usize> {
    coordination::guard(project, &[], &[path.to_owned()], false)?;
    org::stamp_file(path, &lock_directory(project, path)?, clock_id)
}
fn status_links(lane: &Path, id: CardId, state: Lifecycle) -> [(PathBuf, bool); 2] {
    let active = lane.join("active").join(id.to_string());
    let next = lane.join("next").join(id.to_string());
    let next_state = matches!(
        state,
        Lifecycle::Todo | Lifecycle::Next | Lifecycle::Waiting
    );
    [(active, state == Lifecycle::Started), (next, next_state)]
}
/// Check every status-link path a transition will touch before any write:
/// directories exist, no non-symlink occupies a link path, and a kept link
/// resolves to the card.
pub fn preflight_links(lane: &Path, id: CardId, state: Lifecycle) -> Result<()> {
    let card = lane
        .parent()
        .context("lane has no notes directory")?
        .join(id.to_string());
    for (link, wanted) in status_links(lane, id, state) {
        let directory = link.parent().context("status link has no directory")?;
        if !directory.is_dir() {
            bail!("status directory missing: {}", directory.display());
        }
        if link.is_symlink() {
            if wanted && link.canonicalize().ok() != card.canonicalize().ok() {
                bail!("status link does not point to {id}: {}", link.display());
            }
        } else if link.exists() {
            bail!(
                "status link path is occupied by a non-symlink: {}",
                link.display()
            );
        }
    }
    Ok(())
}
pub fn update_links(lane: &Path, id: CardId, state: Lifecycle) -> Result<()> {
    preflight_links(lane, id, state)?;
    let links = status_links(lane, id, state);
    for (link, wanted) in &links {
        if !wanted && link.is_symlink() {
            fs::remove_file(link)
                .with_context(|| format!("removing status link {}", link.display()))?;
        }
    }
    for (link, wanted) in &links {
        if *wanted && !link.is_symlink() {
            std::os::unix::fs::symlink(PathBuf::from("../..").join(id.to_string()), link)
                .with_context(|| format!("creating status link {}", link.display()))?;
        }
    }
    Ok(())
}
/// The sequence text after removing `id`, or None when nothing changes.
fn sequence_text(lane: &Path, id: CardId) -> Result<Option<String>> {
    if !scheduling::active_sequence(lane)? {
        return Ok(None);
    }
    let path = lane.join("sequence.org");
    if !path.exists() && scheduling::enabled_lane(lane)? {
        return Ok(None);
    }
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let document =
        OrgDocument::parse(text.clone()).with_context(|| format!("parsing {}", path.display()))?;
    let entries = sequence_entry_ranges(&document)
        .with_context(|| format!("reading sequence entries in {}", path.display()))?;
    let mut updated = String::with_capacity(text.len());
    let mut copied = 0;
    for (entry, lines) in entries {
        if entry != id {
            continue;
        }
        let start = document.lines[lines.start].start;
        let end = document.lines[lines.end - 1].end;
        updated.push_str(&text[copied..start]);
        copied = end;
    }
    updated.push_str(&text[copied..]);
    Ok((updated != text).then_some(updated))
}
/// Append one entry per successful terminal transition. Same-state requests
/// are handled before staging, so archive text is never used as a receipt.
fn archive_text(lane: &Path, id: CardId, note: &str, now: NaiveDateTime) -> Result<String> {
    let path = lane.join("archive-log.org");
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let doc =
        OrgDocument::parse(text.clone()).with_context(|| format!("parsing {}", path.display()))?;
    let meta = doc
        .headings
        .iter()
        .find(|h| h.level == 1 && doc.name(h) == "meta")
        .with_context(|| format!("archive lacks * COMMENT meta: {}", path.display()))?;
    let offset = if meta.start == 0 {
        if meta.end == doc.lines.len() {
            bail!("archive has no body heading: {}", path.display());
        }
        text.len()
    } else {
        doc.lines[meta.start].start
    };
    let separator = if offset > 0 && !text[..offset].ends_with('\n') {
        doc.eol
    } else {
        ""
    };
    Ok(format!(
        "{}{separator}- {} [[file:../{id}/index.org][{id}]] — {note}{}{}",
        &text[..offset],
        now.format("[%Y-%m-%d %a %H:%M]"),
        doc.eol,
        &text[offset..]
    ))
}
pub fn set_state(
    project: &Project,
    graph: &Graph,
    id: CardId,
    state: Lifecycle,
    context: &AgentContext,
    note: Option<&str>,
    reopen: bool,
) -> Result<()> {
    validate_inputs(note, context)?;
    let card = graph.get(id)?;
    let owner = coordination::guard(project, &[id.to_string()], &[], false)?;
    validate_state_change(project, graph, id, state, note, reopen)?;
    if state == card.todo {
        return Ok(());
    }
    let lane = project.notes.join(&card.lane);
    let _lane = store::lane_lock(&lane)?;
    let locks = lock_directory(project, &card.path)?;
    let local_assigned = owner.is_some() && !project.mode.is_shared();
    let now = Local::now().naive_local();
    let edit = |doc: &mut OrgDocument| {
        if doc.text != card.document.text {
            bail!(
                "{}: card changed after transition preflight; retry",
                card.path.display()
            );
        }
        transition(
            doc,
            &card.org_id,
            &state.to_string(),
            context,
            note,
            true,
            now,
        )
        .with_context(|| card.path.display().to_string())
    };
    // Preflight every step under the lane lock before the first write: the
    // card edit in memory, status-link paths, and the staged sequence and
    // archive texts. The journal below still rolls back unexpected failures.
    edit(&mut card.document.clone())?;
    if local_assigned {
        // A task checkout edits only its own card: one atomic file write.
        return org::modify(&card.path, &locks, edit).map(|_| ());
    }
    preflight_links(&lane, id, state)?;
    let mut staged = Vec::new();
    if (state == Lifecycle::Started || state.terminal())
        && let Some(text) = sequence_text(&lane, id)?
    {
        staged.push((lane.join("sequence.org"), text));
    }
    if state.terminal() {
        let note = note.context("closeout requires a result note")?;
        let result = if state == Lifecycle::Cancelled {
            format!("CANCELLED: {note}")
        } else {
            note.into()
        };
        staged.push((
            lane.join("archive-log.org"),
            archive_text(&lane, id, &result, now)?,
        ));
    }
    store::transaction(project, &lane, &card.path, || {
        org::modify(&card.path, &locks, edit)?;
        update_links(&lane, id, state)?;
        for (path, text) in &staged {
            store::atomic_text(path, text)
                .with_context(|| format!("writing {}", path.display()))?;
        }
        Ok(())
    })
}

/// Add or remove the `parked` file tag and log it in the card's meta
/// LOGBOOK. The TODO state, status links and sequence are untouched.
pub fn park(
    project: &Project,
    graph: &Graph,
    id: CardId,
    add: bool,
    context: &AgentContext,
    note: Option<&str>,
) -> Result<bool> {
    validate_inputs(note, context)?;
    let card = graph.editable(id)?;
    coordination::guard(project, &[id.to_string()], &[], false)?;
    if add && card.todo.terminal() {
        bail!("{id} is closed and cannot be parked");
    }
    let lane = project.notes.join(&card.lane);
    let _lane = store::lane_lock(&lane)?;
    let locks = lock_directory(project, &card.path)?;
    let now = Local::now().naive_local();
    org::modify(&card.path, &locks, |doc| {
        if doc.text != card.document.text {
            bail!(
                "{}: card changed after preflight; retry",
                card.path.display()
            );
        }
        let changed = doc.set_file_tag(crate::model::PARKED_TAG, add)?;
        if changed {
            log(
                doc,
                &card.org_id,
                &format!(
                    "- Card tag {}{}",
                    if add { '+' } else { '-' },
                    crate::model::PARKED_TAG
                ),
                context,
                note,
                false,
                now,
            )?;
        }
        Ok(changed)
    })
}

const SCOPE_PLACEHOLDER: &str =
    "Define allowed paths and acceptance evidence before implementation.";
const TASK_PLACEHOLDER: &str = "Refine this headline into a short, concrete outcome or unit of work before\ndispatch. Put dependencies in Context and detailed steps and the stopping\ncondition in this task body.";

fn validate_completion(doc: &OrgDocument, id: CardId, card_heading_id: &str) -> Result<()> {
    let mut hidden = None;
    let mut unfinished = Vec::new();
    let mut body = String::new();
    for h in &doc.headings {
        if hidden.is_some_and(|level| h.level > level) {
            continue;
        }
        hidden = (h.commented || doc.name(h) == "meta").then_some(h.level);
        if hidden.is_some() {
            continue;
        }
        if h.keyword.is_some() && !h.done && doc.heading_id(h)?.as_deref() != Some(card_heading_id)
        {
            unfinished.push(doc.title(h).to_owned());
        }
        for i in h.start + 1..h.end {
            if !doc.literal_line(i) && !doc.drawer_line(i) {
                body.push_str(doc.line(i).trim_end_matches(['\r', '\n']));
                body.push('\n');
            }
        }
    }
    if !unfinished.is_empty() {
        bail!(
            "{id} has unfinished tasks: {}; finish them with c todo before DONE, or use CANCELLED for abandoned work",
            unfinished.join("; ")
        );
    }
    if body.contains(SCOPE_PLACEHOLDER) || body.contains(TASK_PLACEHOLDER) {
        bail!(
            "{id} contains an unedited creation placeholder; refine Scope and gate and task evidence before DONE"
        );
    }
    Ok(())
}

fn validate_state_change(
    project: &Project,
    graph: &Graph,
    id: CardId,
    state: Lifecycle,
    note: Option<&str>,
    reopen: bool,
) -> Result<()> {
    let card = graph.get(id)?;
    if reopen {
        coordination::primary_only(project)?;
        if !card.todo.terminal()
            || state != Lifecycle::Started
            || note.is_none_or(|n| n.trim().is_empty())
        {
            bail!("--reopen requires closed card, started state and a nonempty reason");
        }
    } else if card.todo.terminal() && state != card.todo {
        bail!("closed cards require --reopen");
    }
    if state == card.todo {
        if note.is_some() {
            bail!(
                "{id} already {state}; --note cannot accompany an unchanged state; change state or explicitly reopen a closed card"
            );
        }
        return Ok(());
    }
    if state.terminal() {
        if note.is_none_or(|n| n.trim().is_empty()) {
            bail!("closeout requires a nonempty result note (--note)");
        }
        if card.activity.clocked_in {
            bail!("closeout requires no open clock; run c clock-out {id}");
        }
    }
    if state == Lifecycle::Done {
        validate_completion(&card.document, id, &card.org_id)?;
    }
    if card.scheduling
        || !card.deps.is_empty()
        || !card.groups.is_empty()
        || !card.members.is_empty()
    {
        graph.ensure_transition(id, state)?;
        if card.scheduling
            && state == Lifecycle::Waiting
            && note.is_none_or(|n| n.trim().is_empty())
        {
            bail!("WAITING requires a reason");
        }
    }
    Ok(())
}
pub fn clock(
    project: &Project,
    graph: &Graph,
    id: CardId,
    action: &str,
    context: &AgentContext,
    note: Option<&str>,
) -> Result<()> {
    clock_many(project, graph, &[id], action, context, note, None)
}

pub fn clock_many(
    project: &Project,
    graph: &Graph,
    ids: &[CardId],
    action: &str,
    context: &AgentContext,
    note: Option<&str>,
    requested_lane: Option<&str>,
) -> Result<()> {
    validate_inputs(note, context)?;
    if !["clock-in", "clock-out"].contains(&action) {
        bail!("unknown Org clock action: {action}");
    }
    let names: Vec<_> = ids.iter().map(ToString::to_string).collect();
    coordination::guard(project, &names, &[], false)?;
    // Preflight the complete requested set before beginning any file edit.
    for id in ids {
        let card = graph.get(*id)?;
        if requested_lane.is_some_and(|lane| lane != card.lane) {
            bail!("{id} belongs to {}", card.lane);
        }
        validate_clock_card(graph, *id, action, context)?;
    }
    let lanes: std::collections::BTreeSet<_> = ids
        .iter()
        .map(|id| graph.get(*id).map(|c| c.lane.clone()))
        .collect::<Result<_>>()?;
    // Hold every lane lock (in sorted order) across preflight and writes.
    let _lane_locks = lanes
        .iter()
        .map(|lane| store::lane_lock(&project.notes.join(lane)))
        .collect::<Result<Vec<_>>>()?;
    let now = Local::now().naive_local();
    // Apply each clock edit in memory first, so a failure on any card stops
    // the command before the first card is written.
    let mut staged = Vec::new();
    for id in ids {
        let snapshot = graph.get(*id)?;
        let card = crate::model::load_card(&snapshot.path)?;
        if card.todo.terminal() {
            bail!("{id}: cannot clock a closed card: {}", card.path.display());
        }
        let properties = crate::model::meta_properties(&card.document)?;
        let owner = properties.get("CLOCK_SESSION_ID");
        if owner.is_some_and(|owner| owner != &context.clock_session()) {
            bail!("{id} clock belongs to another session");
        }
        if (action == "clock-in") == owner.is_some() {
            continue;
        }
        let mut preview = card.document.clone();
        clock_document(&mut preview, &card.org_id, action, context, note, now)
            .with_context(|| format!("{id}: {}", card.path.display()))?;
        staged.push((*id, card));
    }
    let mut written: Vec<(PathBuf, String)> = Vec::new();
    for (id, card) in &staged {
        let result = org::modify(&card.path, &lock_directory(project, &card.path)?, |doc| {
            if doc.text != card.document.text {
                bail!("card changed during clock preflight; retry");
            }
            clock_document(doc, &card.org_id, action, context, note, now)
        })
        .with_context(|| format!("{id}: {}", card.path.display()));
        if let Err(error) = result {
            // Restore cards already written so the command applies all or none.
            for (path, text) in written.iter().rev() {
                if let Err(rollback) = store::atomic_text(path, text) {
                    return Err(error.context(format!(
                        "rollback of {} failed: {rollback:#}",
                        path.display()
                    )));
                }
            }
            return Err(error);
        }
        written.push((card.path.clone(), card.document.text.clone()));
    }
    Ok(())
}

fn validate_clock_card(
    graph: &Graph,
    id: CardId,
    action: &str,
    context: &AgentContext,
) -> Result<()> {
    let card = graph.get(id)?;
    if card.todo.terminal() {
        bail!("{id}: closed card cannot be clocked");
    }
    if action == "clock-in" && (card.scheduling || !card.deps.is_empty() || !card.groups.is_empty())
    {
        graph.ensure_start(id)?;
    }
    let properties = crate::model::meta_properties(&card.document)?;
    if properties
        .get("CLOCK_SESSION_ID")
        .is_some_and(|owner| owner != &context.clock_session())
    {
        bail!("{id} clock belongs to another session");
    }
    Ok(())
}
pub fn create_card(
    project: &Project,
    lane: &str,
    id: CardId,
    title: &str,
    origin: &str,
    context: &AgentContext,
    priority: Option<Priority>,
) -> Result<PathBuf> {
    coordination::primary_only(project)?;
    if [title, origin, &context.agent]
        .iter()
        .any(|s| s.contains(['\r', '\n']))
    {
        bail!("card fields must be one line");
    }
    let dir = project.notes.join(id.to_string());
    let path = dir.join("index.org");
    let caller = if let Some(user) = &context.user {
        format!(":USER: {user}\n")
    } else {
        format!(
            ":SESSION_ID: {}\n",
            context
                .session_id
                .as_deref()
                .context("agent context requires session ID")?
        )
    };
    let priority = priority
        .map(|p| format!(":CARD_PRIORITY: {p}\n"))
        .unwrap_or_default();
    let mut doc = OrgDocument::parse(format!(
        "\
* COMMENT meta
:PROPERTIES:
:CARD_ID:  {id}
:LANE:     {lane}
:TODO_STATE: TODO
{priority}:MODE:     CONTRACT
:ORIGIN:   {origin}
:CREATED_BY: {}
{caller}:END:
#+title: {id} — {title}
#+date: {}
#+TODO: TODO NEXT STARTED WAITING | DONE CANCELLED

* Context

{title}

* Scope and gate

{SCOPE_PLACEHOLDER}

* TODO {title}

{TASK_PLACEHOLDER}

Keep task notes under the relevant TODO heading. Add reports and pinned
=file-rev:= links here as work proceeds.
",
        context.agent,
        Local::now().format("%Y-%m-%d")
    ))?;
    doc.stamp(None, Local::now().naive_local())?;
    fs::create_dir(&dir)?;
    store::atomic_text(&path, &doc.text)?;
    update_links(&project.notes.join(lane), id, Lifecycle::Todo)?;
    Ok(path)
}

pub fn lane_names(project: &Project) -> Result<Vec<String>> {
    let mut lanes = Vec::new();
    for entry in fs::read_dir(&project.notes)? {
        let entry = entry?;
        let path = entry.path();
        if path.join("index.org").is_file()
            && path.join("active").is_dir()
            && path.join("next").is_dir()
        {
            lanes.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    lanes.sort();
    Ok(lanes)
}

pub fn lane_from(project: &Project, requested: Option<&str>) -> Result<(String, PathBuf)> {
    let name = if let Some(name) = requested {
        if !project.notes.join(name).join("index.org").is_file() {
            bail!(
                "no lane entry: {}",
                project.notes.join(name).join("index.org").display()
            );
        }
        name.to_owned()
    } else {
        let lanes = lane_names(project)?;
        if lanes.len() != 1 {
            bail!("select a lane with --lane");
        }
        lanes[0].clone()
    };
    let path = project.notes.join(&name);
    Ok((name, path))
}

pub fn lane_links(lane: &Path) -> Result<std::collections::BTreeMap<CardId, String>> {
    let mut links = std::collections::BTreeMap::new();
    for state in ["active", "next"] {
        for entry in fs::read_dir(lane.join(state))? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_name() == ".gitignore" && path.is_file() && !path.is_symlink() {
                continue;
            }
            let id: CardId = entry.file_name().to_string_lossy().parse()?;
            // Resolve the link's declared target even when its card exists
            // only in the explicitly assigned task checkout.
            let expected = lane.parent().unwrap().join(id.to_string());
            if !path.is_symlink() || {
                let target = path.parent().unwrap().join(fs::read_link(&path)?);
                !target.parent().is_some_and(Path::is_dir)
                    || crate::project::resolve(&target)? != crate::project::resolve(&expected)?
            } {
                bail!("bad status link: {}", path.display());
            }
            if links.insert(id, state.into()).is_some() {
                bail!("duplicate status link: {id}");
            }
        }
    }
    Ok(links)
}

/// Sequence membership is authored at column zero. Literal blocks, drawers,
/// metadata subtrees and nested list rows cannot silently schedule a card.
pub fn sequence_ids(lane: &Path, strict: bool) -> Result<Vec<CardId>> {
    let path = lane.join("sequence.org");
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let doc = OrgDocument::parse(fs::read_to_string(path)?)?;
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (id, _) in sequence_entry_ranges(&doc)? {
        if strict && !seen.insert(id) {
            bail!("duplicate C ID in sequence: {}", lane.display());
        }
        ids.push(id);
    }
    Ok(ids)
}

fn sequence_entry_ranges(doc: &OrgDocument) -> Result<Vec<(CardId, std::ops::Range<usize>)>> {
    let id_pattern = regex::Regex::new(r"\bC[0-9]+\b")?;
    let mut entries = Vec::new();
    let mut block_end = None::<String>;
    let mut drawer = false;
    let mut hidden_level = None;
    let mut heading = 0;
    for line in 0..doc.lines.len() {
        if let Some(h) = doc.headings.get(heading).filter(|h| h.start == line) {
            if hidden_level.is_some_and(|level| h.level <= level) {
                hidden_level = None;
            }
            if hidden_level.is_none()
                && (doc.title(h) == "meta" || doc.title(h).starts_with("COMMENT "))
            {
                hidden_level = Some(h.level);
            }
            heading += 1;
        }
        let text = doc.line(line).trim_end();
        let trimmed = text.trim();
        if let Some(end) = &block_end {
            if trimmed.eq_ignore_ascii_case(end) {
                block_end = None;
            }
            continue;
        }
        if drawer {
            if trimmed.eq_ignore_ascii_case(":END:") {
                drawer = false;
            }
            continue;
        }
        if trimmed
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("#+begin_"))
        {
            if let Some(kind) = trimmed[8..].split_whitespace().next() {
                block_end = Some(format!("#+end_{kind}"));
            }
            continue;
        }
        if trimmed.starts_with(':')
            && trimmed.ends_with(':')
            && !trimmed.eq_ignore_ascii_case(":END:")
        {
            drawer = true;
            continue;
        }
        if hidden_level.is_some() || !text.starts_with("- ") {
            continue;
        }
        if let Some(found) = id_pattern.find(text) {
            let id = found.as_str().parse()?;
            entries.push((id, line..list_item_end(doc, line)));
        }
    }
    Ok(entries)
}

/// Continuations and nested list children are owned by their parent item.
/// A blank separating the next heading/item is kept; blanks inside an
/// indented continuation belong to the item and leave with it.
fn list_item_end(document: &OrgDocument, first: usize) -> usize {
    let mut end = first + 1;
    let mut block_end = None::<String>;
    for line in first + 1..document.lines.len() {
        let text = document.line(line).trim_end_matches(['\r', '\n']);
        if let Some(close) = &block_end {
            if text.trim().eq_ignore_ascii_case(close) {
                block_end = None;
            }
            end = line + 1;
            continue;
        }
        if text.trim().is_empty() {
            continue;
        }
        if !text.starts_with([' ', '\t']) {
            break;
        }
        let trimmed = text.trim();
        if trimmed
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("#+begin_"))
            && let Some(kind) = trimmed[8..].split_whitespace().next()
        {
            block_end = Some(format!("#+end_{kind}"));
        }
        end = line + 1;
    }
    end
}

/// A checkout-local lane can retain the primary status link of a card whose
/// contract was created in its assigned task checkout. Validate that route
/// without importing foreign mutable cards into the local scheduling graph.
fn validate_foreign_lane_card(project: &Project, id: CardId, lane: &str) -> Result<()> {
    let message =
        || format!("status link has no local card or valid registered task checkout: {id}");
    if project.mode.is_shared() {
        bail!(message());
    }
    let data = coordination::snapshot(project)?.with_context(message)?;
    let owner = data["owners"].get(id.to_string()).with_context(message)?;
    if owner["lane"] != lane || !matches!(owner["phase"].as_str(), Some("assigned" | "completed")) {
        bail!(message());
    }
    let worktree = owner["worktree"].as_str().with_context(message)?;
    let foreign = Project::new(Path::new(worktree), None).with_context(message)?;
    let code = project.code_repo()?.with_context(message)?;
    let other = foreign.code_repo()?.with_context(message)?;
    if foreign.root != other.root || other.common != code.common || other.root == code.primary {
        bail!(message());
    }
    // Ownership checks both the registered worktree path and its current
    // branch against the same repository's coordination receipt.
    let actual = coordination::ownership(&foreign)?.with_context(message)?;
    if actual["card"] != id.to_string() || actual["lane"] != lane {
        bail!(message());
    }
    let card = crate::model::load_card(&foreign.notes.join(id.to_string()).join("index.org"))
        .with_context(message)?;
    if card.id != id || card.lane != lane {
        bail!(message());
    }
    Ok(())
}

pub fn check(project: &Project, graph: &Graph, requested_lane: Option<&str>) -> Result<String> {
    scheduling::assert_clean(project)?;
    graph.ensure_valid()?;
    coordination::snapshot(project)?;
    crate::allocator::check(project)?;
    let owner = coordination::ownership(project)?;
    let lanes = requested_lane.map_or_else(|| lane_names(project), |name| Ok(vec![name.into()]))?;
    if lanes.is_empty() {
        bail!(
            "no lanes found in {}; create or adopt a lane with index.org, active/, next/ and archive-log.org (plus sequence.org for a legacy lane)",
            project.notes.display()
        );
    }
    let mut reports = Vec::new();
    for name in lanes {
        let lane = project.notes.join(&name);
        store::assert_clean(&lane)?;
        let scheduled = scheduling::enabled_lane(&lane)?;
        let required: &[&str] = if scheduled {
            &["index.org", "archive-log.org"]
        } else {
            &["index.org", "sequence.org", "archive-log.org"]
        };
        let mut files: Vec<_> = required.iter().map(|name| lane.join(name)).collect();
        if scheduled && scheduling::active_sequence(&lane)? && lane.join("sequence.org").is_file() {
            files.push(lane.join("sequence.org"));
        }
        files.extend(graph.cards.iter().map(|c| c.path.clone()));
        validate_unique_ids(&files)?;
        let links = lane_links(&lane)?;
        for card in graph.cards.iter().filter(|c| c.lane == name) {
            if !project.mode.is_shared()
                && owner
                    .as_ref()
                    .is_some_and(|o| o["card"].as_str() == Some(&card.id.to_string()))
            {
                continue;
            }
            validate_link_state(card, links.get(&card.id).map(String::as_str))?;
        }
        for id in links.keys() {
            match graph.get(*id) {
                Ok(card) if card.lane == name => {}
                Ok(_) => bail!("status link has no lane card: {id}"),
                Err(_) => validate_foreign_lane_card(project, *id, &name)?,
            }
        }
        let sequence = if !scheduling::active_sequence(&lane)? {
            Vec::new()
        } else {
            sequence_ids(&lane, true)?
        };
        for id in &sequence {
            if !project.mode.is_shared()
                && owner
                    .as_ref()
                    .is_some_and(|o| o["card"].as_str() == Some(&id.to_string()))
            {
                continue;
            }
            if scheduled {
                let c = graph.get(*id)?;
                if c.lane != name
                    || !matches!(
                        c.todo,
                        Lifecycle::Todo | Lifecycle::Next | Lifecycle::Waiting
                    )
                {
                    bail!("{id}: active sequence requires a TODO/NEXT/WAITING card in lane {name}");
                }
            }
            if links.get(id).map(String::as_str) != Some("next") {
                bail!("sequenced card is not in next/: {id}");
            }
        }
        let cards: Vec<_> = graph.cards.iter().filter(|c| c.lane == name).collect();
        reports.push(format!(
            "PASS {name}: {} cards, {} started, {} todo, {} waiting, {} sequenced",
            cards.len(),
            links.values().filter(|s| *s == "active").count(),
            cards.iter().filter(|c| c.todo == Lifecycle::Todo).count(),
            cards
                .iter()
                .filter(|c| c.todo == Lifecycle::Waiting)
                .count(),
            sequence.len()
        ));
    }
    Ok(reports.join("\n"))
}

fn validate_unique_ids(files: &[PathBuf]) -> Result<()> {
    let mut locations = std::collections::HashMap::new();
    for path in files {
        let doc = OrgDocument::parse(fs::read_to_string(path).with_context(|| {
            format!(
                "reading required Org file {}; restore it before running c check",
                path.display()
            )
        })?)
        .with_context(|| path.display().to_string())?;
        if doc.headings.is_empty() {
            bail!("no Org headings: {}", path.display());
        }
        for heading in &doc.headings {
            let props = doc
                .properties(heading)
                .with_context(|| format!("{}: heading {}", path.display(), doc.title(heading)))?;
            let id = props
                .get("ID")
                .filter(|id| !id.is_empty())
                .with_context(|| {
                    format!(
                        "{}: heading lacks ID; run c stamp {}",
                        path.display(),
                        path.display()
                    )
                })?;
            if props.get("ADDED").is_none_or(|value| value.is_empty()) {
                bail!(
                    "{}: heading lacks ADDED; run c stamp {}",
                    path.display(),
                    path.display()
                );
            }
            if let Some(previous) = locations.insert(id.clone(), path) {
                bail!(
                    "duplicate Org heading ID {id}: {} and {}",
                    previous.display(),
                    path.display()
                );
            }
        }
    }
    Ok(())
}

fn validate_link_state(card: &crate::model::Card, link: Option<&str>) -> Result<()> {
    match (card.todo, link) {
        (state, None) if !state.terminal() => bail!("open card has no status link: {}", card.id),
        (state, Some(_)) if state.terminal() => bail!("closed card has status link: {}", card.id),
        (Lifecycle::Started, Some(state)) if state != "active" => {
            bail!("STARTED card is not in active/: {}", card.id)
        }
        (Lifecycle::Todo | Lifecycle::Next | Lifecycle::Waiting, Some(state))
            if state != "next" =>
        {
            bail!("TODO/NEXT/WAITING card is not in next/: {}", card.id)
        }
        _ => Ok(()),
    }
}
