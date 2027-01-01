//! The LSPosed page: the modules LSPosed serves, each with the switch that
//! serves it or leaves it out of the next start.

use super::*;

impl App {
    /// The modules LSPosed knows, as the runtime read them, or why it could
    /// not.
    pub fn set_lsposed(&mut self, store: Result<Lsposed, String>) {
        self.state.lsposed = Some(store);
        self.refresh();
    }

    /// What was to be done to an LSPosed module was not done: why.
    pub fn lsposed_failed(&mut self, why: &str, now: u64) {
        self.refresh();
        self.say(why, now);
    }
}

impl State {
    /// Whether LSPosed's modules are within reach: the data partition is
    /// open and so are the owner's own files, as for the root modules.
    pub fn lsposed_reachable(&self) -> bool {
        self.modules_reachable()
    }

    /// The LSPosed modules the page lists, as last read.
    pub fn lsposed_list(&self) -> Option<&[LspModule]> {
        Some(self.lsposed.as_ref()?.as_ref().ok()?.modules.as_slice())
    }

    /// The LSPosed module at `at` in that list.
    pub fn lsposed_at(&self, at: usize) -> Option<&LspModule> {
        self.lsposed_list()?.get(at)
    }
}

impl App {
    /// The LSPosed module at `at`, to change as the runtime is told to
    /// change it: the switch moves at once, and the read that follows says
    /// how it stands.
    pub(super) fn lsposed_mut(&mut self, at: usize) -> Option<&mut LspModule> {
        self.state.lsposed.as_mut()?.as_mut().ok()?.modules.get_mut(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    fn module(package: &str, name: &str, version: Option<&str>, enabled: bool, scope: usize) -> LspModule {
        LspModule {
            package: package.into(),
            name: name.into(),
            version: version.map(str::to_string),
            author: Some("someone".into()),
            description: Some("Does one thing.".into()),
            enabled,
            scope,
        }
    }

    fn store() -> Lsposed {
        Lsposed {
            installed: true,
            modules: vec![module("com.example.one", "Example One", Some("1.2"), true, 3), module("com.example.two", "Example Two", None, false, 0)],
        }
    }

    /// The LSPosed page, the data partition open and the modules read.
    fn page(f: &Fonts, i: &DeviceInfo) -> App {
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.data = Data::Open;
        app.refresh();
        tap(&mut app, f, i, Action::Open(Screen::Lsposed));
        app.set_lsposed(Ok(store()));
        app
    }

    #[test]
    fn the_advanced_page_opens_lsposed_and_asks_for_its_modules() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.data = Data::Open;
        app.refresh();
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Lsposed)), vec![Effect::ReadLsposed]);
        assert_eq!(app.screen(), Screen::Lsposed);
        app.set_lsposed(Ok(store()));
        assert_eq!(tap(&mut app, &f, &i, Action::LsposedServed(1)), vec![Effect::SetLsposedServed { package: "com.example.two".into(), served: true }]);
        assert_eq!(app.screen(), Screen::Lsposed, "the switch stays on the page");
    }

    #[test]
    fn lsposed_asks_for_the_data_partition_first_and_opens_once_it_has() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Lsposed)), vec![Effect::OpenData]);
        assert_eq!(app.screen(), Screen::Decrypt);
        assert_eq!(app.state.decrypt_after, Some(Screen::Lsposed));
        app.data_waiting(None);
        assert_eq!(app.screen(), Screen::Lsposed);
        assert_eq!(app.arrive(), vec![Effect::ReadLsposed]);
    }

    #[test]
    fn a_module_is_served_or_left_out_at_once_and_the_runtime_is_told() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        assert_eq!(tap(&mut app, &f, &i, Action::LsposedServed(0)), vec![Effect::SetLsposedServed { package: "com.example.one".into(), served: false }]);
        app.set_lsposed(Ok(Lsposed {
            installed: true,
            modules: vec![module("com.example.one", "Example One", Some("1.2"), false, 3), module("com.example.two", "Example Two", None, false, 0)],
        }));
        assert!(!app.state.lsposed_at(0).expect("the module").enabled, "left out, which the read says too");
        assert_eq!(tap(&mut app, &f, &i, Action::LsposedServed(0)), vec![Effect::SetLsposedServed { package: "com.example.one".into(), served: true }]);
    }

    #[test]
    fn every_lsposed_module_is_left_out_at_once_once_the_swipe_says_so() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        assert_eq!(swipe(&mut app, &f, &i, Confirm::DisableLsposed), vec![Effect::DisableLsposed]);
        assert!(app.state.lsposed_list().expect("the modules").iter().all(|m| !m.enabled), "the switches move at once");
    }

    #[test]
    fn a_page_of_many_lsposed_modules_is_drawn_to_its_end() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        let many: Vec<LspModule> = (0..40)
            .map(|k| module(&format!("com.example.mod{k:02}"), &format!("Module {k:02}"), Some("1.0"), k % 3 == 0, k))
            .collect();
        app.set_lsposed(Ok(Lsposed { installed: true, modules: many }));
        let screen = app.theme().m.h;
        let fr = app.frame(&f, &i);
        assert!(fr.canvas.h > screen * 3, "40 modules take more than three screens of {screen}");
        let ends: Vec<f32> = fr.hits.iter().map(|h| h.rect.y + h.rect.h).collect();
        assert!(ends.iter().all(|&end| end <= fr.canvas.h as f32), "all of it is on the page: {ends:?} of {}", fr.canvas.h);
        let actions: Vec<Action> = fr.hits.iter().map(|h| h.action).collect();
        assert!(actions.contains(&Action::LsposedServed(39)), "the last module's card is there");
        assert_eq!(actions.last(), Some(&Action::Confirm(Confirm::DisableLsposed)), "and the swipe under them all");
    }

    #[test]
    fn a_phone_without_lsposed_says_so_and_offers_nothing_to_turn_off() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Advanced, W, H, PPD);
        app.state.data = Data::Open;
        app.refresh();
        tap(&mut app, &f, &i, Action::Open(Screen::Lsposed));
        app.set_lsposed(Ok(Lsposed::default()));
        let fr = app.frame(&f, &i);
        assert!(!fr.hits.iter().any(|h| matches!(h.action, Action::Confirm(Confirm::DisableLsposed))));
    }

    #[test]
    fn what_went_wrong_is_said_over_the_page() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        app.lsposed_failed("open /data/adb/lspd/config/modules_config.db: Permission denied", 1000);
        assert_eq!(toast(&app), Some("open /data/adb/lspd/config/modules_config.db: Permission denied"));
    }
}
