//! Mounting a [`skyward_vfs::RemoteFs`] on the local filesystem with FUSE.
//! The mount layer knows nothing about SMB or any other protocol: it only
//! adapts the trait's operations to the kernel's FUSE requests, so that
//! existing code reading and writing ordinary paths works unchanged.

use fuser::{
    AccessFlags, Config, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo, MountOption, OpenAccMode, OpenFlags,
    RenameFlags, ReplyAttr, ReplyCreate, ReplyData, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, ReplyWrite, Request, SessionACL,
    SetAttr, WriteFlags,
};
use skyward_vfs::{Kind, Metadata, OpenMode, RemoteFile, RemoteFs};
use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long the kernel keeps an attribute or name it asked for.
const TTL: Duration = Duration::from_secs(1);

/// A filesystem mounted at a local folder. Dropping it unmounts it; call
/// [`Mounted::unmount`] to hear whether unmounting went cleanly.
pub struct Mounted {
    session: Option<fuser::BackgroundSession>,
    mountpoint: PathBuf,
}

impl Mounted {
    pub fn mountpoint(&self) -> &Path {
        &self.mountpoint
    }

    /// Unmount and wait for the session to end.
    pub fn unmount(mut self) -> io::Result<()> {
        match self.session.take() {
            Some(session) => session.umount_and_join(),
            None => Ok(()),
        }
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            let _ = session.umount_and_join();
        }
    }
}

/// Mount `remote` at `mountpoint`, which is made if it is not there yet.
/// `name` names the filesystem in the mount table, such as `smb`.
pub fn mount(remote: Arc<dyn RemoteFs>, mountpoint: &Path, name: &str) -> io::Result<Mounted> {
    ensure_fuse_device()?;
    fs::create_dir_all(mountpoint).map_err(|e| io::Error::new(e.kind(), format!("make {}: {e}", mountpoint.display())))?;
    let _ = fs::set_permissions(mountpoint, fs::Permissions::from_mode(0o755));
    let root = remote.metadata("/")?;
    if root.kind != Kind::Directory {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the remote root is not a folder"));
    }
    let filesystem = RemoteMount::new(remote, root);
    let mut config = Config::default();
    config.mount_options = vec![
        MountOption::FSName(format!("skyward-{name}")),
        MountOption::Subtype("skyward".into()),
        MountOption::RW,
        MountOption::NoDev,
        MountOption::NoSuid,
        MountOption::NoExec,
        MountOption::NoAtime,
        MountOption::DefaultPermissions,
    ];
    config.acl = SessionACL::Owner;
    // fuser's multi-threaded mode is Linux and macOS only; one thread is
    // plenty for the sequential reads and writes of a backup or an install.
    config.n_threads = Some(1);
    config.clone_fd = false;
    let session = fuser::spawn_mount(filesystem, mountpoint, &config).map_err(|e| {
        io::Error::new(e.kind(), format!("mount {} with FUSE: {e}", mountpoint.display()))
    })?;
    Ok(Mounted { session: Some(session), mountpoint: mountpoint.to_path_buf() })
}

/// FUSE reaches `/dev/fuse` by name; a recovery ramdisk's device nodes are
/// made by ueventd and it may not have made this one.
fn ensure_fuse_device() -> io::Result<()> {
    let path = Path::new("/dev/fuse");
    if path.exists() {
        return Ok(());
    }
    let raw = CString::new("/dev/fuse").expect("the path has no NUL");
    let made = unsafe { libc::mknod(raw.as_ptr(), libc::S_IFCHR | 0o666, libc::makedev(10, 229)) };
    if made != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(io::Error::new(error.kind(), format!("make /dev/fuse: {error}")));
        }
    }
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o666));
    Ok(())
}

/// An inode the kernel knows: its remote path, its parent, and the latest
/// attributes seen for it.
struct Node {
    path: String,
    parent: u64,
    attr: FileAttr,
}

struct State {
    next_ino: u64,
    nodes: HashMap<u64, Node>,
    by_path: HashMap<String, u64>,
    handles: HashMap<u64, Box<dyn RemoteFile>>,
    next_fh: u64,
}

impl State {
    fn new(root: &Metadata) -> State {
        let mut nodes = HashMap::new();
        let mut by_path = HashMap::new();
        nodes.insert(1, Node { path: "/".into(), parent: 1, attr: file_attr(1, root) });
        by_path.insert("/".into(), 1);
        State { next_ino: 2, nodes, by_path, handles: HashMap::new(), next_fh: 1 }
    }

    fn intern(&mut self, path: String, parent: u64, meta: &Metadata) -> FileAttr {
        if let Some(&ino) = self.by_path.get(&path) {
            let attr = file_attr(ino, meta);
            if let Some(node) = self.nodes.get_mut(&ino) {
                node.parent = parent;
                node.attr = attr;
            }
            return attr;
        }
        let ino = self.next_ino;
        self.next_ino += 1;
        let attr = file_attr(ino, meta);
        self.nodes.insert(ino, Node { path: path.clone(), parent, attr });
        self.by_path.insert(path, ino);
        attr
    }

    fn node(&self, ino: INodeNo) -> Option<&Node> {
        self.nodes.get(&ino.0)
    }

    fn node_mut(&mut self, ino: INodeNo) -> Option<&mut Node> {
        self.nodes.get_mut(&ino.0)
    }

    fn forget_path(&mut self, path: &str) {
        if let Some(ino) = self.by_path.remove(path) {
            self.nodes.remove(&ino);
        }
    }

    /// Rewrite the paths of `from` and everything under it after a rename.
    fn move_paths(&mut self, from: &str, to: &str) {
        let prefix = format!("{from}/");
        let moved: Vec<(u64, String)> = self
            .nodes
            .iter()
            .filter_map(|(&ino, node)| {
                if node.path == from {
                    Some((ino, to.to_string()))
                } else {
                    node.path.strip_prefix(&prefix).map(|rest| (ino, format!("{to}/{rest}")))
                }
            })
            .collect();
        for (ino, path) in moved {
            if let Some(node) = self.nodes.get_mut(&ino) {
                let old = std::mem::replace(&mut node.path, path.clone());
                self.by_path.remove(&old);
                self.by_path.insert(path, ino);
            }
        }
    }
}

struct RemoteMount {
    remote: Arc<dyn RemoteFs>,
    state: Mutex<State>,
}

impl RemoteMount {
    fn new(remote: Arc<dyn RemoteFs>, root: Metadata) -> RemoteMount {
        RemoteMount { remote, state: Mutex::new(State::new(&root)) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path_of(&self, ino: INodeNo) -> Result<String, Errno> {
        self.lock().node(ino).map(|n| n.path.clone()).ok_or(Errno::ENOENT)
    }

    fn refresh(&self, ino: INodeNo) -> Result<FileAttr, Errno> {
        let path = self.path_of(ino)?;
        let meta = self.remote.metadata(&path).map_err(Errno::from)?;
        let mut state = self.lock();
        let attr = file_attr(ino.0, &meta);
        if let Some(node) = state.node_mut(ino) {
            node.attr = attr;
        }
        Ok(attr)
    }
}

impl Filesystem for RemoteMount {
    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let Some(name) = name.to_str() else {
            return reply.error(Errno::EINVAL);
        };
        let parent_path = match self.path_of(parent) {
            Ok(path) => path,
            Err(e) => return reply.error(e),
        };
        let path = match skyward_vfs::join(&parent_path, name) {
            Ok(path) => path,
            Err(e) => return reply.error(Errno::from(e)),
        };
        let meta = match self.remote.metadata(&path) {
            Ok(meta) => meta,
            Err(e) => return reply.error(Errno::from(e)),
        };
        let attr = self.lock().intern(path, parent.0, &meta);
        reply.entry(&TTL, &attr, Generation(0));
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        match self.refresh(ino) {
            Ok(attr) => reply.attr(&TTL, &attr),
            Err(e) => reply.error(e),
        }
    }

    fn setattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        changes: SetAttr,
        fh: Option<FileHandle>,
        _kill_suid_gid: bool,
        reply: ReplyAttr,
    ) {
        if let Some(size) = changes.size {
            let changed = (|| -> io::Result<()> {
                if let Some(fh) = fh {
                    let state = self.lock();
                    let handle = state.handles.get(&fh.0).ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
                    handle.set_len(size)?;
                    return Ok(());
                }
                let path = self.path_of(ino).map_err(errno_to_io)?;
                let handle = self.remote.open(&path, OpenMode { write: true, ..OpenMode::default() })?;
                let resized = handle.set_len(size);
                let closed = handle.close();
                resized?;
                closed
            })();
            if let Err(e) = changed {
                return reply.error(Errno::from(e));
            }
            let mut state = self.lock();
            if let Some(node) = state.node_mut(ino) {
                node.attr.size = size;
                node.attr.blocks = size.div_ceil(512);
            }
        }
        // Owner, group, permission bits and times are not kept by SMB in a
        // form POSIX callers can change; a caller that asks for them still
        // gets the entry as it stands.
        let _ = (
            changes.mode,
            changes.uid,
            changes.gid,
            changes.atime,
            changes.mtime,
            changes.ctime,
            changes.crtime,
            changes.chgtime,
            changes.bkuptime,
            changes.flags,
        );
        match self.refresh(ino) {
            Ok(attr) => reply.attr(&TTL, &attr),
            Err(e) => reply.error(e),
        }
    }

    fn open(&self, _req: &Request, ino: INodeNo, flags: OpenFlags, _kill_suid_gid: bool, reply: ReplyOpen) {
        let path = match self.path_of(ino) {
            Ok(path) => path,
            Err(e) => return reply.error(e),
        };
        let (read, write) = match flags.acc_mode() {
            OpenAccMode::O_RDONLY => (true, false),
            OpenAccMode::O_WRONLY => (false, true),
            OpenAccMode::O_RDWR => (true, true),
        };
        let truncate = flags.0 & libc::O_TRUNC != 0;
        let mode = OpenMode { read, write: write || truncate, truncate, ..OpenMode::default() };
        let handle = match self.remote.open(&path, mode) {
            Ok(handle) => handle,
            Err(e) => return reply.error(Errno::from(e)),
        };
        let fh = {
            let mut state = self.lock();
            let fh = state.next_fh;
            state.next_fh += 1;
            state.handles.insert(fh, handle);
            fh
        };
        reply.opened(FileHandle(fh), FopenFlags::empty());
    }

    fn create(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        _mode: fuser::Mode,
        _umask: fuser::Mode,
        flags: OpenFlags,
        _kill_suid_gid: bool,
        _owner: fuser::Owner,
        _security_contexts: &[fuser::SecurityContext<'_>],
        reply: ReplyCreate,
    ) {
        let Some(name) = name.to_str() else {
            return reply.error(Errno::EINVAL);
        };
        let parent_path = match self.path_of(parent) {
            Ok(path) => path,
            Err(e) => return reply.error(e),
        };
        let path = match skyward_vfs::join(&parent_path, name) {
            Ok(path) => path,
            Err(e) => return reply.error(Errno::from(e)),
        };
        let exclusive = flags.0 & libc::O_EXCL != 0;
        let truncate = flags.0 & libc::O_TRUNC != 0;
        let mode = OpenMode { read: true, write: true, create: true, exclusive, truncate };
        let handle = match self.remote.open(&path, mode) {
            Ok(handle) => handle,
            Err(e) => return reply.error(Errno::from(e)),
        };
        let meta = match self.remote.metadata(&path) {
            Ok(meta) => meta,
            Err(e) => {
                let _ = handle.close();
                return reply.error(Errno::from(e));
            }
        };
        let (attr, fh) = {
            let mut state = self.lock();
            let attr = state.intern(path, parent.0, &meta);
            let fh = state.next_fh;
            state.next_fh += 1;
            state.handles.insert(fh, handle);
            (attr, fh)
        };
        reply.created(&TTL, &attr, Generation(0), FileHandle(fh), FopenFlags::empty());
    }

    fn read(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<fuser::LockOwner>,
        reply: ReplyData,
    ) {
        let mut buf = vec![0u8; size as usize];
        let read = {
            let state = self.lock();
            let Some(handle) = state.handles.get(&fh.0) else {
                return reply.error(Errno::EBADF);
            };
            handle.read_at(offset, &mut buf)
        };
        match read {
            Ok(n) => reply.data(&buf[..n]),
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn write(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        data: &[u8],
        _write_flags: WriteFlags,
        _flags: OpenFlags,
        _lock_owner: Option<fuser::LockOwner>,
        reply: ReplyWrite,
    ) {
        let written = {
            let state = self.lock();
            let Some(handle) = state.handles.get(&fh.0) else {
                return reply.error(Errno::EBADF);
            };
            handle.write_at(offset, data)
        };
        match written {
            Ok(n) => {
                let mut state = self.lock();
                if let Some(node) = state.node_mut(ino) {
                    let end = offset + n as u64;
                    if end > node.attr.size {
                        node.attr.size = end;
                        node.attr.blocks = end.div_ceil(512);
                    }
                }
                reply.written(n as u32);
            }
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn flush(&self, _req: &Request, _ino: INodeNo, fh: FileHandle, _lock_owner: fuser::LockOwner, reply: ReplyEmpty) {
        let flushed = {
            let state = self.lock();
            match state.handles.get(&fh.0) {
                Some(handle) => handle.flush(),
                None => return reply.error(Errno::EBADF),
            }
        };
        match flushed {
            Ok(()) => reply.ok(),
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn fsync(&self, _req: &Request, _ino: INodeNo, fh: FileHandle, _datasync: bool, reply: ReplyEmpty) {
        let flushed = {
            let state = self.lock();
            match state.handles.get(&fh.0) {
                Some(handle) => handle.flush(),
                None => return reply.error(Errno::EBADF),
            }
        };
        match flushed {
            Ok(()) => reply.ok(),
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn release(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<fuser::LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        let handle = self.lock().handles.remove(&fh.0);
        if let Some(handle) = handle {
            let _ = handle.close();
        }
        reply.ok();
    }

    fn opendir(&self, _req: &Request, ino: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
        if self.lock().node(ino).is_none() {
            return reply.error(Errno::ENOENT);
        }
        reply.opened(FileHandle(ino.0), FopenFlags::empty());
    }

    fn readdir(&self, _req: &Request, ino: INodeNo, _fh: FileHandle, offset: u64, mut reply: ReplyDirectory) {
        let (path, parent) = match self.lock().node(ino) {
            Some(node) => (node.path.clone(), node.parent),
            None => return reply.error(Errno::ENOENT),
        };
        let listed = match self.remote.read_dir(&path) {
            Ok(listed) => listed,
            Err(e) => return reply.error(Errno::from(e)),
        };
        let mut entries: Vec<(u64, FileType, String)> = vec![(ino.0, FileType::Directory, ".".into()), (parent, FileType::Directory, "..".into())];
        {
            let mut state = self.lock();
            for entry in listed {
                let child = match skyward_vfs::join(&path, &entry.name) {
                    Ok(child) => child,
                    Err(_) => continue,
                };
                let meta = Metadata {
                    kind: entry.kind,
                    size: entry.size,
                    created: entry.modified,
                    modified: entry.modified,
                    accessed: entry.modified,
                    readonly: false,
                };
                let attr = state.intern(child, ino.0, &meta);
                entries.push((attr.ino.0, attr.kind, entry.name));
            }
        }
        for (i, (ino, kind, name)) in entries.into_iter().enumerate().skip(offset as usize) {
            if reply.add(INodeNo(ino), (i + 1) as u64, kind, &name) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(&self, _req: &Request, _ino: INodeNo, _fh: FileHandle, _flags: OpenFlags, reply: ReplyEmpty) {
        reply.ok();
    }

    fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        _mode: fuser::Mode,
        _umask: fuser::Mode,
        _owner: fuser::Owner,
        _security_contexts: &[fuser::SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        let Some(name) = name.to_str() else {
            return reply.error(Errno::EINVAL);
        };
        let parent_path = match self.path_of(parent) {
            Ok(path) => path,
            Err(e) => return reply.error(e),
        };
        let path = match skyward_vfs::join(&parent_path, name) {
            Ok(path) => path,
            Err(e) => return reply.error(Errno::from(e)),
        };
        if let Err(e) = self.remote.create_dir(&path) {
            return reply.error(Errno::from(e));
        }
        let meta = match self.remote.metadata(&path) {
            Ok(meta) => meta,
            Err(e) => return reply.error(Errno::from(e)),
        };
        let attr = self.lock().intern(path, parent.0, &meta);
        reply.entry(&TTL, &attr, Generation(0));
    }

    fn unlink(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let Some(name) = name.to_str() else {
            return reply.error(Errno::EINVAL);
        };
        let parent_path = match self.path_of(parent) {
            Ok(path) => path,
            Err(e) => return reply.error(e),
        };
        let path = match skyward_vfs::join(&parent_path, name) {
            Ok(path) => path,
            Err(e) => return reply.error(Errno::from(e)),
        };
        match self.remote.remove_file(&path) {
            Ok(()) => {
                self.lock().forget_path(&path);
                reply.ok();
            }
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn rmdir(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let Some(name) = name.to_str() else {
            return reply.error(Errno::EINVAL);
        };
        let parent_path = match self.path_of(parent) {
            Ok(path) => path,
            Err(e) => return reply.error(e),
        };
        let path = match skyward_vfs::join(&parent_path, name) {
            Ok(path) => path,
            Err(e) => return reply.error(Errno::from(e)),
        };
        match self.remote.remove_dir(&path) {
            Ok(()) => {
                self.lock().forget_path(&path);
                reply.ok();
            }
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        flags: RenameFlags,
        _owner: Option<fuser::Owner>,
        reply: ReplyEmpty,
    ) {
        let (Some(name), Some(newname)) = (name.to_str(), newname.to_str()) else {
            return reply.error(Errno::EINVAL);
        };
        let (from_parent, to_parent) = match (self.path_of(parent), self.path_of(newparent)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => return reply.error(e),
        };
        let (from, to) = match (skyward_vfs::join(&from_parent, name), skyward_vfs::join(&to_parent, newname)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => return reply.error(Errno::from(e)),
        };
        // RENAME_NOREPLACE is 1 on Linux and Android; fuser names the flag
        // only for Linux targets.
        const RENAME_NOREPLACE: u32 = 1;
        if flags.bits() & RENAME_NOREPLACE != 0 && self.remote.metadata(&to).is_ok() {
            return reply.error(Errno::EEXIST);
        }
        match self.remote.rename(&from, &to) {
            Ok(()) => {
                let mut state = self.lock();
                state.move_paths(&from, &to);
                if let Some(ino) = state.by_path.get(&to).copied()
                    && let Some(node) = state.nodes.get_mut(&ino)
                {
                    node.parent = newparent.0;
                }
                reply.ok();
            }
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        match self.remote.space("/") {
            Ok(space) => {
                let block = space.block_size.max(1);
                let blocks = space.total / block;
                let bfree = space.free / block;
                let bavail = space.available / block;
                let bsize = block.min(u64::from(u32::MAX)) as u32;
                reply.statfs(blocks, bfree, bavail, 1_000_000, 1_000_000, bsize, 255, bsize);
            }
            Err(e) => reply.error(Errno::from(e)),
        }
    }

    fn access(&self, _req: &Request, _ino: INodeNo, _mask: AccessFlags, reply: ReplyEmpty) {
        reply.ok();
    }

    fn getxattr(&self, _req: &Request, _ino: INodeNo, _name: &OsStr, _size: u32, reply: fuser::ReplyXattr) {
        reply.error(Errno::ENODATA);
    }

    fn listxattr(&self, _req: &Request, _ino: INodeNo, size: u32, reply: fuser::ReplyXattr) {
        if size == 0 {
            reply.size(0);
        } else {
            reply.data(&[]);
        }
    }

    fn setxattr(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _name: &OsStr,
        _value: &[u8],
        _flags: fuser::XattrFlags,
        _position: u32,
        _kill_sgid: bool,
        reply: ReplyEmpty,
    ) {
        reply.error(Errno::ENOTSUP);
    }

    fn removexattr(&self, _req: &Request, _ino: INodeNo, _name: &OsStr, reply: ReplyEmpty) {
        reply.error(Errno::ENOTSUP);
    }

    fn fallocate(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _offset: u64,
        _length: u64,
        _mode: fuser::FallocateFlags,
        reply: ReplyEmpty,
    ) {
        reply.error(Errno::ENOSYS);
    }
}

fn file_attr(ino: u64, meta: &Metadata) -> FileAttr {
    let directory = meta.kind == Kind::Directory;
    let perm = if directory { 0o777 } else { 0o666 };
    FileAttr {
        ino: INodeNo(ino),
        size: meta.size,
        blocks: meta.size.div_ceil(512),
        atime: valid_time(meta.accessed),
        mtime: valid_time(meta.modified),
        ctime: valid_time(meta.modified),
        crtime: valid_time(meta.created),
        kind: if directory { FileType::Directory } else { FileType::RegularFile },
        perm,
        nlink: if directory { 2 } else { 1 },
        uid: 0,
        gid: 0,
        rdev: 0,
        blksize: 4096,
        flags: 0,
    }
}

fn errno_to_io(errno: Errno) -> io::Error {
    io::Error::from_raw_os_error(errno.code())
}

/// The kernel does not take a time before the Unix epoch well.
fn valid_time(time: SystemTime) -> SystemTime {
    if time < UNIX_EPOCH { UNIX_EPOCH } else { time }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_has_the_mode_and_type_its_metadata_gives() {
        let meta = Metadata {
            kind: Kind::File,
            size: 4097,
            created: UNIX_EPOCH,
            modified: UNIX_EPOCH,
            accessed: UNIX_EPOCH,
            readonly: false,
        };
        let attr = file_attr(7, &meta);
        assert_eq!((attr.ino, attr.kind, attr.perm, attr.blocks, attr.nlink), (INodeNo(7), FileType::RegularFile, 0o666, 9, 1));
        let dir = Metadata { kind: Kind::Directory, size: 0, ..meta };
        let attr = file_attr(8, &dir);
        assert_eq!((attr.kind, attr.perm, attr.nlink), (FileType::Directory, 0o777, 2));
    }

    #[test]
    fn inodes_keep_one_number_for_a_path_and_follow_a_folder_rename() {
        let root = Metadata {
            kind: Kind::Directory,
            size: 0,
            created: UNIX_EPOCH,
            modified: UNIX_EPOCH,
            accessed: UNIX_EPOCH,
            readonly: false,
        };
        let mut state = State::new(&root);
        let meta = Metadata { kind: Kind::Directory, size: 0, ..root };
        let dir = state.intern("/Skyward".into(), 1, &meta).ino;
        let child = state.intern("/Skyward/backups".into(), dir.0, &meta).ino;
        assert_eq!(state.intern("/Skyward".into(), 1, &meta).ino, dir, "the same path keeps its inode");
        state.move_paths("/Skyward", "/Backup");
        assert_eq!(state.node(dir).map(|n| n.path.as_str()), Some("/Backup"));
        assert_eq!(state.node(child).map(|n| n.path.as_str()), Some("/Backup/backups"));
        assert_eq!(state.by_path.get("/Backup/backups"), Some(&child.0));
        assert!(!state.by_path.contains_key("/Skyward/backups"));
        state.forget_path("/Backup");
        assert!(state.node(dir).is_none());
    }

    #[test]
    fn times_before_the_epoch_become_the_epoch() {
        let old = UNIX_EPOCH - Duration::from_secs(10);
        assert_eq!(valid_time(old), UNIX_EPOCH);
        assert_eq!(valid_time(UNIX_EPOCH + Duration::from_secs(5)), UNIX_EPOCH + Duration::from_secs(5));
    }
}
