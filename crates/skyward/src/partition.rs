//! Exporting a partition's bytes to an image file and writing an image
//! file back into a partition, on a thread of its own, telling the screen
//! how far it has come.

use anyhow::{Context, Result, bail, ensure};
use skyward_block::{BY_NAME, mount};
use skyward_files::{Cancelled, Ownership};
use skyward_install::image;
use skyward_vab::SnapshotState;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The most often how far the work has come is told.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// How much is read or written at a time between two checks of whether
/// the work is to stop.
const CHUNK: usize = 4 << 20;

/// Where a partition is exported from its name among the links the phone
/// gives them.
pub fn device(name: &str) -> PathBuf {
    Path::new(BY_NAME).join(name)
}

pub struct ExportTask {
    /// The partition's name, as the pages list it.
    pub name: String,
    pub device: PathBuf,
    /// The folder the image goes into, called `<name>.img`.
    pub into: PathBuf,
    pub ownership: Ownership,
    /// The mount the place is, when it is shown read-only and so is made
    /// writable for the export, and read-only again after: a USB drive.
    pub remount: Option<PathBuf>,
}

pub struct ImportTask {
    /// The partition's name, as the pages list it.
    pub name: String,
    pub device: PathBuf,
    /// The image file to write into it.
    pub image: PathBuf,
    /// What has to happen before a whole super is written over: the
    /// installed system's partitions come off first.
    pub detach: Option<skyward_install::Detach>,
}

pub enum Task {
    Export(ExportTask),
    Import(ImportTask),
}

pub enum Event {
    /// Bytes done, of how many in the pass under way.
    At { done: u64, of: u64 },
    Ended(End),
}

pub enum End {
    /// Exported to this path.
    Exported { path: PathBuf },
    /// Written into the partition.
    Imported,
    /// Stopped as asked, with no image left behind.
    Stopped,
    Failed(String),
}

pub struct Worker {
    cancel: Arc<AtomicBool>,
    /// The screen lets it go once the work has ended.
    worker: skyward_sys::worker::Worker<Event>,
}

impl Worker {
    pub fn start(task: Task) -> Result<Worker> {
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let worker = skyward_sys::worker::Worker::start("partition", move |teller| {
            let tell = |event: Event| {
                teller.tell(event);
            };
            let ended = match task {
                Task::Export(t) => export(t, &tell, &stop).map(|path| End::Exported { path }),
                Task::Import(t) => import(t, &tell, &stop).map(|()| End::Imported),
            };
            let end = match ended {
                Ok(end) => end,
                Err(e) if e.is::<Cancelled>() => End::Stopped,
                Err(e) => End::Failed(format!("{e:#}")),
            };
            let said = match &end {
                End::Exported { path } => format!("partition exported to {}", path.display()),
                End::Imported => "partition image written".into(),
                End::Stopped => "partition export stopped".into(),
                End::Failed(why) => format!("work on a partition failed: {why}"),
            };
            skyward_sys::kmsg(&said).expect("the kernel log takes a line");
            tell(Event::Ended(end));
        })?;
        Ok(Worker { cancel, worker })
    }

    /// Readable while events wait.
    pub fn fd(&self) -> std::os::fd::RawFd {
        self.worker.fd()
    }

    /// The events since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.worker.events()
    }

    /// Ask the work to stop; an export does between two chunks, and a
    /// write into a partition only before it has begun.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The bytes free where `path` is, or would be made.
fn free_bytes(path: &Path) -> Result<u64> {
    let there = path.ancestors().find(|p| p.exists()).context("the root is always there")?;
    Ok(mount::space(there).with_context(|| format!("look at the room on {}", there.display()))?.available)
}

/// Read `device` whole into `<name>.img` in `into`, telling how far it has
/// come; a stopped or failed export leaves no file behind.
fn export(t: ExportTask, tell: &dyn Fn(Event), cancel: &AtomicBool) -> Result<PathBuf> {
    let ExportTask { name, device, into, ownership, remount } = t;
    let size = skyward_block::size_bytes(&device).with_context(|| format!("size of {}", device.display()))?;
    let free = free_bytes(&into)?;
    ensure!(size <= free, "the image takes {size} bytes, and {free} are free");
    if let Some(at) = &remount {
        mount::remount_writable(at, true)?;
    }
    let made = (|| -> Result<PathBuf> {
        skyward_files::make_folders(&into, ownership)?;
        let path = into.join(format!("{name}.img"));
        let temp = into.join(format!(".{name}.img.saving"));
        match fs::remove_file(&temp) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("take away {}", temp.display())),
        }
        let mut out = skyward_files::make_file(&temp, ownership)?;
        let copied = (|| -> Result<()> {
            let mut from = File::open(&device).with_context(|| format!("open {}", device.display()))?;
            let mut buf = vec![0u8; CHUNK];
            let mut done = 0u64;
            let mut told = Instant::now();
            tell(Event::At { done, of: size });
            while done < size {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Cancelled.into());
                }
                let want = (size - done).min(CHUNK as u64) as usize;
                from.read_exact(&mut buf[..want]).context("read the partition")?;
                out.write_all(&buf[..want]).context("write the image")?;
                done += want as u64;
                if told.elapsed() >= PROGRESS_EVERY {
                    told = Instant::now();
                    tell(Event::At { done, of: size });
                }
            }
            out.sync_all().with_context(|| format!("write {}", temp.display()))?;
            Ok(())
        })();
        if let Err(e) = copied {
            drop(out);
            let _ = fs::remove_file(&temp);
            return Err(e);
        }
        drop(out);
        fs::rename(&temp, &path).with_context(|| format!("put {} in place of {}", temp.display(), path.display()))?;
        Ok(path)
    })();
    let done = if let Some(at) = &remount {
        let read_only = mount::remount_writable(at, false);
        let made = made?;
        read_only?;
        made
    } else {
        made?
    };
    unsafe { libc::sync() };
    Ok(done)
}

/// Write the image file into `device`, as fastboot writes one: the image
/// laid out as it holds, read back afterwards to see the partition holds
/// what was written. Nothing is written on too little charge or while an
/// update is in flight, and a partition still in use comes off its mounts
/// first and goes back on them after.
fn import(t: ImportTask, tell: &dyn Fn(Event), cancel: &AtomicBool) -> Result<()> {
    let ImportTask { name, device, image: file, detach } = t;
    if let Some(low) = skyward_install::low_charge_now()? {
        bail!("the battery holds {}%, too little to write a partition", low.level);
    }
    let state = skyward_vab::snapshot_state()?;
    ensure!(state == SnapshotState::None, "an update is in flight ({state:?}), and the slot's partitions are its to change");
    if cancel.load(Ordering::Relaxed) {
        return Err(Cancelled.into());
    }
    let len = fs::metadata(&file).with_context(|| format!("look at {}", file.display()))?.len();
    ensure!(len > 0, "{} holds no image", file.display());
    let size = skyward_block::size_bytes(&device).with_context(|| format!("size of {}", device.display()))?;
    let mut source = File::open(&file).with_context(|| format!("open {}", file.display()))?;
    let layout = image::Layout::read(&mut source, len).with_context(|| format!("read {}", file.display()))?;
    ensure!(layout.size <= size, "the image takes {} bytes, more than the {size} its partition holds", layout.size);
    // The data partition is reached through a mapping of its own, so its
    // device is in use even where nothing is mounted from it directly.
    if name == "userdata" && (skyward_block::dm::status("userdata")?.is_some() || mount::is_mount_point(Path::new("/data"))?) {
        bail!("the data partition is open, and cannot be written over while it is");
    }
    if name == "super"
        && let Some(detach) = detach
    {
        detach().context("move off the installed system")?;
    }
    let mounts = mount::release(&device).with_context(|| format!("take {} off its mount points", device.display()))?;
    let marked = skyward_block::read_only(&device)?;
    if marked {
        skyward_block::set_read_only(&device, false)?;
    }
    let mut told = Instant::now();
    let written = image::write(&mut source, &layout, std::slice::from_ref(&device), true, &mut |done, total| {
        if done == total || told.elapsed() >= PROGRESS_EVERY {
            told = Instant::now();
            tell(Event::At { done, of: total });
        }
    });
    if marked
        && let Err(e) = skyward_block::set_read_only(&device, true)
    {
        let _ = skyward_sys::kmsg(&format!("{} left writable: {e:#}", device.display()));
    }
    if let Err(e) = mount::restore(&device, &mounts) {
        let _ = skyward_sys::kmsg(&format!("{} is not mounted again where it was: {e:#}", device.display()));
    }
    written.with_context(|| format!("write {}", device.display()))?;
    unsafe { libc::sync() };
    Ok(())
}
