//! A small protocol-agnostic remote filesystem interface, with SMB2/3 as
//! its first implementation. Mounting is kept apart in `skyward-mount`:
//! another protocol only has to implement [`RemoteFs`] and [`RemoteFile`]
//! here to be offered to the same mount layer and the same pages.

pub mod smb;

use std::io;
use std::time::SystemTime;

/// What an entry of a remote filesystem is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
}

/// What a remote filesystem knows of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub kind: Kind,
    pub size: u64,
    pub created: SystemTime,
    pub modified: SystemTime,
    pub accessed: SystemTime,
    pub readonly: bool,
}

/// An entry returned when a remote folder is listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub modified: SystemTime,
}

/// How a remote file is opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenMode {
    pub read: bool,
    pub write: bool,
    /// Make the file if it is not there yet.
    pub create: bool,
    /// Fail if the file is there already.
    pub exclusive: bool,
    /// Cut the file off at nothing as it is opened.
    pub truncate: bool,
}

/// How much room a remote filesystem has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
    pub available: u64,
    pub block_size: u64,
}

/// A remote filesystem a mount layer can present as ordinary paths.
///
/// Paths are UTF-8, start with `/`, and use `/` between names; the root is
/// `/`. A protocol implementation translates them to its own notation.
pub trait RemoteFs: Send + Sync {
    fn metadata(&self, path: &str) -> io::Result<Metadata>;
    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>>;
    fn open(&self, path: &str, mode: OpenMode) -> io::Result<Box<dyn RemoteFile>>;
    fn create_dir(&self, path: &str) -> io::Result<()>;
    fn remove_file(&self, path: &str) -> io::Result<()>;
    fn remove_dir(&self, path: &str) -> io::Result<()>;
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    fn space(&self, path: &str) -> io::Result<Space>;
}

/// One open file of a remote filesystem.
pub trait RemoteFile: Send {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
    fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<usize>;
    fn flush(&self) -> io::Result<()>;
    fn set_len(&self, len: u64) -> io::Result<()>;
    fn close(&self) -> io::Result<()>;
}

/// Split a remote path into its names, refusing anything that could leave
/// the share's root or is not a plain name.
pub(crate) fn components(path: &str) -> io::Result<Vec<&str>> {
    if !path.starts_with('/') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("remote path {path:?} is not absolute")));
    }
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    for part in trimmed.split('/').filter(|part| !part.is_empty()) {
        if part == "." || part == ".." || part.contains('\0') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("bad remote path {path:?}")));
        }
        parts.push(part);
    }
    Ok(parts)
}

/// Join a remote folder and a plain entry name into a remote path.
pub fn join(folder: &str, name: &str) -> io::Result<String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("bad remote name {name:?}")));
    }
    Ok(match folder.trim_end_matches('/') {
        "" => format!("/{name}"),
        parent => format!("{parent}/{name}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths_are_absolute_and_never_climb_out_of_the_share() {
        assert_eq!(components("/").unwrap(), Vec::<&str>::new());
        assert_eq!(components("/Skyward/partitions").unwrap(), ["Skyward", "partitions"]);
        assert_eq!(components("//a//b/").unwrap(), ["a", "b"]);
        for bad in ["", "relative", "/a/../b", "/a/./b", "/a\0b"] {
            assert!(components(bad).is_err(), "{bad:?}");
        }
        assert_eq!(join("/", "Skyward").unwrap(), "/Skyward");
        assert_eq!(join("/Skyward/", "backups").unwrap(), "/Skyward/backups");
        assert!(join("/", "../x").is_err());
    }
}
