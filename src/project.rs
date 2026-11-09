//! Canonical application identity and independently configured notes stores.
//! Logical attachment paths are retained to detect symlink changes before writes;
//! operational paths and repository bindings always use canonical identities.
use crate::git::GitRepo;
use anyhow::{Context, Result, bail};
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesMode {
    CheckoutLocal,
    Shared,
    UnconfiguredShared,
}
impl NotesMode {
    pub fn is_shared(self) -> bool {
        self != Self::CheckoutLocal
    }
}
#[derive(Debug, Clone)]
pub struct Project {
    pub root: PathBuf,
    pub notes_path: PathBuf,
    pub notes: PathBuf,
    pub mode: NotesMode,
    pub project_id: String,
    pub context_roots: Vec<PathBuf>,
    pub related_roots: Vec<PathBuf>,
    code: OnceCell<Option<GitRepo>>,
    notes_git: OnceCell<Option<GitRepo>>,
}

/// Reuse discovery only for one bounded source-preparation pass. Project and
/// long-lived viewer providers must not retain these filesystem facts.
#[derive(Default)]
pub(crate) struct PinnedSourceCache {
    repositories: HashMap<PathBuf, Option<GitRepo>>,
}

impl PinnedSourceCache {
    fn discover(&mut self, path: &Path, deadline: Option<Instant>) -> Result<Option<GitRepo>> {
        let directory = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        if let Some(repo) = self.repositories.get(directory) {
            return Ok(repo.clone());
        }
        let repo = match deadline {
            None => GitRepo::discover(directory)?,
            Some(deadline) => GitRepo::discover_deadline(directory, deadline)?,
        };
        self.repositories.insert(directory.to_owned(), repo.clone());
        Ok(repo)
    }
}
pub fn expand_home(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if (s == "~" || s.starts_with("~/"))
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(s.trim_start_matches('~').trim_start_matches('/'));
    }
    path.to_path_buf()
}
pub fn resolve(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        return Ok(path.canonicalize()?);
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut missing = Vec::new();
    let mut ancestor = abs.as_path();
    while !ancestor.exists() {
        missing.push(ancestor.file_name().context("invalid path")?.to_os_string());
        ancestor = ancestor.parent().context("invalid path")?;
    }
    let mut result = ancestor.canonicalize()?;
    for part in missing.into_iter().rev() {
        if part == ".." {
            result.pop();
        } else if part != "." {
            result.push(part);
        }
    }
    Ok(result)
}
impl Project {
    /// Standalone Org edits need repository locks but no card-store attachment.
    /// This constructor is used only after ordinary card-project discovery fails.
    pub fn for_file_edits(root: &Path) -> Result<Self> {
        let root = resolve(root)?;
        let repo = GitRepo::discover(&root)?;
        Ok(Self {
            notes_path: root.join("notes"),
            notes: root.join("notes"),
            context_roots: vec![root.clone()],
            related_roots: Vec::new(),
            root,
            mode: NotesMode::CheckoutLocal,
            project_id: String::new(),
            code: OnceCell::from(repo.clone()),
            notes_git: OnceCell::from(repo),
        })
    }

    pub fn discover(path: &Path, explicit: bool, notes_dir: Option<&Path>) -> Result<Self> {
        let path = resolve(path)?;
        for candidate in path.ancestors() {
            if candidate.join("AGENTS.md").is_file()
                && (candidate.join(".c.toml").is_file()
                    || candidate.join("notes").is_dir()
                    || notes_dir.is_some())
            {
                return Self::new(candidate, notes_dir);
            }
            if explicit {
                break;
            }
        }
        bail!(
            "no project root with AGENTS.md and notes/configuration; pass --root for external notes"
        )
    }
    pub fn new(root: &Path, notes_dir: Option<&Path>) -> Result<Self> {
        let root = resolve(root)?;
        let config = read_config(&root)?;
        let get = |section: &str, key: &str| config.get(section).and_then(|v| v.get(key));
        let raw = notes_dir.map(Path::to_path_buf).unwrap_or_else(|| {
            PathBuf::from(
                get("notes", "path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("notes"),
            )
        });
        let mut logical = expand_home(&raw);
        if !logical.is_absolute() {
            logical = if notes_dir.is_some() {
                std::env::current_dir()?
            } else {
                root.clone()
            }
            .join(logical)
        }
        if !logical.is_dir() {
            bail!(
                "notes directory missing or dangling: {}; restore attachment or configure [notes] path",
                logical.display()
            )
        }
        let notes = resolve(&logical)?;
        let code_repo = GitRepo::discover(&root)?;
        let notes_anchor = notes.ancestors().find(|p| p.join(".git").exists());
        let code_anchor = root.ancestors().find(|p| p.join(".git").exists());
        let notes_repo = if notes_anchor == code_anchor {
            code_repo.clone()
        } else {
            GitRepo::discover(&notes)?
        };
        let independent = notes_repo
            .as_ref()
            .is_some_and(|n| code_repo.as_ref().is_none_or(|c| c.common != n.common));
        let mode = match get("notes", "mode")
            .and_then(|v| v.as_str())
            .unwrap_or(if independent {
                "unconfigured-shared"
            } else {
                "checkout-local"
            }) {
            "checkout-local" => NotesMode::CheckoutLocal,
            "shared" => NotesMode::Shared,
            "unconfigured-shared" => NotesMode::UnconfiguredShared,
            _ => bail!("notes mode must be shared or checkout-local"),
        };
        if independent && mode == NotesMode::CheckoutLocal {
            bail!("independent notes Git repository requires shared mode")
        }
        if mode == NotesMode::CheckoutLocal && !notes.starts_with(&root) {
            bail!("external notes require shared mode")
        }
        let project_id = match get("project", "id") {
            None => String::new(),
            Some(v) => v.as_str().context("project id must be text")?.to_owned(),
        };
        let mut context_roots = vec![root.clone(), notes.clone()];
        context_roots.extend(configured_roots(&config, &root, "context", "roots")?);
        let mut seen = HashSet::new();
        context_roots.retain(|p| seen.insert(p.clone()));
        let related_roots = configured_roots(&config, &root, "related", "repositories")?;
        let out = Self {
            root,
            notes_path: logical,
            notes,
            mode,
            project_id,
            context_roots,
            related_roots,
            code: OnceCell::from(code_repo),
            notes_git: OnceCell::from(notes_repo),
        };
        out.verify_binding()?;
        Ok(out)
    }
    pub fn code_repo(&self) -> Result<Option<&GitRepo>> {
        Ok(self.code.get().and_then(Option::as_ref))
    }
    pub fn notes_repo(&self) -> Result<Option<&GitRepo>> {
        Ok(self.notes_git.get().and_then(Option::as_ref))
    }
    pub fn backend(&self) -> Result<&Path> {
        if self.mode.is_shared() {
            Ok(&self
                .notes_repo()?
                .context("coordination requires notes Git")?
                .root)
        } else {
            Ok(&self.root)
        }
    }
    pub fn prefix(&self) -> Result<String> {
        Ok(self
            .notes_repo()?
            .map(|r| {
                self.notes
                    .strip_prefix(&r.root)
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .transpose()?
            .unwrap_or_default())
    }
    pub fn verify_binding(&self) -> Result<()> {
        if resolve(&self.notes_path)? != self.notes || !self.notes.is_dir() {
            bail!("notes attachment changed during command; restore configured notes store")
        }
        if let Some(repo) = self.code_repo()? {
            let path = repo.common.join("c-notes-binding.json");
            if path.is_file() {
                let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
                let expected = serde_json::json!([
                    self.notes_repo()?
                        .map(|r| r.common.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    self.prefix()?
                ]);
                if v["project"] != self.project_id || v["location"] != expected {
                    bail!(
                        "notes store differs from the registered project binding; restore the configured notes attachment"
                    )
                }
            }
        }
        Ok(())
    }
    pub fn mutation_ready(&self) -> Result<()> {
        if self.mode == NotesMode::UnconfiguredShared {
            bail!(
                "notes belong to a separate Git repository; declare [notes] mode = \"shared\" and [project] id in .c.toml before mutations"
            )
        }
        if self.mode == NotesMode::Shared {
            let n = self
                .notes_repo()?
                .context("shared notes require Git-backed notes and application repositories")?;
            self.code_repo()?
                .context("shared notes require Git-backed notes and application repositories")?;
            if n.root != n.primary {
                bail!("shared notes must attach the primary notes checkout")
            }
            if self.project_id.is_empty() {
                bail!("shared notes require a stable [project] id in .c.toml")
            }
        }
        self.verify_binding()
    }
    pub fn path_owner(&self, path: &Path) -> Result<Option<GitRepo>> {
        let path = resolve(path)?;
        if !self
            .context_roots
            .iter()
            .chain(&self.related_roots)
            .any(|b| path.starts_with(b))
        {
            bail!(
                "link destination is outside configured context: {}",
                path.display()
            )
        }
        GitRepo::discover(&path)
    }
    pub fn pinned_source(
        &self,
        source: &Path,
        filename: &Path,
        revision: &str,
    ) -> Result<(PathBuf, String)> {
        self.pinned_source_with_deadline(source, filename, revision, None, None)
    }
    pub fn pinned_source_deadline(
        &self,
        source: &Path,
        filename: &Path,
        revision: &str,
        deadline: Instant,
    ) -> Result<(PathBuf, String)> {
        self.pinned_source_with_deadline(source, filename, revision, Some(deadline), None)
    }
    pub(crate) fn pinned_source_cached_deadline(
        &self,
        source: &Path,
        filename: &Path,
        revision: &str,
        deadline: Instant,
        cache: &mut PinnedSourceCache,
    ) -> Result<(PathBuf, String)> {
        self.pinned_source_with_deadline(source, filename, revision, Some(deadline), Some(cache))
    }
    fn pinned_source_with_deadline(
        &self,
        source: &Path,
        filename: &Path,
        revision: &str,
        deadline: Option<Instant>,
        mut cache: Option<&mut PinnedSourceCache>,
    ) -> Result<(PathBuf, String)> {
        let mut discover = |path: &Path| match cache.as_deref_mut() {
            Some(cache) => cache.discover(path, deadline),
            None => match deadline {
                None => GitRepo::discover(path),
                Some(deadline) => GitRepo::discover_deadline(path, deadline),
            },
        };
        let source = resolve(source)?;
        if !self
            .context_roots
            .iter()
            .chain(&self.related_roots)
            .any(|base| source.starts_with(base))
        {
            bail!(
                "link destination is outside configured context: {}",
                source.display()
            );
        }
        let owner = discover(&source)?;

        let mut repos = Vec::new();
        let mut seen = HashSet::new();
        for base in std::iter::once(source.parent().unwrap_or(&source)).chain(
            self.context_roots
                .iter()
                .chain(&self.related_roots)
                .map(PathBuf::as_path),
        ) {
            if let Some(repo) = discover(base)?
                && seen.insert(repo.common.clone())
            {
                repos.push(repo)
            }
        }
        let mut found = Vec::new();
        for repo in repos {
            let path = resolve(&repo.root.join(expand_home(filename)))?;
            if !path.starts_with(&repo.root)
                || !self
                    .context_roots
                    .iter()
                    .chain(&self.related_roots)
                    .any(|b| path.starts_with(b))
            {
                continue;
            }
            let spec = format!("{revision}:{}", path.strip_prefix(&repo.root)?.display());
            let text = match deadline {
                None => repo.try_run(&["show", &spec])?,
                Some(deadline) => repo.try_run_deadline(&["show", &spec], deadline)?,
            };
            if let Some(text) = text {
                found.push((path, text, repo.common))
            }
        }
        if let Some(o) = owner {
            let own: Vec<_> = found.iter().filter(|x| x.2 == o.common).collect();
            if own.len() == 1 {
                return Ok((own[0].0.clone(), own[0].1.clone()));
            }
        }
        if found.len() != 1 {
            bail!(if found.is_empty() {
                "pinned revision or path not found"
            } else {
                "pinned reference matches multiple configured repositories"
            })
        }
        let (p, t, _) = found.remove(0);
        Ok((p, t))
    }
    pub fn file_revision(&self, path: &Path) -> Result<Option<String>> {
        let Some(repo) = self.path_owner(path)? else {
            return Ok(None);
        };
        let rel = resolve(path)?
            .strip_prefix(&repo.root)?
            .to_string_lossy()
            .into_owned();
        Ok(repo
            .try_run(&["log", "-1", "--format=%H", "--", &rel])?
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty()))
    }
}

/// Local configuration overlays table keys while keeping the committed base.
fn read_config(root: &Path) -> Result<toml::Table> {
    let mut config = toml::Table::new();
    for name in [".c.toml", ".c.local.toml"] {
        let path = root.join(name);
        if !path.is_file() {
            continue;
        }
        let incoming: toml::Table = toml::from_str(&std::fs::read_to_string(&path)?)
            .with_context(|| format!("parse {}", path.display()))?;
        for (key, value) in incoming {
            let table = value
                .as_table()
                .with_context(|| format!("{name}: {key} must be a table"))?;
            let slot = config
                .entry(key)
                .or_insert_with(|| toml::Value::Table(Default::default()));
            slot.as_table_mut()
                .context("configuration section must be a table")?
                .extend(table.clone());
        }
    }
    Ok(config)
}

fn configured_roots(
    config: &toml::Table,
    root: &Path,
    table: &str,
    key: &str,
) -> Result<Vec<PathBuf>> {
    let Some(value) = config.get(table).and_then(|v| v.get(key)) else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .with_context(|| format!("{table}.{key} must be an array of paths"))?;
    let mut seen = HashSet::new();
    let mut paths = Vec::with_capacity(values.len());
    for value in values {
        let path = value
            .as_str()
            .with_context(|| format!("{table}.{key} entries must be text"))?;
        let path = resolve(&root.join(expand_home(Path::new(path))))?;
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    Ok(paths)
}
