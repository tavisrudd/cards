//! Optional Linux FUSE adapter. The mount-free provider has no FUSE dependency.
use crate::provider::CardFilesystem;
use anyhow::Result;
use std::path::Path;

#[cfg(not(feature = "fuse"))]
pub fn mount(_backend: CardFilesystem, _mountpoint: &Path) -> Result<()> {
    anyhow::bail!("mount requires the optional fuse feature; use c fs view without FUSE")
}

#[cfg(feature = "fuse")]
mod enabled {
    use super::*;
    use anyhow::{Context, bail};
    use fuser::*;
    use std::{
        collections::HashMap,
        ffi::OsStr,
        sync::{Arc, Mutex},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    struct Node {
        uri: String,
        data: Option<Arc<Vec<u8>>>,
        modified: SystemTime,
        parent: INodeNo,
        lookups: u64,
        opens: usize,
    }
    enum Handle {
        File {
            inode: INodeNo,
            data: Arc<Vec<u8>>,
        },
        Directory {
            inode: INodeNo,
            entries: Vec<String>,
        },
    }
    struct State {
        backend: CardFilesystem,
        nodes: HashMap<INodeNo, Node>,
        identities: HashMap<(String, Option<String>), INodeNo>,
        handles: HashMap<FileHandle, Handle>,
        next_inode: u64,
        next_handle: u64,
    }

    impl State {
        fn new(backend: CardFilesystem) -> Self {
            let root = Node {
                uri: "cards:".into(),
                data: None,
                modified: UNIX_EPOCH,
                parent: INodeNo(1),
                lookups: 1,
                opens: 0,
            };
            Self {
                backend,
                nodes: HashMap::from([(INodeNo(1), root)]),
                identities: HashMap::from([(("cards:".into(), None), INodeNo(1))]),
                handles: HashMap::new(),
                next_inode: 1,
                next_handle: 0,
            }
        }

        fn inode(&mut self, uri: &str, parent: INodeNo) -> Result<INodeNo> {
            let snapshot = if directory(uri) || alias(uri) {
                None
            } else {
                Some(self.backend.read(uri, None, false)?)
            };
            let revision = snapshot
                .as_ref()
                .and_then(|s| s["revision"].as_str())
                .map(str::to_owned);
            let key = (uri.to_owned(), revision);
            if let Some(inode) = self.identities.get(&key) {
                return Ok(*inode);
            }
            self.next_inode += 1;
            let inode = INodeNo(self.next_inode);
            let data = snapshot
                .as_ref()
                .map(|s| Arc::new(s["text"].as_str().unwrap_or("").as_bytes().to_vec()));
            let modified = snapshot
                .as_ref()
                .and_then(|s| s["mtime_ns"].as_u64())
                .map(|ns| UNIX_EPOCH + Duration::from_nanos(ns))
                .unwrap_or(UNIX_EPOCH);
            self.nodes.insert(
                inode,
                Node {
                    uri: uri.into(),
                    data,
                    modified,
                    parent,
                    lookups: 0,
                    opens: 0,
                },
            );
            self.identities.insert(key, inode);
            Ok(inode)
        }

        fn entries(&self, uri: &str) -> Result<Vec<String>> {
            if uri == "cards:" {
                let mut entries = Vec::new();
                for item in std::fs::read_dir(&self.backend.project.root)? {
                    let item = item?;
                    let name = item.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name == "notes" || item.path().is_symlink() {
                        continue;
                    }
                    entries.push(format!(
                        "cards:files/{name}{}",
                        if item.file_type()?.is_dir() { "/" } else { "" }
                    ));
                }
                entries.push("cards:notes/".into());
                entries.extend(
                    self.backend
                        .catalog()?
                        .keys()
                        .map(|id| format!("cards:alias/{id}")),
                );
                entries.extend(["cards:active/".into(), "cards:waiting/".into()]);
                return Ok(entries);
            }
            if matches!(uri, "cards:active/" | "cards:waiting/") {
                return Ok(self
                    .backend
                    .members(uri.trim_start_matches("cards:").trim_end_matches('/'))?
                    .into_iter()
                    .map(|id| {
                        format!(
                            "cards:view-alias/{}/{id}",
                            uri.trim_start_matches("cards:").trim_end_matches('/')
                        )
                    })
                    .collect());
            }
            self.backend.entries(uri, false)
        }

        fn attributes(&self, inode: INodeNo) -> Result<FileAttr> {
            let node = self.nodes.get(&inode).context("missing inode")?;
            let kind = if alias(&node.uri) {
                FileType::Symlink
            } else if directory(&node.uri) {
                FileType::Directory
            } else {
                FileType::RegularFile
            };
            let size = if kind == FileType::Symlink {
                alias_target(&node.uri).len() as u64
            } else {
                node.data.as_ref().map_or(0, |data| data.len() as u64)
            };
            // SAFETY: getuid/getgid have no arguments, mutate no memory and always return process credentials.
            let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
            Ok(FileAttr {
                ino: inode,
                size,
                blocks: size.div_ceil(512),
                atime: node.modified,
                mtime: node.modified,
                ctime: node.modified,
                crtime: UNIX_EPOCH,
                kind,
                perm: match kind {
                    FileType::Directory => 0o555,
                    FileType::Symlink => 0o777,
                    _ => 0o444,
                },
                nlink: 1,
                uid,
                gid,
                rdev: 0,
                blksize: 4096,
                flags: 0,
            })
        }

        fn handle(&mut self, value: Handle) -> FileHandle {
            self.next_handle += 1;
            let handle = FileHandle(self.next_handle);
            self.handles.insert(handle, value);
            handle
        }

        fn retire(&mut self, inode: INodeNo) {
            if inode == INodeNo(1) {
                return;
            }
            if self
                .nodes
                .get(&inode)
                .is_some_and(|node| node.lookups == 0 && node.opens == 0)
            {
                self.nodes.remove(&inode);
                self.identities.retain(|_, value| *value != inode);
            }
        }

        fn release_handle(&mut self, handle: FileHandle) {
            if let Some(handle) = self.handles.remove(&handle) {
                let inode = match handle {
                    Handle::File { inode, .. } | Handle::Directory { inode, .. } => inode,
                };
                if let Some(node) = self.nodes.get_mut(&inode) {
                    node.opens = node.opens.saturating_sub(1);
                }
                self.retire(inode);
            }
        }
    }

    fn directory(uri: &str) -> bool {
        uri == "cards:" || uri.ends_with('/')
    }
    fn alias(uri: &str) -> bool {
        uri.starts_with("cards:alias/") || uri.starts_with("cards:view-alias/")
    }
    fn basename(uri: &str) -> &str {
        uri.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(uri)
            .trim_start_matches("cards:")
    }
    fn alias_target(uri: &str) -> String {
        format!(
            "{}notes/{}",
            if uri.starts_with("cards:view-alias/") {
                "../"
            } else {
                ""
            },
            basename(uri)
        )
    }

    pub struct ReadOnlyCards(Mutex<State>);
    impl Filesystem for ReadOnlyCards {
        fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
            let Ok(mut state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            let result = (|| {
                let parent_node = state.nodes.get(&parent).context("missing parent")?;
                let inode = if name == "." {
                    parent
                } else if name == ".." {
                    parent_node.parent
                } else {
                    let name = name.to_str().context("invalid entry name")?;
                    if name.contains('/') {
                        bail!("invalid lookup");
                    }
                    let entries = state.entries(&parent_node.uri)?;
                    let uri = entries
                        .iter()
                        .find(|uri| basename(uri) == name)
                        .context("missing entry")?;
                    state.inode(uri, parent)?
                };
                state
                    .nodes
                    .get_mut(&inode)
                    .context("missing inode")?
                    .lookups += 1;
                state.attributes(inode)
            })();
            match result {
                Ok(attr) => reply.entry(&Duration::ZERO, &attr, Generation(0)),
                Err(_) => reply.error(Errno::ENOENT),
            }
        }
        fn getattr(
            &self,
            _req: &Request,
            inode: INodeNo,
            _handle: Option<FileHandle>,
            reply: ReplyAttr,
        ) {
            match self.0.lock().ok().and_then(|s| s.attributes(inode).ok()) {
                Some(attr) => reply.attr(&Duration::ZERO, &attr),
                None => reply.error(Errno::ENOENT),
            }
        }
        fn forget(&self, _req: &Request, inode: INodeNo, count: u64) {
            if let Ok(mut state) = self.0.lock() {
                if let Some(node) = state.nodes.get_mut(&inode) {
                    node.lookups = node.lookups.saturating_sub(count);
                }
                state.retire(inode);
            }
        }
        fn open(&self, _req: &Request, inode: INodeNo, flags: OpenFlags, reply: ReplyOpen) {
            if flags.0
                & (libc::O_WRONLY | libc::O_RDWR | libc::O_TRUNC | libc::O_CREAT | libc::O_APPEND)
                != 0
            {
                reply.error(Errno::EROFS);
                return;
            }
            let Ok(mut state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            let Some(node) = state.nodes.get_mut(&inode) else {
                reply.error(Errno::ENOENT);
                return;
            };
            let Some(data) = node.data.clone() else {
                reply.error(Errno::EISDIR);
                return;
            };
            node.opens += 1;
            let handle = state.handle(Handle::File { inode, data });
            reply.opened(handle, FopenFlags::FOPEN_DIRECT_IO);
        }
        fn read(
            &self,
            _req: &Request,
            _inode: INodeNo,
            handle: FileHandle,
            offset: u64,
            size: u32,
            _flags: OpenFlags,
            _owner: Option<LockOwner>,
            reply: ReplyData,
        ) {
            let Ok(state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            let Some(Handle::File { data, .. }) = state.handles.get(&handle) else {
                reply.error(Errno::ENOENT);
                return;
            };
            let start = (offset as usize).min(data.len());
            let end = start.saturating_add(size as usize).min(data.len());
            reply.data(&data[start..end]);
        }
        fn release(
            &self,
            _req: &Request,
            _inode: INodeNo,
            handle: FileHandle,
            _flags: OpenFlags,
            _owner: Option<LockOwner>,
            _flush: bool,
            reply: ReplyEmpty,
        ) {
            if let Ok(mut state) = self.0.lock() {
                state.release_handle(handle);
            }
            reply.ok();
        }
        fn opendir(&self, _req: &Request, inode: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
            let Ok(mut state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            let Some(uri) = state.nodes.get(&inode).map(|node| node.uri.clone()) else {
                reply.error(Errno::ENOENT);
                return;
            };
            if !directory(&uri) {
                reply.error(Errno::ENOTDIR);
                return;
            }
            // Listing failures are I/O failures, not a file-type mismatch.
            match state.entries(&uri) {
                Ok(entries) => {
                    state.nodes.get_mut(&inode).unwrap().opens += 1;
                    let handle = state.handle(Handle::Directory { inode, entries });
                    reply.opened(handle, FopenFlags::empty());
                }
                Err(_) => reply.error(Errno::EIO),
            }
        }
        fn readdir(
            &self,
            _req: &Request,
            _inode: INodeNo,
            handle: FileHandle,
            offset: u64,
            mut reply: ReplyDirectory,
        ) {
            let Ok(mut state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            let Some(Handle::Directory { inode, entries }) = state.handles.get(&handle) else {
                reply.error(Errno::ENOENT);
                return;
            };
            let parent = *inode;
            let entries = entries.clone();
            for (index, uri) in entries.iter().enumerate().skip(offset as usize) {
                let Ok(inode) = state.inode(uri, parent) else {
                    continue;
                };
                let Ok(attr) = state.attributes(inode) else {
                    continue;
                };
                if reply.add(inode, (index + 1) as u64, attr.kind, basename(uri)) {
                    state.retire(inode);
                    break;
                }
                state.nodes.get_mut(&inode).unwrap().lookups += 1;
            }
            reply.ok();
        }
        fn releasedir(
            &self,
            _req: &Request,
            _inode: INodeNo,
            handle: FileHandle,
            _flags: OpenFlags,
            reply: ReplyEmpty,
        ) {
            if let Ok(mut state) = self.0.lock() {
                state.release_handle(handle);
            }
            reply.ok();
        }
        fn readlink(&self, _req: &Request, inode: INodeNo, reply: ReplyData) {
            let Ok(state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            if let Some(node) = state.nodes.get(&inode).filter(|n| alias(&n.uri)) {
                reply.data(alias_target(&node.uri).as_bytes());
            } else {
                reply.error(Errno::EINVAL);
            }
        }
        fn getxattr(
            &self,
            _req: &Request,
            inode: INodeNo,
            name: &OsStr,
            size: u32,
            reply: ReplyXattr,
        ) {
            if name != "user.pere.origin" {
                reply.error(Errno::ENODATA);
                return;
            }
            let Ok(state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            let origin = state
                .nodes
                .get(&inode)
                .filter(|node| !alias(&node.uri))
                .and_then(|node| state.backend.origin(&node.uri).ok().flatten());
            let Some(origin) = origin else {
                reply.error(Errno::ENODATA);
                return;
            };
            let Ok(bytes) = serde_json::to_vec(&origin) else {
                reply.error(Errno::EIO);
                return;
            };
            if size == 0 {
                reply.size(bytes.len() as u32);
            } else if size < (bytes.len() as u32) {
                reply.error(Errno::ERANGE);
            } else {
                reply.data(&bytes);
            }
        }
        fn listxattr(&self, _req: &Request, inode: INodeNo, size: u32, reply: ReplyXattr) {
            let Ok(state) = self.0.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            let bytes = if state
                .nodes
                .get(&inode)
                .is_some_and(|n| !directory(&n.uri) && !alias(&n.uri))
            {
                b"user.pere.origin\0".as_slice()
            } else {
                b""
            };
            if size == 0 {
                reply.size(bytes.len() as u32);
            } else if size < (bytes.len() as u32) {
                reply.error(Errno::ERANGE);
            } else {
                reply.data(bytes);
            }
        }
        fn access(&self, _req: &Request, inode: INodeNo, mask: AccessFlags, reply: ReplyEmpty) {
            if mask.contains(AccessFlags::W_OK) {
                reply.error(Errno::EROFS);
            } else if self
                .0
                .lock()
                .ok()
                .is_some_and(|s| s.nodes.contains_key(&inode))
            {
                reply.ok();
            } else {
                reply.error(Errno::ENOENT);
            }
        }
    }
    pub fn mount(backend: CardFilesystem, path: &Path) -> Result<()> {
        let mut config = Config::default();
        config.mount_options = vec![MountOption::RO, MountOption::FSName("cards".into())];
        fuser::mount2(
            ReadOnlyCards(Mutex::new(State::new(backend))),
            path,
            &config,
        )?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::project::Project;

        fn state() -> Result<(tempfile::TempDir, State)> {
            let directory = tempfile::tempdir()?;
            std::fs::write(directory.path().join("AGENTS.md"), "fixture")?;
            let folder = directory.path().join("notes/C149");
            std::fs::create_dir_all(&folder)?;
            std::fs::write(folder.join("index.org"), "Old snapshot")?;
            let project = Project::new(directory.path(), None)?;
            Ok((directory, State::new(CardFilesystem::new(project))))
        }

        #[test]
        fn file_identity_and_open_handle_pin_immutable_bytes() -> Result<()> {
            let (directory, mut state) = state()?;
            let old = state.inode("cards:C149/index.org", INodeNo(1))?;
            let data = state.nodes.get(&old).unwrap().data.clone().unwrap();
            state.nodes.get_mut(&old).unwrap().opens += 1;
            let handle = state.handle(Handle::File { inode: old, data });
            std::fs::write(
                directory.path().join("notes/C149/index.org"),
                "New snapshot",
            )?;
            let new = state.inode("cards:C149/index.org", INodeNo(1))?;
            assert_ne!(old, new);
            state.retire(old);
            assert!(state.nodes.contains_key(&old));
            let Some(Handle::File { data, .. }) = state.handles.get(&handle) else {
                panic!("missing open handle")
            };
            assert_eq!(data.as_slice(), b"Old snapshot");
            state.release_handle(handle);
            assert!(!state.nodes.contains_key(&old));
            assert!(state.nodes.contains_key(&new));
            Ok(())
        }

        #[test]
        fn directory_handle_survives_forget_and_releases_on_close() -> Result<()> {
            let (_directory, mut state) = state()?;
            let inode = state.inode("cards:notes/C149/", INodeNo(1))?;
            state.nodes.get_mut(&inode).unwrap().opens += 1;
            let handle = state.handle(Handle::Directory {
                inode,
                entries: vec!["cards:C149/index.org".into()],
            });
            state.retire(inode);
            assert!(state.nodes.contains_key(&inode));
            state.release_handle(handle);
            assert!(!state.nodes.contains_key(&inode));
            Ok(())
        }

        #[test]
        fn unaccepted_directory_entry_releases_its_snapshot() -> Result<()> {
            let (_directory, mut state) = state()?;
            let inode = state.inode("cards:C149/index.org", INodeNo(1))?;
            state.retire(inode);
            assert!(!state.nodes.contains_key(&inode));
            assert!(!state.identities.values().any(|value| *value == inode));
            assert_eq!(alias_target("cards:alias/C149"), "notes/C149");
            assert_eq!(
                alias_target("cards:view-alias/active/C149"),
                "../notes/C149"
            );
            Ok(())
        }
    }
}
#[cfg(feature = "fuse")]
pub use enabled::mount;
