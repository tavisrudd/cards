//! Bounded Org context packets. Source identity stays distinct from displayed bytes.
use crate::{model::Card, project::Project};
use anyhow::{Context, Result, anyhow, bail};
use regex::Regex;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct SourceOrigin {
    pub path: PathBuf,
    pub revision: Option<String>,
}
#[derive(Debug, Clone, Default)]
pub struct PacketOutput {
    pub text: String,
    pub sources: BTreeSet<SourceOrigin>,
}
#[derive(Debug, Clone, Copy)]
pub struct BriefOptions {
    pub tokens: usize,
    pub expand: bool,
    pub pretty: bool,
    pub include_lane: bool,
}
impl Default for BriefOptions {
    fn default() -> Self {
        Self {
            tokens: 1500,
            expand: true,
            pretty: false,
            include_lane: false,
        }
    }
}
#[derive(Debug, Clone)]
pub struct Section {
    pub level: usize,
    pub title: String,
    pub line: usize,
    pub body: Vec<String>,
    pub org_id: Option<String>,
    pub custom_id: Option<String>,
    pub revision: Option<String>,
}
impl Section {
    pub fn state(&self) -> Option<&str> {
        let word = self.title.split_whitespace().next()?;
        matches!(
            word,
            "TODO" | "NEXT" | "STARTED" | "WAITING" | "DONE" | "CANCELLED"
        )
        .then_some(word)
    }
}
fn link_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\[\[([^\]\n]+)\](?:\[([^\]\n]*)\])?\]").unwrap())
}
fn block_begin(line: &str) -> Option<String> {
    let line = line.trim().to_ascii_lowercase();
    line.strip_prefix("#+begin_")
        .map(|s| s.split_whitespace().next().unwrap_or("").to_owned())
}
fn block_end(line: &str, kind: &str) -> bool {
    line.trim().eq_ignore_ascii_case(&format!("#+end_{kind}"))
}

pub fn sections(text: &str, pretty: bool) -> Vec<Section> {
    let mut result = vec![Section {
        level: 0,
        title: String::new(),
        line: 1,
        body: vec![],
        org_id: None,
        custom_id: None,
        revision: None,
    }];
    let mut block: Option<String> = None;
    let mut drawer: Option<String> = None;
    for (index, line) in text.lines().enumerate() {
        if let Some(kind) = &block {
            result.last_mut().unwrap().body.push(line.to_owned());
            if block_end(line, kind) {
                block = None;
            }
            continue;
        }
        if let Some(kind) = block_begin(line) {
            block = Some(kind);
            result.last_mut().unwrap().body.push(line.to_owned());
            continue;
        }
        if let Some(kind) = &drawer {
            if kind == "PROPERTIES" {
                let trimmed = line.trim();
                if let Some(v) = trimmed.strip_prefix(":ID:") {
                    result.last_mut().unwrap().org_id = Some(v.trim().to_owned());
                }
                if trimmed.to_ascii_uppercase().starts_with(":CUSTOM_ID:") {
                    result.last_mut().unwrap().custom_id = Some(trimmed[11..].trim().to_owned());
                }
            }
            if line.trim() == ":END:" {
                drawer = None;
            }
            continue;
        }
        if matches!(line.trim(), ":PROPERTIES:" | ":LOGBOOK:" | ":CLOCK:") {
            drawer = Some(line.trim().trim_matches(':').to_owned());
            continue;
        }
        let stars = line.bytes().take_while(|b| *b == b'*').count();
        if stars > 0 && line.as_bytes().get(stars) == Some(&b' ') && line.len() > stars + 1 {
            result.push(Section {
                level: stars,
                title: line[stars + 1..].to_owned(),
                line: index + 1,
                body: vec![],
                org_id: None,
                custom_id: None,
                revision: None,
            });
            continue;
        }
        let lower = line.trim_start().to_ascii_lowercase();
        if ["#+title:", "#+startup:", "#+property:"]
            .iter()
            .any(|p| lower.starts_with(p))
        {
            continue;
        }
        if !pretty
            && lower.starts_with("#+")
            && let Some((key, _)) = lower[2..].split_once(':')
        {
            let key = key.trim();
            if !matches!(
                key,
                "name"
                    | "caption"
                    | "results"
                    | "header"
                    | "headers"
                    | "call"
                    | "include"
                    | "plot"
                    | "tblfm"
            ) && !key.starts_with("attr_")
            {
                continue;
            }
        }
        result.last_mut().unwrap().body.push(line.to_owned());
    }
    result
}

pub fn plain_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut block: Option<String> = None;
    for line in text.split_inclusive('\n') {
        if let Some(kind) = &block {
            out.push_str(line);
            if block_end(line, kind) {
                block = None;
            }
            continue;
        }
        if let Some(kind) = block_begin(line) {
            block = Some(kind);
            out.push_str(line);
            continue;
        }
        out.push_str(
            &link_regex().replace_all(line, |cap: &regex::Captures<'_>| {
                let target = &cap[1];
                let path = if let Some(v) = target.strip_prefix("file:") {
                    Some(v)
                } else if let Some(v) = target.strip_prefix("file-rev:") {
                    v.split_once(':').map(|(_, p)| p)
                } else if target.contains(':') {
                    None
                } else {
                    Some(target)
                };
                if let Some(path) = path {
                    let path = path.split("::").next().unwrap_or(path);
                    let parts = path.split('/').collect::<Vec<_>>();
                    if parts.len() >= 2 && parts.last() == Some(&"index.org") {
                        let cid = parts[parts.len() - 2];
                        if cid.starts_with('C')
                            && cid.len() > 1
                            && cid[1..].bytes().all(|b| b.is_ascii_digit())
                        {
                            return cid.to_owned();
                        }
                    }
                }
                cap[0].to_owned()
            }),
        );
    }
    out
}

fn tokenizer() -> Result<&'static tiktoken_rs::CoreBPE> {
    static ENCODER: OnceLock<std::result::Result<tiktoken_rs::CoreBPE, String>> = OnceLock::new();
    ENCODER
        .get_or_init(|| tiktoken_rs::cl100k_base().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| anyhow!(e.clone()))
}
pub fn token_count(text: &str) -> Result<usize> {
    Ok(tokenizer()?.encode_ordinary(text).len())
}
fn validate_tokens(tokens: usize) -> Result<()> {
    if !(250..=250000).contains(&tokens) {
        bail!("--tokens must be between 250 and 250000");
    }
    Ok(())
}
pub fn bounded(text: &str, limit: usize, hint: &str, suffix: Option<&str>) -> String {
    if text.chars().count() + suffix.unwrap_or("").chars().count() <= limit {
        return text.to_owned() + suffix.unwrap_or("");
    }
    let default = format!("\n\n** omitted\n- More context; {hint}");
    let suffix = suffix.unwrap_or(&default);
    let suffix_chars = suffix.chars().take(limit).collect::<String>();
    let mut available = limit.saturating_sub(suffix_chars.chars().count());
    loop {
        let mut prefix = text.chars().take(available).collect::<String>();
        if let Some(index) = prefix.rfind('\n') {
            prefix.truncate(index);
        }
        let mut block: Option<String> = None;
        for line in prefix.lines() {
            if let Some(kind) = &block {
                if block_end(line, kind) {
                    block = None;
                }
            } else {
                block = block_begin(line);
            }
        }
        let closing = block.map(|b| format!("\n#+end_{b}")).unwrap_or_default();
        let result = prefix + &closing + &suffix_chars;
        let count = result.chars().count();
        if count <= limit {
            return result;
        }
        if available == 0 {
            return suffix_chars;
        }
        available = available.saturating_sub(count - limit);
    }
}
pub fn token_bounded(text: &str, limit: usize, hint: &str, suffix: Option<&str>) -> Result<String> {
    if token_count(&(text.to_owned() + suffix.unwrap_or("")))? <= limit {
        return Ok(text.to_owned() + suffix.unwrap_or(""));
    }
    let mut low = 0;
    let mut high = text.chars().count().saturating_sub(1);
    let mut best = String::new();
    while low <= high {
        let middle = low + (high - low) / 2;
        let candidate = bounded(text, middle, hint, suffix);
        if token_count(&candidate)? <= limit {
            best = candidate;
            low = middle + 1;
        } else {
            if middle == 0 {
                break;
            }
            high = middle - 1;
        }
    }
    Ok(best)
}
fn heading(s: &Section, level: usize, locators: bool) -> String {
    let mut output = if s.title.is_empty() {
        String::new()
    } else {
        format!("{} {}", "*".repeat(level.max(1)), s.title)
    };
    if locators {
        if !output.is_empty() {
            output.push(' ');
        }
        output.push_str(
            &s.org_id
                .as_ref()
                .map(|id| format!("[[id:{id}][L:{}]]", s.line))
                .unwrap_or_else(|| format!("[L:{}]", s.line)),
        );
    }
    output
}
fn absolute(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        Ok(path.canonicalize()?)
    } else if path.is_absolute() {
        Ok(lexical(path))
    } else {
        Ok(lexical(&std::env::current_dir()?.join(path)))
    }
}
fn lexical(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                result.pop();
            }
            std::path::Component::CurDir => {}
            part => result.push(part.as_os_str()),
        }
    }
    result
}
fn expand_home(path: &str) -> PathBuf {
    if path == "~" || path.starts_with("~/") {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join(path.strip_prefix("~/").unwrap_or(""))
    } else {
        PathBuf::from(path)
    }
}
fn git(root: &Path, args: &[&str]) -> Result<String> {
    crate::git::checked(crate::git::command_timeout(
        root,
        args,
        None,
        std::time::Duration::from_secs(5),
    )?)
}
fn repo_for(path: &Path) -> Option<PathBuf> {
    let directory = if path.is_dir() { path } else { path.parent()? };
    git(directory, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|s| PathBuf::from(s.trim()))
}
pub fn file_target(project: &Project, path: &Path, revision: Option<&str>) -> Option<String> {
    let path = absolute(path).ok()?;
    if revision.is_none()
        && path.file_name()?.to_str()? == "index.org"
        && path.parent()?.parent()? == project.notes
        && path.parent()?.file_name()?.to_str()?.starts_with('C')
    {
        return Some(format!(
            "file:{}",
            path.strip_prefix(&project.root).unwrap_or(&path).display()
        ));
    }
    let repo = repo_for(&path);
    let base = repo.as_deref().unwrap_or(&project.root);
    let target = if path.starts_with(&project.root) {
        path.strip_prefix(base).unwrap_or(&path)
    } else {
        &path
    }
    .to_string_lossy();
    let revision = revision.map(str::to_owned).or_else(|| {
        git(base, &["log", "-1", "--format=%h", "--", path.to_str()?])
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_owned())
    })?;
    Some(format!("file-rev:{revision}:{target}"))
}
fn file_header(project: &Project, path: &Path, revision: Option<&str>, level: usize) -> String {
    let relative = path.strip_prefix(&project.notes_path).ok();
    let display = if let Some(relative) = relative {
        let s = relative.to_string_lossy();
        s.strip_suffix("/index.org").unwrap_or(&s).to_owned()
    } else {
        path.strip_prefix(&project.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    };
    let label = file_target(project, path, revision)
        .map(|target| format!("[[{target}][{display}]]"))
        .unwrap_or(display);
    format!("{} {label}", "*".repeat(level))
}
fn absolutize_links(text: &str, source: &Path) -> String {
    let mut out = String::with_capacity(text.len());
    let mut block: Option<String> = None;
    for line in text.split_inclusive('\n') {
        if let Some(kind) = &block {
            out.push_str(line);
            if block_end(line, kind) {
                block = None;
            }
            continue;
        }
        if let Some(kind) = block_begin(line) {
            block = Some(kind);
            out.push_str(line);
            continue;
        }
        out.push_str(
            &link_regex().replace_all(line, |cap: &regex::Captures<'_>| {
                let Some(file) = cap[1].strip_prefix("file:") else {
                    return cap[0].to_owned();
                };
                let (file, jump) = file
                    .split_once("::")
                    .map(|(f, j)| (f, format!("::{j}")))
                    .unwrap_or((file, String::new()));
                let file = expand_home(file);
                let path = if file.is_absolute() {
                    file
                } else {
                    source.parent().unwrap_or(source).join(file)
                };
                let path = lexical(&path);
                let label = cap
                    .get(2)
                    .map(|s| format!("[{}]", s.as_str()))
                    .unwrap_or_default();
                format!("[[file:{}{jump}]{label}]", path.display())
            }),
        );
    }
    out
}

type SectionDestinations = HashMap<(bool, String), Vec<(PathBuf, Section)>>;

struct Builder<'a> {
    project: &'a Project,
    pretty: bool,
    locators: bool,
    cache: HashMap<(PathBuf, Option<String>), Vec<Section>>,
    sources: BTreeSet<SourceOrigin>,
    seen: HashSet<(PathBuf, Option<String>, usize)>,
    id_catalog: Option<SectionDestinations>,
}
impl<'a> Builder<'a> {
    fn new(project: &'a Project, pretty: bool, locators: bool) -> Self {
        Self {
            project,
            pretty,
            locators,
            cache: HashMap::new(),
            sources: BTreeSet::new(),
            seen: HashSet::new(),
            id_catalog: None,
        }
    }
    fn read(&mut self, path: &Path) -> Result<Vec<Section>> {
        let path = absolute(path)?;
        let key = (path.clone(), None);
        if !self.cache.contains_key(&key) {
            let text = std::fs::read_to_string(&path)?;
            let rebased = self.pretty && self.project.notes_path != self.project.root.join("notes");
            let text = if rebased {
                absolutize_links(&text, &path)
            } else {
                text
            };
            self.cache.insert(key.clone(), sections(&text, self.pretty));
        }
        Ok(self.cache[&key].clone())
    }
    /// One scan and one parsed snapshot per file for all ID references in a packet.
    fn prepare_id_catalog(&mut self) -> Result<()> {
        if self.id_catalog.is_some() {
            return Ok(());
        }
        let mut paths = Vec::new();
        for root in &self.project.context_roots {
            collect_org(root, &mut paths)?;
        }
        let mut physical = HashSet::new();
        let mut catalog = SectionDestinations::new();
        for path in paths {
            let path = absolute(&path)?;
            if !physical.insert(path.clone()) {
                continue;
            }
            for section in self.read(&path)? {
                for (custom, identity) in [(false, &section.org_id), (true, &section.custom_id)] {
                    if let Some(identity) = identity {
                        catalog
                            .entry((custom, identity.clone()))
                            .or_default()
                            .push((path.clone(), section.clone()));
                    }
                }
            }
        }
        self.id_catalog = Some(catalog);
        Ok(())
    }

    fn resolve_id(
        &mut self,
        target: &str,
        uuid: &str,
        uuid_shorthand: bool,
    ) -> Result<(PathBuf, Section)> {
        let custom = !(target.starts_with("id:") || target.starts_with("org:") || uuid_shorthand);
        let needle = if custom {
            target
                .trim_start_matches("custom-id:")
                .trim_start_matches('#')
                .to_owned()
        } else if uuid_shorthand {
            format!("org:{uuid}")
        } else {
            target.trim_start_matches("id:").to_owned()
        };
        self.prepare_id_catalog()?;
        let mut matches = self
            .id_catalog
            .as_ref()
            .unwrap()
            .get(&(custom, needle))
            .cloned()
            .unwrap_or_default();
        if matches.len() > 1 {
            let mut preferred = Vec::new();
            let mut tracked: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
            for item in &matches {
                if let Some(repo) = repo_for(&item.0) {
                    if !tracked.contains_key(&repo) {
                        let bytes = crate::git::command_timeout(
                            &repo,
                            &[
                                "ls-files",
                                "--cached",
                                "--others",
                                "--exclude-standard",
                                "-z",
                            ],
                            None,
                            std::time::Duration::from_secs(5),
                        )?;
                        let names = bytes
                            .stdout
                            .split(|b| *b == 0)
                            .filter(|s| !s.is_empty())
                            .map(|s| repo.join(String::from_utf8_lossy(s).as_ref()))
                            .collect();
                        tracked.insert(repo.clone(), names);
                    }
                    if tracked[&repo].contains(&item.0) {
                        preferred.push(item.clone());
                    }
                }
            }
            if preferred.len() == 1 {
                matches = preferred;
            }
        }
        if matches.len() != 1 {
            bail!(
                "{} has {} destinations",
                if custom { "CUSTOM_ID" } else { "ID" },
                matches.len()
            );
        }
        Ok(matches.remove(0))
    }

    fn resolve(&mut self, target: &str, source: &Path) -> Result<(PathBuf, Section)> {
        let uuid = target.trim_start_matches("id:").trim_start_matches("org:");
        let uuid_shorthand = uuid.len() == 36 && uuid.bytes().filter(|b| *b == b'-').count() == 4;
        if target.starts_with("id:")
            || target.starts_with("org:")
            || uuid_shorthand
            || target.starts_with("custom-id:")
            || target.starts_with('#')
            || !target.contains(':')
        {
            return self.resolve_id(target, uuid, uuid_shorthand);
        }
        let (filename, revision) = if let Some(s) = target.strip_prefix("file-rev:") {
            let (rev, file) = s.split_once(':').context("invalid pinned revision link")?;
            if !(4..=64).contains(&rev.len()) || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("invalid pinned revision link");
            }
            (file, Some(rev.to_owned()))
        } else if let Some(s) = target.strip_prefix("file:") {
            (s, None)
        } else {
            bail!("reference is not a local Org ID or file link");
        };
        let (filename, jump) = filename.split_once("::").unwrap_or((filename, ""));
        let p = expand_home(filename);
        let base = if revision.is_some() {
            &self.project.root
        } else {
            source.parent().unwrap_or(source)
        };
        let mut path = absolute(&if p.is_absolute() { p } else { base.join(p) })?;
        if path
            .extension()
            .is_none_or(|s| !s.eq_ignore_ascii_case("org"))
        {
            bail!("non-Org reference; read its source locator");
        }
        let rows = if let Some(revision) = &revision {
            let (resolved, text) = self.project.pinned_source_deadline(
                source,
                Path::new(filename),
                revision,
                std::time::Instant::now() + std::time::Duration::from_secs(5),
            )?;
            path = resolved;
            let key = (path.clone(), Some(revision.clone()));
            if !self.cache.contains_key(&key) {
                let text = if self.pretty {
                    absolutize_links(&text, &path)
                } else {
                    text
                };
                let mut rows = sections(&text, self.pretty);
                for row in &mut rows {
                    row.revision = Some(revision.clone());
                }
                self.cache.insert(key.clone(), rows);
            }
            self.cache[&key].clone()
        } else {
            self.read(&path)?
        };
        if jump.is_empty() {
            return Ok((path, rows[0].clone()));
        }
        if let Ok(line) = jump.parse::<usize>() {
            return Ok((
                path,
                rows.into_iter()
                    .rev()
                    .find(|s| s.line <= line)
                    .context("line destination missing")?,
            ));
        }
        let query = jump.trim_start_matches('*').trim();
        let matches = rows
            .into_iter()
            .filter(|s| {
                if let Some(anchor) = jump.strip_prefix('#') {
                    s.custom_id.as_deref() == Some(anchor)
                } else {
                    s.title == query
                }
            })
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            bail!("heading destination missing or ambiguous");
        }
        Ok((path, matches[0].clone()))
    }
    fn rows(&mut self, path: &Path, s: &Section) -> Result<Vec<Section>> {
        if s.revision.is_some() {
            Ok(self.cache[&(path.to_owned(), s.revision.clone())].clone())
        } else {
            self.read(path)
        }
    }
    fn excerpt(&mut self, path: &Path, s: &Section, level: usize) -> Result<String> {
        if matches!(s.title.as_str(), "meta" | "COMMENT meta") {
            return Ok("** omitted\n- Metadata.".to_owned());
        }
        let rows = self.rows(path, s)?;
        let at = rows
            .iter()
            .position(|r| r.line == s.line)
            .context("missing excerpt section")?;
        let mut output = if s.title.is_empty() {
            String::new()
        } else {
            heading(s, level, self.locators)
        };
        let body = s.body.join("\n").trim_matches('\n').to_owned();
        if !body.is_empty() {
            if !output.is_empty() {
                output.push_str("\n\n");
            }
            output.push_str(&body);
        }
        let mut hidden = None;
        let mut children = Vec::new();
        for child in &rows[at + 1..] {
            if s.level != 0 && child.level <= s.level {
                break;
            }
            if hidden.is_some_and(|l| child.level > l) {
                continue;
            }
            hidden = matches!(child.title.as_str(), "meta" | "COMMENT meta").then_some(child.level);
            if hidden.is_some() {
                continue;
            }
            let depth = level + child.level - s.level - usize::from(s.level == 0);
            children.push(heading(child, depth, self.locators));
        }
        if !children.is_empty() {
            if !output.is_empty() {
                output.push_str("\n\n");
            }
            output.push_str(&children.join("\n"));
        }
        Ok(output.trim().to_owned())
    }
}
pub fn collect_org(root: &Path, result: &mut Vec<PathBuf>) -> Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if !matches!(
                    entry.file_name().to_str(),
                    Some(".git" | "target" | "node_modules" | "__pycache__")
                ) {
                    stack.push(entry.path());
                }
            } else if entry
                .path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("org"))
            {
                result.push(entry.path());
            }
        }
    }
    result.sort();
    Ok(())
}

fn select_card_sections(rows: &[Section], short: bool) -> (Vec<Section>, Vec<Section>) {
    let mut selected = Vec::new();
    let mut tasks = Vec::new();
    let mut hidden = None;
    for row in rows {
        if hidden.is_some_and(|l| row.level > l) {
            continue;
        }
        hidden = (row.title.starts_with("COMMENT ")
            || row.title == "meta"
            || (!short && matches!(row.state(), Some("DONE" | "CANCELLED"))))
        .then_some(row.level);
        if hidden.is_some() {
            continue;
        }
        if short {
            selected.push(row.clone());
        } else {
            if matches!(
                row.title.to_ascii_lowercase().as_str(),
                "context" | "scope and gate"
            ) {
                selected.push(row.clone());
            }
            if row.state().is_some() {
                tasks.push(row.clone());
            }
        }
    }
    if !short
        && let Some(current) = tasks
            .iter()
            .find(|s| s.state() == Some("STARTED"))
            .or(tasks.first())
    {
        selected.push(current.clone());
        let at = rows.iter().position(|r| r.line == current.line).unwrap();
        let mut hidden = None;
        for child in &rows[at + 1..] {
            if child.level <= current.level {
                break;
            }
            if hidden.is_some_and(|l| child.level > l) {
                continue;
            }
            hidden = matches!(child.state(), Some("DONE" | "CANCELLED")).then_some(child.level);
            if hidden.is_none() {
                selected.push(child.clone());
            }
        }
    }
    (selected, tasks)
}

fn append_card_sections(
    parts: &mut Vec<String>,
    selected: &[Section],
    tasks: &[Section],
    pretty: bool,
) {
    for row in selected {
        let body = row.body.join("\n");
        let body = body.trim_matches('\n');
        let mut content = if row.level > 0 {
            heading(row, row.level + 1, pretty)
        } else {
            String::new()
        };
        if !body.is_empty() {
            if !content.is_empty() {
                content.push_str("\n\n");
            }
            content.push_str(body);
        }
        if !content.is_empty() {
            parts.push(content);
        }
    }
    let selected_lines = selected
        .iter()
        .map(|section| section.line)
        .collect::<HashSet<_>>();
    let others = tasks
        .iter()
        .filter(|section| !selected_lines.contains(&section.line));
    let headings = others
        .map(|section| heading(section, 3, pretty))
        .collect::<Vec<_>>();
    if !headings.is_empty() {
        parts.push(format!("** Open tasks:\n{}", headings.join("\n")));
    }
}

pub(crate) fn lifecycle_label(project: &Project, card: &Card) -> Result<&'static str> {
    if project
        .notes_repo()?
        .is_some_and(|repository| repository.root != repository.primary)
    {
        return Ok(card.todo.label());
    }
    let lane = project.notes.join(&card.lane);
    if lane.join("active").join(card.id.to_string()).is_symlink() {
        return Ok("started");
    }
    if lane.join("next").join(card.id.to_string()).is_symlink() || card.todo.terminal() {
        return Ok(card.todo.label());
    }
    Ok("unlinked")
}

fn card_header(project: &Project, card: &Card, options: BriefOptions) -> Result<Vec<String>> {
    let lane = if options.include_lane {
        format!(" | {}", card.lane)
    } else {
        String::new()
    };
    let activity = if card.todo == crate::model::Lifecycle::Started
        && card.activity.active(chrono::Local::now().naive_local())
    {
        "active"
    } else {
        "inactive"
    };
    let mut parts = vec![format!(
        "* {}{lane} | {} | {activity} | {}",
        card.id,
        lifecycle_label(project, card)?,
        card.title
    )];
    if let Some(route) = &card.routing {
        parts.push(format!(
            "** Branch routing\n{}",
            crate::coordination::route_lines(project, route)?.join("\n")
        ));
    }
    if card.scheduling {
        let mut values = Vec::new();
        if card.priority != crate::model::Priority::B {
            values.push(format!("- Priority :: [#{}]", card.priority));
        }
        for (label, ids) in [("Prerequisites", &card.deps), ("Groups", &card.groups)] {
            if !ids.is_empty() {
                values.push(format!(
                    "- {label} :: {}",
                    ids.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        let mut blockers = card
            .unmet_states
            .iter()
            .map(|(id, state)| format!("{id} ({state})"))
            .collect::<Vec<_>>();
        if card.todo == crate::model::Lifecycle::Waiting {
            blockers.push(format!(
                "manual hold: {}",
                card.waiting_reason
                    .as_deref()
                    .unwrap_or("reason not recorded")
            ));
        }
        if !blockers.is_empty() {
            values.push(format!("- Blocked by :: {}", blockers.join(", ")));
        }
        if !values.is_empty() {
            parts.push(format!("** Scheduling\n{}", values.join("\n")));
        }
    }
    Ok(parts)
}

fn reference_rows(
    project: &Project,
    source: &Path,
    references: &[(String, String)],
    pretty: bool,
) -> Vec<String> {
    references
        .iter()
        .map(|(target, label)| {
            if !pretty {
                return if target.starts_with("file:") || target.starts_with("file-rev:") {
                    format!("- {}", plain_links(&format!("[[{target}][{label}]]")))
                } else {
                    format!("- {label}: {target}")
                };
            }
            let actionable = if let Some(filename) = target.strip_prefix("file:") {
                let (filename, jump) = filename.split_once("::").unwrap_or((filename, ""));
                let path = expand_home(filename);
                let path = if path.is_absolute() {
                    path
                } else {
                    source.parent().unwrap_or(source).join(path)
                };
                file_target(project, &path, None).map(|target| {
                    if jump.is_empty() {
                        target
                    } else {
                        format!("{target}::{jump}")
                    }
                })
            } else {
                Some(target.clone())
            };
            actionable
                .map(|target| format!("- [[{target}][{label}]]"))
                .unwrap_or_else(|| format!("- {label}: {target}"))
        })
        .collect()
}

pub fn brief(project: &Project, cards: &[Card], options: BriefOptions) -> Result<PacketOutput> {
    validate_tokens(options.tokens)?;
    let mut builder = Builder::new(project, options.pretty, options.pretty);
    let mut chunks = Vec::with_capacity(cards.len());
    for card in cards {
        let path = absolute(&card.path)?;
        builder.sources.insert(SourceOrigin {
            path: path.clone(),
            revision: None,
        });
        let text = if options.pretty && project.notes != project.root.join("notes") {
            absolutize_links(&card.document.text, &path)
        } else {
            card.document.text.clone()
        };
        builder
            .cache
            .entry((path.clone(), None))
            .or_insert_with(|| sections(&text, options.pretty));
        let rows = builder.read(&path)?;
        let mut parts = card_header(project, card, options)?;
        let short = card.document.lines.len() < 50;
        let (selected, tasks) = select_card_sections(&rows, short);
        append_card_sections(&mut parts, &selected, &tasks, options.pretty);
        let mut omissions = Vec::new();
        if !short {
            let completed = rows
                .iter()
                .filter(|r| matches!(r.state(), Some("DONE" | "CANCELLED")))
                .count();
            if completed > 0 {
                omissions.push(format!(
                    "- {completed} completed task{}.",
                    if completed == 1 { "" } else { "s" }
                ));
            }
        }
        let mut refs = Vec::new();
        if !short {
            for s in &selected {
                for cap in link_regex().captures_iter(&s.body.join("\n")) {
                    if !refs
                        .iter()
                        .any(|(target, _): &(String, String)| target == &cap[1])
                    {
                        refs.push((
                            cap[1].to_owned(),
                            cap.get(2).map(|s| s.as_str()).unwrap_or(&cap[1]).to_owned(),
                        ));
                    }
                }
            }
        }
        if !refs.is_empty() {
            let items = reference_rows(project, &path, &refs, options.pretty);
            parts.push(format!("** References:\n{}", items.join("\n")));
        }
        let hint = format!(
            "c {} --tokens {}",
            card.id.to_string().trim_start_matches('C'),
            options.tokens * 2
        );
        let limit = options.tokens.saturating_sub(2);
        let raw = parts.join("\n\n");
        let raw = if options.pretty {
            raw
        } else {
            plain_links(&raw)
        };
        let base_limit = if options.expand && !refs.is_empty() {
            limit * 2 / 3
        } else {
            limit
        };
        let main = token_bounded(&raw, base_limit, &hint, Some(""))?;
        let mut truncated = main != raw;
        let mut additions = Vec::new();
        let mut included = Vec::new();
        let mut shown_file = (path.clone(), None);
        if options.expand && !short {
            for (target, label) in refs.iter().take(8) {
                if !target.starts_with("id:")
                    && !target.starts_with("file:")
                    && !target.starts_with("file-rev:")
                {
                    continue;
                }
                match builder.resolve(target, &path) {
                    Ok((linked, s)) => {
                        let key = (linked.clone(), s.revision.clone(), s.line);
                        if builder.seen.contains(&key) {
                            omissions.push(format!("- {label}: already included above."));
                            continue;
                        }
                        let next = (linked.clone(), s.revision.clone());
                        let header = if shown_file != next {
                            format!(
                                "{}\n",
                                file_header(project, &linked, s.revision.as_deref(), 2)
                            )
                        } else {
                            String::new()
                        };
                        shown_file = next;
                        let raw = builder.excerpt(&linked, &s, 3)?;
                        let raw = if options.pretty {
                            raw
                        } else {
                            plain_links(&raw)
                        };
                        let excerpt = token_bounded(
                            &raw,
                            2000,
                            &format!("c peek {target:?} --tokens 4000"),
                            Some(""),
                        )?;
                        truncated |= raw != excerpt;
                        let expansion = header + &excerpt;
                        builder.sources.insert(SourceOrigin {
                            path: linked,
                            revision: s.revision,
                        });
                        included.push((key, expansion.clone()));
                        additions.push(expansion);
                    }
                    Err(error) => omissions.push(format!("- {label}: {error}")),
                }
            }
            if refs.len() > 8 {
                omissions.push(format!("- {} links; limit 8.", refs.len() - 8));
            }
        }
        let mut text = main;
        if !additions.is_empty() {
            text.push_str("\n\n");
            text.push_str(&additions.join("\n\n"));
        }
        if !options.pretty {
            text = plain_links(&text);
        }
        let mut footer = if omissions.is_empty() {
            String::new()
        } else {
            format!("\n\n** omitted\n{}", omissions.join("\n"))
        };
        if truncated || token_count(&(text.clone() + &footer))? > limit {
            omissions.push(format!("- More context; {hint}"));
            footer = format!("\n\n** omitted\n{}", omissions.join("\n"));
        }
        let mut result = token_bounded(&text, limit, &hint, Some(&footer))?;
        result = token_bounded(&(result + "\n"), options.tokens, &hint, None)?
            .trim_end_matches('\n')
            .to_owned();
        for (key, expansion) in included {
            if result.contains(&expansion) {
                builder.seen.insert(key);
            }
        }
        chunks.push(result);
    }
    Ok(PacketOutput {
        text: chunks.join("\n\n"),
        sources: builder.sources,
    })
}
pub fn peek(
    project: &Project,
    targets: &[String],
    source: &Path,
    tokens: usize,
    pretty: bool,
) -> Result<PacketOutput> {
    validate_tokens(tokens)?;
    if targets.is_empty() {
        bail!("peek needs a target");
    }
    let per = tokens.saturating_sub(7 * (targets.len() - 1)) / targets.len();
    if per < 125 {
        bail!("too many links for budget; increase --tokens");
    }
    let mut builder = Builder::new(project, pretty, true);
    let mut chunks = Vec::new();
    let mut shown = None;
    for raw in targets {
        let target = link_regex()
            .captures(raw)
            .filter(|c| c[0].len() == raw.len())
            .map(|c| c[1].to_owned())
            .unwrap_or_else(|| raw.clone());
        let (path, s) = builder.resolve(&target, source)?;
        let key = (path.clone(), s.revision.clone(), s.line);
        if !builder.seen.insert(key) {
            continue;
        }
        builder.sources.insert(SourceOrigin {
            path: path.clone(),
            revision: s.revision.clone(),
        });
        let file = (path.clone(), s.revision.clone());
        let mut text = if shown.as_ref() != Some(&file) {
            format!(
                "{}\n",
                file_header(project, &path, s.revision.as_deref(), 1)
            )
        } else {
            String::new()
        };
        shown = Some(file);
        let rows = builder.rows(&path, &s)?;
        let mut parents: Vec<Section> = Vec::new();
        for parent in rows.iter().take_while(|r| r.line < s.line) {
            if parent.level == 0 {
                continue;
            }
            while parents.last().is_some_and(|p| p.level >= parent.level) {
                parents.pop();
            }
            parents.push(parent.clone());
        }
        for parent in parents
            .iter()
            .filter(|p| p.level < s.level && !matches!(p.title.as_str(), "meta" | "COMMENT meta"))
        {
            text.push_str(&heading(parent, parent.level + 1, true));
            text.push('\n');
        }
        text.push_str(&builder.excerpt(&path, &s, (s.level + 1).max(2))?);
        if !pretty {
            text = plain_links(&text);
        }
        chunks.push(token_bounded(
            &text,
            per,
            &format!("c peek {target:?} --tokens {}", tokens * 2),
            None,
        )?);
    }
    let text = token_bounded(
        &(chunks.join("\n\n") + "\n"),
        tokens,
        &format!("c peek {:?} --tokens {}", targets[0], tokens * 2),
        None,
    )?
    .trim_end_matches('\n')
    .to_owned();
    Ok(PacketOutput {
        text,
        sources: builder.sources,
    })
}
pub fn pretty_full(card: &Card) -> Result<String> {
    let text = std::fs::read_to_string(&card.path)?;
    let mut chunks = vec![format!(
        "* [[file:{}][{} - {}:]]",
        card.path.display(),
        card.id,
        card.title
    )];
    let mut hidden = None;
    for s in sections(&text, true) {
        if hidden.is_some_and(|l| s.level > l) {
            continue;
        }
        hidden = (s.title == "meta" || s.title.starts_with("COMMENT ")).then_some(s.level);
        if hidden.is_some() {
            continue;
        }
        let mut text = if s.title.is_empty() {
            String::new()
        } else {
            heading(&s, s.level, false)
        };
        let body = s.body.join("\n").trim_matches('\n').to_owned();
        if !body.is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&body);
        }
        if !text.is_empty() {
            chunks.push(absolutize_links(&text, &card.path));
        }
    }
    Ok(chunks.join("\n\n"))
}
pub fn plain_full(card: &Card, rendered: &str, tokens: usize) -> Result<String> {
    validate_tokens(tokens)?;
    let mut rows = rendered.lines().collect::<Vec<_>>();
    let cid = card.id.to_string();
    if rows.first().is_some_and(|s| {
        s.starts_with(&(cid.clone() + " — ")) || s.starts_with(&(cid.clone() + " - "))
    }) {
        rows.remove(0);
        if rows.first().is_some_and(|s| {
            *s == card.path.to_string_lossy() || s.ends_with(&format!("notes/{cid}/index.org"))
        }) {
            rows.remove(0);
        }
    }
    let body = rows.join("\n").trim_matches('\n').to_owned();
    let mut text = format!("* {cid} - {}:", plain_links(&card.title));
    if !body.is_empty() {
        text.push_str("\n\n");
        text.push_str(&plain_links(&body));
    }
    token_bounded(
        &text,
        tokens - 2,
        &format!(
            "c show-full {} --tokens {}",
            cid.trim_start_matches('C'),
            tokens * 2
        ),
        None,
    )
}
