//! Stable common-Git locks and durable lane transactions.
//! Ordinary errors restore the before-image; process crashes retain the journal
//! for explicit primary-checkout repair. Shared and checkout-local lanes both
//! journal multi-file transitions.
use crate::{
    git::GitRepo,
    project::{NotesMode, Project, resolve},
};
use anyhow::{Context, Result, bail};
use fs2::FileExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}
pub fn lock_file(path: &Path, exclusive: bool) -> Result<Lock> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p)?;
    }
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    if exclusive {
        f.lock_exclusive()?
    } else {
        FileExt::lock_shared(&f)?
    }
    Ok(Lock(f))
}
pub fn stable_key(path: &Path) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(resolve(path)?.to_string_lossy().as_bytes())
    ))
}
pub fn atomic_text(path: &Path, text: &str) -> Result<()> {
    let parent = path.parent().context("file has no parent")?;
    let mut temp = tempfile::Builder::new()
        .prefix(&format!(".{}", path.file_name().unwrap().to_string_lossy()))
        .tempfile_in(parent)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
pub fn lane_paths(lane: &Path) -> Result<(PathBuf, PathBuf)> {
    let base = GitRepo::discover(lane)?
        .map(|r| r.common.join("c-lanes"))
        .unwrap_or_else(|| lane.join(".c-locks"));
    fs::create_dir_all(&base)?;
    let key = stable_key(lane)?;
    Ok((
        base.join(format!("{key}.lock")),
        base.join(format!("{key}.json")),
    ))
}
/// Lock and journal paths a lane at `lane` would use in the Git common
/// directory `common`, without requiring the lane directory to exist.
pub fn lane_paths_in(common: &Path, lane: &Path) -> Result<(PathBuf, PathBuf)> {
    let key = stable_key(lane)?;
    let base = common.join("c-lanes");
    Ok((
        base.join(format!("{key}.lock")),
        base.join(format!("{key}.json")),
    ))
}
pub fn lane_lock(lane: &Path) -> Result<Lock> {
    lock_file(&lane_paths(lane)?.0, true)
}
pub fn shared_mutation_lock(project: &Project) -> Result<Option<Lock>> {
    if project.mode == NotesMode::Shared {
        Ok(Some(lock_file(
            &project
                .notes_repo()?
                .context("missing notes Git")?
                .common
                .join("c-store-mutation.lock"),
            true,
        )?))
    } else {
        Ok(None)
    }
}
pub fn assert_clean(lane: &Path) -> Result<()> {
    let j = lane_paths(lane)?.1;
    if j.is_file() {
        bail!(
            "interrupted lane update: {}; run c repair --lane {} from the primary application checkout",
            j.display(),
            lane.file_name().unwrap().to_string_lossy()
        )
    }
    Ok(())
}
fn restore(lane: &Path, data: &Value) -> Result<()> {
    if data["lane"] != resolve(lane)?.to_string_lossy().as_ref() {
        bail!("journal lane binding mismatch")
    }
    let notes = resolve(lane.parent().context("lane parent")?)?;
    for (name, value) in data["files"].as_object().context("journal files")? {
        let p = Path::new(name);
        let allowed = p == lane.join("sequence.org")
            || p == lane.join("archive-log.org")
            || (p.parent().and_then(Path::parent) == Some(notes.as_path())
                && p.parent()
                    .and_then(Path::file_name)
                    .is_some_and(|n| n.to_string_lossy().starts_with('C'))
                && p.file_name().is_some_and(|n| n == "index.org"));
        if !allowed || p.is_symlink() {
            bail!("invalid journal file destination")
        }
        let text = value.as_str().context("journal text")?;
        // Rewrite only files the interrupted transaction actually changed.
        if fs::read_to_string(p).ok().as_deref() != Some(text) {
            atomic_text(p, text).with_context(|| format!("restoring {}", p.display()))?
        }
    }
    for (name, value) in data["links"].as_object().context("journal links")? {
        let p = Path::new(name);
        if p.parent() != Some(lane.join("active").as_path())
            && p.parent() != Some(lane.join("next").as_path())
        {
            bail!("invalid journal link destination")
        }
        if p.is_symlink() {
            fs::remove_file(p)?
        } else if p.exists() {
            if value.is_null() {
                // The transaction never creates non-symlinks; leave it as found.
                continue;
            }
            bail!("journal recovery cannot replace user file: {}", p.display())
        }
        if let Some(target) = value.as_str() {
            std::os::unix::fs::symlink(target, p)?
        }
    }
    Ok(())
}
fn finish(journal: &Path, data: &Value) -> Result<()> {
    let mut dirs = std::collections::HashSet::new();
    for key in ["files", "links"] {
        for name in data[key].as_object().context("journal paths")?.keys() {
            if let Some(p) = Path::new(name).parent() {
                dirs.insert(p.to_path_buf());
            }
        }
    }
    dirs.insert(journal.parent().context("journal parent")?.to_path_buf());
    for p in dirs {
        File::open(p)?.sync_all()?
    }
    fs::remove_file(journal)?;
    File::open(journal.parent().unwrap())?.sync_all()?;
    Ok(())
}
pub fn recover(lane: &Path) -> Result<bool> {
    let (lock, journal) = lane_paths(lane)?;
    let _lock = lock_file(&lock, true)?;
    if !journal.is_file() {
        return Ok(false);
    }
    let data: Value = serde_json::from_str(&fs::read_to_string(&journal)?)?;
    restore(lane, &data)?;
    finish(&journal, &data)?;
    Ok(true)
}
/// Journal the card, sequence, archive and status links before `action`, in
/// every notes mode. The project argument is kept for caller compatibility.
pub fn transaction<T>(
    _project: &Project,
    lane: &Path,
    card: &Path,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    assert_clean(lane)?;
    let journal = lane_paths(lane)?.1;
    let mut files = serde_json::Map::new();
    for path in [
        card.to_path_buf(),
        lane.join("sequence.org"),
        lane.join("archive-log.org"),
    ] {
        if path.exists() {
            files.insert(
                resolve(&path)?.to_string_lossy().into_owned(),
                Value::String(fs::read_to_string(path)?),
            );
        }
    }
    let mut links = serde_json::Map::new();
    for name in ["active", "next"] {
        let path = lane.join(name).join(
            card.parent()
                .context("card folder")?
                .file_name()
                .context("card name")?,
        );
        let target = if path.is_symlink() {
            json!(fs::read_link(&path)?.to_string_lossy())
        } else {
            Value::Null
        };
        links.insert(path.to_string_lossy().into_owned(), target);
    }
    let data = json!({"lane":resolve(lane)?.to_string_lossy(),"files":files,"links":links});
    atomic_text(&journal, &serde_json::to_string(&data)?)?;
    match action() {
        Ok(value) => {
            finish(&journal, &data)?;
            Ok(value)
        }
        Err(error) => {
            if let Err(rollback) = restore(lane, &data).and_then(|()| finish(&journal, &data)) {
                return Err(error.context(format!(
                    "rollback failed ({rollback:#}); before-image kept at {}; run c repair",
                    journal.display()
                )));
            }
            Err(error)
        }
    }
}
