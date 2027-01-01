//! The SMB page: the server and share to mount, what is typed for them,
//! and how mounting stands. The mounted share is offered as a place beside
//! internal storage, a USB drive and the virtual SD card.

use super::*;

/// Where a mounted SMB share shows in the recovery's filesystem.
pub const SMB_MOUNT: &str = "/mnt/smb";

/// A field of the SMB page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmbField {
    Server,
    Share,
    Username,
    Password,
}

/// What is typed on the SMB page: the server, its share, and what opens it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmbForm {
    pub server: Line,
    pub share: Line,
    pub username: Line,
    pub password: Line,
    /// The password shows as typed rather than as dots.
    pub show_password: bool,
}

/// How an SMB share stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SmbStatus {
    #[default]
    Off,
    Mounting,
    Mounted { server: String, share: String },
    Unmounting,
    Failed(String),
}

/// What is asked of the runtime to mount an SMB share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmbConfig {
    pub server: String,
    pub share: String,
    pub username: String,
    pub password: Secret,
}

impl State {
    /// The SMB server mounted, where one is.
    pub fn smb_mounted(&self) -> Option<(&str, &str)> {
        match &self.smb_status {
            SmbStatus::Mounted { server, share } => Some((server, share)),
            _ => None,
        }
    }

    /// What the SMB page has typed, where it names a server and a share.
    pub fn smb_config(&self) -> Option<SmbConfig> {
        let server = self.smb.server.to_string().trim().to_string();
        let share = self.smb.share.to_string().trim().to_string();
        if server.is_empty() || share.is_empty() {
            return None;
        }
        let username = self.smb.username.to_string().trim().to_string();
        Some(SmbConfig {
            server,
            share,
            // The SMB client needs a name for a guest session; an empty
            // field means the usual guest one.
            username: if username.is_empty() { "guest".into() } else { username },
            password: Secret(self.smb.password.to_string()),
        })
    }

    /// Whether SMB work is under way, mounting or unmounting.
    pub fn smb_busy(&self) -> bool {
        matches!(self.smb_status, SmbStatus::Mounting | SmbStatus::Unmounting)
    }
}

impl App {
    /// The runtime mounted the share `server` names, `share` on it.
    pub fn smb_mounted(&mut self, server: String, share: String) {
        self.state.smb_status = SmbStatus::Mounted { server, share };
        self.refresh();
    }

    /// Mounting the SMB share failed: why.
    pub fn smb_failed(&mut self, why: String, now: u64) {
        self.state.smb_status = SmbStatus::Failed(why);
        self.refresh();
        let text = self.state.lang.pick(texts::smb::FAILED);
        self.say(text, now);
    }

    /// Unmounting the SMB share has begun.
    pub fn smb_unmounting(&mut self) {
        self.state.smb_status = SmbStatus::Unmounting;
        self.refresh();
    }

    /// The SMB share is no longer mounted: places that pointed at it fall
    /// back to internal storage, and a backup page of a backup on it goes.
    pub fn smb_unmounted(&mut self) -> Vec<Effect> {
        self.state.smb_status = SmbStatus::Off;
        self.state.smb_folder = Folder::new("");
        if self.state.backup_to == Place::Smb {
            self.state.backup_to = Place::Storage;
        }
        if self.state.partition_export_to == Place::Smb {
            self.state.partition_export_to = Place::Storage;
        }
        if self.state.partition_import.as_ref().is_some_and(|image| image.place == Place::Smb) {
            self.state.partition_import = None;
        }
        self.state.backups.retain(|entry| entry.place != Place::Smb);
        self.refresh();
        let gone = self.state.restore.as_ref().is_some_and(|(entry, _)| entry.place == Place::Smb);
        match self.screen() {
            Screen::RestoreBackup | Screen::BackupName if gone => {
                self.state.restore = None;
                self.state.naming = None;
                self.state.asking_delete = false;
                self.state.confirm = 0.0;
                self.leave(true);
                while matches!(self.screen(), Screen::RestoreBackup | Screen::BackupName) {
                    self.stack.pop();
                }
                self.settle_page();
                return vec![self.find_backups()];
            }
            Screen::Restore => return vec![self.find_backups()],
            _ => {}
        }
        Vec::new()
    }

    /// Whether work under way is using SMB, which unmounting would cut off.
    pub(super) fn smb_in_use(&self) -> bool {
        self.state.backup_job.as_ref().is_some_and(|job| job.outcome.is_none())
            || self.state.partition_job.as_ref().is_some_and(|job| job.outcome.is_none())
            || self.state.module_job.as_ref().is_some_and(|job| job.stage.running())
            || !matches!(self.state.install, Install::Idle | Install::Finished { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;
    use skyward_net::wlan::Link;

    /// The SMB page with its fields filled and a WLAN joined.
    fn ready(f: &Fonts, i: &DeviceInfo) -> App {
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.wlan = Some(Wlan {
            power: Power::On,
            networks: Vec::new(),
            joined: Some(Joined {
                ssid: b"Home".to_vec(),
                name: "Home".into(),
                security: Security::Psk,
                stage: Joining::Connected(Link {
                    address: "192.168.1.20".parse().unwrap(),
                    mask: "255.255.255.0".parse().unwrap(),
                    router: Some("192.168.1.1".parse().unwrap()),
                    dns: Vec::new(),
                    signal: -40,
                    frequency: 5180,
                    speed: None,
                    generation: None,
                    mac: "00:11:22:33:44:55".into(),
                    reach: None,
                }),
            }),
        });
        app.state.smb.server = "nas.local".into();
        app.state.smb.share = "backup".into();
        app.state.smb.username = "u".into();
        app.state.smb.password = "p".into();
        app.refresh();
        tap(&mut app, f, i, Action::Open(Screen::Smb));
        app
    }

    #[test]
    fn a_server_share_and_password_are_typed_and_mounted() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Smb)), Vec::<Effect>::new());
        tap(&mut app, &f, &i, Action::SmbEdit(SmbField::Server));
        assert_eq!(app.screen(), Screen::SmbField(SmbField::Server));
        type_text(&mut app, &f, &i, "nas.local");
        assert!(tap(&mut app, &f, &i, Action::Type(Cap::Enter)).is_empty());
        assert_eq!(app.screen(), Screen::Smb);
        tap(&mut app, &f, &i, Action::SmbEdit(SmbField::Share));
        type_text(&mut app, &f, &i, "backup");
        tap(&mut app, &f, &i, Action::Type(Cap::Enter));
        // No WLAN joined yet: the page says so and mounts nothing.
        assert!(tap(&mut app, &f, &i, Action::SmbMount).is_empty());
        assert!(toast(&app).is_some_and(|t| t.contains("WLAN")), "{:?}", app.toast);
        // Joined, the mount starts and the runtime is asked to mount it.
        let mut app = ready(&f, &i);
        let config = SmbConfig { server: "nas.local".into(), share: "backup".into(), username: "u".into(), password: Secret("p".into()) };
        assert_eq!(tap(&mut app, &f, &i, Action::SmbMount), vec![Effect::MountSmb { config: config.clone() }]);
        assert_eq!(app.state.smb_status, SmbStatus::Mounting);
        assert!(!app.state.place_open(Place::Smb), "not a place until mounted");
        app.smb_mounted("nas.local".into(), "backup".into());
        assert!(app.state.place_open(Place::Smb));
        assert_eq!(app.state.smb_mounted(), Some(("nas.local", "backup")));
        // An empty username asks for the guest account the SMB client needs.
        app.state.smb.username.clear();
        assert_eq!(app.state.smb_config().unwrap().username, "guest");
        // The password never shows in an effect's debug form.
        let shown = format!("{:?}", Effect::MountSmb { config: SmbConfig { password: Secret("hunter2".into()), ..config } });
        assert!(!shown.contains("hunter2") && shown.contains("Secret"), "{shown}");
    }

    #[test]
    fn a_mounted_share_is_offered_for_installs_backups_and_partition_images() {
        let (f, i) = (fonts(), info());
        // Install page: choose a package on SMB.
        let mut app = App::new(Screen::Install, W, H, PPD);
        app.smb_mounted("nas.local".into(), "backup".into());
        app.data_waiting(None);
        app.refresh();
        assert!(app.frame(&f, &i).hits.iter().any(|h| h.action == Action::Open(Screen::Choose(Place::Smb))));
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Choose(Place::Smb))), vec![Effect::ReadPlace(Place::Smb, String::new())]);
        app.set_place(Place::Smb, String::new(), Ok(vec![entry("rom.zip", FileKind::File)]), LISTED);
        assert_eq!(tap(&mut app, &f, &i, Action::ChooseEntry(0)), vec![Effect::InstallFile(Place::Smb, "rom.zip".into())]);
        app.install(Event::Finished(Outcome::Refused(Refusal::Unknown)), 0);
        // Backup page: SMB is a destination.
        let mut app = App::new(Screen::Backup, W, H, PPD);
        app.smb_mounted("nas.local".into(), "backup".into());
        app.data_waiting(None);
        app.refresh();
        assert_eq!(tap(&mut app, &f, &i, Action::BackupTo(Place::Smb)), Vec::<Effect>::new());
        let fx = swipe(&mut app, &f, &i, Confirm::Backup);
        assert!(matches!(fx.as_slice(), [Effect::Backup { place: Place::Smb, .. }]), "{fx:?}");
        // Partition page: SMB is a place to export to.
        let mut app = App::new(Screen::Partitions, W, H, PPD);
        app.smb_mounted("nas.local".into(), "backup".into());
        app.set_partitions(Ok(vec![PartitionRow { name: "boot_a".into(), device: "/dev/block/by-name/boot_a".into(), size: Some(64 << 20) }]));
        tap(&mut app, &f, &i, Action::OpenPartition(0));
        tap(&mut app, &f, &i, Action::PartitionExportTo(Place::Smb));
        assert_eq!(
            swipe(&mut app, &f, &i, Confirm::ExportPartition),
            vec![Effect::ExportPartition { name: "boot_a".into(), place: Place::Smb }]
        );
    }

    #[test]
    fn unmounting_waits_for_work_and_puts_places_back_to_internal_storage() {
        let (f, i) = (fonts(), info());
        let mut app = ready(&f, &i);
        app.smb_mounted("nas.local".into(), "backup".into());
        app.state.backup_to = Place::Smb;
        app.backup_started(false, Place::Smb, true);
        app.refresh();
        // Unmounting is refused while the backup runs.
        app.stack = vec![(Screen::Smb, 0.0, Focus::Unset)];
        app.refresh();
        assert!(tap(&mut app, &f, &i, Action::SmbUnmount).is_empty());
        assert!(toast(&app).is_some_and(|t| t.contains("SMB")), "{:?}", app.toast);
        app.toast = None;
        app.backup_ended(BackupEnd::Stopped, 0);
        assert_eq!(tap_at(&mut app, &f, &i, Action::SmbUnmount, 10_000), vec![Effect::UnmountSmb]);
        assert_eq!(app.state.smb_status, SmbStatus::Unmounting);
        app.smb_unmounted();
        assert_eq!(app.state.smb_status, SmbStatus::Off);
        assert_eq!(app.state.backup_to, Place::Storage);
        assert!(!app.state.place_open(Place::Smb));
        // A backup open from SMB leaves its page and is not listed again.
        let mut app = ready(&f, &i);
        app.smb_mounted("nas.local".into(), "backup".into());
        app.set_backups(vec![BackupEntry { place: Place::Smb, name: "20260101-000000".into(), held: Err("x".into()) }]);
        app.state.restore = Some((app.state.backups[0].clone(), [false; 5]));
        app.stack = vec![(Screen::Restore, 0.0, Focus::Unset), (Screen::RestoreBackup, 0.0, Focus::Unset)];
        let fx = app.smb_unmounted();
        assert_eq!(app.screen(), Screen::Restore);
        assert!(matches!(fx.as_slice(), [Effect::FindBackups { .. }]), "{fx:?}");
        assert!(app.state.backups.is_empty());
    }

    #[test]
    fn a_failed_mount_says_why_on_the_page() {
        let (f, i) = (fonts(), info());
        let mut app = ready(&f, &i);
        tap(&mut app, &f, &i, Action::SmbMount);
        app.smb_failed("the server refused the password".into(), 0);
        assert_eq!(app.state.smb_status, SmbStatus::Failed("the server refused the password".into()));
        let frame = app.frame(&f, &i);
        assert!(frame.hits.iter().any(|h| h.action == Action::SmbMount), "mounting can be tried again");
        assert!(frame.hits.iter().all(|h| h.action != Action::SmbUnmount));
    }
}
