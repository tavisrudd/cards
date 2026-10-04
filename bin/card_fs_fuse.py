"""Optional unprivileged pyfuse3 adapter; backend needs no FUSE dependency."""
import errno
import os
import stat
import json


def operations(backend, fuse):
    class ReadOnlyCards(fuse.Operations):
        def __init__(self):
            super().__init__()
            self.paths = {fuse.ROOT_INODE: 'cards:'}
            self.inodes = {'cards:': fuse.ROOT_INODE}
            self.handles = {}
            self.next_handle = 0
            self.snapshots = {}
            self.timestamps = {}
            self.next_inode = fuse.ROOT_INODE
            self.lookups = {}
            self.parents = {fuse.ROOT_INODE: fuse.ROOT_INODE}
            self.open_counts = {}
            self.file_inodes = {}

        def inode(self, uri):
            snapshot = None
            key = uri
            if not self.directory(uri) and not uri.startswith(('cards:alias/', 'cards:view-alias/')):
                snapshot = backend.read(uri, watch=False)
                key = (uri, snapshot['revision'])
            if key not in self.inodes:
                self.next_inode += 1
                value = self.next_inode
                self.inodes[key] = value
                self.paths[value] = uri
                if snapshot:
                    self.snapshots[value] = snapshot['text'].encode()
                    self.timestamps[value] = snapshot['mtime_ns']
            return self.inodes[key]

        def path(self, inode):
            try:
                return self.paths[inode]
            except KeyError:
                raise fuse.FUSEError(errno.ENOENT) from None

        def handle(self, value):
            self.next_handle += 1
            self.handles[self.next_handle] = value
            return self.next_handle

        def directory(self, uri):
            return uri == 'cards:' or uri.endswith('/')

        def entries(self, uri):
            if uri == 'cards:':
                mirrored = ['cards:files/' + path.name + ('/' if path.is_dir() else '')
                            for path in backend.bounded_paths(backend.location.root.iterdir())
                            if not path.is_symlink() and not path.name.startswith('.') and path.name != 'notes']
                mirrored.append('cards:notes/')
                return mirrored + ['cards:alias/' + cid for cid in backend.catalog()] + [
                    'cards:' + view + '/' for view in ('active', 'waiting')]
            if uri in ('cards:active/', 'cards:waiting/'):
                return ['cards:view-alias/' + uri[6:-1] + '/' + cid
                        for cid in backend.members(uri[6:-1])]
            return backend.entries(uri)

        async def getattr(self, inode, ctx=None):
            uri = self.path(inode)
            attr = fuse.EntryAttributes()
            attr.st_ino = inode
            attr.st_uid, attr.st_gid = os.getuid(), os.getgid()
            attr.st_nlink = 1
            attr.entry_timeout = attr.attr_timeout = 0
            attr.st_atime_ns = attr.st_mtime_ns = attr.st_ctime_ns = self.timestamps.get(inode, 0)
            if uri.startswith(('cards:alias/', 'cards:view-alias/')):
                attr.st_mode = stat.S_IFLNK | 0o777
                attr.st_size = len('notes/' + uri.split('/')[-1])
            elif self.directory(uri):
                attr.st_mode = stat.S_IFDIR | 0o555
                attr.st_size = 0
            else:
                try:
                    data = self.snapshots[inode]
                except (OSError, ValueError, UnicodeError):
                    raise fuse.FUSEError(errno.ENOENT) from None
                attr.st_mode = stat.S_IFREG | 0o444
                attr.st_size = len(data)
            attr.st_blksize = 4096
            attr.st_blocks = (attr.st_size + 511) // 512
            return attr

        async def lookup(self, parent_inode, name, ctx=None):
            parent = self.path(parent_inode)
            try:
                name = os.fsdecode(name)
                if name == '.':
                    self.lookups[parent_inode] = self.lookups.get(parent_inode, 0) + 1
                    return await self.getattr(parent_inode)
                if name == '..':
                    value = self.parents.get(parent_inode, fuse.ROOT_INODE)
                    self.lookups[value] = self.lookups.get(value, 0) + 1
                    return await self.getattr(value)
                if '/' in name:
                    raise ValueError('invalid lookup')
                candidates = self.entries(parent)
                uri = next(candidate for candidate in candidates if candidate.rstrip('/').split(':', 1)[1].split('/')[-1] == name)
                value = self.inode(uri)
            except (OSError, ValueError, UnicodeError, StopIteration):
                raise fuse.FUSEError(errno.ENOENT) from None
            self.parents[value] = parent_inode
            self.lookups[value] = self.lookups.get(value, 0) + 1
            return await self.getattr(value)

        async def forget(self, inode_list):
            for inode, count in inode_list:
                self.lookups[inode] = max(0, self.lookups.get(inode, 0) - count)
                self.retire(inode)

        def retire(self, inode):
            if not self.lookups.get(inode, 0) and not self.open_counts.get(inode, 0) and inode != fuse.ROOT_INODE:
                self.snapshots.pop(inode, None)
                self.timestamps.pop(inode, None)
                self.paths.pop(inode, None)
                self.parents.pop(inode, None)
                self.inodes = {key: value for key, value in self.inodes.items() if value != inode}
                self.lookups.pop(inode, None)

        async def opendir(self, inode, ctx=None):
            try:
                entries = self.entries(self.path(inode))
            except (OSError, ValueError):
                raise fuse.FUSEError(errno.ENOTDIR) from None
            handle = self.handle((inode, tuple(entries)))
            self.open_counts[inode] = self.open_counts.get(inode, 0) + 1
            return handle

        async def readdir(self, fh, start_id, token):
            parent, entries = self.handles[fh]
            for offset, uri in enumerate(entries, 1):
                if offset <= start_id:
                    continue
                name = uri.rstrip('/').split(':', 1)[1].split('/')[-1].encode()
                try:
                    value = self.inode(uri)
                except (OSError, ValueError, UnicodeError):
                    continue  # The pathname may disappear after opendir's snapshot.
                self.parents[value] = parent
                if not fuse.readdir_reply(token, name, await self.getattr(value), offset):
                    self.retire(value)
                    break
                self.lookups[value] = self.lookups.get(value, 0) + 1

        async def releasedir(self, fh):
            handle = self.handles.pop(fh, None)
            if handle is not None:
                inode = handle[0]
                self.open_counts[inode] -= 1
                self.retire(inode)

        async def open(self, inode, flags, ctx=None):
            if flags & (os.O_WRONLY | os.O_RDWR | os.O_TRUNC | os.O_CREAT | os.O_APPEND):
                raise fuse.FUSEError(errno.EROFS)
            if self.directory(self.path(inode)):
                raise fuse.FUSEError(errno.EISDIR)
            try:
                data = self.snapshots[inode]
            except (OSError, ValueError, UnicodeError):
                raise fuse.FUSEError(errno.ENOENT) from None
            info = fuse.FileInfo(fh=self.handle(data))
            self.file_inodes[info.fh] = inode
            self.open_counts[inode] = self.open_counts.get(inode, 0) + 1
            info.direct_io = True
            info.keep_cache = False
            return info

        async def read(self, fh, off, size):
            return self.handles[fh][off:off + size]

        async def release(self, fh):
            self.handles.pop(fh, None)
            inode = self.file_inodes.pop(fh, None)
            if inode is not None:
                self.open_counts[inode] -= 1
                self.retire(inode)

        async def access(self, inode, mode, ctx=None):
            if mode & os.W_OK:
                raise fuse.FUSEError(errno.EROFS)
            await self.getattr(inode)
            return True

        async def readlink(self, inode, ctx=None):
            uri = self.path(inode)
            if not uri.startswith(('cards:alias/', 'cards:view-alias/')):
                raise fuse.FUSEError(errno.EINVAL)
            # Relative to the mirror root, preserving source notes ancestry.
            return (('../' if uri.startswith('cards:view-alias/') else '') + 'notes/' + uri.split('/')[-1]).encode()

        async def getxattr(self, inode, name, ctx=None):
            if name != b'user.ov.origin':
                raise fuse.FUSEError(errno.ENODATA)
            try:
                origin = backend.origin(backend.canonical(self.path(inode)))
            except (OSError, ValueError):
                origin = None
            if not origin:
                raise fuse.FUSEError(errno.ENODATA)
            return json.dumps(origin).encode()

        async def listxattr(self, inode, ctx=None):
            uri = self.path(inode)
            return [] if self.directory(uri) or uri.startswith(('cards:alias/', 'cards:view-alias/')) else [b'user.ov.origin']

    return ReadOnlyCards()


def mount(backend, mountpoint):
    try:
        import pyfuse3
        import trio
    except ImportError:
        raise ValueError('mount requires optional pyfuse3 and trio; use c fs view without FUSE') from None
    options = set(pyfuse3.default_options) | {'ro', 'fsname=cards'}
    pyfuse3.init(operations(backend, pyfuse3), str(mountpoint), options)
    try:
        trio.run(pyfuse3.main)
    finally:
        pyfuse3.close(unmount=True)
