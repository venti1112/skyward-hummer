//! The partition pages: every partition under /dev/block/by-name that can
//! be read, exporting one to an image file, and writing an image file back
//! into one.

use super::*;

/// A partition under /dev/block/by-name, as the runtime read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartitionRow {
    /// Its name, as the link under by-name is called.
    pub name: String,
    /// Where its device is, as the phone names it.
    pub device: String,
    /// Bytes it holds; none where it cannot be read.
    pub size: Option<u64>,
}

/// What the page of a partition does with it: export it to an image file,
/// or write an image file back into it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PartitionWork {
    #[default]
    Export,
    Import,
}

/// An image chosen to write into a partition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartitionImage {
    pub place: Place,
    /// Its path from the top of the place.
    pub path: String,
    /// The file's own name.
    pub name: String,
    pub size: u64,
}

/// Work on a partition under way, as its page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartitionJob {
    pub work: PartitionWork,
    /// The partition's name, as the pages list it.
    pub name: String,
    /// Bytes done, and of how many in the pass under way; zero while the
    /// work still measures what it covers.
    pub done: u64,
    pub of: u64,
    pub outcome: Option<PartitionEnd>,
    /// Stopping was asked for and is under way.
    pub stopping: bool,
}

/// How work on a partition ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartitionEnd {
    /// Exported to this path, as the place names it.
    Exported { path: String },
    /// Written into the partition.
    Imported,
    Stopped,
    Failed(String),
}

impl State {
    /// The partition the page of one shows.
    pub fn partition_row(&self) -> Option<&PartitionRow> {
        self.partitions.as_ref()?.as_ref().ok()?.get(self.part_chosen)
    }

    /// The partitions matching what is typed on the search page, by their
    /// place in the list: their names hold it, case not counted.
    pub fn partition_matches(&self) -> Vec<usize> {
        let query = self.partition_search.as_str().trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let Some(Ok(rows)) = &self.partitions else { return Vec::new() };
        rows.iter().enumerate().filter(|(_, row)| row.name.to_lowercase().contains(&query)).map(|(i, _)| i).collect()
    }

    /// The first partition the typing finds that can be opened.
    pub fn first_partition_match(&self) -> Option<usize> {
        let Some(Ok(rows)) = &self.partitions else { return None };
        self.partition_matches().into_iter().find(|&i| rows.get(i).is_some_and(|row| row.size.is_some()))
    }
}

impl App {
    /// The partitions under /dev/block/by-name, as the runtime read them,
    /// or why it could not.
    pub fn set_partitions(&mut self, rows: Result<Vec<PartitionRow>, String>) {
        self.state.partitions = Some(rows);
        self.refresh();
    }

    /// Why `place` cannot be read or written now, where it cannot: the data
    /// partition not open, a USB drive not shown, the virtual SD card not
    /// mounted.
    pub(super) fn partition_place_refusal(&self, place: Place) -> Option<Text> {
        if self.state.place_open(place) {
            return None;
        }
        Some(match (place, &self.state.usb_drive) {
            (Place::Storage, _) if self.state.data == Data::Erased => DATA_ERASED,
            (Place::Storage, _) => DECRYPT_FIRST,
            (Place::UsbDrive, Some(UsbDrive::Unreadable(_))) => USB_DRIVE_UNREADABLE,
            (Place::UsbDrive, _) => USB_DRIVE_WANTED,
            (Place::VirtualSd, _) => texts::place::VIRTUAL_SD_MISSING,
            (Place::Smb, _) => texts::smb::NOT_MOUNTED,
        })
    }

    /// Work on a partition has begun: its page shows how far it comes.
    pub fn partition_started(&mut self, work: PartitionWork, name: String) {
        self.state.partition_job = Some(PartitionJob { work, name, done: 0, of: 0, outcome: None, stopping: false });
        self.open(Screen::PartitionJob);
    }

    /// How far the work has come, in bytes done of how many in the pass.
    pub fn partition_at(&mut self, done: u64, of: u64) {
        let job = self.state.partition_job.as_mut().expect("only work under way moves on");
        job.done = done;
        job.of = of;
        if self.screen() == Screen::PartitionJob {
            self.refresh();
        }
    }

    /// Work on a partition has ended: its page says how, lit for the user
    /// to read.
    pub fn partition_ended(&mut self, end: PartitionEnd, now: u64) {
        let job = self.state.partition_job.as_mut().expect("only work under way ends");
        job.stopping = false;
        job.outcome = Some(end);
        self.wake(now);
        self.refresh();
    }

    /// The image chosen in `place` at `path` is the one to write into the
    /// partition: the chooser goes, back to the partition's page, which
    /// shows it.
    pub fn partition_image_chosen(&mut self, place: Place, path: String, name: String, size: u64) {
        self.state.partition_import = Some(PartitionImage { place, path, name, size });
        self.leave(true);
        while self.stack.len() > 1 && self.screen() != Screen::Partition {
            self.stack.pop();
        }
        self.settle_page();
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    /// Partitions as the partitions page lists them, one of them unreadable.
    fn rows() -> Vec<PartitionRow> {
        vec![
            PartitionRow { name: "boot_a".into(), device: "/dev/block/by-name/boot_a".into(), size: Some(64 << 20) },
            PartitionRow { name: "super".into(), device: "/dev/block/by-name/super".into(), size: Some(9 << 30) },
            PartitionRow { name: "userdata".into(), device: "/dev/block/by-name/userdata".into(), size: Some(200 << 30) },
            PartitionRow { name: "broken".into(), device: "/dev/block/by-name/broken".into(), size: None },
        ]
    }

    /// The partitions page, the data partition open and the list read.
    fn page(f: &Fonts, i: &DeviceInfo) -> App {
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.data = Data::Open;
        app.refresh();
        tap(&mut app, f, i, Action::Open(Screen::Partitions));
        app.set_partitions(Ok(rows()));
        app
    }

    #[test]
    fn the_partitions_page_lists_what_reads_and_opens_one() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Partitions)), vec![Effect::ReadPartitions]);
        app.set_partitions(Ok(rows()));
        let opens: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).filter(|a| matches!(a, Action::OpenPartition(_))).collect();
        assert_eq!(opens, [Action::OpenPartition(0), Action::OpenPartition(1), Action::OpenPartition(2)], "a partition that cannot be read opens nothing");
        tap(&mut app, &f, &i, Action::OpenPartition(0));
        assert_eq!(app.screen(), Screen::Partition);
        assert_eq!(app.state.partition_work, PartitionWork::Export);
        let actions: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(actions.contains(&Action::Confirm(Confirm::ExportPartition)));
        assert!(actions.contains(&Action::ChoosePartitionWork(PartitionWork::Import)));
    }

    #[test]
    fn a_long_list_of_partitions_is_drawn_to_its_end() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Partitions, W, H, PPD);
        let many: Vec<PartitionRow> =
            (0..80).map(|k| PartitionRow { name: format!("part{k:02}"), device: format!("/dev/block/by-name/part{k:02}"), size: Some(1 << 20) }).collect();
        app.set_partitions(Ok(many));
        let screen = app.theme().m.h;
        let fr = app.frame(&f, &i);
        assert!(fr.canvas.h > screen * 3, "80 partitions take more than three screens of {screen}");
        let last = fr.hits.iter().find(|h| h.action == Action::OpenPartition(79)).expect("the last partition opens");
        assert!(last.rect.y + last.rect.h <= fr.canvas.h as f32, "all of it is on the page");
    }

    #[test]
    fn the_partitions_page_opens_a_search_that_finds_a_partition_by_name() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::PartitionSearch)), vec![]);
        assert_eq!(app.screen(), Screen::PartitionSearch);
        type_text(&mut app, &f, &i, "data");
        assert_eq!(app.state.partition_matches(), [2], "userdata by the part of its name typed");
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(hits.contains(&Action::OpenPartition(2)));
        assert_eq!(tap(&mut app, &f, &i, Action::Type(Cap::Enter)), vec![]);
        assert_eq!(app.screen(), Screen::Partition);
        assert_eq!(app.state.partition_row().expect("the partition opened").name, "userdata");
    }

    #[test]
    fn a_partition_search_finds_nothing_and_says_so() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::Open(Screen::PartitionSearch));
        type_text(&mut app, &f, &i, "zzz");
        assert!(app.state.partition_matches().is_empty());
        let fr = app.frame(&f, &i);
        assert!(fr.hits.iter().all(|h| !matches!(h.action, Action::OpenPartition(_))));
        tap(&mut app, &f, &i, Action::ClearPartitionQuery);
        assert_eq!(app.state.partition_search.as_str(), "");
    }

    #[test]
    fn a_partition_is_exported_to_the_place_chosen_and_stopped_when_asked() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::OpenPartition(0));
        tap(&mut app, &f, &i, Action::PartitionExportTo(Place::Storage));
        let export = Effect::ExportPartition { name: "boot_a".into(), place: Place::Storage };
        assert_eq!(swipe(&mut app, &f, &i, Confirm::ExportPartition), vec![export]);
        app.partition_started(PartitionWork::Export, "boot_a".into());
        assert_eq!(app.screen(), Screen::PartitionJob);
        assert!(app.frame(&f, &i).hits.iter().any(|h| h.action == Action::StopPartition));
        assert_eq!(tap(&mut app, &f, &i, Action::StopPartition), vec![Effect::StopPartition]);
        assert!(app.state.partition_job.as_ref().unwrap().stopping);
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::StopPartition), "only one stop is asked for");
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::PartitionJob, "the page stays while it stops");
        app.partition_ended(PartitionEnd::Stopped, 0);
        tap_at(&mut app, &f, &i, Action::Back, 1000);
        assert_eq!((app.screen(), app.state.partition_job.clone()), (Screen::Partition, None));
    }

    #[test]
    fn an_image_is_chosen_and_written_into_the_partition() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::OpenPartition(0));
        tap(&mut app, &f, &i, Action::ChoosePartitionWork(PartitionWork::Import));
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::Confirm(Confirm::ImportPartition)), "nothing to write before an image is chosen");
        assert_eq!(tap(&mut app, &f, &i, Action::PartitionImport(Place::Storage)), vec![Effect::ReadPlace(Place::Storage, String::new())]);
        assert_eq!((app.screen(), app.state.choosing), (Screen::Choose(Place::Storage), Wanted::PartitionImage));
        // Only folders and .img files are offered.
        let listed = vec![
            entry("Download", folder(2)),
            entry("boot_a.img", FileKind::File),
            entry("notes.txt", FileKind::File),
            entry("ota.zip", FileKind::File),
        ];
        app.set_place(Place::Storage, String::new(), Ok(listed), LISTED);
        let shown: Vec<&str> = app.state.storage.entries.as_ref().expect("listed").iter().map(|e| e.name.as_str()).collect();
        assert_eq!(shown, ["Download", "boot_a.img"], "a zip or a text file is not an image");
        tap(&mut app, &f, &i, Action::ChooseEntry(0));
        app.set_place(Place::Storage, "Download".into(), Ok(vec![entry("boot_a.img", FileKind::File)]), LISTED);
        assert!(tap(&mut app, &f, &i, Action::ChooseEntry(0)).is_empty());
        assert_eq!(
            (app.screen(), app.state.partition_import.as_ref().map(|im| im.path.as_str())),
            (Screen::Partition, Some("Download/boot_a.img")),
            "the chooser goes back to the partition's page, which shows the image"
        );
        let import = Effect::ImportPartition { name: "boot_a".into(), place: Place::Storage, path: "Download/boot_a.img".into() };
        assert_eq!(swipe(&mut app, &f, &i, Confirm::ImportPartition), vec![import]);
        app.partition_started(PartitionWork::Import, "boot_a".into());
        assert_eq!(app.screen(), Screen::PartitionJob);
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::StopPartition), "writing goes on to its end");
        app.partition_at(1 << 20, 4 << 20);
        let job = app.state.partition_job.as_ref().expect("the page shows the work");
        assert_eq!((job.done, job.of), (1 << 20, 4 << 20));
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::PartitionJob, "back waits for the write to end");
        app.partition_ended(PartitionEnd::Imported, 0);
        assert!(app.frame(&f, &i).back);
    }

    #[test]
    fn an_image_larger_than_its_partition_is_not_written() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::OpenPartition(0));
        tap(&mut app, &f, &i, Action::ChoosePartitionWork(PartitionWork::Import));
        app.partition_image_chosen(Place::Storage, "big.img".into(), "big.img".into(), 128 << 20);
        app.refresh();
        assert!(swipe(&mut app, &f, &i, Confirm::ImportPartition).is_empty(), "too large for boot_a's 64 MiB");
        assert!(toast(&app).is_some_and(|t| t.contains("超过")), "{:?}", app.toast);
    }
}
