//! Mounting an SMB share on a thread of its own: the protocol client and
//! the FUSE mount live in their own crates, and this thread only keeps the
//! mount up until the screen asks for it to go, telling how it went.

use anyhow::{Context, Result};
use skyward_mount::Mounted;
use skyward_ui::app::SMB_MOUNT;
use skyward_vfs::RemoteFs;
use skyward_vfs::smb::{Config, SmbFs};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

/// What the SMB thread tells the screen.
pub enum Event {
    /// The share is mounted.
    Mounted { server: String, share: String },
    /// It could not be mounted, and why.
    Failed(String),
    /// It has been unmounted.
    Unmounted,
}

pub struct Worker {
    stop: Sender<()>,
    worker: skyward_sys::worker::Worker<Event>,
}

impl Worker {
    /// Connect to `config`'s share and mount it at [`SMB_MOUNT`], telling
    /// how it went. The thread keeps the mount up until [`Worker::unmount`]
    /// or until it is let go.
    pub fn start(config: Config) -> Result<Worker> {
        let (stop, stopped) = mpsc::channel();
        let server = config.server.clone();
        let share = config.share.clone();
        let worker = skyward_sys::worker::Worker::start("smb", move |tell| {
            let mounted = (|| -> Result<Mounted> {
                let remote: Arc<dyn RemoteFs> = Arc::new(SmbFs::connect(&config).context("connect to the SMB share")?);
                skyward_mount::mount(remote, Path::new(SMB_MOUNT), "smb").context("mount the SMB share")
            })();
            match mounted {
                Ok(mounted) => {
                    let _ = skyward_sys::kmsg(&format!("SMB share {server}/{share} mounted at {SMB_MOUNT}"));
                    tell.tell(Event::Mounted { server: server.clone(), share: share.clone() });
                    // The screen lets the thread go when it unmounts.
                    let _ = stopped.recv();
                    if let Err(e) = mounted.unmount() {
                        let _ = skyward_sys::kmsg(&format!("SMB share {server}/{share} did not unmount cleanly: {e:#}"));
                    } else {
                        let _ = skyward_sys::kmsg(&format!("SMB share {server}/{share} unmounted"));
                    }
                    tell.tell(Event::Unmounted);
                }
                Err(e) => {
                    let why = format!("{e:#}");
                    let _ = skyward_sys::kmsg(&format!("SMB share {server}/{share} not mounted: {why}"));
                    tell.tell(Event::Failed(why));
                }
            }
        })?;
        Ok(Worker { stop, worker })
    }

    /// Ask the thread to unmount and end.
    pub fn unmount(&self) {
        let _ = self.stop.send(());
    }

    /// Readable while events wait.
    pub fn fd(&self) -> std::os::fd::RawFd {
        self.worker.fd()
    }

    /// The events since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.worker.events()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.unmount();
    }
}
