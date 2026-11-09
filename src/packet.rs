//! Bounded Org context packets. Source identity stays distinct from displayed bytes.
use crate::{model::Card, org::OrgDocument, project::Project};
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
    pub name: String,
    pub keyword: Option<String>,
    pub done: bool,
    pub hidden: bool,
    pub references: Vec<(String, String)>,
    pub base_directory: Option<PathBuf>,
    pub source_path: Option<PathBuf>,
}
impl Section {
    pub fn state(&self) -> Option<&str> {
        self.keyword.as_deref()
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

pub fn sections(text: &str, pretty: bool) -> Result<Vec<Section>> {
    let doc = OrgDocument::parse(text)?;
    let mut result = vec![Section {
        level: 0,
        title: String::new(),
        name: String::new(),
        keyword: None,
        done: false,
        hidden: false,
        references: vec![],
        line: 1,
        body: vec![],
        org_id: None,
        custom_id: None,
        revision: None,
        source_path: None,
        base_directory: doc
            .preamble_properties()?
            .get("BASE-DIRECTORY")
            .map(PathBuf::from),
    }];
    let mut headings = doc.headings.iter().peekable();
    for index in 0..doc.lines.len() {
        let line = doc.line(index).trim_end_matches(['\r', '\n']);
        if headings.peek().is_some_and(|h| h.start == index) {
            let h = headings.next().unwrap();
            let properties = doc.properties(h)?;
            result.push(Section {
                level: h.level,
                title: doc.title(h).to_owned(),
                name: doc.name(h).to_owned(),
                keyword: h.keyword.clone(),
                done: h.done,
                hidden: h.commented || doc.name(h) == "meta",
                references: vec![],
                line: index + 1,
                body: vec![],
                org_id: properties.get("ID").cloned(),
                custom_id: properties.get("CUSTOM_ID").cloned(),
                revision: None,
                source_path: None,
                base_directory: properties.get("BASE-DIRECTORY").map(PathBuf::from),
            });
            continue;
        }
        if doc.literal_line(index) {
            result.last_mut().unwrap().body.push(line.to_owned());
            continue;
        }
        if doc.drawer_line(index) {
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
        let section = result.last_mut().unwrap();
        for cap in link_regex().captures_iter(line) {
            section.references.push((
                cap[1].to_owned(),
                cap.get(2).map_or(&cap[1], |v| v.as_str()).to_owned(),
            ));
        }
        section.body.push(line.to_owned());
    }
    Ok(result)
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
                let source_locator = cap.get(2).is_some_and(|label| {
                    label.as_str().strip_prefix("L:").is_some_and(|line| {
                        !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit())
                    })
                });
                if source_locator && target.contains("::") {
                    return cap[0].to_owned();
                }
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
        complete_drawers(&mut prefix, text);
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
fn heading(s: &Section, level: usize, locators: bool, pretty: bool) -> Result<String> {
    let mut output = if s.title.is_empty() {
        String::new()
    } else {
        format!("{} {}", "*".repeat(level.max(1)), s.title)
    };
    if locators {
        if !output.is_empty() {
            output.push(' ');
        }
        if let Some(path) = &s.source_path {
            let target = match &s.revision {
                Some(revision) => format!("file-rev:{revision}:{}", path.display()),
                None => format!("file:{}", path.display()),
            };
            // Org bracket links cannot contain brackets in the heading search.
            let selector = if s.name.is_empty() || s.name.contains(['[', ']']) {
                s.line.to_string()
            } else {
                format!("*{}", s.name)
            };
            output.push_str(&format!("[[{target}::{selector}][L:{}]]", s.line));
        } else {
            output.push_str(&format!("[L:{}]", s.line));
        }
    }
    if pretty
        && !s.title.is_empty()
        && let Some(base) = &s.base_directory
    {
        output.push_str(&base_drawer(base)?);
    }
    Ok(output)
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
fn source_target(project: &Project, path: &Path, revision: Option<&str>) -> Option<String> {
    let path = absolute(path).ok()?;
    let target = file_target(project, &path, revision)?;
    if target.starts_with("file:") {
        Some(format!("file:{}", path.display()))
    } else {
        let (revision, _) = target.strip_prefix("file-rev:")?.split_once(':')?;
        Some(format!("file-rev:{revision}:{}", path.display()))
    }
}

fn file_header(
    project: &Project,
    path: &Path,
    revision: Option<&str>,
    level: usize,
    pretty: bool,
    source_base: &Path,
) -> Result<String> {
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
    let label = source_target(project, path, revision)
        .map(|target| format!("[[{target}][{display}]]"))
        .unwrap_or(display);
    let mut header = format!("{} {label}", "*".repeat(level));
    if pretty {
        header.push_str(&base_drawer(source_base)?);
    }
    Ok(header)
}
/// Resolve inherited authored bases before selecting or reparenting sections.
/// Generated headings carry absolute values so omitted ancestors cannot change
/// a descendant's interpretation. Original files and link spelling stay intact.
fn source_sections(
    project: &Project,
    text: &str,
    pretty: bool,
    source: &Path,
) -> Result<Vec<Section>> {
    prepare_source_sections(project, sections(text, pretty)?, pretty, source, None)
}

fn card_sections(
    project: &Project,
    text: &str,
    pretty: bool,
    source: &Path,
    closed: bool,
) -> Result<Vec<Section>> {
    let rows = sections(text, pretty)?;
    let short = text.lines().count() < 50;
    let (selected, _) = select_card_sections(&rows, short);
    let mut bodies = selected.iter().map(|row| row.line).collect::<HashSet<_>>();
    if closed
        && !short
        && let Some(outcome) = last_completed(&rows)
    {
        bodies.insert(outcome.line);
    }
    prepare_source_sections(project, rows, pretty, source, Some(&bodies))
}

/// Resolve inherited bases for every heading, but prepare bodies only when
/// their caller will render them. Outline headings keep their rich links.
fn prepare_source_sections(
    project: &Project,
    mut rows: Vec<Section>,
    pretty: bool,
    source: &Path,
    bodies: Option<&HashSet<usize>>,
) -> Result<Vec<Section>> {
    let source_path = absolute(source)?;
    let fallback = source_path.parent().context("source parent")?.to_owned();
    let revision_base = if pretty
        && rows.iter().any(|row| {
            row.title.contains("file-rev:")
                || (bodies.is_none_or(|bodies| bodies.contains(&row.line))
                    && row.body.iter().any(|line| line.contains("file-rev:")))
        }) {
        repo_for(source).unwrap_or_else(|| project.root.clone())
    } else {
        project.root.clone()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut revisions = RevisionPaths::default();
    let mut stack: Vec<(usize, PathBuf, bool)> = Vec::new();
    for row in &mut rows {
        row.source_path = Some(source_path.clone());
        while stack
            .last()
            .is_some_and(|(level, _, _)| *level >= row.level)
        {
            stack.pop();
        }
        let inherited = stack.last().map_or(&fallback, |(_, base, _)| base);
        let authored =
            row.base_directory.is_some() || stack.last().is_some_and(|(_, _, authored)| *authored);
        let base = if let Some(declared) = &row.base_directory {
            let value = declared.to_str().context("non-UTF-8 BASE-DIRECTORY")?;
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                bail!(
                    "invalid BASE-DIRECTORY in {} at line {}",
                    source.display(),
                    row.line
                );
            }
            let declared = expand_home(value);
            lexical(&if declared.is_absolute() {
                declared
            } else {
                inherited.join(declared)
            })
        } else {
            inherited.clone()
        };
        if authored {
            for (target, _) in &mut row.references {
                *target = reference_with_base(target, &base);
            }
        }
        if pretty && !authored {
            if bodies.is_none_or(|bodies| bodies.contains(&row.line)) {
                for (target, _) in &mut row.references {
                    *target = revision_target(
                        project,
                        source,
                        target,
                        &revision_base,
                        deadline,
                        &mut revisions,
                    )?;
                }
                let body = revision_links(
                    project,
                    source,
                    &row.body.join("\n"),
                    &revision_base,
                    deadline,
                    &mut revisions,
                )?;
                row.body = body.lines().map(str::to_owned).collect();
            }
            row.title = revision_links(
                project,
                source,
                &row.title,
                &revision_base,
                deadline,
                &mut revisions,
            )?;
        }
        row.base_directory = Some(base.clone());
        stack.push((row.level, base, authored));
    }
    Ok(rows)
}

fn base_drawer(base: &Path) -> Result<String> {
    let value = base.to_str().context("non-UTF-8 BASE-DIRECTORY")?;
    if value.chars().any(char::is_control) {
        bail!("invalid BASE-DIRECTORY path");
    }
    Ok(format!("\n:PROPERTIES:\n:BASE-DIRECTORY: {value}\n:END:"))
}

#[derive(Default)]
struct RevisionPaths {
    paths: HashMap<(String, String), std::result::Result<PathBuf, String>>,
    repositories: crate::project::PinnedSourceCache,
}

fn revision_target(
    project: &Project,
    source: &Path,
    target: &str,
    base: &Path,
    deadline: std::time::Instant,
    cache: &mut RevisionPaths,
) -> Result<String> {
    if !target.starts_with("file-rev:") {
        return Ok(target.to_owned());
    }
    let (revision, filename) = target
        .strip_prefix("file-rev:")
        .unwrap()
        .split_once(':')
        .unwrap_or(("", ""));
    if !(4..=64).contains(&revision.len()) || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Ok(target.to_owned());
    }
    let (filename, selector) = filename
        .split_once("::")
        .map_or((filename, String::new()), |(file, selector)| {
            (file, format!("::{selector}"))
        });
    if filename.is_empty() || expand_home(filename).is_absolute() {
        Ok(target.to_owned())
    } else {
        let repositories = &mut cache.repositories;
        let path = cache
            .paths
            .entry((revision.to_owned(), filename.to_owned()))
            .or_insert_with(|| {
                project
                    .pinned_source_cached_deadline(
                        source,
                        Path::new(filename),
                        revision,
                        deadline,
                        repositories,
                    )
                    .map(|(path, _)| path)
                    .map_err(|error| error.to_string())
                    .or_else(|error| {
                        if error.contains("matches multiple") {
                            return Err(error);
                        }
                        Ok(std::iter::once(base)
                            .chain(std::iter::once(project.root.as_path()))
                            .chain(
                                project
                                    .context_roots
                                    .iter()
                                    .chain(&project.related_roots)
                                    .map(PathBuf::as_path),
                            )
                            .map(|root| lexical(&root.join(filename)))
                            .find(|path| path.exists())
                            .unwrap_or_else(|| lexical(&base.join(filename))))
                    })
            });
        let path = path.as_ref().map_err(|message| anyhow!(message.clone()))?;
        Ok(format!("file-rev:{revision}:{}{selector}", path.display()))
    }
}

fn revision_links(
    project: &Project,
    source: &Path,
    text: &str,
    base: &Path,
    deadline: std::time::Instant,
    cache: &mut RevisionPaths,
) -> Result<String> {
    let mut failure = None;
    let mut block: Option<String> = None;
    let mut output = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if let Some(kind) = &block {
            output.push_str(line);
            if block_end(line, kind) {
                block = None;
            }
        } else if let Some(kind) = block_begin(line) {
            block = Some(kind);
            output.push_str(line);
        } else {
            output.push_str(
                &link_regex().replace_all(line, |captures: &regex::Captures<'_>| {
                    if !captures[1].starts_with("file-rev:") {
                        return captures[0].to_owned();
                    }
                    let target =
                        match revision_target(project, source, &captures[1], base, deadline, cache)
                        {
                            Ok(target) => target,
                            Err(error) => {
                                failure = Some(error);
                                return captures[0].to_owned();
                            }
                        };
                    let label = captures
                        .get(2)
                        .map(|label| format!("[{}]", label.as_str()))
                        .unwrap_or_default();
                    format!("[[{target}]{label}]")
                }),
            );
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(output)
}

fn reference_with_base(target: &str, base: &Path) -> String {
    let (prefix, filename) = if let Some(rest) = target.strip_prefix("file:") {
        ("file:".to_owned(), rest)
    } else if let Some((revision, filename)) = target
        .strip_prefix("file-rev:")
        .and_then(|rest| rest.split_once(':'))
    {
        (format!("file-rev:{revision}:"), filename)
    } else {
        return target.to_owned();
    };
    let (filename, selector) = filename
        .split_once("::")
        .map_or((filename, String::new()), |(file, selector)| {
            (file, format!("::{selector}"))
        });
    let path = expand_home(filename);
    if path.is_absolute() || filename.is_empty() {
        return target.to_owned();
    }
    format!("{prefix}{}{selector}", lexical(&base.join(path)).display())
}

#[derive(Clone)]
struct SectionLocation {
    path: PathBuf,
    line: usize,
}
type SectionDestinations = HashMap<(bool, String), Vec<SectionLocation>>;
/// A linked excerpt's identity: file, pinned revision and heading line.
type ExcerptKey = (PathBuf, Option<String>, usize);

struct Builder<'a> {
    project: &'a Project,
    pretty: bool,
    locators: bool,
    cache: HashMap<(PathBuf, Option<String>), Vec<Section>>,
    /// Card snapshots already loaded by the command, reused for self links.
    originals: HashMap<PathBuf, String>,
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
            originals: HashMap::new(),
            sources: BTreeSet::new(),
            seen: HashSet::new(),
            id_catalog: None,
        }
    }
    fn read(&mut self, path: &Path) -> Result<Vec<Section>> {
        let path = absolute(path)?;
        let key = (path.clone(), None);
        if !self.cache.contains_key(&key) {
            let text = match self.originals.get(&path) {
                Some(text) => text.clone(),
                None => std::fs::read_to_string(&path)?,
            };
            self.cache.insert(
                key.clone(),
                source_sections(self.project, &text, self.pretty, &path)?,
            );
        }
        Ok(self.cache[&key].clone())
    }
    /// Discover identities without rendering bodies or resolving revision links.
    /// Only a selected destination enters the rich section cache.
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
            let text = match self.originals.get(&path) {
                Some(text) => text.clone(),
                None => std::fs::read_to_string(&path)?,
            };
            let document = OrgDocument::parse(&text)?;
            for heading in &document.headings {
                let properties = document.properties(heading)?;
                for (custom, key) in [(false, "ID"), (true, "CUSTOM_ID")] {
                    if let Some(identity) = properties.get(key) {
                        catalog.entry((custom, identity.clone())).or_default().push(
                            SectionLocation {
                                path: path.clone(),
                                line: heading.start + 1,
                            },
                        );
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
            .get(&(custom, needle.clone()))
            .cloned()
            .unwrap_or_default();
        if matches.len() > 1 {
            let mut preferred = Vec::new();
            let mut tracked: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
            for item in &matches {
                if let Some(repo) = repo_for(&item.path) {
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
                    if tracked[&repo].contains(&item.path) {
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
        let destination = matches.remove(0);
        let section = self
            .read(&destination.path)?
            .into_iter()
            .find(|section| {
                let identity = if custom {
                    section.custom_id.as_deref()
                } else {
                    section.org_id.as_deref()
                };
                section.line == destination.line && identity == Some(needle.as_str())
            })
            .context("ID destination changed during packet construction; retry read")?;
        Ok((destination.path, section))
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
                let mut rows = source_sections(self.project, &text, self.pretty, &path)?;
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
        let mut matches = rows
            .iter()
            .filter(|s| {
                if let Some(anchor) = jump.strip_prefix('#') {
                    s.custom_id.as_deref() == Some(anchor)
                } else {
                    s.name == query || s.title == query
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        if matches.is_empty() && !jump.starts_with('#') {
            // Org dedicated target `<<name>>`: the section holding it.
            let target = format!("<<{query}>>");
            matches = rows
                .iter()
                .filter(|s| s.body.iter().any(|l| l.contains(&target)))
                .cloned()
                .collect();
        }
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
        if s.hidden {
            return Ok("** omitted\n- Metadata.".to_owned());
        }
        let rows = self.rows(path, s)?;
        let at = rows
            .iter()
            .position(|r| r.line == s.line && r.level == s.level)
            .context("missing excerpt section")?;
        let mut output = if s.title.is_empty() {
            String::new()
        } else {
            heading(s, level, self.locators, self.pretty)?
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
            hidden = child.hidden.then_some(child.level);
            if hidden.is_some() {
                continue;
            }
            let depth = level + child.level - s.level - usize::from(s.level == 0);
            children.push(heading(child, depth, self.locators, self.pretty)?);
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
        hidden = (row.hidden || (!short && row.done)).then_some(row.level);
        if hidden.is_some() {
            continue;
        }
        if short {
            selected.push(row.clone());
        } else {
            if matches!(
                row.name.to_ascii_lowercase().as_str(),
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
            hidden = (child.hidden || child.done).then_some(child.level);
            if hidden.is_none() {
                selected.push(child.clone());
            }
        }
    }
    (selected, tasks)
}

/// Budget tiers for packet pieces. Fixed pieces (headers, headings, the
/// open-task outline) are never clipped by the allocator; reserved bodies
/// (Scope and gate, closeout result) are funded before flexible bodies
/// (Context, task notes, references).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tier {
    Fixed,
    Reserved,
    Flexible,
}
#[derive(Clone, Debug)]
struct Piece {
    text: String,
    tier: Tier,
}
type Part = Vec<Piece>;

/// Marker appended where a body is clipped inside a line or after its last kept line.
const CLIP_MARKER: &str = "[...]";

fn render(text: &str, pretty: bool) -> String {
    if pretty {
        text.to_owned()
    } else {
        plain_links(text)
    }
}

fn section_part(row: &Section, level: usize, pretty: bool, tier: Tier) -> Result<Part> {
    let mut part = Vec::new();
    if row.level > 0 {
        part.push(Piece {
            text: render(&heading(row, level, pretty, pretty)?, pretty),
            tier: Tier::Fixed,
        });
    }
    let body = row.body.join("\n");
    let body = body.trim_matches('\n');
    if !body.is_empty() {
        part.push(Piece {
            text: render(body, pretty),
            tier,
        });
    }
    Ok(part)
}

fn join_parts(parts: &[Part], mut piece: impl FnMut(usize, usize, &Piece) -> String) -> String {
    parts
        .iter()
        .enumerate()
        .map(|(p, part)| {
            part.iter()
                .enumerate()
                .map(|(i, x)| piece(p, i, x))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Roll an incomplete drawer back with its heading: retaining that heading
/// without its base would silently change the links which follow it.
fn complete_drawers(prefix: &mut String, original: &str) {
    let retained = prefix
        .bytes()
        .zip(original.bytes())
        .take_while(|(left, right)| left == right)
        .count();
    let mut block: Option<String> = None;
    let mut drawer = None;
    let mut heading = 0;
    let mut offset = 0;
    for line in original.split_inclusive('\n') {
        if let Some(kind) = &block {
            if block_end(line, kind) {
                block = None;
            }
        } else if let Some(kind) = block_begin(line) {
            block = Some(kind);
        } else if line.trim().eq_ignore_ascii_case(":PROPERTIES:") {
            drawer = Some(heading);
        } else if line.trim().eq_ignore_ascii_case(":END:") {
            if let Some(start) = drawer.take() {
                let end = offset + line.trim_end_matches(['\n', '\r']).len();
                if start < retained && retained < end {
                    prefix.truncate(start);
                    return;
                }
            }
        } else if line.starts_with('*')
            && line
                .split_once(' ')
                .is_some_and(|(stars, _)| stars.chars().all(|c| c == '*'))
        {
            heading = offset;
        }
        offset += line.len();
    }
    if let Some(start) = drawer
        && start < retained
    {
        prefix.truncate(start);
    }
}

/// Close any literal block left open by a clipped prefix.
fn closing_block(prefix: &str) -> String {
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
    block.map(|b| format!("\n#+end_{b}")).unwrap_or_default()
}

/// Clip text to a token limit at a line boundary, clipping the first line
/// that does not fit at a word boundary. A clipped result ends with
/// [`CLIP_MARKER`]; open literal blocks are closed. Never drops a fitting
/// prefix of a long line.
fn clip_text(text: &str, limit: usize) -> Result<String> {
    if token_count(text)? <= limit {
        return Ok(text.to_owned());
    }
    let lines = text.lines().collect::<Vec<_>>();
    let candidate = |full: usize, words: Option<&[&str]>| -> String {
        let mut prefix = lines[..full].join("\n");
        match words {
            Some(words) if !words.is_empty() => {
                if !prefix.is_empty() {
                    prefix.push('\n');
                }
                prefix.push_str(words.join(" ").trim_end());
                prefix.push(' ');
                prefix.push_str(CLIP_MARKER);
            }
            _ => {
                if !prefix.is_empty() {
                    prefix.push('\n');
                }
                prefix.push_str(CLIP_MARKER);
            }
        }
        complete_drawers(&mut prefix, text);
        let closing = closing_block(&prefix);
        prefix + &closing
    };
    // Largest number of whole lines that fit with a marker.
    let (mut low, mut high) = (0, lines.len().saturating_sub(1));
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if token_count(&candidate(middle, None))? <= limit {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    let full = low;
    let mut best = if token_count(&candidate(full, None))? <= limit {
        Some(candidate(full, None))
    } else {
        None
    };
    if let Some(next) = lines.get(full) {
        let words = next.split(' ').collect::<Vec<_>>();
        let (mut low, mut high) = (0, words.len().saturating_sub(1));
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            if token_count(&candidate(full, Some(&words[..middle])))? <= limit {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        if low > 0 && !words[..low].iter().all(|w| w.is_empty()) {
            let text = candidate(full, Some(&words[..low]));
            if token_count(&text)? <= limit {
                best = Some(text);
            }
        }
    }
    Ok(best.unwrap_or_default())
}

/// Give each size its full amount when it is below the equal share of what
/// remains; the rest split the remainder evenly. Deterministic for equal sizes.
fn waterfill(sizes: &[usize], budget: usize) -> Vec<usize> {
    let mut order = (0..sizes.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| (sizes[i], i));
    let mut result = vec![0; sizes.len()];
    let mut remaining = budget;
    for (done, &i) in order.iter().enumerate() {
        let share = remaining / (order.len() - done);
        result[i] = sizes[i].min(share);
        remaining -= result[i];
    }
    result
}

/// Fit parts into a token budget. Fixed pieces always stay; reserved bodies
/// are funded first, then flexible bodies share what remains. Returns the
/// text and whether anything was clipped.
fn fit_parts(parts: &[Part], budget: usize) -> Result<(String, bool)> {
    let full = join_parts(parts, |_, _, x| x.text.clone());
    if token_count(&full)? <= budget {
        return Ok((full, false));
    }
    let fixed = join_parts(parts, |_, _, x| {
        if x.tier == Tier::Fixed {
            x.text.clone()
        } else {
            String::new()
        }
    });
    let mut keys = Vec::new();
    let mut sizes = HashMap::new();
    for (p, part) in parts.iter().enumerate() {
        for (i, x) in part.iter().enumerate() {
            if x.tier != Tier::Fixed {
                keys.push((p, i, x.tier));
                sizes.insert((p, i), token_count(&x.text)?);
            }
        }
    }
    let mut available = budget.saturating_sub(token_count(&fixed)?);
    loop {
        // Reserved bodies are funded first but capped at half the room while
        // flexible bodies still need some; what flexible bodies leave over
        // returns to reserved bodies.
        let members = |tier: Tier| {
            keys.iter()
                .filter(|k| k.2 == tier)
                .map(|k| (k.0, k.1))
                .collect::<Vec<_>>()
        };
        let (reserved, flexible) = (members(Tier::Reserved), members(Tier::Flexible));
        let reserved_need = reserved.iter().map(|k| sizes[k]).collect::<Vec<_>>();
        let first_cap = if flexible.is_empty() {
            available
        } else {
            available / 2
        };
        let mut given = waterfill(&reserved_need, first_cap);
        let mut left = available - given.iter().sum::<usize>();
        let flexible_given =
            waterfill(&flexible.iter().map(|k| sizes[k]).collect::<Vec<_>>(), left);
        left -= flexible_given.iter().sum::<usize>();
        let extra = waterfill(
            &reserved_need
                .iter()
                .zip(&given)
                .map(|(need, got)| need - got)
                .collect::<Vec<_>>(),
            left,
        );
        for (amount, more) in given.iter_mut().zip(extra) {
            *amount += more;
        }
        let allowances = reserved
            .into_iter()
            .zip(given)
            .chain(flexible.into_iter().zip(flexible_given))
            .collect::<HashMap<_, _>>();
        let mut pieces = HashMap::new();
        for (key, amount) in &allowances {
            let (p, i) = *key;
            pieces.insert(*key, clip_text(&parts[p][i].text, *amount)?);
        }
        let text = join_parts(parts, |p, i, x| {
            pieces
                .get(&(p, i))
                .cloned()
                .unwrap_or_else(|| x.text.clone())
        });
        let count = token_count(&text)?;
        if count <= budget || available == 0 {
            return Ok((text, true));
        }
        available = available.saturating_sub(count - budget);
    }
}

fn outline_part(tasks: &[Section], pretty: bool) -> Result<Option<Part>> {
    if tasks.is_empty() {
        return Ok(None);
    }
    let headings = tasks
        .iter()
        .map(|section| heading(section, 3, pretty, pretty))
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(vec![Piece {
        text: render(&format!("** Open tasks:\n{}", headings.join("\n")), pretty),
        tier: Tier::Fixed,
    }]))
}

/// Note recorded on the card's latest terminal transition, if still terminal.
fn closeout_note(text: &str) -> Option<String> {
    let mut note = None;
    let mut terminal = false;
    let mut in_meta = false;
    for line in text.lines() {
        if line.starts_with("* ") {
            in_meta = line.trim() == "* COMMENT meta" || line.trim() == "* meta";
            continue;
        }
        if !in_meta {
            continue;
        }
        let trimmed = line.trim();
        if let Some(entry) = trimmed.strip_prefix("- Card state ") {
            terminal = [" → DONE ", " → CANCELLED "]
                .iter()
                .any(|s| entry.contains(s));
            note = None;
        } else if terminal && let Some(text) = trimmed.strip_prefix("Note: ") {
            note = Some(text.to_owned());
        }
    }
    note.filter(|_| terminal)
}

/// Last completed task outside metadata subtrees.
fn last_completed(rows: &[Section]) -> Option<Section> {
    let mut hidden = None;
    let mut last = None;
    for row in rows {
        if hidden.is_some_and(|l| row.level > l) {
            continue;
        }
        hidden = row.hidden.then_some(row.level);
        if hidden.is_none() && row.done {
            last = Some(row.clone());
        }
    }
    last
}

/// Whether a reference can expand into an Org excerpt (ID or .org file link).
fn org_target(target: &str) -> bool {
    if target.starts_with("id:") {
        return true;
    }
    let file = if let Some(s) = target.strip_prefix("file-rev:") {
        s.split_once(':').map(|(_, f)| f)
    } else {
        target.strip_prefix("file:")
    };
    file.map(|f| f.split("::").next().unwrap_or(f))
        .is_some_and(|f| {
            Path::new(f)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("org"))
        })
}

fn footer(omissions: &[String]) -> String {
    if omissions.is_empty() {
        String::new()
    } else {
        format!("\n\n** omitted\n{}", omissions.join("\n"))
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

fn card_header(
    project: &Project,
    card: &Card,
    options: BriefOptions,
    source_base: &Path,
) -> Result<Vec<String>> {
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
    let tags: String = card.tags.iter().map(|tag| format!(" | {tag}")).collect();
    let mut parts = vec![format!(
        "* {}{lane} | {}{tags} | {activity} | {}",
        card.id,
        lifecycle_label(project, card)?,
        card.title
    )];
    if options.pretty {
        parts[0].push_str(&base_drawer(source_base)?);
    }
    if let Some(route) = &card.routing {
        parts.push(format!(
            "** Branch routing\n{}",
            crate::coordination::route_lines(project, route)?.join("\n")
        ));
    }
    if card.scheduling {
        let mut values = Vec::new();
        if let Some(position) = card.sequence_position {
            values.push(format!("- Sequence position :: {}", position + 1));
        }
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
            .unmet_labels
            .iter()
            .map(|(id, label)| format!("{id} ({label})"))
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
    // Header parts are fixed-tier, so problem lines survive any budget.
    if !card.problems.is_empty() {
        parts.push(format!(
            "** Problems\n{}",
            card.problems
                .iter()
                .map(|note| format!("- Problem :: {note}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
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
                source_target(project, &path, None).map(|target| {
                    if jump.is_empty() {
                        target
                    } else {
                        format!("{target}::{jump}")
                    }
                })
            } else if target.starts_with("file-rev:") {
                Some(reference_with_base(
                    target,
                    &repo_for(source).unwrap_or_else(|| project.root.clone()),
                ))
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
        let text = card.document.text.clone();
        builder.originals.insert(path.clone(), text.clone());
        let rows = card_sections(project, &text, options.pretty, &path, card.todo.terminal())?;
        let pretty = options.pretty;
        let number = card.id.to_string().trim_start_matches('C').to_owned();
        let mut parts: Vec<Part> = card_header(
            project,
            card,
            options,
            rows[0].base_directory.as_deref().context("source base")?,
        )?
        .into_iter()
        .map(|text| {
            vec![Piece {
                text: render(&text, pretty),
                tier: Tier::Fixed,
            }]
        })
        .collect();
        let short = card.document.lines.len() < 50;
        let (selected, tasks) = select_card_sections(&rows, short);
        for row in &selected {
            let tier = if row.name.eq_ignore_ascii_case("scope and gate") {
                Tier::Reserved
            } else {
                Tier::Flexible
            };
            let part = section_part(row, row.level + 1, pretty, tier)?;
            if !part.is_empty() {
                parts.push(part);
            }
        }
        let closed = card.todo.terminal();
        if closed && let Some(note) = closeout_note(&card.document.text) {
            parts.push(vec![
                Piece {
                    text: "** Closeout note".to_owned(),
                    tier: Tier::Fixed,
                },
                Piece {
                    text: render(&note, pretty),
                    tier: Tier::Reserved,
                },
            ]);
        }
        let outcome = (closed && !short).then(|| last_completed(&rows)).flatten();
        if let Some(row) = &outcome {
            parts.push(section_part(row, row.level + 1, pretty, Tier::Reserved)?);
        }
        let selected_lines = selected
            .iter()
            .map(|section| section.line)
            .collect::<HashSet<_>>();
        let mut outline = tasks
            .iter()
            .filter(|section| !selected_lines.contains(&section.line))
            .cloned()
            .collect::<Vec<_>>();
        let mut omissions = Vec::new();
        if !short {
            let completed = rows.iter().filter(|r| r.done).count() - usize::from(outcome.is_some());
            if completed > 0 {
                omissions.push(format!(
                    "- {completed} {}completed task{}; c show-full {number}",
                    if outcome.is_some() { "earlier " } else { "" },
                    if completed == 1 { "" } else { "s" }
                ));
            } else if outcome.is_some() {
                omissions.push(format!("- Full card; c show-full {number}"));
            }
        }
        let mut refs = Vec::new();
        if !short {
            for s in selected.iter().chain(outcome.iter()) {
                for (target, description) in &s.references {
                    let target = target.clone();
                    if !refs.iter().any(|(t, _): &(String, String)| t == &target) {
                        refs.push((target, description.clone()));
                    }
                }
            }
        }
        let references = (!refs.is_empty()).then(|| {
            let items = reference_rows(project, &path, &refs, pretty);
            vec![Piece {
                text: render(&format!("** References:\n{}", items.join("\n")), pretty),
                tier: Tier::Flexible,
            }]
        });
        let hint = format!("c {number} --tokens {}", options.tokens * 2);
        let limit = options.tokens.saturating_sub(2);
        let mut truncated = false;
        let mut additions: Vec<(ExcerptKey, String)> = Vec::new();
        let mut shown_file = (path.clone(), None);
        if options.expand && !short {
            // Only expandable Org targets (IDs and .org files) use the 8 slots;
            // other links are listed under References and skipped here.
            let mut over = 0;
            for (target, label) in &refs {
                if !org_target(target) {
                    continue;
                }
                if additions.len() == 8 {
                    over += 1;
                    continue;
                }
                match builder.resolve(target, &path) {
                    Ok((linked, s)) => {
                        let key = (linked.clone(), s.revision.clone(), s.line);
                        if builder.seen.contains(&key) || additions.iter().any(|(k, _)| k == &key) {
                            omissions.push(format!("- {label}: already included above."));
                            continue;
                        }
                        let next = (linked.clone(), s.revision.clone());
                        let header = if shown_file != next {
                            format!(
                                "{}\n",
                                file_header(
                                    project,
                                    &linked,
                                    s.revision.as_deref(),
                                    2,
                                    pretty,
                                    s.base_directory.as_deref().context("source base")?
                                )?
                            )
                        } else {
                            String::new()
                        };
                        shown_file = next;
                        let raw = render(&builder.excerpt(&linked, &s, 3)?, pretty);
                        let excerpt = token_bounded(
                            &raw,
                            2000,
                            &format!("c peek {target:?} --tokens 4000"),
                            Some(""),
                        )?;
                        truncated |= raw != excerpt;
                        let expansion = render(&header, pretty) + &excerpt;
                        builder.sources.insert(SourceOrigin {
                            path: linked,
                            revision: s.revision,
                        });
                        additions.push((key, expansion));
                    }
                    Err(error) => omissions.push(format!("- {label}: {error}")),
                }
            }
            if over > 0 {
                omissions.push(format!(
                    "- {over} more Org link{}; limit 8.",
                    if over == 1 { "" } else { "s" }
                ));
            }
        }
        let expansion_need = if additions.is_empty() {
            0
        } else {
            token_count(
                &additions
                    .iter()
                    .map(|(_, text)| text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            )? + 2
        };
        let more = format!("- More context; {hint}");
        // Dropped open tasks are named, but the naming line itself stays small.
        let dropped_line = |dropped: &[String]| -> Result<String> {
            let line = render(
                &format!(
                    "- {} open task{} not shown: {}",
                    dropped.len(),
                    if dropped.len() == 1 { "" } else { "s" },
                    dropped.join("; ")
                ),
                pretty,
            );
            clip_text(&line, (limit / 8).max(40))
        };
        // Reserve the worst-case footer, then the fixed card pieces; drop
        // outline entries (named under omitted) only if those cannot fit.
        let mut dropped = Vec::new();
        let (card_text, available, clipped) = loop {
            let mut reserve = omissions.clone();
            if !dropped.is_empty() {
                reserve.push(dropped_line(&dropped)?);
            }
            reserve.push(more.clone());
            let available = limit.saturating_sub(token_count(&footer(&reserve))?);
            let mut all = parts.clone();
            all.extend(outline_part(&outline, pretty)?);
            all.extend(references.clone());
            let fixed = join_parts(&all, |_, _, x| {
                if x.tier == Tier::Fixed {
                    x.text.clone()
                } else {
                    String::new()
                }
            });
            let fixed_cost = token_count(&fixed)?;
            // Keep a quarter of the room for bodies (the gate first) when the
            // outline alone would otherwise crowd them out.
            if fixed_cost > available * 3 / 4
                && let Some(task) = outline.pop()
            {
                dropped.insert(0, task.title);
                continue;
            }
            let need = token_count(&join_parts(&all, |_, _, x| x.text.clone()))?;
            // Linked context gets at most a third, and only when something expands.
            let floor = if additions.is_empty() {
                available
            } else {
                available * 2 / 3
            };
            let budget = need
                .min(floor.max(available.saturating_sub(expansion_need)))
                .max(fixed_cost)
                .min(available);
            let (text, clipped) = fit_parts(&all, budget)?;
            break (text, available, clipped);
        };
        truncated |= clipped || !dropped.is_empty();
        let mut text = card_text;
        let mut included = Vec::new();
        for (key, expansion) in additions {
            let candidate = format!("{text}\n\n{expansion}");
            if token_count(&candidate)? <= available {
                text = candidate;
                included.push((key, expansion));
                continue;
            }
            truncated = true;
            let remaining = available.saturating_sub(token_count(&text)? + 2);
            if remaining >= 40 {
                let clipped = clip_text(&expansion, remaining)?;
                let candidate = format!("{text}\n\n{clipped}");
                if !clipped.is_empty() && token_count(&candidate)? <= available {
                    text = candidate;
                }
            }
            break;
        }
        if !dropped.is_empty() {
            omissions.push(dropped_line(&dropped)?);
        }
        if truncated {
            omissions.push(more);
        }
        let tail = footer(&omissions);
        let mut result = if token_count(&(text.clone() + &tail))? <= limit {
            text + &tail
        } else {
            token_bounded(&text, limit, &hint, Some(&tail))?
        };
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
                file_header(
                    project,
                    &path,
                    s.revision.as_deref(),
                    1,
                    pretty,
                    s.base_directory.as_deref().context("source base")?
                )?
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
        for parent in parents.iter().filter(|p| p.level < s.level && !p.hidden) {
            text.push_str(&heading(parent, parent.level + 1, true, pretty)?);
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
pub fn pretty_full(project: &Project, card: &Card) -> Result<String> {
    let text = std::fs::read_to_string(&card.path)?;
    let rows = source_sections(project, &text, true, &card.path)?;
    let mut chunks = vec![format!(
        "* [[file:{}][{} - {}:]]",
        card.path.display(),
        card.id,
        card.title
    )];
    chunks[0].push_str(&base_drawer(
        rows[0].base_directory.as_deref().context("source base")?,
    )?);
    let mut hidden = None;
    for s in rows {
        if hidden.is_some_and(|l| s.level > l) {
            continue;
        }
        hidden = s.hidden.then_some(s.level);
        if hidden.is_some() {
            continue;
        }
        let mut text = if s.title.is_empty() {
            String::new()
        } else {
            heading(&s, s.level + 1, false, true)?
        };
        let body = s.body.join("\n").trim_matches('\n').to_owned();
        if !body.is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&body);
        }
        if !text.is_empty() {
            chunks.push(text);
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
