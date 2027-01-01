//! LSPosed's modules: the apps it hooks with, as its own database under
//! `/data/adb/lspd` lists them, and telling it to serve each or leave it out.

use crate::module;
use anyhow::{Context, Result, ensure};
use apk_info_axml::{ARSC, AXML};
use rusqlite::{Connection, OpenFlags, params};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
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
/// Where such a module lists the apps it asks to be scoped to.
const SCOPE_LIST: &str = "META-INF/xposed/scope.list";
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
    /// The apps its APK asks to be scoped to, where it asks for any.
    pub recommended: Vec<String>,
    /// Its scope is fixed to those apps: no other app can be chosen.
    pub static_scope: bool,
}

/// What the pages show: whether LSPosed is there, and the modules it knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lsposed {
    /// Its database is there: LSPosed is installed and has run.
    pub installed: bool,
    pub modules: Vec<LspModule>,
}

/// An app installed on the phone, and the name it goes by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledApp {
    pub package: String,
    pub name: String,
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
    // A module whose app is gone is one LSPosed was never told of: its
    // database keeps the row, and the pages leave it out. Where the
    // packages file cannot be read, the APK path has to say it is there.
    let installed = installed_map(adb);
    let mut modules = Vec::new();
    for row in rows {
        let (package, apk, enabled, scope) = row.context("read an LSPosed module")?;
        let apk = match &installed {
            Some(map) => match map.get(&package) {
                None => continue,
                Some(path) if path.as_os_str().is_empty() => apk.map(PathBuf::from),
                Some(path) => Some(path.clone()),
            },
            None => match apk.as_deref().map(Path::new) {
                Some(path) if path.is_file() => Some(path.to_path_buf()),
                _ => continue,
            },
        };
        let meta = apk.as_deref().map(describe).unwrap_or_default();
        modules.push(LspModule {
            name: meta.name.unwrap_or_else(|| package.clone()),
            version: meta.version,
            author: meta.author,
            description: meta.description,
            package,
            enabled: enabled != 0,
            scope: usize::try_from(scope).unwrap_or(0),
            recommended: meta.recommended,
            static_scope: meta.static_scope,
        });
    }
    modules.sort_by_cached_key(|m| (m.name.to_lowercase(), m.package.clone()));
    Ok(Lsposed { installed: true, modules })
}

/// The apps installed on the phone under the data partition at `adb`: those
/// `/data/system/packages.xml` lists, with the name each APK gives itself
/// where it can be read, and the system framework that has no package of its
/// own for a module to scope.
pub fn installed_apps(adb: &Path) -> Result<Vec<InstalledApp>> {
    let packages = packages(adb)?;
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for (package, apk) in packages {
        let name = (!apk.as_os_str().is_empty()).then(|| apk_details(&apk).label).flatten();
        found.insert(package.clone(), name.unwrap_or(package));
    }
    found.insert("system".into(), "System Framework".into());
    let mut apps: Vec<InstalledApp> = found.into_iter().map(|(package, name)| InstalledApp { package, name }).collect();
    apps.sort_by_cached_key(|a| (a.name.to_lowercase(), a.package.clone()));
    Ok(apps)
}

/// The packages the module `module` is scoped to for the owner.
pub fn scope_of(adb: &Path, module: &str) -> Result<BTreeSet<String>> {
    let at = database(adb);
    ensure!(at.is_file(), "LSPosed's database is not at {}", at.display());
    let db = Connection::open_with_flags(&at, OpenFlags::SQLITE_OPEN_READ_WRITE).with_context(|| format!("open {}", at.display()))?;
    let _ = db.busy_timeout(Duration::from_secs(3));
    let mut query =
        db.prepare("SELECT app_pkg_name FROM scope WHERE module_pkg_name = ?1 AND user_id = ?2").context("read the module's scope")?;
    let rows = query.query_map(params![module, OWNER], |row| row.get::<_, String>(0)).context("read the module's scope")?;
    let mut scoped = BTreeSet::new();
    for row in rows {
        scoped.insert(row.context("read the module's scope")?);
    }
    Ok(scoped)
}

/// Scope the module `module` to the app `app` for the owner, or take the
/// app out of its scope.
pub fn set_scoped(adb: &Path, module: &str, app: &str, scoped: bool) -> Result<()> {
    ensure!(!app.is_empty(), "an app is needed");
    set_scoped_many(adb, module, &[app.to_string()], scoped)
}

/// Scope the module `module` to the apps `apps` for the owner, or take them
/// out of its scope, in one go.
pub fn set_scoped_many(adb: &Path, module: &str, apps: &[String], scoped: bool) -> Result<()> {
    ensure!(!module.is_empty(), "a module is needed");
    let at = database(adb);
    let mut db = open_write(&at)?;
    let tx = db.transaction().context("change the module's scope")?;
    let known: bool = tx
        .query_row("SELECT EXISTS(SELECT 1 FROM modules WHERE module_pkg_name = ?1)", params![module], |row| row.get(0))
        .context("look the module up")?;
    ensure!(known, "{module} is not an LSPosed module");
    for app in apps {
        ensure!(!app.is_empty(), "an app is needed");
        if scoped {
            tx.execute("INSERT OR IGNORE INTO scope (module_pkg_name, app_pkg_name, user_id) VALUES (?1, ?2, ?3)", params![module, app, OWNER])
                .context("tell LSPosed of the module's scope")?;
        } else {
            tx.execute(
                "DELETE FROM scope WHERE module_pkg_name = ?1 AND app_pkg_name = ?2 AND user_id = ?3",
                params![module, app, OWNER],
            )
            .context("tell LSPosed of the module's scope")?;
        }
    }
    tx.commit().context("tell LSPosed of the module's scope")?;
    Ok(())
}

/// The packages installed on the phone, each with the APK its code path
/// gives; none where `/data/system/packages.xml` cannot be read.
fn installed_map(adb: &Path) -> Option<BTreeMap<String, PathBuf>> {
    packages(adb).ok()
}

/// The packages `/data/system/packages.xml` under `adb` lists, each with
/// the code path it gives: Android writes the file as binary XML (ABX), and
/// an older system as text XML.
fn packages(adb: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let data = adb.parent().unwrap_or(Path::new("/data"));
    let file = data.join("system/packages.xml");
    let bytes = fs::read(&file).with_context(|| format!("read {}", file.display()))?;
    let listed = if bytes.starts_with(&android_abx::MAGIC) {
        abx_packages(&bytes).with_context(|| format!("read {}", file.display()))?
    } else {
        xml_packages(&String::from_utf8_lossy(&bytes)).with_context(|| format!("read {}", file.display()))?
    };
    Ok(listed
        .into_iter()
        .map(|(package, code)| {
            let apk = code.as_deref().and_then(|code| apk_of(Path::new(code))).unwrap_or_default();
            (package, apk)
        })
        .collect())
}

/// The packages of an ABX packages file, each with its code path.
fn abx_packages(bytes: &[u8]) -> Result<Vec<(String, Option<String>)>> {
    let mut parser = android_abx::AbxParser::new(bytes)?;
    let mut found = Vec::new();
    while let Some(event) = parser.next_event()? {
        let android_abx::Event::StartTag { name, attributes } = event else { continue };
        if name.as_str() != "package" {
            continue;
        }
        let attr = |key: &str| {
            attributes
                .iter()
                .find(|a| a.name.as_str() == key)
                .map(|a| a.as_str().into_owned())
                .filter(|value| !value.is_empty())
        };
        if let Some(package) = attr("name") {
            found.push((package, attr("codePath")));
        }
    }
    Ok(found)
}

/// The packages of a text XML packages file, each with its code path.
fn xml_packages(text: &str) -> Result<Vec<(String, Option<String>)>> {
    let doc = roxmltree::Document::parse(text)?;
    let mut found = Vec::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("package")) {
        let Some(package) = node.attribute("name") else { continue };
        found.push((package.to_string(), node.attribute("codePath").map(str::to_string)));
    }
    Ok(found)
}

/// The APK under the code path of an installed package: the file itself,
/// its `base.apk`, or the framework's resources where it is that. A system
/// partition mounted under `/mnt` in the recovery is looked in as well, as
/// the code paths the phone wrote name it at the root.
fn apk_of(code: &Path) -> Option<PathBuf> {
    apk_at(code).or_else(|| recovery_code_path(code).and_then(|path| apk_at(&path)))
}

fn apk_at(code: &Path) -> Option<PathBuf> {
    if code.is_file() {
        return Some(code.to_path_buf());
    }
    for name in ["base.apk", "framework-res.apk"] {
        let candidate = code.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let mut found: Vec<PathBuf> = fs::read_dir(code)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "apk"))
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Where the recovery keeps the system partition a code path names: system
/// at `/mnt/system/system`, system_ext and product under `/mnt`.
fn recovery_code_path(code: &Path) -> Option<PathBuf> {
    let text = code.to_str()?;
    let (base, rest) = if let Some(rest) = text.strip_prefix("/system/") {
        ("/mnt/system/system", rest)
    } else if let Some(rest) = text.strip_prefix("/system_ext/") {
        ("/mnt/system_ext", rest)
    } else {
        ("/mnt/product", text.strip_prefix("/product/")?)
    };
    Some(Path::new(base).join(rest))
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
    recommended: Vec<String>,
    static_scope: bool,
}

fn describe(apk: &Path) -> Meta {
    let props = prop_in_apk(apk);
    let get = |key: &str| {
        props
            .as_ref()
            .and_then(|props| props.get(key))
            .map(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let recommended = scope_in_apk(apk);
    let mut meta = Meta {
        name: get("name"),
        version: get("version"),
        author: get("author"),
        description: get("description"),
        recommended: recommended.clone(),
        static_scope: get("staticScope").is_some_and(|v| v.eq_ignore_ascii_case("true")),
    };
    if meta.name.is_none() || meta.version.is_none() || meta.description.is_none() || (props.is_none() && meta.recommended.is_empty()) {
        let details = apk_details(apk);
        if meta.name.is_none() {
            meta.name = details.label;
        }
        if meta.version.is_none() {
            meta.version = details.version;
        }
        if meta.description.is_none() {
            meta.description = details.description;
        }
        if props.is_none() && meta.recommended.is_empty() {
            meta.recommended = details.legacy_scope;
        }
    }
    // A module that fixes its scope and names nothing has fixed it at no
    // apps at all: that is a packaging slip, and the scope stays the user's.
    if meta.static_scope && meta.recommended.is_empty() {
        meta.static_scope = false;
    }
    meta
}

/// What the module's own `module.prop` in its APK says of it; none where the
/// APK cannot be read or brings no such file.
fn prop_in_apk(apk: &Path) -> Option<BTreeMap<String, String>> {
    let file = File::open(apk).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let bytes = read_entry(&mut archive, PROP, 64 * 1024)?;
    let text = String::from_utf8_lossy(&bytes);
    Some(module::fields(&text))
}

/// The apps a module of the new API asks to be scoped to, in its
/// `META-INF/xposed/scope.list`.
fn scope_in_apk(apk: &Path) -> Vec<String> {
    let Ok(file) = File::open(apk) else { return Vec::new() };
    let Ok(mut archive) = ZipArchive::new(file) else { return Vec::new() };
    let Some(bytes) = read_entry(&mut archive, SCOPE_LIST, 256 * 1024) else { return Vec::new() };
    let text = String::from_utf8_lossy(&bytes);
    let mut seen = BTreeSet::new();
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter(|line| seen.insert((*line).to_string()))
        .map(str::to_string)
        .collect()
}

/// What the app of an APK says of itself: its label, its version name, the
/// description an Xposed module of old gives in its manifest, and the scope
/// it asks for there.
#[derive(Default)]
struct Details {
    label: Option<String>,
    version: Option<String>,
    description: Option<String>,
    legacy_scope: Vec<String>,
}

fn apk_details(apk: &Path) -> Details {
    let Ok(file) = File::open(apk) else { return Details::default() };
    let Ok(mut archive) = ZipArchive::new(file) else { return Details::default() };
    let Some(manifest) = read_entry(&mut archive, "AndroidManifest.xml", 8 * 1024 * 1024) else {
        return Details::default();
    };
    let arsc = read_entry(&mut archive, "resources.arsc", 32 * 1024 * 1024).and_then(|bytes| {
        let mut slice = bytes.as_slice();
        ARSC::new(&mut slice).ok()
    });
    let mut slice = manifest.as_slice();
    let Ok(axml) = AXML::new(&mut slice, arsc.as_ref()) else { return Details::default() };
    let label = axml.get_attribute_value("application", "label", arsc.as_ref());
    let version = axml.get_attribute_value("manifest", "versionName", arsc.as_ref());
    let description = meta_value(&axml, arsc.as_ref(), "xposeddescription");
    let legacy_scope = meta_value(&axml, arsc.as_ref(), "xposedscope").map(|value| legacy_scope(&value)).unwrap_or_default();
    Details { label, version, description, legacy_scope }
}

/// The scope an Xposed module of old gives in its manifest, under
/// `xposedscope`: packages joined by semicolons, with the framework's two
/// names the other way round from the daemon's.
fn legacy_scope(value: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    value
        .split(';')
        .map(str::trim)
        .filter(|package| !package.is_empty())
        .map(|package| match package {
            "android" => "system",
            "system" => "android",
            other => other,
        })
        .filter(|package| seen.insert((*package).to_string()))
        .map(str::to_string)
        .collect()
}

/// A `meta-data` value an Xposed module of old keeps in its manifest, under
/// `key`, with a string resource it names read.
fn meta_value(axml: &AXML, arsc: Option<&ARSC>, key: &str) -> Option<String> {
    let value = axml
        .root
        .descendants()
        .find(|el| el.name() == "meta-data" && el.attr("name") == Some(key))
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
        // Every module the phone holds is an app the package manager knows,
        // as the phone it is copied from has them.
        let system = dir.path().join("system");
        fs::create_dir_all(&system).unwrap();
        let mut xml = String::from("<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n<packages>\n");
        for (package, apk, _, _) in modules {
            xml.push_str(&format!("  <package name=\"{package}\" codePath=\"{apk}\" />\n"));
        }
        xml.push_str("</packages>\n");
        fs::write(system.join("packages.xml"), xml).unwrap();
        dir
    }

    /// An APK holding `META-INF/xposed/module.prop` as given.
    fn apk(path: &Path, prop: &str) {
        apk_with(path, &[(PROP, prop)]);
    }

    /// An APK holding the files given, by their path in it.
    fn apk_with(path: &Path, files: &[(&str, &str)]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut w = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, text) in files {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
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
        // The database keeps a module whose app has been uninstalled; the
        // packages the phone has say it is gone, and the pages leave it out.
        let db = Connection::open(database(&phone.path().join("adb"))).unwrap();
        db.execute("INSERT INTO modules VALUES ('com.example.uninstalled', '/nowhere/gone.apk')", []).unwrap();
        db.execute("INSERT INTO scope VALUES ('com.example.uninstalled', 'app0', 0)", []).unwrap();
        let found = read(&phone.path().join("adb")).unwrap();
        assert!(found.installed);
        let names: Vec<&str> = found.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["com.example.gone", "Example One", "Example Two"], "by name, with a package where no APK says one, and no uninstalled module");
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
    fn without_the_packages_file_a_module_is_installed_where_its_apk_is() {
        let dir = tempfile::tempdir().unwrap();
        let apk_path = dir.path().join("one.apk");
        apk(&apk_path, "id=com.example.one\nname=Example One\n");
        let phone = phone(&[
            ("com.example.one", apk_path.to_str().unwrap(), true, 0),
            ("com.example.uninstalled", "/nowhere/gone.apk", true, 0),
        ]);
        fs::remove_file(phone.path().join("system/packages.xml")).unwrap();
        let found = read(&phone.path().join("adb")).unwrap();
        assert_eq!(found.modules.iter().map(|m| m.package.as_str()).collect::<Vec<_>>(), ["com.example.one"]);
    }

    #[test]
    fn the_installed_apps_are_the_packages_the_phone_has_and_the_system_framework() {
        let phone = phone(&[("com.example.one", "/nowhere/one.apk", false, 0), ("com.example.two", "/nowhere/two.apk", false, 0)]);
        let apps = installed_apps(&phone.path().join("adb")).unwrap();
        let packages: Vec<&str> = apps.iter().map(|a| a.package.as_str()).collect();
        assert!(packages.contains(&"com.example.one") && packages.contains(&"com.example.two"));
        assert!(packages.contains(&"system"), "the system framework has no package of its own");
        let system = apps.iter().find(|a| a.package == "system").unwrap();
        assert_eq!(system.name, "System Framework");
        assert!(apps.windows(2).all(|w| (w[0].name.to_lowercase(), &w[0].package) <= (w[1].name.to_lowercase(), &w[1].package)), "sorted by name");
    }

    #[test]
    fn a_module_that_asks_for_a_scope_says_which_apps_and_whether_they_are_fixed() {
        let dir = tempfile::tempdir().unwrap();
        let apk_path = dir.path().join("scene.apk");
        apk_with(
            &apk_path,
            &[
                (PROP, "minApiVersion=101\ntargetApiVersion=101\nstaticScope=true\n"),
                (SCOPE_LIST, "system\nandroid\ncom.example.app\n\n# a comment\ncom.example.app\n"),
            ],
        );
        let fixed = phone(&[("com.example.scene", apk_path.to_str().unwrap(), true, 0)]);
        let found = read(&fixed.path().join("adb")).unwrap();
        let module = &found.modules[0];
        assert_eq!(module.recommended, ["system", "android", "com.example.app"]);
        assert!(module.static_scope);

        // A fixed scope that names nothing is a packaging slip, and leaves
        // the scope open.
        let empty = dir.path().join("empty.apk");
        apk_with(&empty, &[(PROP, "name=Empty\nstaticScope=true\n")]);
        let open = phone(&[("com.example.empty", empty.to_str().unwrap(), true, 0)]);
        let found = read(&open.path().join("adb")).unwrap();
        assert!(!found.modules[0].static_scope);
        assert!(found.modules[0].recommended.is_empty());
    }

    #[test]
    fn a_system_partition_is_looked_for_under_mnt_in_the_recovery() {
        assert_eq!(recovery_code_path(Path::new("/system/priv-app/Settings")), Some(PathBuf::from("/mnt/system/system/priv-app/Settings")));
        assert_eq!(recovery_code_path(Path::new("/system_ext/priv-app/Settings")), Some(PathBuf::from("/mnt/system_ext/priv-app/Settings")));
        assert_eq!(recovery_code_path(Path::new("/product/overlay/a.apk")), Some(PathBuf::from("/mnt/product/overlay/a.apk")));
        assert_eq!(recovery_code_path(Path::new("/data/app/~~x/pkg/base.apk")), None, "a data app is where it says");
    }

    #[test]
    fn a_packages_file_in_abx_is_read_as_a_text_one_is() {
        use android_abx::{Attribute, AttributeValue, Event};
        let phone = phone(&[("com.example.one", "/nowhere/one.apk", true, 0), ("com.example.two", "/nowhere/two.apk", false, 0)]);
        let mut events = vec![Event::StartDocument, Event::StartTag { name: "packages".into(), attributes: Vec::new() }];
        for (package, apk) in [("com.example.one", "/nowhere/one.apk"), ("com.example.two", "/nowhere/two.apk")] {
            events.push(Event::StartTag {
                name: "package".into(),
                attributes: vec![
                    Attribute { name: "name".into(), value: AttributeValue::String(package.into()) },
                    Attribute { name: "codePath".into(), value: AttributeValue::String(apk.into()) },
                ],
            });
            events.push(Event::EndTag { name: "package".into() });
        }
        events.push(Event::EndTag { name: "packages".into() });
        events.push(Event::EndDocument);
        let abx = android_abx::events_to_abx(&events).unwrap();
        assert!(abx.starts_with(&android_abx::MAGIC));
        fs::write(phone.path().join("system/packages.xml"), abx).unwrap();
        let adb = phone.path().join("adb");
        let found = read(&adb).unwrap();
        assert_eq!(found.modules.iter().map(|m| m.package.as_str()).collect::<Vec<_>>(), ["com.example.one", "com.example.two"]);
        let apps = installed_apps(&adb).unwrap();
        assert!(apps.iter().any(|a| a.package == "com.example.one") && apps.iter().any(|a| a.package == "com.example.two"));
    }

    #[test]
    fn a_module_is_scoped_to_an_app_and_no_longer_scoped_when_taken_out() {
        let phone = phone(&[("com.example.one", "/nowhere/one.apk", true, 0)]);
        let adb = phone.path().join("adb");
        assert!(scope_of(&adb, "com.example.one").unwrap().is_empty());
        set_scoped(&adb, "com.example.one", "com.example.app", true).unwrap();
        set_scoped(&adb, "com.example.one", "system", true).unwrap();
        set_scoped(&adb, "com.example.one", "com.example.app", true).unwrap();
        assert_eq!(
            scope_of(&adb, "com.example.one").unwrap().into_iter().collect::<Vec<_>>(),
            ["com.example.app", "system"],
            "told twice, it stands as told once"
        );
        set_scoped(&adb, "com.example.one", "com.example.app", false).unwrap();
        assert_eq!(scope_of(&adb, "com.example.one").unwrap().into_iter().collect::<Vec<_>>(), ["system"]);
        set_scoped_many(&adb, "com.example.one", &["com.example.one".into(), "com.example.two".into()], true).unwrap();
        assert_eq!(
            scope_of(&adb, "com.example.one").unwrap().into_iter().collect::<Vec<_>>(),
            ["com.example.one", "com.example.two", "system"]
        );
        assert!(set_scoped(&adb, "com.example.other", "com.example.app", true).is_err(), "a package the database does not know is no module");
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
