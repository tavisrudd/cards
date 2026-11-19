//! Read-only cards resources with immutable bounded snapshots shared by adapters.
use crate::{
    model::{Card, parse_card},
    org::OrgDocument,
    project::{Project, expand_home, resolve},
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::Read,
    path::{Path, PathBuf},
};
#[cfg(not(feature = "socket-viewer"))]
pub const MAX_BYTES: usize = 1024 * 1024;
#[cfg(feature = "socket-viewer")]
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_SNAPSHOTS: usize = 128;
pub const MAX_RETAINED_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 4096;
pub const MAX_WATCHES: usize = 128;
/// Live rendered `c list` document, `cards:list`.
pub const LIST_VIEW: &str = "list";
pub const VIEWS: [&str; 8] = [
    "active",
    "waiting",
    "started",
    "todo",
    "next",
    "done",
    "cancelled",
    "stale",
];
#[derive(Clone)]
struct GeneratedResource {
    text: String,
    name: String,
    cwd: PathBuf,
    context_uri: Option<String>,
    /// Overview options of a live view; reads after bootstrap refresh from cards.
    live: Option<crate::overview::OverviewOptions>,
    /// A published invocation already has a fresh overview for its first read.
    launch_pending: bool,
}

#[derive(Clone)]
pub struct CardFilesystem {
    pub project: Project,
    retained: HashMap<(String, String), Value>,
    lru: VecDeque<(String, String)>,
    retained_bytes: usize,
    pub watched: BTreeMap<String, Option<String>>,
    generated: HashMap<String, GeneratedResource>,
    context_sources: HashMap<String, PathBuf>,
    listed_packet: Option<String>,
}
impl CardFilesystem {
    pub fn new(project: Project) -> Self {
        Self {
            project,
            retained: HashMap::new(),
            lru: VecDeque::new(),
            retained_bytes: 0,
            watched: BTreeMap::new(),
            generated: HashMap::new(),
            context_sources: HashMap::new(),
            listed_packet: None,
        }
    }
    /// Command viewers list their packet alone; reads and link resolution keep
    /// access to the complete provider. General filesystem adapters stay unscoped.
    pub fn list_only_packet(&mut self, uri: &str) -> Result<()> {
        if !self.generated.contains_key(uri) {
            bail!("listing scope requires a published packet");
        }
        self.listed_packet = Some(uri.to_owned());
        Ok(())
    }
    /// Admit only an explicit, already selected source for packet query context.
    pub fn publish_context_source(&mut self, path: &Path) -> Result<String> {
        if self.context_sources.len() >= MAX_SNAPSHOTS {
            bail!("packet context limit reached");
        }
        let path = path.canonicalize()?;
        let uri = format!("cards:context/source-{}.org", self.context_sources.len());
        self.context_sources.insert(uri.clone(), path);
        Ok(uri)
    }
    /// The project segment of generated URIs: the project root's basename,
    /// kept clear of every root segment the real namespace parses.
    pub fn project_segment(&self) -> String {
        let name = sanitize_segment(
            &self
                .project
                .root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let name = if name.is_empty() {
            "project".to_owned()
        } else {
            name
        };
        let reserved = matches!(name.as_str(), "files" | "notes" | "context" | "generated")
            || name == LIST_VIEW
            || VIEWS.contains(&name.as_str())
            || name.strip_prefix('C').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
            });
        if reserved {
            format!("project-{name}")
        } else {
            name
        }
    }
    /// Publish an immutable invocation packet without assigning source
    /// positions, as `cards:<project>/<label>.org`. Generated URIs are exact
    /// keys: they never reach real-path parsing and are not listed.
    pub fn publish_packet(
        &mut self,
        text: String,
        name: String,
        cwd: PathBuf,
        context_uri: Option<String>,
        label: &str,
    ) -> Result<String> {
        let bytes = self
            .generated
            .values()
            .map(|resource| resource.text.len())
            .sum::<usize>();
        if text.len() > MAX_BYTES
            || bytes + text.len() > MAX_RETAINED_BYTES
            || self.generated.len() >= MAX_SNAPSHOTS
        {
            bail!("generated packet exceeds provider limits");
        }
        if let Some(uri) = &context_uri {
            self.canonical(uri)?;
        }
        let label = sanitize_segment(label);
        let label = if label.is_empty() {
            "packet".to_owned()
        } else {
            label
        };
        let base = format!("cards:{}/{label}", self.project_segment());
        let mut uri = format!("{base}.org");
        let mut suffix = 2;
        while self.generated.contains_key(&uri) {
            uri = format!("{base}-{suffix}.org");
            suffix += 1;
        }
        self.generated.insert(
            uri.clone(),
            GeneratedResource {
                text,
                name,
                cwd,
                context_uri,
                live: None,
                launch_pending: true,
            },
        );
        Ok(uri)
    }
    /// Make a published overview packet live. The first read uses its launch
    /// text; later reads render with these options for watches and reloads.
    pub fn make_live(&mut self, uri: &str, options: crate::overview::OverviewOptions) {
        if let Some(resource) = self.generated.get_mut(uri) {
            resource.live = Some(options);
        }
    }
    /// Bootstrap only already-published packets, without opening an unrelated source.
    pub fn initial_resource(&mut self, uri: &str) -> Result<Option<Value>> {
        if self.generated.contains_key(uri) {
            self.read(uri, None, true).map(Some)
        } else {
            Ok(None)
        }
    }
    pub fn canonical(&self, uri: &str) -> Result<String> {
        if self.generated.contains_key(uri) || self.context_sources.contains_key(uri) {
            return Ok(uri.to_owned());
        }
        let tail = uri.strip_prefix("cards:").context("expected cards: URI")?;
        let tail = percent_encoding::percent_decode_str(tail).decode_utf8()?;
        if tail.chars().any(|c| c < ' ' || "\\?#".contains(c)) {
            bail!("invalid resource path");
        }
        let parts = if tail.is_empty() {
            vec![]
        } else {
            tail.trim_end_matches('/').split('/').collect::<Vec<_>>()
        };
        if parts.iter().any(|p| matches!(*p, "" | "." | "..")) {
            bail!("path traversal or empty component");
        }
        if parts.is_empty() {
            return Ok("cards:".into());
        }
        if parts == [LIST_VIEW] {
            return Ok(format!("cards:{LIST_VIEW}"));
        }
        if VIEWS.contains(&parts[0]) && parts.len() == 1 {
            return Ok(format!("cards:{}/", parts[0]));
        }
        if matches!(parts[0], "files" | "notes") {
            let card_parts = if parts[0] == "notes" {
                Some(&parts[1..])
            } else if let Ok(prefix) = self.project.notes.strip_prefix(&self.project.root) {
                let prefix = prefix
                    .components()
                    .map(|p| p.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                if parts[1..].starts_with(&prefix.iter().map(String::as_str).collect::<Vec<_>>()) {
                    Some(&parts[1 + prefix.len()..])
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(card_parts) = card_parts.filter(|p| !p.is_empty() && valid_card(p[0])) {
                return self.canonical(&format!(
                    "cards:{}{}",
                    card_parts.join("/"),
                    if uri.ends_with('/') { "/" } else { "" }
                ));
            }
            return Ok(format!(
                "cards:{}{}",
                parts.join("/"),
                if uri.ends_with('/') { "/" } else { "" }
            ));
        }
        if !valid_card(parts[0]) {
            bail!("resource not found: {uri}");
        }
        let mut result = format!("cards:{}", parts.join("/"));
        if uri.ends_with('/') {
            result.push('/');
        } else if parts.len() == 1 {
            result.push_str("/index.org");
        }
        Ok(result)
    }
    pub fn source_path(&self, canonical: &str) -> Result<(PathBuf, Vec<String>)> {
        if let Some(path) = self.context_sources.get(canonical) {
            return Ok((
                path.parent().context("source parent missing")?.to_owned(),
                vec![
                    path.file_name()
                        .context("source filename missing")?
                        .to_string_lossy()
                        .into_owned(),
                ],
            ));
        }
        let (base, tail) = if let Some(t) = canonical.strip_prefix("cards:files/") {
            (&self.project.root, t)
        } else if let Some(t) = canonical.strip_prefix("cards:notes/") {
            (&self.project.notes, t)
        } else {
            (
                &self.project.notes,
                canonical
                    .strip_prefix("cards:")
                    .context("invalid canonical URI")?,
            )
        };
        Ok((
            base.clone(),
            tail.trim_end_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        ))
    }
    pub fn source_bytes(&self, canonical: &str) -> Result<(Vec<u8>, u64)> {
        self.project.verify_binding()?;
        let (base, parts) = self.source_path(canonical)?;
        secure_bytes(&base, &parts)
    }
    pub fn origin(&self, canonical: &str) -> Result<Option<Value>> {
        if self.generated.contains_key(canonical) {
            return Ok(None);
        }
        if let Some(path) = self.context_sources.get(canonical) {
            return Ok(Some(json!({"path": path, "cwd": path.parent()})));
        }
        if canonical == "cards:" || canonical.ends_with('/') {
            return Ok(None);
        }
        let (base, parts) = self.source_path(canonical)?;
        let path = parts.iter().fold(base, |p, s| p.join(s));
        let repository = if path.starts_with(&self.project.notes) {
            self.project.notes_repo()?
        } else {
            self.project.code_repo()?
        };
        let mut value =
            json!({"path":path,"cwd":path.parent(),"repository":repository.map(|r|&r.root)});
        if let Some(code) = self.project.code_repo()?
            && repository.is_none_or(|r| r.root != code.root)
        {
            value["link_repository"] = json!(code.root);
        }
        Ok(Some(value))
    }
    pub fn uri_for_path(&self, path: &Path, directory: bool) -> Result<String> {
        let uri = if let Ok(relative) = path.strip_prefix(&self.project.notes) {
            let text = relative.to_string_lossy();
            let first = relative
                .components()
                .next()
                .map(|s| s.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default();
            format!(
                "cards:{}{text}",
                if valid_card(&first) { "" } else { "notes/" }
            )
        } else {
            format!(
                "cards:files/{}",
                path.strip_prefix(&self.project.root)?.display()
            )
        };
        Ok(uri + if directory { "/" } else { "" })
    }
    pub fn catalog(&self) -> Result<BTreeMap<crate::model::CardId, Card>> {
        let mut cards = BTreeMap::new();
        let mut bytes = 0;
        let mut sources = 0;
        for entry in bounded_dir(&self.project.notes)? {
            let name = entry.file_name().unwrap_or_default().to_string_lossy();
            if !valid_card(&name) || entry.is_symlink() {
                continue;
            }
            let index = entry.join("index.org");
            if !index.is_file() || index.is_symlink() {
                continue;
            }
            let (data, _) = self.source_bytes(&format!("cards:{name}/index.org"))?;
            bytes += data.len();
            sources += 1;
            if bytes > MAX_RETAINED_BYTES || sources > MAX_ENTRIES {
                bail!("catalog exceeds source or scan byte limit");
            }
            // One broken card must not empty the namespace: skip it here and
            // leave the diagnosis to `c check` and the read views.
            let Ok(mut card) = String::from_utf8(data)
                .map_err(anyhow::Error::from)
                .and_then(|text| parse_card(&index, text))
            else {
                continue;
            };
            for report in bounded_dir(&entry)? {
                let n = report.file_name().unwrap_or_default().to_string_lossy();
                if report.is_symlink() || !n.starts_with("report--") || !n.ends_with(".org") {
                    continue;
                }
                let (data, _) = self.source_bytes(&format!("cards:{name}/{n}"))?;
                bytes += data.len();
                sources += 1;
                if bytes > MAX_RETAINED_BYTES || sources > MAX_ENTRIES {
                    bail!("catalog exceeds source or scan byte limit");
                }
                // A malformed report only loses its activity evidence.
                if let Ok(evidence) = String::from_utf8(data)
                    .map_err(anyhow::Error::from)
                    .and_then(OrgDocument::parse)
                    .and_then(|document| crate::activity::activity(&document))
                {
                    card.activity.merge(evidence);
                }
            }
            cards.insert(card.id, card);
        }
        Ok(cards)
    }
    pub fn members(&self, view: &str) -> Result<Vec<String>> {
        let now = chrono::Local::now().naive_local();
        Ok(self
            .catalog()?
            .into_values()
            .filter(|c| match view {
                "active" => c.todo == crate::model::Lifecycle::Started && c.activity.active(now),
                "stale" => c.todo == crate::model::Lifecycle::Started && !c.activity.active(now),
                _ => c.todo.label() == view,
            })
            .map(|c| c.id.to_string())
            .collect())
    }
    pub fn entries(&self, uri: &str, recursive: bool) -> Result<Vec<String>> {
        if let Some(packet) = &self.listed_packet {
            // Return the complete resource URI at the root, without introducing
            // directory buffers or traversing the filesystem catalog.
            if uri == "cards:" || (uri.ends_with('/') && packet.starts_with(uri)) {
                return Ok(vec![packet.clone()]);
            }
            self.canonical(uri)?;
            return Ok(Vec::new());
        }
        let canonical = self.canonical(uri)?;
        if canonical == "cards:" {
            let mut entries = vec![format!("cards:{LIST_VIEW}")];
            entries.extend(VIEWS.iter().map(|s| format!("cards:{s}/")));
            entries.extend(self.catalog()?.keys().map(|cid| format!("cards:{cid}/")));
            return Ok(entries);
        }
        let tail = canonical.trim_start_matches("cards:").trim_end_matches('/');
        if VIEWS.contains(&tail) {
            return Ok(self
                .members(tail)?
                .into_iter()
                .map(|cid| format!("cards:{cid}/index.org"))
                .collect());
        }
        let (base, parts) = self.source_path(&canonical)?;
        let mut directory = base.clone();
        for part in &parts {
            directory.push(part);
            if directory.is_symlink() {
                bail!("symlink directory is outside read-only namespace");
            }
        }
        if !directory.is_dir() {
            bail!("not a directory: {uri}");
        }
        let paths = if recursive
            && !canonical.starts_with("cards:files/")
            && !canonical.starts_with("cards:notes/")
        {
            let mut paths = Vec::new();
            let mut stack = vec![directory.clone()];
            while let Some(dir) = stack.pop() {
                for path in bounded_dir(&dir)? {
                    if paths.len() >= MAX_ENTRIES {
                        bail!("directory exceeds entry limit");
                    }
                    if path.is_symlink() {
                        continue;
                    }
                    if path.is_dir() {
                        if !matches!(
                            path.file_name().and_then(|n| n.to_str()),
                            Some(".git" | "target" | "node_modules" | "__pycache__")
                        ) {
                            stack.push(path.clone());
                        }
                        paths.push(path);
                    } else {
                        paths.push(path);
                    }
                }
            }
            paths.sort();
            paths
        } else {
            bounded_dir(&directory)?
        };
        let mut result = Vec::new();
        for path in paths {
            if path.is_symlink() {
                continue;
            }
            if path.is_file() {
                result.push(self.uri_for_path(&path, false)?);
            } else if path.is_dir() && !recursive {
                result.push(self.uri_for_path(&path, true)?);
            }
        }
        Ok(result)
    }
    /// Register the live `c list` view in the generated map; links resolve
    /// against the project root like the stdin packet of `c list`.
    fn render_list(&mut self, canonical: &str) -> Result<()> {
        self.generated.insert(
            canonical.to_owned(),
            GeneratedResource {
                text: String::new(),
                name: "*c list*".into(),
                cwd: self.project.root.clone(),
                context_uri: None,
                live: Some(crate::overview::OverviewOptions {
                    kind: crate::overview::OverviewKind::List,
                    pretty: true,
                    tui: true,
                    ..Default::default()
                }),
                launch_pending: false,
            },
        );
        self.rerender(canonical)
    }
    /// Re-render a live generated view from the current cards.
    fn rerender(&mut self, canonical: &str) -> Result<()> {
        if let Some(resource) = self.generated.get_mut(canonical)
            && resource.launch_pending
        {
            resource.launch_pending = false;
            return Ok(());
        }
        let Some(options) = self
            .generated
            .get(canonical)
            .and_then(|resource| resource.live.clone())
        else {
            return Ok(());
        };
        let text = crate::overview::render_current(&self.project, &options)?;
        if text.len() > MAX_BYTES {
            bail!("generated resource exceeds byte limit");
        }
        if let Some(resource) = self.generated.get_mut(canonical) {
            resource.text = crate::display::text(&text);
        }
        Ok(())
    }
    pub fn read(&mut self, uri: &str, revision: Option<&str>, watch: bool) -> Result<Value> {
        let canonical = self.canonical(uri)?;
        if watch && !self.watched.contains_key(&canonical) && self.watched.len() >= MAX_WATCHES {
            bail!("provider watch limit reached");
        }
        if let Some(revision) = revision {
            if let Some(row) = self.retained.get(&(canonical.clone(), revision.into())) {
                let mut row = row.clone();
                row["uri"] = json!(uri);
                return Ok(row);
            }
            let current = self.read(uri, None, watch)?;
            if current["revision"].as_str() == Some(revision) {
                return Ok(current);
            }
            bail!("snapshot revision is not retained");
        }
        if canonical == format!("cards:{LIST_VIEW}") && !self.generated.contains_key(&canonical) {
            self.render_list(&canonical)?;
        } else {
            self.rerender(&canonical)?;
        }
        let (data, mtime_ns) = if let Some(resource) = self.generated.get(&canonical) {
            (resource.text.as_bytes().to_vec(), 0)
        } else if canonical == "cards:" || canonical.ends_with('/') {
            let entries = self.entries(&canonical, false)?;
            let text = format!(
                "#+title: {}\n\n{}",
                if canonical == "cards:" {
                    "Cards"
                } else {
                    &canonical[6..]
                },
                entries
                    .iter()
                    .map(|e| format!("- [[{e}][{}]]\n", &e[6..]))
                    .collect::<String>()
            );
            if text.len() > MAX_BYTES {
                bail!("generated resource exceeds byte limit");
            }
            (
                text.into_bytes(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
                    .min(u64::MAX as u128) as u64,
            )
        } else {
            self.source_bytes(&canonical)?
        };
        let revision = format!("sha256:{:x}", Sha256::digest(&data));
        let text = String::from_utf8(data)?;
        let key = (canonical.clone(), revision.clone());
        let mut row = if let Some(row) = self.retained.get(&key) {
            row.clone()
        } else {
            let name = if canonical == "cards:" {
                "Cards"
            } else {
                &canonical[6..]
            };
            let mut row = json!({
                "uri": canonical,
                "canonical_uri": canonical,
                "revision": revision,
                "text": text,
                "name": name,
                "mtime_ns": mtime_ns,
            });
            let origin = self.origin(&canonical)?;
            if origin.is_none() || canonical.ends_with(".org") {
                row["mime"] = json!("text/org");
            }
            if origin.is_none() {
                let project_root = self
                    .project
                    .root
                    .to_str()
                    .context("project root navigation requires UTF-8")?;
                row["navigation"] = json!({
                    "directory": project_root,
                    "project_root": project_root,
                });
            }
            if let Some(origin) = origin {
                row["origin"] = origin;
            }
            if let Some(resource) = self.generated.get(&canonical) {
                row["name"] = json!(resource.name);
                if let Some(uri) = &resource.context_uri {
                    row["producer_context"] = json!({"uri": uri});
                }
            }
            self.retained_bytes += row["text"].as_str().unwrap().len();
            self.retained.insert(key.clone(), row.clone());
            row
        };
        self.lru.retain(|k| k != &key);
        self.lru.push_back(key);
        while self.retained.len() > MAX_SNAPSHOTS || self.retained_bytes > MAX_RETAINED_BYTES {
            if let Some(expired) = self.lru.pop_front() {
                if let Some(row) = self.retained.remove(&expired) {
                    self.retained_bytes -= row["text"].as_str().unwrap_or("").len();
                }
            } else {
                break;
            }
        }
        if watch {
            self.watched.insert(canonical, Some(revision));
        }
        row["uri"] = json!(uri);
        Ok(row)
    }
    pub fn changes(&mut self) -> Result<Vec<Value>> {
        let watched = self.watched.clone();
        let mut changes = Vec::new();
        for (uri, previous) in watched {
            let current = self
                .read(&uri, None, true)
                .ok()
                .and_then(|r| r["revision"].as_str().map(str::to_owned));
            if current != previous {
                let mut row = json!({"uri":uri});
                if let Some(revision) = &current {
                    row["revision"] = json!(revision);
                }
                changes.push(row);
                self.watched.insert(uri, current);
            }
        }
        Ok(changes)
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn context_source_path(&self, uri: &str) -> Option<PathBuf> {
        self.context_sources.get(uri).cloned()
    }

    pub(crate) fn time_dependent_watches(&self) -> bool {
        self.watched.keys().any(|uri| {
            matches!(
                uri.as_str(),
                "cards:list" | "cards:active/" | "cards:stale/"
            ) || self
                .generated
                .get(uri)
                .is_some_and(|resource| resource.live.is_some())
        })
    }
    fn resolve_id(&self, needle: &str) -> Result<Value> {
        // Notes own the card namespace. Do not make a valid notes link depend
        // on the size of unrelated application code or data.
        let mut paths = Vec::new();
        collect_source_org(&self.project.notes, &mut paths)?;
        if let Some(found) = self.find_id(needle, paths)? {
            return Ok(found);
        }
        let mut paths = Vec::new();
        collect_source_org(&self.project.root, &mut paths)?;
        paths.retain(|path| !path.starts_with(&self.project.notes));
        self.find_id(needle, paths)?
            .ok_or_else(|| anyhow::anyhow!("missing or ambiguous Org ID"))
    }

    fn find_id(&self, needle: &str, mut paths: Vec<PathBuf>) -> Result<Option<Value>> {
        paths.sort();
        paths.dedup();
        let mut matches = Vec::new();
        let mut bytes = 0;
        let mut sources = 0;
        for path in paths {
            let uri = self.uri_for_path(&path, false)?;
            let (data, _) = match self.source_bytes(&uri) {
                Ok(v) => v,
                Err(_) => continue,
            };
            bytes += data.len();
            sources += 1;
            if bytes > MAX_RETAINED_BYTES || sources > MAX_ENTRIES {
                bail!("ID resolution exceeds scan limit");
            }
            let doc = OrgDocument::parse(String::from_utf8(data)?)?;
            for heading in &doc.headings {
                if doc
                    .properties(heading)?
                    .get("ID")
                    .is_some_and(|id| id == needle)
                {
                    matches.push(format!("file:{}", path.display()));
                }
            }
        }
        match matches.as_slice() {
            [] => Ok(None),
            [uri] => Ok(Some(json!({"uri": uri, "target": {"id": needle}}))),
            _ => bail!("missing or ambiguous Org ID"),
        }
    }

    pub fn resolve(&mut self, uri: &str, target: &str) -> Result<Value> {
        let canonical = self.canonical(uri)?;
        if target.is_empty() || target.len() > 8192 {
            bail!("invalid link target");
        }
        if target.starts_with('*') {
            return Ok(
                json!({"uri":canonical,"target":{"heading":target.trim_start_matches(['*',' '])}}),
            );
        }
        if let Some(anchor) = target.strip_prefix('#') {
            return Ok(json!({"uri":canonical,"target":{"anchor":anchor}}));
        }
        if let Some(anchor) = target.strip_prefix("<<").and_then(|s| s.strip_suffix(">>")) {
            return Ok(json!({"uri":canonical,"target":{"anchor":anchor}}));
        }
        if let Some(needle) = target.strip_prefix("id:") {
            // Generated views (c list, c next, packets) carry their own
            // heading IDs; those links stay inside the viewed document.
            if canonical == format!("cards:{LIST_VIEW}") && !self.generated.contains_key(&canonical)
            {
                self.render_list(&canonical)?;
            }
            if self
                .generated
                .get(&canonical)
                .is_some_and(|resource| org_defines_id(&resource.text, needle))
            {
                return Ok(json!({"uri":canonical,"target":{"id":needle}}));
            }
            return self.resolve_id(needle);
        }
        let (target, selector) = if let Some((target, search)) = target.split_once("::") {
            let selector = if let Ok(line) = search.parse::<u64>() {
                if line > 0 {
                    json!({"line":line})
                } else {
                    json!({"heading":search})
                }
            } else if let Some(id) = search.strip_prefix("id:") {
                json!({"id":id})
            } else if let Some(anchor) = search.strip_prefix('#') {
                json!({"anchor":anchor})
            } else {
                json!({"heading":search.trim_start_matches(['*',' '])})
            };
            (target, Some(selector))
        } else {
            (target, None)
        };
        let mut result = if let Some(pinned) = target.strip_prefix("file-rev:") {
            let (revision, filename) = pinned.split_once(':').context("invalid Git revision")?;
            if !(7..=40).contains(&revision.len())
                || !revision.bytes().all(|b| b.is_ascii_hexdigit())
            {
                bail!("invalid Git revision");
            }
            self.revision_link(&canonical, filename, revision)?
        } else {
            let target = target.strip_prefix("file:").unwrap_or(target);
            if target.starts_with("cards:") {
                let resolved = self.canonical(target)?;
                if self.generated.contains_key(&resolved) {
                    json!({"uri":resolved})
                } else if resolved == "cards:" || resolved.ends_with('/') {
                    // Only synthetic resources stay in the provider namespace.
                    self.read(&resolved, None, true)?;
                    json!({"uri":resolved})
                } else {
                    let (base, parts) = self.source_path(&resolved)?;
                    let physical = resolve(&parts.iter().fold(base, |p, s| p.join(s)))?;
                    json!({"uri": self.real_link(&physical, target)?})
                }
            } else {
                let physical = self.relative_link_path(&canonical, target)?;
                json!({"uri": self.real_link(&physical, target)?})
            }
        };
        if let Some(selector) = selector {
            result["target"] = selector;
        }
        Ok(result)
    }
    /// Real files are handed to the viewer by their real path (`file:`), so
    /// it opens and edits them from disk exactly as for a stdin packet with
    /// the same `--cwd`. `physical` is already canonical (symlinks resolved),
    /// and only regular files inside the notes store or a configured
    /// context/related root are handed out.
    fn real_link(&self, physical: &Path, target: &str) -> Result<String> {
        if !physical.starts_with(&self.project.notes)
            && !self
                .project
                .context_roots
                .iter()
                .chain(&self.project.related_roots)
                .any(|r| physical.starts_with(r))
        {
            bail!("link destination is outside configured context");
        }
        if !physical.is_file() {
            bail!("link destination missing: {target}");
        }
        Ok(format!("file:{}", physical.display()))
    }
    pub fn relative_link_path(&self, canonical: &str, target: &str) -> Result<PathBuf> {
        let target = expand_home(Path::new(target));
        if target.is_absolute() {
            return resolve(&target);
        }
        if let Some(resource) = self.generated.get(canonical) {
            return resolve(&resource.cwd.join(target));
        }
        if let Some(source) = self.context_sources.get(canonical) {
            let parent = source.parent().context("source parent missing")?;
            return resolve(&parent.join(target));
        }
        let logical = if let Some(t) = canonical.strip_prefix("cards:files/") {
            PathBuf::from(t)
        } else if let Some(t) = canonical.strip_prefix("cards:notes/") {
            Path::new("notes").join(t)
        } else {
            Path::new("notes").join(canonical.trim_start_matches("cards:"))
        };
        let mut normalized = PathBuf::new();
        for part in logical
            .parent()
            .unwrap_or(Path::new(""))
            .join(target)
            .components()
        {
            match part {
                std::path::Component::ParentDir => {
                    if !normalized.pop() {
                        bail!("link escapes project namespace");
                    }
                }
                std::path::Component::CurDir => {}
                part => normalized.push(part.as_os_str()),
            }
        }
        if let Ok(tail) = normalized.strip_prefix("notes") {
            resolve(&self.project.notes.join(tail))
        } else {
            resolve(&self.project.root.join(normalized))
        }
    }
    /// Revision discovery and probes share one deadline, including related roots.
    fn historical_link(&self, filename: &Path, revision: &str, bases: &[PathBuf]) -> Result<Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let query = |root: &Path, args: &[&str]| -> Result<std::process::Output> {
            let remaining = deadline
                .checked_duration_since(std::time::Instant::now())
                .context("pinned repository lookup timed out")?;
            crate::git::command_timeout(root, args, None, remaining)
        };
        let code = self
            .project
            .code_repo()?
            .map(|repository| repository.root.clone());
        let mut repositories = Vec::new();
        if let Some(code) = &code {
            repositories.push(code.clone());
        }
        if let Some(notes) = self.project.notes_repo()?
            && !repositories.contains(&notes.root)
        {
            repositories.push(notes.root.clone());
        }
        for base in bases {
            if repositories
                .iter()
                .any(|root| base.starts_with(root) && !base.join(".git").exists())
            {
                continue;
            }
            let probe = query(base, &["rev-parse", "--show-toplevel"])?;
            if probe.status.success() {
                let root = resolve(Path::new(String::from_utf8(probe.stdout)?.trim()))?;
                if !repositories.contains(&root) {
                    repositories.push(root);
                }
            }
        }
        let mut matches = Vec::new();
        for repository in repositories {
            let path = resolve(&if filename.is_absolute() {
                filename.to_owned()
            } else {
                repository.join(filename)
            })?;
            if !path.starts_with(&repository)
                || !self
                    .project
                    .context_roots
                    .iter()
                    .chain(&self.project.related_roots)
                    .any(|root| path.starts_with(root))
            {
                continue;
            }
            let relative = path.strip_prefix(&repository)?.to_string_lossy();
            let spec = format!("{revision}:{relative}");
            if query(&repository, &["cat-file", "-e", &spec])?
                .status
                .success()
            {
                if code.as_ref() == Some(&repository) {
                    return Ok(
                        json!({"uri": format!("file:{}", path.display()), "revision": revision}),
                    );
                }
                matches.push(path);
            }
        }
        if matches.len() != 1 {
            bail!("missing or ambiguous pinned reference in configured repositories");
        }
        Ok(json!({"uri": format!("file:{}", matches[0].display()), "revision": revision}))
    }

    fn revision_link(&mut self, canonical: &str, filename: &str, revision: &str) -> Result<Value> {
        let allowed = self
            .project
            .context_roots
            .iter()
            .chain(&self.project.related_roots)
            .collect::<Vec<_>>();
        let mut bases = vec![self.project.root.clone()];
        bases.extend(self.project.related_roots.clone());
        bases.extend(self.project.context_roots.clone());
        let file = expand_home(Path::new(filename));
        for base in &bases {
            let candidate = resolve(&if file.is_absolute() {
                file.clone()
            } else {
                base.join(&file)
            })?;
            if candidate.is_file() && allowed.iter().any(|r| candidate.starts_with(r)) {
                return self.resolve(canonical, &format!("file:{}", candidate.display()));
            }
        }
        self.historical_link(&file, revision, &bases)
    }
}
/// Scan bounds count visited entries, not only the Org files selected afterward.
fn collect_source_org(root: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    let mut pending = vec![root.to_owned()];
    let mut visited = 0;
    while let Some(directory) = pending.pop() {
        for path in bounded_dir(&directory)? {
            visited += 1;
            if visited > MAX_ENTRIES {
                bail!("ID resolution exceeds source limit");
            }
            if path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                if !matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some(".git" | "target" | "node_modules" | "__pycache__")
                ) {
                    pending.push(path);
                }
            } else if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("org"))
            {
                files.push(path);
            }
        }
    }
    Ok(())
}

/// The readable label of a generated packet: view commands by name
/// (`status` shows as `next`), card packets by their card IDs plus a command
/// suffix (`C170`, `C170-C171-full`, `C170-members`, more than four as
/// `C125-to-C140-12-cards`), and peeks as `peek-<file>`. Never empty.
///
/// Subject cards come from the packet's top-level headings, which name each
/// subject (`* C170 | …`, `* C170 members …`, `* [[file:…][C170 - …:]]`);
/// sources also hold linked excerpts, so they are only the fallback.
pub fn packet_label(command: &str, text: &str, sources: &[PathBuf]) -> String {
    let card_of = |path: &Path| {
        path.parent()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| valid_card(name))
    };
    let subjects = text
        .lines()
        .filter_map(|line| {
            let heading = line.strip_prefix("* ")?;
            let heading = heading
                .strip_prefix("[[")
                .and_then(|link| link.split_once("][").map(|(_, label)| label))
                .unwrap_or(heading);
            let end = heading
                .char_indices()
                .skip(1)
                .find(|(_, c)| !c.is_ascii_digit())
                .map_or(heading.len(), |(at, _)| at);
            Some(heading[..end].to_owned()).filter(|id| valid_card(id))
        })
        .collect::<Vec<_>>();
    let command = if command == "status" { "next" } else { command };
    let label = if command == "peek" {
        sources.first().and_then(|path| {
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            Some(format!(
                "peek-{}",
                if stem == "index" {
                    card_of(path).unwrap_or(stem)
                } else {
                    stem
                }
            ))
        })
    } else if matches!(
        command,
        "show-brief" | "show-full" | "members" | "deps" | "groups" | "priority" | "related" | "go"
    ) {
        let mut ids = Vec::<String>::new();
        let fallback = || sources.iter().filter_map(|path| card_of(path)).collect();
        let candidates: Vec<String> = if subjects.is_empty() {
            fallback()
        } else {
            subjects
        };
        for id in candidates {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let suffix = match command {
            "show-brief" => String::new(),
            "show-full" => "-full".to_owned(),
            other => format!("-{other}"),
        };
        match ids.len() {
            0 => None,
            1..=4 => Some(ids.join("-") + &suffix),
            count => Some(format!(
                "{}-to-{}-{count}-cards{suffix}",
                ids[0],
                ids[count - 1]
            )),
        }
    } else {
        None
    };
    let label = sanitize_segment(&label.unwrap_or_else(|| command.to_owned()));
    if label.is_empty() {
        "packet".to_owned()
    } else {
        label
    }
}

/// Keep `[A-Za-z0-9._-]`, map anything else to `-`, and trim separators so
/// the segment can never be `.`/`..` or empty-looking.
pub fn sanitize_segment(text: &str) -> String {
    let mapped = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>();
    mapped.trim_matches(['-', '.']).to_owned()
}

/// Whether an Org text has a property line `:ID: <id>` (key case-insensitive).
fn org_defines_id(text: &str, id: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.len() > 4 && line[..4].eq_ignore_ascii_case(":ID:") && line[4..].trim() == id
    })
}

fn valid_card(name: &str) -> bool {
    let Some(digits) = name.strip_prefix('C') else {
        return false;
    };
    !digits.is_empty() && !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit())
}
fn bounded_dir(path: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(path)? {
        if paths.len() >= MAX_ENTRIES {
            bail!("directory exceeds entry limit");
        }
        paths.push(entry?.path());
    }
    paths.sort();
    Ok(paths)
}
#[cfg(unix)]
fn secure_bytes(base: &Path, parts: &[String]) -> Result<(Vec<u8>, u64)> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
    };
    if parts.is_empty() {
        bail!("resource is not a regular file");
    }
    let name = CString::new(base.as_os_str().as_bytes())?;
    // SAFETY: path is a valid NUL-terminated C string; returned descriptor has one owner.
    let fd = unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: fd is a freshly opened descriptor transferred once to OwnedFd.
    let mut directory = unsafe { OwnedFd::from_raw_fd(fd) };
    for part in &parts[..parts.len() - 1] {
        let name = CString::new(part.as_bytes())?;
        // SAFETY: dirfd is live and name is valid; NOFOLLOW prevents component symlinks.
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: freshly opened fd is uniquely transferred.
        directory = unsafe { OwnedFd::from_raw_fd(fd) };
    }
    let name = CString::new(parts.last().unwrap().as_bytes())?;
    // SAFETY: live dirfd/name, nofollow and nonblock reject escaped or blocking sources.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: fd has exactly one File owner.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let before = file.metadata()?;
    if !before.is_file() {
        bail!("resource is not a regular file");
    }
    let mut data = Vec::with_capacity((before.len() as usize).min(MAX_BYTES));
    file.by_ref()
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MAX_BYTES {
        bail!("resource exceeds byte limit");
    }
    let after = file.metadata()?;
    if (
        before.len(),
        before.mtime(),
        before.mtime_nsec(),
        before.ctime(),
        before.ctime_nsec(),
    ) != (
        after.len(),
        after.mtime(),
        after.mtime_nsec(),
        after.ctime(),
        after.ctime_nsec(),
    ) {
        bail!("source changed during snapshot capture; retry read");
    }
    let mtime = (after.mtime().max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(after.mtime_nsec().max(0) as u64);
    Ok((data, mtime))
}
#[cfg(not(unix))]
fn secure_bytes(_base: &Path, _parts: &[String]) -> Result<(Vec<u8>, u64)> {
    bail!("secure cards resource reads currently require Unix")
}
