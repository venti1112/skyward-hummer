//! LSPosed's modules: read from its database under `/data/adb/lspd`, told
//! to serve them or leave them out, and told which apps each is scoped to.

use anyhow::Result;
use skyward_root::lsposed::{InstalledApp, Lsposed};
use std::collections::BTreeSet;
use std::os::fd::RawFd;
use std::path::Path;

const ADB: &str = "/data/adb";

/// The modules LSPosed knows, for the pages to show.
pub fn read() -> Result<Lsposed, String> {
    skyward_root::lsposed::read(Path::new(ADB)).map_err(|e| format!("{e:#}"))
}

/// Serve the module `package`, or leave it out of the next start.
pub fn serve(package: &str, served: bool) -> Result<()> {
    skyward_root::lsposed::set_enabled(Path::new(ADB), package, served)
}

/// Leave every LSPosed module out of the next start.
pub fn disable_all() -> Result<usize> {
    skyward_root::lsposed::disable_all(Path::new(ADB))
}

/// Scope the module `module` to the app `app`, or take the app out of its
/// scope.
pub fn set_scoped(module: &str, app: &str, scoped: bool) -> Result<()> {
    skyward_root::lsposed::set_scoped(Path::new(ADB), module, app, scoped)
}

/// Scope the module `module` to the apps `apps`, or take them out of its
/// scope, in one go.
pub fn set_scoped_many(module: &str, apps: &[String], scoped: bool) -> Result<()> {
    skyward_root::lsposed::set_scoped_many(Path::new(ADB), module, apps, scoped)
}

/// The work reading a module's scope does.
pub enum Task {
    /// Read the apps installed on the phone, where `apps` are not read yet,
    /// and the apps the module `module` is scoped to.
    Scope { module: String, apps: Option<Vec<InstalledApp>> },
}

/// What reading a module's scope tells.
pub enum Event {
    Done { apps: Vec<InstalledApp>, scoped: BTreeSet<String> },
    Failed(String),
}

pub struct Worker {
    /// The screen lets it go once the work has ended.
    worker: skyward_sys::worker::Worker<Event>,
}

impl Worker {
    pub fn start(task: Task) -> Result<Worker> {
        let worker = skyward_sys::worker::Worker::start("lsposed", move |tell| {
            let Task::Scope { module, apps } = task;
            let done = (|| -> std::result::Result<(Vec<InstalledApp>, BTreeSet<String>), String> {
                let adb = Path::new(ADB);
                let apps = match apps {
                    Some(apps) => apps,
                    None => skyward_root::lsposed::installed_apps(adb).map_err(|e| format!("{e:#}"))?,
                };
                let scoped = skyward_root::lsposed::scope_of(adb, &module).map_err(|e| format!("{e:#}"))?;
                Ok((apps, scoped))
            })();
            tell.tell(match done {
                Ok((apps, scoped)) => Event::Done { apps, scoped },
                Err(why) => Event::Failed(why),
            });
        })?;
        Ok(Worker { worker })
    }

    /// Readable while events wait.
    pub fn fd(&self) -> RawFd {
        self.worker.fd()
    }

    /// The events since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.worker.events()
    }

    /// Whether the work has ended.
    pub fn ended(&self) -> bool {
        self.worker.ended()
    }
}
