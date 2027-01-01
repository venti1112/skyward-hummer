//! LSPosed's modules: the apps it hooks with, as its own database under
//! `/data/adb/lspd` lists them, and telling it to serve each or leave it out.

use crate::module;
use anyhow::{Context, Result, ensure};
use apk_info_axml::{ARSC, AXML};
use rusqlite::{Connection, OpenFlags, params};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zip::ZipArchive;

/// Where LSPosed keeps what is its own, under `/data/adb`.
pub const LSPD: &str = "lspd";
/// Its configuration database, under that folder.
pub const DATABASE: &str = "config/modules_config.db";
/// Where a module of the new Xposed API says what it is, inside its APK.
const PROP: &str = "META-INF/xposed/module.prop";
/// The owner's modules: user 0, whose state the pages show and change.
const OWNER: u32 = 0;

/// An LSPosed module: what its APK says of it, whether LSPosed serves it for
/// the owner, and how many apps it is scoped to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LspModule {
    /// The package name of the module's app, which LSPosed knows it by.
    pub package: String,
    /// The name it goes by: what its `META-INF/xposed/module.prop` or its
    /// app label says, else its package.
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub description: Option<String>,
    /// LSPosed serves it for the owner.
    pub enabled: bool,
    /// How many apps it is scoped to for the owner.
    pub scope: usize,
}

/// What the pages show: whether LSPosed is there, and the modules it knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lsposed {
    /// Its database is there: LSPosed is installed and has run.
    pub installed: bool,
    pub modules: Vec<LspModule>,
}

/// Where the database of the modules LSPosed serves is, under `adb`.
pub fn database(adb: &Path) -> PathBuf {
    adb.join(LSPD).join(DATABASE)
}

/// The modules LSPosed knows, read from its database under `adb`. A phone
/// without LSPosed, or one whose daemon has never run, has none to list.
pub fn read(adb: &Path) -> Result<Lsposed> {
    let at = database(adb);
    if !at.is_file() {
        return Ok(Lsposed::default());
    }
    // Opened read-write even to read: a connection opened read-only leaves
    // the shared-memory and write-ahead files it made behind, and the daemon
    // reads them on a phone whose recovery gave them a label it cannot use.
    let db = Connection::open_with_flags(&at, OpenFlags::SQLITE_OPEN_READ_WRITE).with_context(|| format!("open {}", at.display()))?;
    let _ = db.busy_timeout(Duration::from_secs(3));
    let mut query = db
        .prepare(
            "SELECT m.module_pkg_name, m.apk_path, COALESCE(s.enabled, 0),
                    (SELECT COUNT(*) FROM scope sc WHERE sc.module_pkg_name = m.module_pkg_name AND sc.user_id = ?1)
             FROM modules m
             LEFT JOIN modules_state s ON s.module_pkg_name = m.module_pkg_name AND s.user_id = ?1",
        )
        .context("read the LSPosed modules")?;
    let rows = query
        .query_map(params![OWNER], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, i64>(2)?, row.get::<_, i64>(3)?))
        })
        .context("read the LSPosed modules")?;
    let mut modules = Vec::new();
    for row in rows {
        let (package, apk, enabled, scope) = row.context("read an LSPosed module")?;
        let meta = apk.as_deref().map(Path::new).map(describe).unwrap_or_default();
        modules.push(LspModule {
            name: meta.name.unwrap_or_else(|| package.clone()),
            version: meta.version,
            author: meta.author,
            description: meta.description,
            package,
            enabled: enabled != 0,
            scope: usize::try_from(scope).unwrap_or(0),
        });
    }
    modules.sort_by_cached_key(|m| (m.name.to_lowercase(), m.package.clone()));
    Ok(Lsposed { installed: true, modules })
}

/// Serve the module `package` for every user, or leave it out of their
/// starts: the daemon reads its database as the system starts.
pub fn set_enabled(adb: &Path, package: &str, on: bool) -> Result<()> {
    let at = database(adb);
    let mut db = open_write(&at)?;
    let tx = db.transaction().context("change the LSPosed modules")?;
    let known: bool = tx
        .query_row("SELECT EXISTS(SELECT 1 FROM modules WHERE module_pkg_name = ?1)", params![package], |row| row.get(0))
        .context("look the module up")?;
    ensure!(known, "{package} is not an LSPosed module");
    tx.execute("UPDATE modules_state SET enabled = ?2 WHERE module_pkg_name = ?1", params![package, on])
        .context("tell LSPosed of the module")?;
    tx.execute(
        "INSERT INTO modules_state (module_pkg_name, user_id, enabled, scope_request_blocked) VALUES (?1, ?2, ?3, 0)
         ON CONFLICT(module_pkg_name, user_id) DO UPDATE SET enabled = excluded.enabled",
        params![package, OWNER, on],
    )
    .context("tell LSPosed of the module")?;
    tx.commit().context("tell LSPosed of the module")?;
    Ok(())
}

/// Leave every LSPosed module out of the next start, for a system one keeps
/// from starting; gives how many modules were served before.
pub fn disable_all(adb: &Path) -> Result<usize> {
    let at = database(adb);
    let mut db = open_write(&at)?;
    let tx = db.transaction().context("turn the LSPosed modules off")?;
    let count: i64 = tx
        .query_row("SELECT COUNT(DISTINCT module_pkg_name) FROM modules_state WHERE enabled <> 0", [], |row| row.get(0))
        .context("count the LSPosed modules")?;
    tx.execute("UPDATE modules_state SET enabled = 0 WHERE enabled <> 0", []).context("turn the LSPosed modules off")?;
    tx.commit().context("turn the LSPosed modules off")?;
    Ok(usize::try_from(count).unwrap_or(0))
}

fn open_write(at: &Path) -> Result<Connection> {
    ensure!(at.is_file(), "LSPosed's database is not at {}", at.display());
    let db = Connection::open_with_flags(at, OpenFlags::SQLITE_OPEN_READ_WRITE).with_context(|| format!("open {}", at.display()))?;
    let _ = db.busy_timeout(Duration::from_secs(3));
    Ok(db)
}

/// What an APK says of a module, in its own `module.prop` where it has one
/// and otherwise as the app it is.
#[derive(Default)]
struct Meta {
    name: Option<String>,
    version: Option<String>,
    author: Option<String>,
    description: Option<String>,
}

fn describe(apk: &Path) -> Meta {
    let props = prop_in_apk(apk);
    let get = |key: &str| props.get(key).map(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_string);
    let mut meta = Meta {
        name: get("name"),
        version: get("version"),
        author: get("author"),
        description: get("description"),
    };
    if meta.name.is_some() && meta.version.is_some() && meta.description.is_some() {
        return meta;
    }
    let (label, version, description) = apk_details(apk);
    if meta.name.is_none() {
        meta.name = label;
    }
    if meta.version.is_none() {
        meta.version = version;
    }
    if meta.description.is_none() {
        meta.description = description;
    }
    meta
}

/// What the module's own `module.prop` in its APK says of it; none where the
/// APK cannot be read or brings no such file.
fn prop_in_apk(apk: &Path) -> BTreeMap<String, String> {
    let Ok(file) = File::open(apk) else { return BTreeMap::new() };
    let Ok(mut archive) = ZipArchive::new(file) else { return BTreeMap::new() };
    let Some(bytes) = read_entry(&mut archive, PROP, 64 * 1024) else { return BTreeMap::new() };
    let text = String::from_utf8_lossy(&bytes);
    module::fields(&text)
}

/// What the app of an APK says of itself: its label, its version name, and
/// the description an Xposed module of old gives in its manifest.
fn apk_details(apk: &Path) -> (Option<String>, Option<String>, Option<String>) {
    let Ok(file) = File::open(apk) else { return (None, None, None) };
    let Ok(mut archive) = ZipArchive::new(file) else { return (None, None, None) };
    let Some(manifest) = read_entry(&mut archive, "AndroidManifest.xml", 8 * 1024 * 1024) else {
        return (None, None, None);
    };
    let arsc = read_entry(&mut archive, "resources.arsc", 32 * 1024 * 1024).and_then(|bytes| {
        let mut slice = bytes.as_slice();
        ARSC::new(&mut slice).ok()
    });
    let mut slice = manifest.as_slice();
    let Ok(axml) = AXML::new(&mut slice, arsc.as_ref()) else { return (None, None, None) };
    let label = axml.get_attribute_value("application", "label", arsc.as_ref());
    let version = axml.get_attribute_value("manifest", "versionName", arsc.as_ref());
    let description = meta_description(&axml, arsc.as_ref());
    (label, version, description)
}

/// The description an Xposed module of old keeps in a `meta-data` of its
/// manifest, under `xposeddescription`.
fn meta_description(axml: &AXML, arsc: Option<&ARSC>) -> Option<String> {
    let value = axml
        .root
        .descendants()
        .find(|el| el.name() == "meta-data" && el.attr("name") == Some("xposeddescription"))
        .and_then(|el| el.attr("value"))?;
    match value.strip_prefix('@') {
        Some(name) => arsc?.get_resource_value_by_name(name),
        None => Some(value.to_string()),
    }
}

fn read_entry(archive: &mut ZipArchive<File>, name: &str, limit: u64) -> Option<Vec<u8>> {
    let entry = archive.by_name(name).ok()?;
    if entry.size() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    entry.take(limit).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    /// A phone whose LSPosed database holds the modules named, each with its
    /// APK path, served or left out for user 0, and scoped to the apps given.
    fn phone(modules: &[(&str, &str, bool, usize)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("adb/lspd/config");
        fs::create_dir_all(&config).unwrap();
        let db = Connection::open(config.join("modules_config.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE modules (module_pkg_name text PRIMARY KEY NOT NULL, apk_path text);
             CREATE TABLE modules_state(module_pkg_name text NOT NULL, user_id integer NOT NULL, enabled BOOLEAN DEFAULT 0, scope_request_blocked BOOLEAN DEFAULT 0, PRIMARY KEY (module_pkg_name, user_id));
             CREATE TABLE scope (module_pkg_name text NOT NULL, app_pkg_name text NOT NULL, user_id integer NOT NULL, PRIMARY KEY (module_pkg_name, app_pkg_name, user_id));",
        )
        .unwrap();
        for (package, apk, enabled, scope) in modules {
            db.execute("INSERT INTO modules VALUES (?1, ?2)", params![package, apk]).unwrap();
            if *enabled || *scope > 0 {
                db.execute("INSERT INTO modules_state VALUES (?1, 0, ?2, 0)", params![package, enabled]).unwrap();
            }
            for k in 0..*scope {
                db.execute("INSERT INTO scope VALUES (?1, ?2, 0)", params![package, format!("app{k}")]).unwrap();
            }
        }
        dir
    }

    /// An APK holding `META-INF/xposed/module.prop` as given.
    fn apk(path: &Path, prop: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut w = zip::ZipWriter::new(File::create(path).unwrap());
        w.start_file(PROP, SimpleFileOptions::default()).unwrap();
        w.write_all(prop.as_bytes()).unwrap();
        w.finish().unwrap();
    }

    #[test]
    fn a_phone_without_lspd_has_none_to_show() {
        let dir = tempfile::tempdir().unwrap();
        let found = read(&dir.path().join("adb")).unwrap();
        assert!(!found.installed);
        assert!(found.modules.is_empty());
    }

    #[test]
    fn the_modules_are_what_the_database_and_their_apks_say_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let apks = dir.path().join("apks");
        let one = apks.join("one.apk");
        let two = apks.join("two.apk");
        apk(&one, "id=com.example.one\nname=Example One\nversion=1.2\nauthor=Someone\ndescription=Does one thing.\n");
        apk(&two, "id=com.example.two\nname=Example Two\nversion=2.0\n");
        let phone = phone(&[
            ("com.example.one", one.to_str().unwrap(), true, 3),
            ("com.example.two", two.to_str().unwrap(), false, 0),
            ("com.example.gone", "/nowhere/missing.apk", false, 1),
        ]);
        let found = read(&phone.path().join("adb")).unwrap();
        assert!(found.installed);
        let names: Vec<&str> = found.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["com.example.gone", "Example One", "Example Two"], "by name, with a package where no APK says one");
        let gone = &found.modules[0];
        assert_eq!((gone.enabled, gone.scope), (false, 1));
        let one = &found.modules[1];
        assert_eq!((one.package.as_str(), one.version.as_deref(), one.author.as_deref()), ("com.example.one", Some("1.2"), Some("Someone")));
        assert_eq!(one.description.as_deref(), Some("Does one thing."));
        assert_eq!((one.enabled, one.scope), (true, 3));
        let two = &found.modules[2];
        assert_eq!((two.enabled, two.scope), (false, 0), "a module the daemon has never been told of is left out");
        assert_eq!(two.author, None);
    }

    #[test]
    fn a_module_is_served_or_left_out_for_every_user_and_a_module_never_known_is_refused() {
        let phone = phone(&[("com.example.one", "/nowhere.apk", false, 0)]);
        let adb = phone.path().join("adb");
        set_enabled(&adb, "com.example.one", true).unwrap();
        let found = read(&adb).unwrap();
        assert!(found.modules[0].enabled);
        set_enabled(&adb, "com.example.one", false).unwrap();
        assert!(!read(&adb).unwrap().modules[0].enabled);
        assert!(set_enabled(&adb, "com.example.other", true).is_err(), "a package the database does not know is no module");
        assert!(!database(&adb).with_extension("db-wal").exists(), "the write leaves no side file behind");
    }

    #[test]
    fn turning_every_module_off_leaves_them_all_out_and_gives_how_many_were_served() {
        let phone = phone(&[
            ("com.example.one", "/nowhere.apk", true, 2),
            ("com.example.two", "/nowhere.apk", true, 0),
            ("com.example.three", "/nowhere.apk", false, 0),
        ]);
        let adb = phone.path().join("adb");
        assert_eq!(disable_all(&adb).unwrap(), 2);
        let found = read(&adb).unwrap();
        assert!(found.modules.iter().all(|m| !m.enabled));
        assert_eq!(disable_all(&adb).unwrap(), 0, "told again, nothing is left to turn off");
    }

    #[test]
    fn a_database_that_cannot_be_read_is_told_why() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("adb/lspd/config");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("modules_config.db"), b"not a database").unwrap();
        assert!(read(&dir.path().join("adb")).is_err());
    }
}
