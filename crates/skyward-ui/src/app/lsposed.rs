//! The LSPosed page: the modules LSPosed serves, each with the switch that
//! serves it or leaves it out of the next start.

use super::*;

/// The LSPosed module whose scope is being managed, and how reading the
/// apps and its scope stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LsposedScope {
    /// The package name of the module, which LSPosed knows it by.
    pub module: String,
    /// The name the module goes by.
    pub name: String,
    /// What is typed to find an app to add.
    pub query: Line,
    /// The packages the module is scoped to for the owner, as last read.
    pub scoped: BTreeSet<String>,
    /// The apps its APK asks to be scoped to, where it asks for any.
    pub recommended: BTreeSet<String>,
    /// Its scope is fixed to those apps: no other app can be chosen.
    pub static_scope: bool,
    /// The installed apps and the scope are being read.
    pub loading: bool,
    /// Why they could not be read, where they could not.
    pub failed: Option<String>,
}

/// The name an installed app shows: the system framework's, which has no
/// package of its own, or what its APK calls itself.
pub fn lsposed_app_name(l: Lang, app: &InstalledApp) -> String {
    match app.package.as_str() {
        "system" => l.pick(texts::lsposed::SYSTEM_FRAMEWORK).to_string(),
        _ => app.name.clone(),
    }
}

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

    /// The apps installed on the phone and the scope of the module `module`,
    /// as the runtime read them. A read for a module whose page has gone
    /// keeps the apps, and leaves the page open for another alone.
    pub fn lsposed_scope_read(&mut self, module: &str, apps: Vec<InstalledApp>, scoped: BTreeSet<String>) {
        self.state.lsposed_apps = Some(apps);
        if let Some(scope) = &mut self.state.lsposed_scope
            && scope.module == module
        {
            let count = scoped.len();
            scope.scoped = scoped;
            scope.loading = false;
            scope.failed = None;
            let module = scope.module.clone();
            if let Some(Ok(store)) = self.state.lsposed.as_mut()
                && let Some(module) = store.modules.iter_mut().find(|m| m.package == module)
            {
                module.scope = count;
            }
        }
        self.refresh();
    }

    /// The installed apps or the scope of the module `module` could not be
    /// read: why.
    pub fn lsposed_scope_failed(&mut self, module: &str, why: &str) {
        if let Some(scope) = &mut self.state.lsposed_scope
            && scope.module == module
        {
            scope.loading = false;
            scope.failed = Some(why.to_string());
        }
        self.refresh();
    }

    /// Scoping an app did not go through: the switch goes back, and why is
    /// said over the page.
    pub fn lsposed_scope_denied(&mut self, app: &str, scoped: bool, why: &str, now: u64) {
        self.lsposed_scope_put_back(&[app.to_string()], scoped);
        self.refresh();
        self.say(why, now);
    }

    /// Scoping the apps a module asks for did not go through: the switches
    /// go back, and why is said over the page.
    pub fn lsposed_scope_bulk_denied(&mut self, apps: &[String], scoped: bool, why: &str, now: u64) {
        self.lsposed_scope_put_back(apps, scoped);
        self.refresh();
        self.say(why, now);
    }

    /// Put the apps `apps` back as they stood before scoping them, or
    /// taking them out of the scope, did not go through.
    fn lsposed_scope_put_back(&mut self, apps: &[String], scoped: bool) {
        if let Some(scope) = &mut self.state.lsposed_scope {
            for app in apps {
                if scoped {
                    scope.scoped.remove(app);
                } else {
                    scope.scoped.insert(app.clone());
                }
            }
            let count = scope.scoped.len();
            let module = scope.module.clone();
            if let Some(Ok(store)) = self.state.lsposed.as_mut()
                && let Some(module) = store.modules.iter_mut().find(|m| m.package == module)
            {
                module.scope = count;
            }
        }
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

    /// The apps matching what is typed on the page that adds one to a
    /// scope, by their place in the installed list: their name or package
    /// holds it.
    pub fn lsposed_matches(&self) -> Vec<usize> {
        let Some(scope) = &self.lsposed_scope else { return Vec::new() };
        let query = scope.query.as_str().trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let Some(apps) = &self.lsposed_apps else { return Vec::new() };
        apps.iter()
            .enumerate()
            .filter(|(_, app)| {
                (!scope.static_scope || scope.recommended.contains(&app.package))
                    && (lsposed_app_name(self.lang, app).to_lowercase().contains(&query) || app.package.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// The apps the module whose scope page is open asks for that are
    /// installed and not in its scope yet, by their place in the installed
    /// list.
    pub fn lsposed_recommended_missing(&self) -> Vec<usize> {
        let Some(scope) = &self.lsposed_scope else { return Vec::new() };
        let Some(apps) = &self.lsposed_apps else { return Vec::new() };
        apps.iter()
            .enumerate()
            .filter(|(_, app)| scope.recommended.contains(&app.package) && !scope.scoped.contains(&app.package))
            .map(|(i, _)| i)
            .collect()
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
            recommended: Vec::new(),
            static_scope: false,
        }
    }

    fn store() -> Lsposed {
        Lsposed {
            installed: true,
            modules: vec![module("com.example.one", "Example One", Some("1.2"), true, 3), module("com.example.two", "Example Two", None, false, 0)],
        }
    }

    fn apps() -> Vec<InstalledApp> {
        vec![
            InstalledApp { package: "com.example.app".into(), name: "Example App".into() },
            InstalledApp { package: "system".into(), name: "System Framework".into() },
            InstalledApp { package: "com.android.systemui".into(), name: "System UI".into() },
        ]
    }

    /// The scope page of the first module, its apps read and scoped to two
    /// of them.
    fn scoping(f: &Fonts, i: &DeviceInfo) -> App {
        let mut app = page(f, i);
        tap(&mut app, f, i, Action::LsposedScope(0));
        app.lsposed_scope_read("com.example.one", apps(), BTreeSet::from(["com.example.app".into(), "system".into()]));
        app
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

    #[test]
    fn the_scope_page_opens_for_a_module_and_reads_its_apps() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        assert_eq!(
            tap(&mut app, &f, &i, Action::LsposedScope(0)),
            vec![Effect::ReadLsposedScope { module: "com.example.one".into() }]
        );
        assert_eq!(app.screen(), Screen::LsposedScope);
        assert!(app.state.lsposed_scope.as_ref().expect("the page shows one").loading);
        app.lsposed_scope_read("com.example.one", apps(), BTreeSet::from(["com.example.app".into(), "system".into()]));
        let scope = app.state.lsposed_scope.as_ref().expect("the page shows one");
        assert!(!scope.loading);
        assert_eq!(scope.scoped.len(), 2);
        assert_eq!(app.state.lsposed_at(0).expect("the module").scope, 2, "the card counts the apps it is scoped to");
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(hits.contains(&Action::LsposedApp(0)) && hits.contains(&Action::LsposedApp(1)), "the apps in scope answer");
        assert!(hits.contains(&Action::LsposedAdd), "and the row that adds one");
    }

    #[test]
    fn scoping_an_app_moves_the_switch_at_once_and_tells_the_runtime() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::LsposedScope(0));
        app.lsposed_scope_read("com.example.one", apps(), BTreeSet::from(["com.example.app".into()]));
        assert_eq!(
            tap(&mut app, &f, &i, Action::LsposedApp(0)),
            vec![Effect::SetLsposedScoped { module: "com.example.one".into(), app: "com.example.app".into(), scoped: false }]
        );
        assert!(!app.state.lsposed_scope.as_ref().expect("the page shows one").scoped.contains("com.example.app"));
        assert_eq!(app.state.lsposed_at(0).expect("the module").scope, 0);
    }

    #[test]
    fn a_scope_that_could_not_be_told_goes_back_and_says_why() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::LsposedScope(0));
        app.lsposed_scope_read("com.example.one", apps(), BTreeSet::from(["com.example.app".into()]));
        tap(&mut app, &f, &i, Action::LsposedApp(0));
        app.lsposed_scope_denied("com.example.app", false, "database is locked", 1000);
        assert!(app.state.lsposed_scope.as_ref().expect("the page shows one").scoped.contains("com.example.app"));
        assert_eq!(app.state.lsposed_at(0).expect("the module").scope, 1);
        assert_eq!(toast(&app), Some("database is locked"));
    }

    #[test]
    fn the_add_page_finds_apps_by_name_or_package_and_toggles_them() {
        let (f, i) = (fonts(), info());
        let mut app = scoping(&f, &i);
        assert!(tap(&mut app, &f, &i, Action::LsposedAdd).is_empty());
        assert_eq!(app.screen(), Screen::LsposedAdd);
        type_text(&mut app, &f, &i, "ui");
        assert_eq!(app.state.lsposed_matches(), [2], "System UI by its name");
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(hits.contains(&Action::LsposedApp(2)));
        assert_eq!(
            tap(&mut app, &f, &i, Action::LsposedApp(2)),
            vec![Effect::SetLsposedScoped { module: "com.example.one".into(), app: "com.android.systemui".into(), scoped: true }]
        );
        tap(&mut app, &f, &i, Action::ClearLsposedQuery);
        assert_eq!(app.state.lsposed_scope.as_ref().expect("the page shows one").query.as_str(), "");
        type_text(&mut app, &f, &i, "example");
        assert_eq!(app.state.lsposed_matches(), [0], "Example App by its package too");
        assert_eq!(
            tap(&mut app, &f, &i, Action::Type(Cap::Enter)),
            vec![Effect::SetLsposedScoped { module: "com.example.one".into(), app: "com.example.app".into(), scoped: false }],
            "return takes the first app found"
        );
    }

    #[test]
    fn leaving_the_scope_page_puts_down_the_module_it_managed() {
        let (f, i) = (fonts(), info());
        let mut app = scoping(&f, &i);
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::Lsposed);
        assert!(app.state.lsposed_scope.is_none());
        assert!(app.state.lsposed_apps.is_some(), "the apps read stay for the next module");
    }

    #[test]
    fn a_scope_that_cannot_be_read_says_why() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::LsposedScope(0));
        app.lsposed_scope_failed("com.example.one", "read /data/system/packages.xml: Permission denied");
        let scope = app.state.lsposed_scope.as_ref().expect("the page shows one");
        assert!(!scope.loading);
        assert_eq!(scope.failed.as_deref(), Some("read /data/system/packages.xml: Permission denied"));
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::LsposedAdd), "nothing to add until the apps are read");
    }

    #[test]
    fn the_apps_a_module_asks_for_are_listed_even_when_left_out_and_can_all_be_taken_at_once() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        app.set_lsposed(Ok(Lsposed {
            installed: true,
            modules: vec![LspModule {
                recommended: vec!["com.example.app".into(), "system".into(), "com.android.systemui".into()],
                ..module("com.example.one", "Example One", Some("1.2"), true, 1)
            }],
        }));
        tap(&mut app, &f, &i, Action::LsposedScope(0));
        app.lsposed_scope_read("com.example.one", apps(), BTreeSet::from(["com.example.app".into()]));
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(hits.contains(&Action::LsposedApp(0)), "the app in scope");
        assert!(hits.contains(&Action::LsposedApp(1)), "the system framework it asks for, though left out");
        assert!(hits.contains(&Action::LsposedApp(2)), "and the other app it asks for");
        assert!(hits.contains(&Action::LsposedUseRecommended), "and the row that takes all it asks for");
        assert_eq!(
            tap(&mut app, &f, &i, Action::LsposedUseRecommended),
            vec![Effect::SetLsposedScopedMany {
                module: "com.example.one".into(),
                apps: vec!["system".into(), "com.android.systemui".into()],
                scoped: true,
            }]
        );
        let scope = app.state.lsposed_scope.as_ref().expect("the page shows one");
        assert_eq!(scope.scoped.len(), 3);
        assert_eq!(app.state.lsposed_at(0).expect("the module").scope, 3);
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::LsposedUseRecommended), "nothing left to take");
    }

    #[test]
    fn a_fixed_scope_lists_only_what_the_module_asks_for_and_offers_no_other_app() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        app.set_lsposed(Ok(Lsposed {
            installed: true,
            modules: vec![LspModule {
                recommended: vec!["system".into(), "com.android.systemui".into()],
                static_scope: true,
                ..module("com.example.one", "Example One", Some("1.2"), true, 0)
            }],
        }));
        tap(&mut app, &f, &i, Action::LsposedScope(0));
        app.lsposed_scope_read("com.example.one", apps(), BTreeSet::new());
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(hits.contains(&Action::LsposedApp(1)) && hits.contains(&Action::LsposedApp(2)), "what the module asks for");
        assert!(!hits.contains(&Action::LsposedApp(0)), "not an app outside its fixed scope");
        assert!(!hits.contains(&Action::LsposedAdd), "and no page to add one");
        assert!(hits.contains(&Action::LsposedUseRecommended), "the fixed scope can still be taken at once");
    }

    /// Many installed apps named App 000, App 001, …
    fn many_apps(n: usize) -> Vec<InstalledApp> {
        (0..n).map(|k| InstalledApp { package: format!("com.example.app{k:03}"), name: format!("App {k:03}") }).collect()
    }

    #[test]
    fn a_scope_of_many_apps_is_drawn_to_its_end() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        let apps = many_apps(160);
        let recommended = apps.iter().map(|a| a.package.clone()).collect();
        app.set_lsposed(Ok(Lsposed {
            installed: true,
            modules: vec![LspModule { recommended, ..module("com.example.one", "Example One", Some("1.2"), true, 0) }],
        }));
        tap(&mut app, &f, &i, Action::LsposedScope(0));
        app.lsposed_scope_read("com.example.one", apps, BTreeSet::new());
        let screen = app.theme().m.h;
        let fr = app.frame(&f, &i);
        assert!(fr.canvas.h > screen * 3, "160 apps take more than three screens of {screen}");
        let ends: Vec<f32> = fr.hits.iter().map(|h| h.rect.y + h.rect.h).collect();
        assert!(ends.iter().all(|&end| end <= fr.canvas.h as f32), "all of it is on the page: {ends:?} of {}", fr.canvas.h);
        let actions: Vec<Action> = fr.hits.iter().map(|h| h.action).collect();
        assert!(actions.contains(&Action::LsposedApp(159)), "the last app's row is there");
        assert!(actions.contains(&Action::LsposedUseRecommended), "and the swipe to take them all");
    }

    #[test]
    fn the_add_page_lists_every_match_and_scrolls_above_the_keyboard() {
        let (f, i) = (fonts(), info());
        let mut app = page(&f, &i);
        tap(&mut app, &f, &i, Action::LsposedScope(0));
        app.lsposed_scope_read("com.example.one", many_apps(160), BTreeSet::new());
        tap(&mut app, &f, &i, Action::LsposedAdd);
        type_text(&mut app, &f, &i, "app");
        let screen = app.theme().m.h;
        let fr = app.frame(&f, &i);
        assert!(fr.canvas.h > screen, "the matches are as tall as they are, not one screen");
        assert!(fr.dock.is_some(), "the keyboard is held at the bottom while the list scrolls");
        assert!(fr.hits.iter().any(|h| h.action == Action::LsposedApp(159)), "the last match is there to scroll to");
        assert!(app.max_scroll() > 0.0, "the page scrolls");
    }
}
