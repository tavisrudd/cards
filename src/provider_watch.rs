//! Filesystem invalidation for socket resources. Reads never generate events.
use crate::provider::CardFilesystem;
use anyhow::Result;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use std::{
    collections::BTreeSet,
    ffi::CString,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::ffi::OsStrExt,
};

pub struct ResourceWatch {
    #[cfg(target_os = "linux")]
    fd: OwnedFd,
}

impl ResourceWatch {
    pub fn new(backend: &CardFilesystem) -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            // SAFETY: inotify_init1 takes flags only and returns a new owned fd.
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let watch = Self {
                // SAFETY: the successful call above transferred ownership of this fd.
                fd: unsafe { OwnedFd::from_raw_fd(fd) },
            };
            let mut directories = BTreeSet::new();
            for (path, recursive) in backend.watch_roots()? {
                // A missing dependency still needs its nearest existing parent,
                // so recreation and atomic replacement wake the provider.
                let mut parent = path.as_path();
                while !parent.is_dir() {
                    parent = parent
                        .parent()
                        .ok_or_else(|| anyhow::anyhow!("watch path has no parent"))?;
                }
                directories.insert(parent.to_owned());
                if recursive && path.is_dir() {
                    // Register parents before listing children to cover creation
                    // during setup. Symlink directories are not traversed.
                    let mut pending = vec![path];
                    while let Some(directory) = pending.pop() {
                        watch.add(&directory)?;
                        directories.remove(&directory);
                        let entries = match std::fs::read_dir(&directory) {
                            Ok(entries) => entries,
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                            Err(error) => return Err(error.into()),
                        };
                        for entry in entries {
                            let entry = entry?;
                            let file_type = match entry.file_type() {
                                Ok(file_type) => file_type,
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                    continue;
                                }
                                Err(error) => return Err(error.into()),
                            };
                            if file_type.is_dir() && entry.file_name() != ".git" {
                                pending.push(entry.path());
                            }
                        }
                    }
                }
            }
            for directory in directories {
                watch.add(&directory)?;
            }
            Ok(watch)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = backend;
            Ok(Self {})
        }
    }

    #[cfg(target_os = "linux")]
    fn add(&self, path: &std::path::Path) -> Result<()> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let mask = libc::IN_CLOSE_WRITE
            | libc::IN_ATTRIB
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF
            | libc::IN_ONLYDIR;
        // SAFETY: fd is live and path is a terminated string valid for the call.
        if unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), path.as_ptr(), mask) } < 0 {
            let error = std::io::Error::last_os_error();
            // Directories may disappear between enumeration and registration.
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
        Ok(())
    }

    pub fn descriptor(&self) -> Option<i32> {
        #[cfg(target_os = "linux")]
        {
            Some(self.fd.as_raw_fd())
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    /// Any event, including queue overflow or lost watches, invalidates the
    /// snapshot. The caller rebuilds the directory watches before refreshing.
    pub fn drain(&self) -> Result<bool> {
        #[cfg(target_os = "linux")]
        {
            let mut changed = false;
            let mut bytes = [0u8; 65536];
            loop {
                // SAFETY: the writable buffer and live fd remain valid throughout.
                let count = unsafe {
                    libc::read(self.fd.as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len())
                };
                if count < 0 {
                    let error = std::io::Error::last_os_error();
                    match error.kind() {
                        std::io::ErrorKind::WouldBlock => return Ok(changed),
                        std::io::ErrorKind::Interrupted => continue,
                        _ => return Err(error.into()),
                    }
                }
                if count == 0 {
                    return Ok(changed);
                }
                changed = true;
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(false)
        }
    }
}

#[cfg(target_os = "linux")]
impl CardFilesystem {
    pub(crate) fn watch_roots(&self) -> Result<Vec<(PathBuf, bool)>> {
        let mut roots = vec![
            (self.project.notes.clone(), true),
            (self.project.root.clone(), false),
        ];
        for repo in [self.project.code_repo()?, self.project.notes_repo()?]
            .into_iter()
            .flatten()
        {
            roots.push((repo.common.clone(), false));
            for subdir in ["refs", "logs", "worktrees"] {
                roots.push((repo.common.join(subdir), true));
            }
            let git = repo.root.join(".git");
            if git.is_file()
                && let Some(path) = std::fs::read_to_string(git)?
                    .trim()
                    .strip_prefix("gitdir: ")
            {
                roots.push((repo.root.join(path), false));
            }
        }
        for uri in self.watched.keys() {
            if let Some(path) = self.context_source_path(uri) {
                roots.push((path, false));
            } else if let Ok((base, parts)) = self.source_path(uri) {
                let path = parts.iter().fold(base, |p, s| p.join(s));
                if let Ok(resolved) = path.canonicalize() {
                    roots.push((resolved, false));
                }
                roots.push((path, false));
            }
        }
        roots.sort();
        roots.dedup();
        Ok(roots)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::project::Project;

    #[test]
    fn git_refs_wake_the_watch_but_reads_and_object_writes_do_not() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        std::fs::write(root.join("AGENTS.md"), "fixture")?;
        std::fs::create_dir(root.join("notes"))?;
        crate::git::run(root, &["init", "-q"])?;
        let backend = CardFilesystem::new(Project::new(root, None)?);
        let watch = ResourceWatch::new(&backend)?;
        assert!(!watch.drain()?);
        std::fs::read(root.join(".git/HEAD"))?;
        assert!(!watch.drain()?);
        std::fs::write(root.join(".git/objects/irrelevant"), "object")?;
        assert!(!watch.drain()?);
        std::fs::write(root.join(".git/refs/heads/new"), "ref")?;
        assert!(watch.drain()?);
        assert!(!watch.drain()?);
        std::fs::create_dir(root.join(".git/refs/heads/group"))?;
        assert!(watch.drain()?);
        let watch = ResourceWatch::new(&backend)?;
        std::fs::write(root.join(".git/refs/heads/group/new"), "ref")?;
        assert!(watch.drain()?);
        Ok(())
    }

    #[test]
    fn external_context_parent_survives_atomic_save() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        std::fs::write(root.join("AGENTS.md"), "fixture")?;
        std::fs::create_dir(root.join("notes"))?;
        let external = tempfile::tempdir()?;
        let source = external.path().join("source.org");
        std::fs::write(&source, "before")?;
        let mut backend = CardFilesystem::new(Project::new(root, None)?);
        let uri = backend.publish_context_source(&source)?;
        backend.read(&uri, None, true)?;
        let watch = ResourceWatch::new(&backend)?;
        let staged = external.path().join("staged.org");
        std::fs::write(&staged, "after")?;
        std::fs::rename(staged, &source)?;
        assert!(watch.drain()?);
        assert_eq!(backend.changes()?.len(), 1);
        backend.read(&uri, None, true)?;
        assert!(!watch.drain()?);
        std::fs::write(&source, "again")?;
        assert!(watch.drain()?);
        assert_eq!(backend.changes()?.len(), 1);
        Ok(())
    }
}
