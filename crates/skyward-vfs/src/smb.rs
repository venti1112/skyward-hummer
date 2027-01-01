//! SMB2/3 through the pure-Rust `smb` crate, adapted to [`RemoteFs`].
//! Nothing here knows how the filesystem is mounted.

use crate::{DirEntry, Kind, Metadata, OpenMode, RemoteFile, RemoteFs, Space, components};
use smb::resource::SetLen;
use smb::{
    Client, ClientConfig, CreateDisposition, CreateOptions, FileAccessMask, FileAttributes, FileCreateArgs, FileDirectoryInformation,
    FileFsFullSizeInformation, FileFsSizeInformation, FileNetworkOpenInformation, FileRenameInformation, GetLen, ReadAt, ShareAccessFlags, UncPath,
    WriteAt,
};
use std::io;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// How much is asked of the server in one read or write request. The
/// negotiated maximum may be smaller, so a chunk this size is split no
/// further than the server is likely to accept; the `smb` crate sends one
/// request per call.
const CHUNK: usize = 64 << 10;

/// Where an SMB share is and who opens it.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// Host name or address, with an optional `:port`.
    pub server: String,
    pub share: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("server", &self.server)
            .field("share", &self.share)
            .field("username", &self.username)
            .field("password", &"***")
            .finish()
    }
}

impl Config {
    fn unc(&self) -> io::Result<UncPath> {
        let server = self.server.trim();
        let share = self.share.trim();
        if server.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no SMB server is named"));
        }
        if share.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no SMB share is named"));
        }
        if server.contains(['/', '\\']) || share.contains(['/', '\\']) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "an SMB server and share cannot contain slashes"));
        }
        let server = UncPath::new(server).map_err(io_error)?;
        server.with_share(share).map_err(io_error)
    }
}

/// An SMB share presented through [`RemoteFs`].
pub struct SmbFs {
    client: Mutex<Client>,
    unc: UncPath,
}

impl SmbFs {
    /// Connect and authenticate to the share `config` names.
    pub fn connect(config: &Config) -> io::Result<SmbFs> {
        let unc = config.unc()?;
        let mut client_config = ClientConfig::default();
        // SMB2/3 only: no SMB1 negotiation fallback, which some servers
        // answer slowly or not at all.
        client_config.connection.timeout = Some(Duration::from_secs(15));
        client_config.connection.smb2_only_negotiate = true;
        // Guest shares on routers and NAS boxes often answer unsigned.
        client_config.connection.allow_unsigned_guest_access = true;
        let client = Client::new(client_config);
        client.share_connect(&unc, config.username.trim(), config.password.clone()).map_err(io_error)?;
        Ok(SmbFs { client: Mutex::new(client), unc })
    }

    fn unc_path(&self, path: &str) -> io::Result<UncPath> {
        let parts = components(path)?;
        let joined = parts.join("\\");
        Ok(self.unc.clone().with_path(&joined))
    }
}

impl RemoteFs for SmbFs {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        let target = self.unc_path(path)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true).with_synchronize(true));
        let resource = self.client.lock().map_err(locked)?.create_file(&target, &args).map_err(io_error)?;
        let info = handle(&resource).query_info::<FileNetworkOpenInformation>();
        let closed = handle(&resource).close();
        let info = info.map_err(io_error)?;
        closed.map_err(io_error)?;
        Ok(Metadata {
            kind: if info.file_attributes.directory() { Kind::Directory } else { Kind::File },
            size: if info.file_attributes.directory() { 0 } else { info.end_of_file },
            created: SystemTime::from(info.creation_time),
            modified: SystemTime::from(info.last_write_time),
            accessed: SystemTime::from(info.last_access_time),
            readonly: info.file_attributes.readonly(),
        })
    }

    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        let target = self.unc_path(path)?;
        let args = FileCreateArgs::make_list_dir();
        let resource = self.client.lock().map_err(locked)?.create_file(&target, &args).map_err(io_error)?;
        let dir = match resource {
            smb::Resource::Directory(dir) => dir,
            other => {
                let _ = handle(&other).close();
                return Err(io::Error::new(io::ErrorKind::NotADirectory, format!("{path} is not a folder")));
            }
        };
        let listed = (|| -> smb::Result<Vec<DirEntry>> {
            let mut rows = Vec::new();
            for entry in dir.query::<FileDirectoryInformation>("*")? {
                let entry = entry?;
                let name = entry.file_name.to_string();
                if name == "." || name == ".." {
                    continue;
                }
                let directory = entry.file_attributes.directory();
                rows.push(DirEntry {
                    name,
                    kind: if directory { Kind::Directory } else { Kind::File },
                    size: if directory { 0 } else { entry.end_of_file },
                    modified: SystemTime::from(entry.last_write_time),
                });
            }
            Ok(rows)
        })();
        let closed = dir.close();
        let rows = listed.map_err(io_error)?;
        closed.map_err(io_error)?;
        Ok(rows)
    }

    fn open(&self, path: &str, mode: OpenMode) -> io::Result<Box<dyn RemoteFile>> {
        let target = self.unc_path(path)?;
        let mut access = FileAccessMask::new();
        if mode.read {
            access = access.with_generic_read(true);
        }
        if mode.write {
            access = access.with_generic_write(true);
        }
        let disposition = match (mode.create, mode.exclusive) {
            (true, true) => CreateDisposition::Create,
            (true, false) => CreateDisposition::OpenIf,
            (false, _) => CreateDisposition::Open,
        };
        let args = FileCreateArgs::default()
            .with_desired_access(access)
            .with_disposition(disposition)
            .with_share_access(ShareAccessFlags::new().with_read(true).with_write(true).with_delete(true));
        let resource = self.client.lock().map_err(locked)?.create_file(&target, &args).map_err(io_error)?;
        match resource {
            smb::Resource::File(file) => {
                let mut size = file.get_len().map_err(io_error)?;
                // Cut the file off after opening: a new file is empty
                // already, and one there before loses what it held.
                if mode.truncate {
                    file.set_len(0).map_err(io_error)?;
                    size = 0;
                }
                Ok(Box::new(SmbFile { file: Mutex::new(file), size: Mutex::new(size) }))
            }
            other => {
                let _ = handle(&other).close();
                Err(io::Error::new(io::ErrorKind::IsADirectory, format!("{path} is a folder")))
            }
        }
    }

    fn create_dir(&self, path: &str) -> io::Result<()> {
        let target = self.unc_path(path)?;
        let args = FileCreateArgs::make_create_new(
            FileAttributes::new().with_directory(true),
            CreateOptions::new().with_directory_file(true),
        );
        let resource = self.client.lock().map_err(locked)?.create_file(&target, &args).map_err(io_error)?;
        handle(&resource).close().map_err(io_error)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        let target = self.unc_path(path)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true).with_synchronize(true));
        let resource = self.client.lock().map_err(locked)?.create_file(&target, &args).map_err(io_error)?;
        let marked = handle(&resource).mark_for_deletion();
        let closed = handle(&resource).close();
        marked.map_err(io_error)?;
        closed.map_err(io_error)
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        if path.trim_matches('/').is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the root of a share cannot be removed"));
        }
        if !self.read_dir(path)?.is_empty() {
            return Err(io::Error::new(io::ErrorKind::DirectoryNotEmpty, format!("{path} is not empty")));
        }
        let target = self.unc_path(path)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true).with_synchronize(true))
            .with_options(CreateOptions::new().with_directory_file(true));
        let resource = self.client.lock().map_err(locked)?.create_file(&target, &args).map_err(io_error)?;
        let marked = handle(&resource).mark_for_deletion();
        let closed = handle(&resource).close();
        marked.map_err(io_error)?;
        closed.map_err(io_error)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let source = self.unc_path(from)?;
        let target = self.unc_path(to)?;
        let target_name = target.path().unwrap_or("").to_string();
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true).with_synchronize(true));
        let resource = self.client.lock().map_err(locked)?.create_file(&source, &args).map_err(io_error)?;
        let renamed = handle(&resource).set_info(FileRenameInformation {
            replace_if_exists: true.into(),
            root_directory: 0,
            file_name: target_name.into(),
        });
        let closed = handle(&resource).close();
        renamed.map_err(io_error)?;
        closed.map_err(io_error)
    }

    fn space(&self, path: &str) -> io::Result<Space> {
        let target = self.unc_path(path)?;
        let args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true).with_synchronize(true));
        let resource = self.client.lock().map_err(locked)?.create_file(&target, &args).map_err(io_error)?;
        let handle = handle(&resource);
        // Full size carries separate caller and actual free counts; the
        // older size class is a fallback for servers that do not answer it.
        let measured = match handle.query_fs_info::<FileFsFullSizeInformation>() {
            Ok(info) => {
                let unit = u64::from(info.sectors_per_allocation_unit) * u64::from(info.bytes_per_sector);
                Ok((info.total_allocation_units, info.actual_available_allocation_units, info.caller_available_allocation_units, unit))
            }
            Err(_) => handle.query_fs_info::<FileFsSizeInformation>().map(|info| {
                let unit = u64::from(info.sectors_per_allocation_unit) * u64::from(info.bytes_per_sector);
                (info.total_allocation_units, info.available_allocation_units, info.available_allocation_units, unit)
            }),
        };
        let closed = handle.close();
        let (total, free, available, unit) = measured.map_err(io_error)?;
        closed.map_err(io_error)?;
        let unit = unit.max(1);
        let bytes = |units: u64| units.saturating_mul(unit);
        Ok(Space { total: bytes(total), free: bytes(free), available: bytes(available), block_size: unit })
    }
}

/// One open SMB file. Positional reads and writes are synchronized so a
/// single handle sees one operation at a time.
struct SmbFile {
    file: Mutex<smb::File>,
    /// The file's length as last seen by this handle. SMB has no cheap
    /// "tell me the length" call, and reading past the end is an error on
    /// some servers rather than a short read.
    size: Mutex<u64>,
}

impl RemoteFile for SmbFile {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let file = self.file.lock().map_err(locked)?;
        let mut size = self.size.lock().map_err(locked)?;
        if offset >= *size {
            return Ok(0);
        }
        let limit = (*size - offset).min(buf.len() as u64) as usize;
        let mut done = 0;
        while done < limit {
            let want = (limit - done).min(CHUNK);
            let n = file.read_at(&mut buf[done..done + want], offset + done as u64).map_err(io_error)?;
            done += n;
            // A short SMB read is the end of the file; asking again past it
            // would only cost another round trip.
            if n < want {
                *size = offset + done as u64;
                break;
            }
        }
        Ok(done)
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<usize> {
        let file = self.file.lock().map_err(locked)?;
        let mut done = 0;
        while done < buf.len() {
            let end = (done + CHUNK).min(buf.len());
            let n = file.write_at(&buf[done..end], offset + done as u64).map_err(io_error)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "the SMB server wrote no bytes"));
            }
            done += n;
        }
        let end = offset + done as u64;
        let mut size = self.size.lock().map_err(locked)?;
        if end > *size {
            *size = end;
        }
        Ok(done)
    }

    fn flush(&self) -> io::Result<()> {
        self.file.lock().map_err(locked)?.flush()
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        let file = self.file.lock().map_err(locked)?;
        file.set_len(len).map_err(io_error)?;
        *self.size.lock().map_err(locked)? = len;
        Ok(())
    }

    fn close(&self) -> io::Result<()> {
        let file = self.file.lock().map_err(locked)?;
        file.close().map_err(io_error)
    }
}

/// The common handle behind an opened resource, whatever kind it is.
fn handle(resource: &smb::Resource) -> &smb::ResourceHandle {
    match resource {
        smb::Resource::File(file) => file,
        smb::Resource::Directory(dir) => dir,
        smb::Resource::Pipe(pipe) => pipe,
    }
}

fn locked<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::other("the SMB client lock was poisoned")
}

fn io_error(error: smb::Error) -> io::Error {
    use std::io::ErrorKind;
    let kind = match &error {
        smb::Error::IoError(e) => return io::Error::new(e.kind(), error.to_string()),
        smb::Error::ReceivedErrorMessage(status, _) | smb::Error::UnexpectedMessageStatus(status) => {
            // Match raw SMB status codes: the status enum does not name
            // every code servers return, and POSIX callers need the right
            // error kind for the common ones.
            match *status {
                // STATUS_NO_SUCH_FILE, OBJECT_NAME_NOT_FOUND, OBJECT_PATH_NOT_FOUND,
                // BAD_NETWORK_NAME, NETWORK_NAME_DELETED
                0xC000000F | 0xC0000034 | 0xC000003A | 0xC00000CC | 0xC00000C9 => ErrorKind::NotFound,
                // OBJECT_NAME_COLLISION
                0xC0000035 => ErrorKind::AlreadyExists,
                // ACCESS_DENIED, LOGON_FAILURE, WRONG_PASSWORD, NO_SUCH_USER,
                // ACCOUNT_DISABLED, ACCOUNT_RESTRICTION, PASSWORD_EXPIRED,
                // PASSWORD_MUST_CHANGE, CANNOT_DELETE
                0xC0000022 | 0xC000006D | 0xC000006A | 0xC0000064 | 0xC0000072 | 0xC000006E | 0xC0000071 | 0xC0000224 | 0xC0000121 => {
                    ErrorKind::PermissionDenied
                }
                // FILE_IS_A_DIRECTORY
                0xC00000BA => ErrorKind::IsADirectory,
                // NOT_A_DIRECTORY
                0xC0000103 => ErrorKind::NotADirectory,
                // DIRECTORY_NOT_EMPTY
                0xC0000101 => ErrorKind::DirectoryNotEmpty,
                // NOT_SUPPORTED, NOT_IMPLEMENTED
                0xC00000BB | 0xC0000002 => ErrorKind::Unsupported,
                // INVALID_PARAMETER, OBJECT_NAME_INVALID
                0xC000000D | 0xC0000033 => ErrorKind::InvalidInput,
                // SHARING_VIOLATION, FILE_LOCK_CONFLICT
                0xC0000043 | 0xC0000054 => ErrorKind::ResourceBusy,
                // IO_TIMEOUT
                0xC00000B5 => ErrorKind::TimedOut,
                // DISK_FULL
                0xC000007F => ErrorKind::StorageFull,
                // MEDIA_WRITE_PROTECTED
                0xC00000A2 => ErrorKind::ReadOnlyFilesystem,
                _ => ErrorKind::Other,
            }
        }
        smb::Error::MissingPermissions(_) => ErrorKind::PermissionDenied,
        smb::Error::TransportError(smb::transport::TransportError::NotConnected) | smb::Error::ConnectionStopped => ErrorKind::NotConnected,
        smb::Error::OperationTimeout(..) => ErrorKind::TimedOut,
        smb::Error::NotFound(_) => ErrorKind::NotFound,
        _ => ErrorKind::Other,
    };
    io::Error::new(kind, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_needs_a_server_and_a_share_name_and_no_slashes() {
        let base = Config { server: "192.168.1.10".into(), share: "backup".into(), username: "u".into(), password: "p".into() };
        assert!(base.unc().is_ok());
        for bad in [
            Config { server: "".into(), ..base.clone() },
            Config { share: "".into(), ..base.clone() },
            Config { server: "a/b".into(), ..base.clone() },
            Config { share: "a\\b".into(), ..base.clone() },
        ] {
            assert!(bad.unc().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_config_never_prints_its_password() {
        let config = Config { server: "s".into(), share: "x".into(), username: "u".into(), password: "hunter2".into() };
        let shown = format!("{config:?}");
        assert!(!shown.contains("hunter2") && shown.contains("***"), "{shown}");
    }

    #[test]
    fn server_errors_become_the_error_kinds_posix_callers_expect() {
        use std::io::ErrorKind;
        let error = |status: u32| io_error(smb::Error::UnexpectedMessageStatus(status));
        assert_eq!(error(0xC000000F).kind(), ErrorKind::NotFound, "STATUS_NO_SUCH_FILE");
        assert_eq!(error(0xC0000034).kind(), ErrorKind::NotFound, "STATUS_OBJECT_NAME_NOT_FOUND");
        assert_eq!(error(0xC0000035).kind(), ErrorKind::AlreadyExists, "STATUS_OBJECT_NAME_COLLISION");
        assert_eq!(error(0xC0000022).kind(), ErrorKind::PermissionDenied, "STATUS_ACCESS_DENIED");
        assert_eq!(error(0xC00000BA).kind(), ErrorKind::IsADirectory, "STATUS_FILE_IS_A_DIRECTORY");
        assert_eq!(error(0xC0000103).kind(), ErrorKind::NotADirectory, "STATUS_NOT_A_DIRECTORY");
        assert_eq!(error(0xC0000101).kind(), ErrorKind::DirectoryNotEmpty, "STATUS_DIRECTORY_NOT_EMPTY");
        assert_eq!(error(0xC000007F).kind(), ErrorKind::StorageFull, "STATUS_DISK_FULL");
        assert_eq!(error(0xC00000A2).kind(), ErrorKind::ReadOnlyFilesystem, "STATUS_MEDIA_WRITE_PROTECTED");
    }
}
