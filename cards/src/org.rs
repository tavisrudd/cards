//! Lossless Org profile parsing and serialized native edits.
use anyhow::{Context, Result, bail};
use chrono::{Local, NaiveDateTime};
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
    ops::Range,
    path::Path,
};
#[derive(Clone, Debug)]
pub struct Heading {
    pub start: usize,
    pub end: usize,
    pub level: usize,
    pub title_range: Range<usize>,
    pub name_range: Range<usize>,
    pub keyword: Option<String>,
    pub done: bool,
    pub commented: bool,
}
#[derive(Clone, Debug)]
pub struct OrgDocument {
    pub text: String,
    pub lines: Vec<Range<usize>>,
    pub headings: Vec<Heading>,
    pub eol: &'static str,
    literal: Vec<bool>,
    drawers: Vec<Range<usize>>,
}
fn marker(s: &str) -> Option<&str> {
    let s = s.trim();
    if s.starts_with(':')
        && s.ends_with(':')
        && s.len() > 2
        && s[1..s.len() - 1]
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    {
        Some(&s[1..s.len() - 1])
    } else {
        None
    }
}
fn block_begin(s: &str) -> Option<String> {
    ascii_prefix(s.trim(), "#+begin_")
        .and_then(|r| r.split_whitespace().next())
        .map(str::to_ascii_lowercase)
}

fn ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let candidate = text.get(..prefix.len())?;
    candidate
        .eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn block_end(line: &str, kind: &str) -> bool {
    ascii_prefix(line.trim(), "#+end_").is_some_and(|suffix| suffix.eq_ignore_ascii_case(kind))
}
/// The property delimiter is the colon before whitespace (or end of line),
/// not the colon separating a Babel key from its language suffix.
fn property(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim().strip_prefix(':')?;
    let (index, _) = rest.char_indices().find(|(i, c)| {
        *c == ':'
            && rest[*i + 1..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
    })?;
    let key = &rest[..index];
    (!key.is_empty() && !key.chars().any(char::is_whitespace))
        .then_some((key, rest[index + 1..].trim()))
}

/// Org decorations are positional: declared TODO, priority, COMMENT, tags.
/// Progress cookies and arbitrary leading words remain part of the name.
fn heading_name<'a>(raw: &'a str, states: &HashSet<String>) -> (&'a str, Option<String>, bool) {
    let mut name = raw.trim();
    let first = name.split_whitespace().next().unwrap_or("");
    let keyword = states.contains(first).then(|| first.to_owned());
    if keyword.is_some() {
        name = name[first.len()..].trim_start();
    }
    if name.starts_with("[#")
        && name.as_bytes().get(3) == Some(&b']')
        && name
            .get(4..)
            .is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace))
    {
        name = name[4..].trim_start();
    }
    let commented = name == "COMMENT" || name.starts_with("COMMENT ");
    if commented {
        name = name[7..].trim_start();
    }
    if let Some(tags) = name.split_whitespace().last()
        && tags.len() > 2
        && tags.starts_with(':')
        && tags.ends_with(':')
        && tags[1..tags.len() - 1].split(':').all(|tag| {
            !tag.is_empty()
                && tag
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '%'))
        })
    {
        name = name[..name.len() - tags.len()].trim_end();
    }
    (name, keyword, commented)
}

impl OrgDocument {
    pub fn parse(text: impl Into<String>) -> Result<Self> {
        let text = text.into();
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut lines = Vec::new();
        let mut pos = 0;
        for line in text.split_inclusive('\n') {
            lines.push(pos..pos + line.len());
            pos += line.len();
        }
        let mut headings: Vec<Heading> = Vec::new();
        let mut block = None::<String>;
        let mut literal = vec![false; lines.len()];
        for (i, range) in lines.iter().enumerate() {
            let line = text[range.clone()].trim_end_matches(['\r', '\n']);
            if let Some(name) = &block {
                literal[i] = true;
                if block_end(line, name) {
                    block = None;
                }
                continue;
            }
            if let Some(name) = block_begin(line) {
                literal[i] = true;
                block = Some(name);
                continue;
            }
            let level = line.bytes().take_while(|b| *b == b'*').count();
            if level > 0 && line.as_bytes().get(level) == Some(&b' ') {
                if let Some(last) = headings.last_mut() {
                    last.end = i;
                }
                let title_range = range.start + level + 1..range.start + line.len();
                headings.push(Heading {
                    start: i,
                    end: lines.len(),
                    level,
                    name_range: title_range.clone(),
                    title_range,
                    keyword: None,
                    done: false,
                    commented: false,
                });
            }
        }
        if block.is_some() {
            bail!("unclosed Org block");
        }
        // Cache the next END and heading in one backwards pass. A marker
        // with no END before that heading is ordinary body text.
        let mut ends = vec![None; lines.len()];
        let mut end = None;
        let mut boundary = lines.len();
        let mut heading = headings.iter().rev().peekable();
        for i in (0..lines.len()).rev() {
            if heading.peek().is_some_and(|h| h.start == i) {
                boundary = i;
                heading.next();
            }
            if !literal[i] && text[lines[i].clone()].trim().eq_ignore_ascii_case(":END:") {
                end = Some(i);
            }
            ends[i] = end.filter(|e| *e < boundary);
        }
        let mut drawers = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            if !literal[i]
                && marker(text[lines[i].clone()].trim())
                    .is_some_and(|n| !n.eq_ignore_ascii_case("END"))
                && let Some(end) = ends[i]
            {
                drawers.push(i..end + 1);
                i = end + 1;
            } else {
                i += 1;
            }
        }
        let mut doc = Self {
            text,
            lines,
            headings,
            eol,
            literal,
            drawers,
        };
        let (states, done) = doc.keywords()?;
        for h in &mut doc.headings {
            let raw = &doc.text[h.title_range.clone()];
            let (name, keyword, commented) = heading_name(raw, &states);
            let offset = name.as_ptr() as usize - raw.as_ptr() as usize;
            h.name_range = h.title_range.start + offset..h.title_range.start + offset + name.len();
            h.done = keyword.as_ref().is_some_and(|k| done.contains(k));
            h.keyword = keyword;
            h.commented = commented;
        }
        Ok(doc)
    }
    pub fn name(&self, h: &Heading) -> &str {
        &self.text[h.name_range.clone()]
    }
    pub fn literal_line(&self, i: usize) -> bool {
        self.literal[i]
    }
    pub fn drawer_line(&self, i: usize) -> bool {
        let at = self.drawers.partition_point(|r| r.start <= i);
        at > 0 && i < self.drawers[at - 1].end
    }
    pub fn line(&self, index: usize) -> &str {
        &self.text[self.lines[index].clone()]
    }
    pub fn title(&self, h: &Heading) -> &str {
        &self.text[h.title_range.clone()]
    }
    pub fn drawer(&self, h: &Heading, name: &str) -> Result<Option<Range<usize>>> {
        Ok(self
            .drawers
            .iter()
            .find(|r| {
                r.start > h.start
                    && r.end <= h.end
                    && marker(self.line(r.start)).is_some_and(|n| n.eq_ignore_ascii_case(name))
            })
            .cloned())
    }
    pub fn properties(&self, h: &Heading) -> Result<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        if let Some(r) = self.drawer(h, "PROPERTIES")? {
            for i in r.start + 1..r.end - 1 {
                let s = self.line(i).trim();
                if let Some((key, value)) = property(s) {
                    let key = key.to_ascii_uppercase();
                    if out.insert(key.clone(), value.trim().to_owned()).is_some() {
                        bail!("duplicate Org property: {key}");
                    }
                }
            }
        }
        Ok(out)
    }
    /// Byte range of `key`'s trimmed value in `h`'s property drawer, so an
    /// edit can replace the value alone and keep the line's alignment.
    pub fn property_value_range(&self, h: &Heading, key: &str) -> Result<Option<Range<usize>>> {
        let Some(r) = self.drawer(h, "PROPERTIES")? else {
            return Ok(None);
        };
        for i in r.start + 1..r.end - 1 {
            let line = self.line(i);
            if let Some((name, value)) = property(line)
                && name.eq_ignore_ascii_case(key)
            {
                let start =
                    self.lines[i].start + (value.as_ptr() as usize - line.as_ptr() as usize);
                return Ok(Some(start..start + value.len()));
            }
        }
        Ok(None)
    }
    /// The file's own property drawer, before its first heading.
    pub fn preamble_properties(&self) -> Result<BTreeMap<String, String>> {
        let end = self
            .headings
            .first()
            .map_or(self.lines.len(), |heading| heading.start);
        let mut out = BTreeMap::new();
        for range in self.drawers.iter().filter(|range| range.end <= end) {
            if !marker(self.line(range.start))
                .is_some_and(|name| name.eq_ignore_ascii_case("PROPERTIES"))
            {
                continue;
            }
            for index in range.start + 1..range.end - 1 {
                if let Some((key, value)) = property(self.line(index).trim()) {
                    let key = key.to_ascii_uppercase();
                    if out.insert(key.clone(), value.trim().to_owned()).is_some() {
                        bail!("duplicate Org property: {key}");
                    }
                }
            }
        }
        Ok(out)
    }
    pub fn find(&self, id: &str) -> Result<Heading> {
        let mut matches = Vec::new();
        for h in &self.headings {
            if self.properties(h)?.get("ID").is_some_and(|v| v == id) {
                matches.push(h.clone());
            }
        }
        if matches.len() != 1 {
            bail!("ID {id} has {} destinations in the file", matches.len());
        }
        Ok(matches.remove(0))
    }
    pub fn heading_id(&self, h: &Heading) -> Result<Option<String>> {
        Ok(self.properties(h)?.get("ID").cloned())
    }
    /// `#+filetags:` lines of the card header, which ends at the first
    /// top-level heading other than the metadata heading. Each entry is the
    /// line index and its tags; a line that is not `:tag1:tag2:` is an error.
    pub fn file_tags(&self) -> Result<Vec<(usize, Vec<String>)>> {
        let mut found = Vec::new();
        for i in 0..self.lines.len() {
            let line = self.line(i).trim_end_matches(['\r', '\n']);
            if line.starts_with("* ") && !matches!(line, "* meta" | "* COMMENT meta") {
                break;
            }
            let Some(rest) = ascii_prefix(line, "#+filetags:") else {
                continue;
            };
            let value = rest.trim();
            let valid = value.len() > 2
                && value.starts_with(':')
                && value.ends_with(':')
                && value[1..value.len() - 1].split(':').all(|tag| {
                    !tag.is_empty()
                        && tag
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '%'))
                });
            if !valid {
                bail!(
                    "malformed #+filetags line {}: {line:?}; use #+filetags: :tag1:tag2: \
                     (colon-delimited tags of letters, digits, _ @ # %)",
                    i + 1
                );
            }
            found.push((
                i,
                value[1..value.len() - 1]
                    .split(':')
                    .map(str::to_owned)
                    .collect(),
            ));
        }
        Ok(found)
    }
    /// Add or remove one file tag. Returns whether the document changed.
    pub fn set_file_tag(&mut self, tag: &str, add: bool) -> Result<bool> {
        let lines = self.file_tags()?;
        if lines.iter().any(|(_, tags)| tags.iter().any(|t| t == tag)) == add {
            return Ok(false);
        }
        let eol = self.eol;
        if add {
            if let Some((i, tags)) = lines.first() {
                let line = format!("#+filetags: :{}:{tag}:{eol}", tags.join(":"));
                self.replace(self.lines[*i].clone(), &line)?;
            } else {
                let at = (0..self.lines.len())
                    .find(|i| ascii_prefix(self.line(*i), "#+title:").is_some())
                    .map(|i| i + 1)
                    .or_else(|| self.headings.first().map(|h| h.end))
                    .unwrap_or(self.lines.len());
                self.insert_lines(at, &format!("#+filetags: :{tag}:"))?;
            }
        } else {
            for (i, tags) in lines.iter().rev() {
                if !tags.iter().any(|t| t == tag) {
                    continue;
                }
                let kept: Vec<_> = tags.iter().filter(|t| *t != tag).cloned().collect();
                let line = if kept.is_empty() {
                    String::new()
                } else {
                    format!("#+filetags: :{}:{eol}", kept.join(":"))
                };
                self.replace(self.lines[*i].clone(), &line)?;
            }
        }
        Ok(true)
    }
    pub fn replace(&mut self, range: Range<usize>, value: &str) -> Result<()> {
        let mut text = self.text.clone();
        text.replace_range(range, value);
        *self = Self::parse(text)?;
        Ok(())
    }
    pub fn insert_lines(&mut self, index: usize, value: &str) -> Result<()> {
        if value.is_empty() {
            return Ok(());
        }
        let offset = self.lines.get(index).map_or(self.text.len(), |r| r.start);
        let mut insert = String::new();
        if offset > 0 && !self.text[..offset].ends_with('\n') {
            insert.push_str(self.eol);
        }
        for line in value.lines() {
            insert.push_str(line);
            insert.push_str(self.eol);
        }
        self.replace(offset..offset, &insert)
    }
    pub fn put(&mut self, id: &str, key: &str, value: Option<&str>) -> Result<()> {
        let h = self.find(id)?;
        let r = self
            .drawer(&h, "PROPERTIES")?
            .ok_or_else(|| anyhow::anyhow!("heading ID requires a properties drawer"))?;
        for i in r.start + 1..r.end - 1 {
            let s = self.line(i).trim();
            if property(s).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key)) {
                let new = value.map_or(String::new(), |v| format!(":{key}: {v}{}", self.eol));
                return self.replace(self.lines[i].clone(), &new);
            }
        }
        if let Some(value) = value {
            self.insert_lines(r.end - 1, &format!(":{key}: {value}"))?;
        }
        Ok(())
    }
    pub fn append_drawer(&mut self, id: &str, name: &str, value: &str) -> Result<()> {
        let h = self.find(id)?;
        if let Some(r) = self.drawer(&h, name)? {
            self.insert_lines(r.end - 1, value)
        } else {
            let i = self
                .drawer(&h, "PROPERTIES")?
                .map_or(h.start + 1, |r| r.end);
            self.insert_lines(i, &format!(":{name}:\n{value}\n:END:"))
        }
    }
    pub fn keywords(&self) -> Result<(HashSet<String>, HashSet<String>)> {
        let mut declarations = Vec::new();
        let mut block = None::<String>;
        for i in 0..self.lines.len() {
            let s = self.line(i).trim();
            if let Some(n) = &block {
                if block_end(s, n) {
                    block = None;
                }
                continue;
            }
            if let Some(n) = block_begin(s) {
                block = Some(n);
                continue;
            }
            if let Some((key, value)) = s.split_once(':')
                && ["#+todo", "#+seq_todo", "#+typ_todo"]
                    .iter()
                    .any(|k| key.eq_ignore_ascii_case(k))
            {
                declarations.push(value.to_owned());
            }
        }
        if declarations.is_empty() {
            declarations.push("TODO | DONE".into());
        }
        let mut states = HashSet::new();
        let mut done = HashSet::new();
        for declaration in declarations {
            let words: Vec<_> = declaration
                .split_whitespace()
                .map(|w| w.split('(').next().unwrap_or(w))
                .collect();
            if words.is_empty() || words.last() == Some(&"|") {
                bail!("invalid Org TODO declaration");
            }
            let separator = words
                .iter()
                .rposition(|w| *w == "|")
                .map_or(words.len().saturating_sub(1), |i| i + 1);
            for (i, w) in words.iter().enumerate() {
                if *w != "|" {
                    states.insert((*w).into());
                    if i >= separator {
                        done.insert((*w).into());
                    }
                }
            }
        }
        Ok((states, done))
    }
    pub fn stamp(&mut self, clock_id: Option<&str>, now: NaiveDateTime) -> Result<usize> {
        if clock_id.is_some_and(|v| v.is_empty() || v.chars().any(char::is_whitespace)) {
            bail!("--clock-id must be one Org ID");
        }
        let mut ids = HashSet::new();
        for h in &self.headings {
            if let Some(id) = self.properties(h)?.get("ID")
                && !id.is_empty()
                && !ids.insert(id.clone())
            {
                bail!("duplicate Org heading ID");
            }
        }
        let mut changed = 0;
        let entries = self.headings.clone();
        for h in entries.into_iter().rev() {
            let props = self.properties(&h)?;
            let fields = missing_stamp_fields(&props, clock_id, now);
            if fields.is_empty() {
                continue;
            }
            self.insert_stamp_fields(&h, fields)?;
            changed += 1;
        }
        Ok(changed)
    }

    fn insert_stamp_fields(
        &mut self,
        heading: &Heading,
        fields: Vec<(&str, String)>,
    ) -> Result<()> {
        if let Some(drawer) = self.drawer(heading, "PROPERTIES")? {
            let mut replacements = Vec::new();
            let mut additions = Vec::new();
            for (key, value) in fields {
                let prefix = format!(":{key}:");
                let existing = (drawer.start + 1..drawer.end - 1).find(|line| {
                    self.line(*line)
                        .trim()
                        .get(..prefix.len())
                        .is_some_and(|text| text.eq_ignore_ascii_case(&prefix))
                });
                if let Some(line) = existing {
                    replacements.push((
                        self.lines[line].clone(),
                        format!(":{key}: {value}{}", self.eol),
                    ));
                } else {
                    additions.push(format!(":{key}: {value}"));
                }
            }
            self.insert_lines(drawer.end - 1, &additions.join("\n"))?;
            replacements.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
            for (range, value) in replacements {
                self.replace(range, &value)?;
            }
            return Ok(());
        }
        let mut line = heading.start + 1;
        while line < heading.end
            && ["SCHEDULED:", "DEADLINE:", "CLOSED:"]
                .iter()
                .any(|prefix| self.line(line).trim_start().starts_with(prefix))
        {
            line += 1;
        }
        let body = fields
            .into_iter()
            .map(|(key, value)| format!(":{key}: {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.insert_lines(line, &format!(":PROPERTIES:\n{body}\n:END:"))
    }
}

fn missing_stamp_fields(
    properties: &BTreeMap<String, String>,
    clock_id: Option<&str>,
    now: NaiveDateTime,
) -> Vec<(&'static str, String)> {
    let mut fields = Vec::with_capacity(3);
    if properties.get("ID").is_none_or(|value| value.is_empty()) {
        fields.push(("ID", new_id()));
    }
    if properties.get("ADDED").is_none_or(|value| value.is_empty()) {
        fields.push(("ADDED", now.format("[%Y-%m-%d %a %H:%M]").to_string()));
        if let Some(id) = clock_id
            && !properties.contains_key("CLOCK-WHEN-ADDED")
        {
            fields.push(("CLOCK-WHEN-ADDED", id.into()));
        }
    }
    fields
}
pub fn new_id() -> String {
    format!("org:{}", uuid::Uuid::now_v7())
}
pub fn normalize_id(value: &str) -> String {
    let value = value.strip_prefix("id:").unwrap_or(value);
    let raw = value.strip_prefix("org:").unwrap_or(value);
    uuid::Uuid::parse_str(raw)
        .map(|u| format!("org:{u}"))
        .unwrap_or_else(|_| value.into())
}
pub fn modify<T>(
    path: &Path,
    lock_directory: &Path,
    edit: impl FnOnce(&mut OrgDocument) -> Result<T>,
) -> Result<T> {
    let path = path.canonicalize()?;
    std::fs::create_dir_all(lock_directory)?;
    let key = format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()));
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(lock_directory.join(key))?;
    lock.lock_exclusive()?;
    let original = std::fs::read(&path)?;
    let mut doc = String::from_utf8(original.clone())
        .map_err(anyhow::Error::from)
        .and_then(OrgDocument::parse)
        .with_context(|| path.display().to_string())?;
    let result = edit(&mut doc)?;
    if doc.text.as_bytes() != original {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        temp.write_all(doc.text.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.as_file()
            .set_permissions(std::fs::metadata(&path)?.permissions())?;
        if std::fs::read(&path)? != original {
            bail!("file changed during Org edit: {}", path.display());
        }
        temp.persist(&path).map_err(|e| e.error)?;
        std::fs::File::open(path.parent().unwrap())?.sync_all()?;
    }
    Ok(result)
}
pub fn stamp_file(path: &Path, lock_directory: &Path, clock_id: Option<&str>) -> Result<usize> {
    modify(path, lock_directory, |doc| {
        doc.stamp(clock_id, Local::now().naive_local())
    })
}
