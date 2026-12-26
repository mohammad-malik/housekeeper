//! sources.toml: the apps Housekeeper can't find an update source for by itself,
//! plus a small state file that remembers versions Housekeeper installed or was told.

use crate::appimage;
use crate::model::{Row, Status};
use crate::upstream;
use crate::util::{clean, expand, strip_v, xdg_dir};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Folders scanned for AppImages.
    #[serde(default = "default_dirs")]
    pub appimage_dirs: Vec<String>,
    /// App names or Flatpak IDs to leave out.
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default)]
    pub app: Vec<App>,
}

fn default_dirs() -> Vec<String> {
    vec!["~/Applications".into()]
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub name: String,
    // Where it is installed. The first one found is used; none found = not installed.
    pub installed_flatpak: Option<String>,
    pub installed_appimage: Option<String>,
    pub installed_rpm: Option<String>,
    pub installed_file: Option<String>,
    pub installed_version: Option<String>,
    /// A link to the installed program whose target has the version in its path,
    /// e.g. ~/.local/bin/claude -> ~/.local/share/claude/versions/2.1.355.
    pub installed_link: Option<String>,
    /// A command that prints the version, e.g. "~/.opencode/bin/opencode --version".
    pub installed_cmd: Option<String>,
    /// With `installed_file`: the version is the word after this text, not the whole file.
    pub version_after: Option<String>,
    /// File inside the AppImage to search for the latest version string, for apps
    /// that don't state their version anywhere else, e.g. "usr/bin/app".
    pub version_in: Option<String>,
    // Where new versions come from.
    pub github: Option<String>,
    /// Release file `housekeeper get` downloads, matched by the end of its name, e.g. "x86_64.flatpak".
    pub asset: Option<String>,
    pub json_url: Option<String>,
    pub json_pointer: Option<String>,
    /// A second source, newer than the main one but not to be installed yet (e.g. the
    /// app's own newest build, ahead of the one an add-on supports). When it is ahead, the row is flagged with
    /// `ahead_note` and no update button.
    pub ahead_json_url: Option<String>,
    pub ahead_json_pointer: Option<String>,
    pub ahead_note: Option<String>,
    /// "host/owner/repo" on a Gitea or Forgejo site such as Codeberg.
    pub gitea: Option<String>,
    /// A page that holds only the version.
    pub text_url: Option<String>,
    /// The "Packages" file of an apt repository, and the package's name in it.
    pub apt_repo: Option<String>,
    pub apt_name: Option<String>,
    /// A package in Google's Android SDK list, e.g. "platform-tools".
    pub android_sdk: Option<String>,
    pub rpm_repo: Option<String>,
    pub rpm_name: Option<String>,
    /// Treat any difference as an update (for build IDs with hashes).
    #[serde(default)]
    pub exact: bool,
    pub fix: Option<String>,
    pub note: Option<String>,
    /// An icon name or image file, for an app whose own icon can't be found.
    pub icon: Option<String>,
}

pub fn config_path() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", "~/.config").join("housekeeper/sources.toml")
}

fn state_path() -> PathBuf {
    xdg_dir("XDG_STATE_HOME", "~/.local/state").join("housekeeper/installed.json")
}

pub fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", "~/.cache").join("housekeeper")
}

/// Housekeeper used to be called upcheck: take over its settings and history, once. The old
/// files stay as they are, so the old version still works.
pub fn adopt_old_files() {
    for base in [xdg_dir("XDG_CONFIG_HOME", "~/.config"), xdg_dir("XDG_STATE_HOME", "~/.local/state")] {
        if let Err(e) = adopt(&base.join("upcheck"), &base.join("housekeeper")) {
            eprintln!("housekeeper: couldn't copy the settings of upcheck from {}: {e}", base.display());
        }
    }
}

/// Copy the files of `old` to `new`, whole or not at all; never over a folder that is there.
fn adopt(old: &std::path::Path, new: &std::path::Path) -> std::io::Result<()> {
    if new.exists() || !old.is_dir() {
        return Ok(());
    }
    let half = new.with_extension(format!("new-{}", std::process::id()));
    std::fs::create_dir_all(&half)?;
    let copied = (|| {
        for e in std::fs::read_dir(old)? {
            let e = e?;
            // `metadata` follows a link, as the copy does.
            if std::fs::metadata(e.path())?.is_file() {
                std::fs::copy(e.path(), half.join(e.file_name()))?;
            }
        }
        std::fs::rename(&half, new)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&half);
    }
    // Another copy that started at the same moment got there first.
    if new.exists() { Ok(()) } else { copied }
}

pub const DEFAULT_CONFIG: &str = include_str!("../sources.toml");

/// Load the config, writing the default one on first run.
pub fn load() -> Result<Config, String> {
    let path = config_path();
    if !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, DEFAULT_CONFIG).map_err(|e| format!("{}: {e}", path.display()))?;
        eprintln!("Created {}", path.display());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut cfg = parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    add_catalog(&mut cfg, parse(CATALOG).map_err(|e| format!("catalog.toml: {e}"))?.app);
    Ok(cfg)
}

/// Apps Housekeeper knows by itself; see catalog.toml.
const CATALOG: &str = include_str!("../catalog.toml");

/// Add the known apps that are on this machine and that the user's file doesn't already track.
fn add_catalog(cfg: &mut Config, known: Vec<App>) {
    let names: HashSet<String> = cfg.app.iter().map(|a| a.name.to_lowercase()).collect();
    let paths: HashSet<PathBuf> = cfg.app.iter().flat_map(App::paths).collect();
    cfg.app.extend(
        known.into_iter().filter(|a| !names.contains(&a.name.to_lowercase()) && a.is_here() && !a.paths().iter().any(|p| paths.contains(p))),
    );
}

/// sources.toml as it is on disk, or the default one if there is none yet.
pub fn read_text() -> Result<String, String> {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DEFAULT_CONFIG.to_string()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Save a new sources.toml, only if Housekeeper can read it back. Written aside and renamed, so a
/// crash never leaves half a file. A symlinked file (dotfiles) is updated where it really lives.
pub fn save_text(text: &str) -> Result<(), String> {
    save_text_to(&config_path(), text)
}

fn save_text_to(link: &Path, text: &str) -> Result<(), String> {
    parse(text)?;
    let link = link.to_path_buf();
    let path = std::fs::canonicalize(&link).unwrap_or(link);
    let dir = path.parent().ok_or("bad config path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".sources.toml.{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        if let Ok(meta) = std::fs::metadata(&path) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        std::fs::rename(&tmp, &path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

fn edit_doc(text: &str) -> Result<toml_edit::DocumentMut, String> {
    // A file Housekeeper can't read isn't edited: fix it by hand first.
    parse(text)?;
    text.parse::<toml_edit::DocumentMut>().map_err(|e| e.to_string())
}

/// Leave an app out of the checks (`ignored`), or check it again. Only the `ignore` list
/// changes; every comment and the rest of the layout stay as they were.
pub fn set_ignored(text: &str, name: &str, ignored: bool) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("no app name given".into());
    }
    let mut doc = edit_doc(text)?;
    if !doc.contains_key("ignore") {
        if !ignored {
            return Ok(text.to_string());
        }
        doc.insert("ignore", toml_edit::value(toml_edit::Array::new()));
    }
    let list = doc["ignore"].as_array_mut().ok_or("`ignore` in sources.toml isn't a list")?;
    let same = |v: &toml_edit::Value| v.as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case(name));
    let had = list.iter().any(same);
    if ignored && !had {
        let one_line = !list.to_string().contains('\n');
        list.push(name);
        if one_line {
            list.fmt();
        }
    } else if !ignored {
        list.retain(|v| !same(v));
    }
    let out = doc.to_string();
    parse(&out)?;
    Ok(out)
}

/// Add an `[[app]]` entry at the end, checked by the same rules as the rest of the file.
pub fn add_app(text: &str, app: &App) -> Result<String, String> {
    let mut doc = edit_doc(text)?;
    let mut table = toml_edit::Table::new();
    let fields = [
        ("name", Some(&app.name)),
        ("installed_flatpak", app.installed_flatpak.as_ref()),
        ("installed_appimage", app.installed_appimage.as_ref()),
        ("installed_rpm", app.installed_rpm.as_ref()),
        ("installed_file", app.installed_file.as_ref()),
        ("installed_version", app.installed_version.as_ref()),
        ("github", app.github.as_ref()),
        ("asset", app.asset.as_ref()),
        ("json_url", app.json_url.as_ref()),
        ("json_pointer", app.json_pointer.as_ref()),
        ("ahead_json_url", app.ahead_json_url.as_ref()),
        ("ahead_json_pointer", app.ahead_json_pointer.as_ref()),
        ("ahead_note", app.ahead_note.as_ref()),
        ("icon", app.icon.as_ref()),
        ("rpm_repo", app.rpm_repo.as_ref()),
        ("rpm_name", app.rpm_name.as_ref()),
        ("fix", app.fix.as_ref()),
        ("note", app.note.as_ref()),
    ];
    for (key, v) in fields {
        if let Some(v) = v.map(|v| v.trim()).filter(|v| !v.is_empty()) {
            table.insert(key, toml_edit::value(v));
        }
    }
    if app.exact {
        table.insert("exact", toml_edit::value(true));
    }
    // Comments after the last entry (all the examples, in a new file) stay above the new one:
    // left as the file's ending, they would be written below it.
    let mut before = doc.trailing().as_str().unwrap_or_default().to_string();
    doc.set_trailing("");
    if !before.is_empty() && !before.ends_with('\n') {
        before.push('\n');
    }
    // A blank line before it, like the entries written by hand.
    before.push('\n');
    table.decor_mut().set_prefix(before);
    if !doc.contains_key("app") {
        doc.insert("app", toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new()));
    }
    doc["app"].as_array_of_tables_mut().ok_or("`app` in sources.toml isn't a list of [[app]] entries")?.push(table);
    let mut out = doc.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    parse(&out)?;
    Ok(out)
}

pub(crate) fn parse(text: &str) -> Result<Config, String> {
    let cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    for app in &cfg.app {
        let n = &app.name;
        let problem = if n.trim().is_empty() {
            Some("an [[app]] has an empty name".to_string())
        } else if !seen.insert(n.to_lowercase()) {
            Some(format!("two apps are called \"{n}\""))
        } else if app.sources().iter().filter(|s| s.is_some()).count() > 1 {
            Some(format!("{n}: set only one of github, gitea, json_url, text_url, apt_repo, android_sdk and rpm_repo"))
        } else if app.json_url.is_some() != app.json_pointer.is_some() {
            Some(format!("{n}: json_url and json_pointer go together"))
        } else if app.ahead_json_url.is_some() != app.ahead_json_pointer.is_some() {
            Some(format!("{n}: ahead_json_url and ahead_json_pointer go together"))
        } else if app.ahead_note.is_some() && app.ahead_json_url.is_none() {
            Some(format!("{n}: ahead_note needs ahead_json_url"))
        } else if app.ahead_json_url.is_some() && !app.has_source() {
            Some(format!("{n}: ahead_json_url needs a main source (github, json_url or rpm_repo)"))
        } else if app.rpm_repo.is_some() && app.rpm_name.is_none() && app.installed_rpm.is_none() {
            Some(format!("{n}: rpm_repo needs rpm_name or installed_rpm"))
        } else if app.apt_repo.is_some() != app.apt_name.is_some() {
            Some(format!("{n}: apt_repo and apt_name go together"))
        } else if app.version_after.is_some() && app.installed_file.is_none() {
            Some(format!("{n}: version_after only works with installed_file"))
        } else if app.gitea.as_deref().is_some_and(|g| g.split('/').count() != 3 || g.split('/').any(|p| p.trim().is_empty()) || g.contains(':')) {
            Some(format!("{n}: gitea should be \"host/owner/repo\", not a URL"))
        } else if app.asset.is_some() && app.github.is_none() && app.gitea.is_none() {
            Some(format!("{n}: asset only works with github or gitea"))
        } else if app.version_in.is_some() && app.installed_appimage.is_none() {
            Some(format!("{n}: version_in only works with installed_appimage"))
        } else if app.github.as_deref().is_some_and(|g| {
            let parts: Vec<&str> = g.split('/').collect();
            parts.len() != 2 || parts.iter().any(|p| p.trim().is_empty() || p.contains(char::is_whitespace)) || g.contains(':')
        }) {
            Some(format!("{n}: github should be \"owner/repo\", not a URL"))
        } else if [&app.json_pointer, &app.ahead_json_pointer].iter().any(|p| p.as_deref().is_some_and(|p| !p.starts_with('/'))) {
            Some(format!("{n}: json_pointer must start with /, e.g. \"/version\""))
        } else if [&app.json_url, &app.rpm_repo, &app.ahead_json_url, &app.text_url, &app.apt_repo].iter().any(|u| u.as_deref().is_some_and(|u| !u.starts_with("https://"))) {
            Some(format!("{n}: json_url, ahead_json_url, text_url, apt_repo and rpm_repo must be https:// addresses"))
        } else if [&app.installed_flatpak, &app.installed_appimage, &app.installed_rpm, &app.installed_file, &app.installed_version, &app.installed_link, &app.installed_cmd]
            .iter()
            .all(|k| k.is_none())
        {
            Some(format!("{n}: add an installed_* key so Housekeeper can find it"))
        } else if app.asset.as_deref().is_some_and(|a| a.to_lowercase().ends_with(".appimage")) && app.installed_appimage.is_none() {
            Some(format!("{n}: an AppImage asset needs installed_appimage, the path `housekeeper get` installs to"))
        } else if app.asset.as_deref().is_some_and(|a| a.to_lowercase().ends_with(".flatpak")) && app.installed_flatpak.is_none() {
            Some(format!("{n}: a .flatpak asset needs installed_flatpak, so Housekeeper can find it after `housekeeper get`"))
        } else if app.asset.as_deref().is_some_and(|a| a.trim().is_empty()) {
            Some(format!("{n}: asset is empty"))
        } else if app.installed_version.as_deref().is_some_and(|v| v.trim().is_empty()) {
            Some(format!("{n}: installed_version is empty"))
        } else if [&app.installed_appimage, &app.installed_file, &app.installed_link, &app.installed_cmd]
            .iter()
            .any(|p| p.as_deref().is_some_and(|p| !p.starts_with('/') && !p.starts_with("~/")))
        {
            Some(format!("{n}: installed_appimage, installed_file, installed_link and installed_cmd need a full path (starting with / or ~/)"))
        } else {
            None
        };
        if let Some(p) = problem {
            return Err(p);
        }
    }
    Ok(cfg)
}

/// A version Housekeeper remembers for an app.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum Recorded {
    /// Tied to one AppImage file: only trusted while its size and modified time are unchanged.
    File { version: String, size: u64, modified: u64 },
    /// Older entries, and apps that aren't a single file.
    Version(String),
}

/// (size, modified seconds) of a file, to notice when it has been replaced.
fn fingerprint(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((meta.len(), modified))
}

pub type State = BTreeMap<String, Recorded>;

/// The remembered versions. A missing file is an empty state; an unreadable one is an error.
pub fn load_state() -> Result<State, String> {
    read_state(&state_path())
}

fn read_state(path: &Path) -> Result<State, String> {
    match std::fs::read(path) {
        Ok(b) if b.iter().all(u8::is_ascii_whitespace) => Ok(State::new()),
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} is damaged ({e}); fix or delete it", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Can the state file be written? Checked by `get` before it downloads anything.
pub fn check_state_writable() -> Result<(), String> {
    let path = state_path();
    let dir = path.parent().ok_or("bad state path")?;
    // The record is written as a new file and renamed, so the folder itself must be writable.
    crate::util::writable_dir(dir).map_err(|e| format!("can't save Housekeeper's versions: {e}"))
}

/// Remember `version` for `name`, tied to `file` when given. Locked and written atomically,
/// so two `housekeeper get` runs at once can't lose each other's entries.
pub fn save_state_version(name: &str, version: &str, file: Option<&Path>) -> Result<(), String> {
    let path = state_path();
    let dir = path.parent().ok_or("bad state path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("installed.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| format!("couldn't lock {}: {e}", path.display()))?;

    let mut state = read_state(&path)?;
    let entry = match file.and_then(fingerprint) {
        Some((size, modified)) => Recorded::File { version: version.to_string(), size, modified },
        None => Recorded::Version(version.to_string()),
    };
    state.insert(name.to_lowercase(), entry);
    let json = serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".installed.json.{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&json)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// How an installed app was found.
#[derive(Default)]
struct Found {
    kind: &'static str,
    version: Option<String>,
    /// The AppImage to search with `version_in` once the latest version is known.
    search: Option<PathBuf>,
    /// The app is (probably) there, but reading it failed: report a failed check.
    error: Option<String>,
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Run a lookup that fails with "... not installed" when the thing is absent.
/// Ok(None) = absent; Err = the lookup itself failed.
fn lookup(prog: &str, args: &[&str]) -> Result<Option<String>, String> {
    let out = crate::util::run_raw(20, prog, args)?;
    if out.status.success() {
        return Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()));
    }
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if text.contains("not installed") {
        Ok(None)
    } else {
        let last = text.trim().lines().last().unwrap_or("").trim().to_string();
        Err(if last.is_empty() { format!("{prog} failed ({})", out.status) } else { format!("{prog}: {last}") })
    }
}

/// What is installed on this machine, read once for many apps instead of one lookup per app.
/// A list that isn't `*_loaded` is unknown, and each app looks itself up as before.
#[derive(Default)]
pub struct LocalEnv {
    pub flatpaks_loaded: bool,
    /// Installed Flatpak app ID -> its version, if Flatpak states one.
    pub flatpaks: HashMap<String, Option<String>>,
    pub rpms_loaded: bool,
    /// Installed RPM name -> (epoch, version, release) of each installed copy.
    pub rpms: HashMap<String, Vec<(String, String, String)>>,
}

/// Ask RPM about many packages in one run. Returns the installed ones, and whether the answer
/// can be trusted for every package asked about (`false`: look each one up on its own).
pub fn batch_rpm_versions(pkgs: &[&str]) -> (HashMap<String, Vec<(String, String, String)>>, bool) {
    if pkgs.is_empty() || !crate::util::have("rpm") {
        return (HashMap::new(), true);
    }
    let mut args = vec!["-q", "--qf", "%{NAME}\t%{EPOCHNUM}\t%{VERSION}\t%{RELEASE}\n"];
    args.extend_from_slice(pkgs);
    let Ok(out) = crate::util::run_raw(20, "rpm", &args) else {
        return (HashMap::new(), false);
    };
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    parse_rpm_batch(pkgs, &stdout, &stderr, out.status.success())
}

/// Read `rpm -q` output for several packages. `rpm` exits non-zero when any one is missing,
/// so only trust the answer when every package asked about is either listed or reported
/// "not installed" and nothing else went wrong.
fn parse_rpm_batch(
    pkgs: &[&str],
    stdout: &str,
    stderr: &str,
    success: bool,
) -> (HashMap<String, Vec<(String, String, String)>>, bool) {
    let mut map: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
    let mut absent = HashSet::new();
    for line in stdout.lines().chain(stderr.lines()) {
        let line = line.trim_end_matches('\r');
        let cols: Vec<&str> = line.split('\t').collect();
        if let [name, epoch, ver, rel] = cols[..] {
            if !name.is_empty() && !ver.is_empty() {
                map.entry(name.to_string()).or_default().push((epoch.to_string(), ver.to_string(), rel.to_string()));
                continue;
            }
        }
        if let Some(name) = line.trim().strip_prefix("package ").and_then(|r| r.strip_suffix(" is not installed")) {
            absent.insert(name.to_string());
        } else if !success && !line.trim().is_empty() {
            // Some other complaint: RPM itself had trouble.
            return (HashMap::new(), false);
        }
    }
    // A name RPM answered under another name (e.g. "glibc.x86_64") can't be matched up.
    let complete = pkgs.iter().all(|p| map.contains_key(*p) || absent.contains(*p));
    if complete { (map, true) } else { (HashMap::new(), false) }
}

impl App {
    /// The remembered version, if any. A file-tied entry only counts for that unchanged file.
    fn remembered(&self, state: &State, file: Option<&Path>) -> Option<String> {
        match state.get(&self.name.to_lowercase())? {
            Recorded::File { version, size, modified } => {
                let fp = file.and_then(fingerprint);
                (file.is_none() || fp == Some((*size, *modified))).then(|| version.clone())
            }
            Recorded::Version(v) => Some(v.clone()),
        }
    }

    /// Where the app is installed and which version, trying each `installed_*` key in order.
    fn presence(&self, state: &State) -> Option<Found> {
        self.presence_with_env(state, &LocalEnv::default())
    }

    /// `presence`, using lists of installed Flatpaks and RPMs already read where there are some.
    fn presence_with_env(&self, state: &State, env: &LocalEnv) -> Option<Found> {
        let failed = |kind, e: String| Some(Found { kind, error: Some(e), ..Default::default() });
        if let Some(v) = self.installed_version.as_deref().and_then(non_empty) {
            return Some(Found { kind: "app", version: Some(v), ..Default::default() });
        }
        if let Some(id) = &self.installed_flatpak {
            if env.flatpaks_loaded {
                if let Some(v) = env.flatpaks.get(id) {
                    let version = v.clone().or_else(|| self.remembered(state, None));
                    return Some(Found { kind: "flatpak file", version, ..Default::default() });
                }
            } else {
                match lookup("flatpak", &["info", id]) {
                    Ok(Some(info)) => {
                        let v = info.lines().find_map(|l| l.trim().strip_prefix("Version:")).and_then(non_empty);
                        let version = v.or_else(|| self.remembered(state, None));
                        return Some(Found { kind: "flatpak file", version, ..Default::default() });
                    }
                    Ok(None) => {}
                    Err(e) => return failed("flatpak file", e),
                }
            }
        }
        if let Some(p) = &self.installed_appimage {
            let path = expand(p);
            if path.is_file() {
                // An app that prints its version is asked, when the file itself doesn't state one.
                if let Some(Ok(v)) = self.installed_cmd.as_deref().map(version_from_cmd) {
                    return Some(Found { kind: "appimage", version: Some(v), ..Default::default() });
                }
                return Some(self.appimage_presence(state, path));
            }
        }
        if let Some(pkg) = &self.installed_rpm {
            // Compared with an RPM repo: the full epoch:version-release. Otherwise just the version.
            let full = self.rpm_repo.is_some();
            let pick = |e: Option<&str>, v: &str, r: Option<&str>| if full { upstream::evr(e, v, r) } else { v.to_string() };
            let newest = |vs: Vec<String>| vs.into_iter().max_by(|a, b| crate::util::rpm_compare(a, b));
            if env.rpms_loaded {
                if let Some(copies) = env.rpms.get(pkg) {
                    let v = newest(copies.iter().map(|(e, v, r)| pick(Some(e.as_str()), v, Some(r.as_str()))).collect());
                    return Some(Found { kind: "rpm", version: v, ..Default::default() });
                }
            } else {
                match lookup("rpm", &["-q", "--qf", "%{EPOCHNUM}\t%{VERSION}\t%{RELEASE}\n", pkg]) {
                    Ok(Some(out)) => {
                        let v = newest(
                            out.lines()
                                .filter_map(|l| {
                                    let mut c = l.split('\t');
                                    let (e, v, r) = (c.next(), c.next()?, c.next());
                                    Some(pick(e, v, r))
                                })
                                .collect(),
                        );
                        return Some(Found { kind: "rpm", version: v, ..Default::default() });
                    }
                    Ok(None) => {}
                    Err(e) => return failed("rpm", e),
                }
            }
        }
        if let Some(p) = &self.installed_file {
            match std::fs::read_to_string(expand(p)) {
                Ok(v) => {
                    let v = match &self.version_after {
                        Some(mark) => v.split_once(mark.as_str()).and_then(|(_, r)| r.split_whitespace().next()).unwrap_or_default().to_string(),
                        None => v,
                    };
                    let version = non_empty(&v).or_else(|| self.remembered(state, None));
                    return Some(Found { kind: "app", version, ..Default::default() });
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return failed("app", format!("{p}: {e}")),
            }
        }
        if let Some(target) = self.installed_link.as_deref().and_then(|p| std::fs::canonicalize(expand(p)).ok()) {
            let version = version_in_path(&target).or_else(|| self.remembered(state, None));
            return Some(Found { kind: "app", version, ..Default::default() });
        }
        if let (Some(cmd), None) = (&self.installed_cmd, &self.installed_appimage) {
            if cmd_program(cmd).is_file() {
                return match version_from_cmd(cmd) {
                    Ok(v) => Some(Found { kind: "app", version: Some(v), ..Default::default() }),
                    Err(e) => failed("app", e),
                };
            }
        }
        None
    }

    /// Every update source this app could have; at most one is set.
    fn sources(&self) -> [&Option<String>; 7] {
        [&self.github, &self.gitea, &self.json_url, &self.text_url, &self.apt_repo, &self.android_sdk, &self.rpm_repo]
    }

    /// The files this app is installed as, as far as its entry names them.
    pub fn paths(&self) -> Vec<PathBuf> {
        let plain = [&self.installed_appimage, &self.installed_file, &self.installed_link].into_iter().flatten().map(|p| expand(p));
        plain
            .chain(self.installed_cmd.as_deref().map(cmd_program))
            .map(|p| p.canonicalize().unwrap_or(p))
            .collect()
    }

    /// Is a catalog app on this machine, in the form its entry can read?
    fn is_here(&self) -> bool {
        match (&self.installed_link, &self.installed_cmd) {
            (Some(l), _) => std::fs::canonicalize(expand(l)).is_ok_and(|t| version_in_path(&t).is_some()),
            (_, Some(c)) => cmd_program(c).is_file(),
            _ => self.paths().iter().any(|p| p.is_file()),
        }
    }

    /// The newest release with its files, for sources `housekeeper get` can download from.
    pub fn release(&self) -> Result<upstream::Release, String> {
        match (&self.github, &self.gitea, &self.apt_repo, &self.apt_name) {
            (Some(repo), ..) => upstream::github(repo),
            (_, Some(repo), ..) => upstream::gitea(repo),
            (_, _, Some(url), Some(name)) => upstream::apt(url, name),
            _ => Err("no release to download from".into()),
        }
    }

    /// Version of a tracked AppImage, most trustworthy source first:
    /// 1. a version the AppImage states itself (.desktop, package.json);
    /// 2. a version `housekeeper get` / `mark` recorded for this exact file;
    /// 3. `version_in`, searched once the latest version is known;
    /// 4. the file name, then an older recorded version not tied to a file.
    /// If the AppImage can't be read at all, only (2) is trusted; otherwise it's a failed check.
    fn appimage_presence(&self, state: &State, path: PathBuf) -> Found {
        let info = appimage::inspect(&path);
        let found = |version| Found { kind: "appimage", version, ..Default::default() };
        if let (Some(v), false) = (&info.version, info.version_from_name) {
            return found(Some(v.clone()));
        }
        if let Some(Recorded::File { .. }) = state.get(&self.name.to_lowercase()) {
            if let Some(v) = self.remembered(state, Some(&path)) {
                return found(Some(v));
            }
        }
        let fallback = info.version.or_else(|| match state.get(&self.name.to_lowercase()) {
            Some(Recorded::Version(v)) => Some(v.clone()),
            _ => None,
        });
        if let Some(e) = info.error {
            let error = format!(
                "couldn't read {}: {e}. If the file is fine, record its version with `housekeeper mark {} <version>`.",
                path.display(),
                shell_word(&self.name)
            );
            return Found { kind: "appimage", version: fallback, error: Some(error), search: None };
        }
        if self.version_in.is_some() {
            return Found { kind: "appimage", version: fallback, search: Some(path), error: None };
        }
        found(fallback)
    }

    pub(crate) fn configured_kind(&self) -> &'static str {
        if self.installed_flatpak.is_some() {
            "flatpak file"
        } else if self.installed_appimage.is_some() {
            "appimage"
        } else if self.installed_rpm.is_some() {
            "rpm"
        } else {
            "app"
        }
    }

    /// Latest version and a page to get it from.
    fn latest(&self) -> Result<(String, Option<String>), String> {
        if let Some(repo) = &self.github {
            let (v, page) = upstream::github_latest(repo)?;
            return Ok((v, Some(page)));
        }
        if self.gitea.is_some() || self.apt_repo.is_some() {
            let r = self.release()?;
            return Ok((r.version, Some(r.page).filter(|p| !p.is_empty())));
        }
        if let Some(url) = &self.text_url {
            return Ok((upstream::text(url)?, None));
        }
        if let Some(package) = &self.android_sdk {
            return Ok((upstream::android_sdk(package)?, None));
        }
        if let (Some(url), Some(ptr)) = (&self.json_url, &self.json_pointer) {
            return Ok((upstream::json(url, ptr)?, None));
        }
        if let (Some(repo), Some(name)) = (&self.rpm_repo, self.rpm_name.as_ref().or(self.installed_rpm.as_ref())) {
            return Ok((upstream::rpm_repo(repo, name)?, None));
        }
        Err("no update source set (add github, json_url or rpm_repo)".into())
    }

    /// `get` can install it: an AppImage or Flatpak release file. Other files (a .tar.gz) are only
    /// saved, so the window offers the release page for them instead.
    pub fn can_get(&self) -> bool {
        let installable = |a: &String| [".appimage", ".flatpak"].iter().any(|e| a.to_lowercase().ends_with(e));
        // A .deb is unpacked beside the installed copy, and the link is moved to it.
        (self.apt_repo.is_some() && self.installed_link.is_some())
            || ((self.github.is_some() || self.gitea.is_some()) && self.asset.as_ref().is_some_and(installable))
    }

    /// The version Housekeeper would read for this app right now, without asking upstream
    /// (`None` if it isn't installed or the version can't be read). Used by `mark`.
    pub fn detected_version(&self, state: &State) -> Option<Option<String>> {
        self.presence(state).map(|f| f.version)
    }

    /// The form a version is stored and shown in: build IDs (`exact`) only lose a leading `v`.
    pub fn normalize(&self, v: &str) -> String {
        if self.exact { strip_v(v) } else { clean(v) }
    }

    /// Do two versions name the same release, by this app's rules?
    pub fn same_version(&self, a: &str, b: &str) -> bool {
        if self.exact {
            strip_v(a) == strip_v(b)
        } else {
            crate::util::compare(a, b) == Some(std::cmp::Ordering::Equal)
        }
    }

    pub fn check(&self, state: &State) -> Row {
        let row = self.check_with(state, || self.latest());
        self.flag_ahead(row, self.ahead())
    }

    /// The `ahead_*` source's version, if it has one and it could be read.
    fn ahead(&self) -> Option<String> {
        let (url, ptr) = (self.ahead_json_url.as_ref()?, self.ahead_json_pointer.as_ref()?);
        upstream::json(url, ptr).ok()
    }

    /// An up-to-date row whose `ahead` source is newer: show that version, with the note
    /// and no fix, so it can't be installed by mistake but isn't missed either.
    pub(crate) fn flag_ahead(&self, mut row: Row, ahead: Option<String>) -> Row {
        let Some(ahead) = ahead else { return row };
        let older = |v: &Option<String>| v.as_deref().is_some_and(|v| crate::util::compare(v, &ahead) == Some(std::cmp::Ordering::Less));
        if row.status == Status::UpToDate && older(&row.installed) && older(&row.latest) {
            row.status = Status::Update;
            row.latest = Some(crate::util::shown(&ahead, self.exact));
            row.fix = None;
            row.note = Some(self.ahead_note.clone().unwrap_or_else(|| "A newer version is out, but not the recommended one yet.".into()));
        }
        row
    }

    fn has_source(&self) -> bool {
        self.sources().iter().any(|s| s.is_some())
    }

    /// The check, with the latest version supplied by the caller (`get` already has it).
    pub fn check_with(&self, state: &State, latest: impl FnOnce() -> Result<(String, Option<String>), String>) -> Row {
        self.finish_check(self.presence(state), latest)
    }

    /// The check, reading the installed version from `env` where it can. Looking at this machine
    /// and asking upstream for the latest version run at the same time.
    pub fn check_with_env(&self, state: &State, env: &LocalEnv) -> Row {
        self.check_lazy(state, || env)
    }

    /// `check_with_env`, with `env` only fetched when this app looks at what is installed,
    /// so a shared list can still be loading while upstream is asked.
    pub fn check_lazy<'e>(&self, state: &State, env: impl FnOnce() -> &'e LocalEnv) -> Row {
        if !self.has_source() {
            return self.finish_check(self.presence_with_env(state, env()), || Err("no update source".into()));
        }
        let (found, latest, ahead) = std::thread::scope(|s| {
            let latest = s.spawn(|| self.latest());
            let ahead = self.ahead_json_url.is_some().then(|| s.spawn(|| self.ahead()));
            let found = self.presence_with_env(state, env());
            let latest = latest.join().unwrap_or_else(|_| Err("checking the latest version crashed".into()));
            (found, latest, ahead.and_then(|h| h.join().ok().flatten()))
        });
        self.flag_ahead(self.finish_check(found, || latest), ahead)
    }

    /// Turn what was found on this machine and upstream into a row. `latest` is only
    /// called when the app has an update source and was read without error.
    fn finish_check(&self, found: Option<Found>, latest: impl FnOnce() -> Result<(String, Option<String>), String>) -> Row {
        let has_source = self.has_source();
        let kind = found.as_ref().map_or(self.configured_kind(), |f| f.kind);
        let failed = |e: String, installed: Option<String>| {
            let mut r = Row::error(&self.name, kind, e);
            r.installed = installed;
            r
        };
        if let Some(Found { error: Some(e), version, .. }) = found {
            return failed(e, version);
        }
        let mut row = Row::new(&self.name, kind);
        if !has_source && found.is_none() {
            row.status = Status::NotInstalled;
            row.note = self.note.clone().or(Some("not found where sources.toml says, and no update source set".into()));
            return row;
        }
        if !has_source {
            row.status = Status::NoSource;
            row.note = self.note.clone().or(Some("no update source set in sources.toml".into()));
            row.installed = found.and_then(|f| f.version);
            return row;
        }
        let (latest, page) = match latest() {
            Ok(l) => l,
            Err(e) => return failed(e, found.and_then(|f| f.version)),
        };
        row.news = page.clone();
        let mut found = found;
        if let Some(f) = &mut found {
            if let (Some(file), Some(inner)) = (&f.search, &self.version_in) {
                match appimage::contains(file, inner, &self.normalize(&latest), self.exact) {
                    Ok((true, _)) => f.version = Some(latest.clone()),
                    // Not the latest. A version from the file name or an old record is still worth
                    // comparing (it may be newer than upstream); one equal to the latest is contradicted.
                    // Next best: a version inside the file shaped like the latest one.
                    // Without either, Housekeeper only knows the build differs, not whether it's older.
                    Ok((false, inside)) => {
                        let differs = |v: &String| !self.same_version(v, &latest);
                        let v = f.version.take().filter(differs).or_else(|| inside.filter(differs));
                        f.version = Some(v.unwrap_or_else(|| "different build".into()));
                    }
                    Err(e) => return failed(format!("couldn't search {inner}: {e}"), f.version.clone()),
                }
            }
        }
        let get_cmd = format!("housekeeper get {}", shell_word(&self.name));
        row = match found {
            None => {
                row.status = Status::NotInstalled;
                row.latest = Some(crate::util::shown(&latest, self.exact));
                row.fix = Some(if self.can_get() { get_cmd.clone() } else { page.clone().unwrap_or_default() })
                    .filter(|f| !f.is_empty());
                row
            }
            Some(Found { version: None, .. }) => {
                row.status = Status::Unknown;
                row.latest = Some(crate::util::shown(&latest, self.exact));
                let mark = format!("`housekeeper mark {} <version>`", shell_word(&self.name));
                row.note = Some(if self.can_get() {
                    format!("installed version unknown. Run `{get_cmd}` once, or {mark}.")
                } else {
                    format!("installed version unknown. Record it with {mark}.")
                });
                row
            }
            Some(Found { version: Some(v), .. }) => {
                // RPM repos publish version-release; compare by RPM's rules whatever the install kind
                // (a missing release on one side is ignored).
                if self.rpm_repo.is_some() {
                    // A version read elsewhere than RPM may carry a "v" the repo doesn't, or the reverse.
                    let (a, b) = if kind == "rpm" { (v.clone(), latest.clone()) } else { (strip_v(&v), strip_v(&latest)) };
                    let order = Some(crate::util::rpm_compare(&a, &b));
                    row.versions_by(&v, &latest, self.exact, order)
                } else {
                    row.versions(&v, &latest, self.exact)
                }
            }
        };
        if row.status == Status::Update {
            row.fix = self.fix.clone().or_else(|| if self.can_get() { Some(get_cmd) } else { page });
        }
        if row.note.is_none() {
            row.note = self.note.clone();
        }
        row
    }
}

/// The program an `installed_cmd` runs.
fn cmd_program(cmd: &str) -> PathBuf {
    expand(cmd.split_whitespace().next().unwrap_or_default())
}

/// Run an `installed_cmd` and take the first version it prints.
fn version_from_cmd(cmd: &str) -> Result<String, String> {
    let args: Vec<&str> = cmd.split_whitespace().skip(1).collect();
    let out = crate::util::run(15, &cmd_program(cmd).to_string_lossy(), &args)?;
    first_version(&out).ok_or_else(|| format!("`{cmd}` printed no version"))
}

/// The first word that is a dotted version: "OpenRGB 0.9+ (1.0rc2)" -> "0.9+".
fn first_version(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| strip_v(w.trim_matches(['(', ')', ',', ';', ':'])))
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.'))
}

/// The version in a path, looking from the file up: ".../claude-desktop-3.6556.2/usr/bin/x" -> "3.6556.2".
fn version_in_path(path: &Path) -> Option<String> {
    path.iter().rev().find_map(|c| appimage::version_in_name(&c.to_string_lossy()))
}

/// Quote a name for the shell if it needs it.
pub fn shell_word(s: &str) -> String {
    let s = s.to_lowercase();
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        s
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_apps_give_way_to_the_users_own() {
        let known = parse(CATALOG).unwrap().app;
        assert!(known.iter().all(App::has_source));
        let dir = std::env::temp_dir().join(format!("housekeeper-catalog-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("v/tool-1.2.3/bin")).unwrap();
        std::fs::write(dir.join("v/tool-1.2.3/bin/tool"), "").unwrap();
        let link = dir.join("tool");
        let _ = std::os::unix::fs::symlink(dir.join("v/tool-1.2.3/bin/tool"), &link);
        let app = |name: &str, link: &Path| App {
            name: name.into(),
            installed_link: Some(link.to_string_lossy().into_owned()),
            github: Some("a/b".into()),
            ..Default::default()
        };
        let mut cfg = Config::default();
        add_catalog(&mut cfg, vec![app("Tool", &link), app("Gone", &dir.join("gone"))]);
        assert_eq!(cfg.app.len(), 1, "only what is installed");
        assert_eq!(cfg.app[0].detected_version(&State::new()), Some(Some("1.2.3".into())));
        add_catalog(&mut cfg, vec![app("tool", &link), app("Same file", &link)]);
        assert_eq!(cfg.app.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_versions_from_output_and_paths() {
        assert_eq!(first_version("OpenRGB 0.9+ (1.0rc2), for controlling").as_deref(), Some("0.9+"));
        assert_eq!(first_version("opencode v2.6.6\n").as_deref(), Some("2.6.6"));
        assert_eq!(first_version("no version"), None);
        let v = |p: &str| version_in_path(Path::new(p));
        assert_eq!(v("/h/.codex/releases/0.179.0-x86_64-unknown-linux-musl/bin/codex").as_deref(), Some("0.179.0"));
        assert_eq!(v("/h/claude/versions/2.1.355").as_deref(), Some("2.1.355"));
        assert_eq!(v("/usr/bin/codex"), None);
    }


    #[test]
    fn flags_a_newer_unapproved_version() {
        let app = App {
            name: "Example Chat".into(),
            json_url: Some("https://x/a.json".into()),
            json_pointer: Some("/v".into()),
            ahead_json_url: Some("https://x/b.json".into()),
            ahead_json_pointer: Some("/v".into()),
            ahead_note: Some("Wait for Testlab.".into()),
            ..Default::default()
        };
        let row = |installed: &str, latest: &str| Row::new("Example Chat", "appimage").versions(installed, latest, false);
        // Up to date with the main source, but the other one is ahead: flagged, with no button.
        let r = app.flag_ahead(row("0.1.0.2498", "0.1.0.2498"), Some("2.0.101081".into()));
        assert_eq!((r.status, r.latest.as_deref(), r.fix, r.note.as_deref()), (Status::Update, Some("2.0.101081"), None, Some("Wait for Testlab.")));
        // Not ahead, unreadable, or a real update from the main source: left alone.
        assert_eq!(app.flag_ahead(row("2.0.1", "2.0.1"), Some("2.0.1".into())).status, Status::UpToDate);
        assert_eq!(app.flag_ahead(row("2.0.1", "2.0.1"), None).status, Status::UpToDate);
        let update = app.flag_ahead(row("1.0", "2.0").fix("run it"), Some("3.0".into()));
        assert_eq!((update.latest.as_deref(), update.fix.as_deref()), (Some("2.0"), Some("run it")));
        // Config rules.
        let ok = "[[app]]\nname = \"A\"\ninstalled_version = \"1\"\njson_url = \"https://x\"\njson_pointer = \"/v\"\n";
        assert!(parse(&format!("{ok}ahead_json_url = \"https://y\"\nahead_json_pointer = \"/v\"\nahead_note = \"n\"\n")).is_ok());
        assert!(parse(&format!("{ok}ahead_json_url = \"https://y\"\n")).is_err());
        assert!(parse(&format!("{ok}ahead_json_url = \"http://y\"\nahead_json_pointer = \"/v\"\n")).is_err());
        assert!(parse(&format!("{ok}ahead_note = \"n\"\n")).is_err());
    }

    #[test]
    fn reads_old_and_new_state() {
        let state: State =
            serde_json::from_str(r#"{"my app": "1.1.3", "example": {"version": "0.2.51", "size": 10, "modified": 20}}"#)
                .unwrap();
        assert_eq!(state["my app"], Recorded::Version("1.1.3".into()));
        assert_eq!(state["example"], Recorded::File { version: "0.2.51".into(), size: 10, modified: 20 });
    }

    #[test]
    fn damaged_state_is_an_error() {
        let dir = std::env::temp_dir().join(format!("housekeeper-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("installed.json");
        std::fs::write(&p, "{not json").unwrap();
        assert!(read_state(&p).is_err());
        std::fs::write(&p, "").unwrap();
        assert!(read_state(&p).unwrap().is_empty());
        assert!(read_state(&dir.join("missing.json")).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_tied_versions_expire_when_the_file_changes() {
        let dir = std::env::temp_dir().join(format!("housekeeper-fp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("Example-0.2.50-linux-x64.AppImage");
        std::fs::write(&f, b"new build").unwrap();
        let (size, modified) = fingerprint(&f).unwrap();
        let app = App { name: "Example".into(), ..Default::default() };
        let mut state = State::new();
        state.insert("example".into(), Recorded::File { version: "0.2.51".into(), size, modified });
        assert_eq!(app.remembered(&state, Some(&f)).as_deref(), Some("0.2.51"));
        std::fs::write(&f, b"replaced by hand").unwrap();
        assert_eq!(app.remembered(&state, Some(&f)), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn validates_config() {
        assert!(parse(DEFAULT_CONFIG).is_ok());
        assert!(parse("[[app]]\nname = \"A\"\ninstalled_version = \"1\"\njson_url = \"https://x\"\n").is_err());
        let ok = "[[app]]\nname = \"A\"\ninstalled_version = \"1\"\n";
        assert!(parse(ok).is_ok());
        assert!(parse(&format!("{ok}github = \"https://github.com/o/r\"\n")).is_err());
        assert!(parse(&format!("{ok}json_url = \"https://x\"\njson_pointer = \"version\"\n")).is_err());
        assert!(parse(&format!("{ok}json_url = \"http://x\"\njson_pointer = \"/version\"\n")).is_err());
        assert!(parse(&format!("{ok}github = \"o/r\"\nasset = \"x86_64.AppImage\"\n")).is_err());
        assert!(parse("[[app]]\nname = \"A\"\ngithub = \"o/r\"\n").is_err());
        assert!(parse("[[app]]\nname = \"A\"\ninstalled_version = \"1\"\n[[app]]\nname = \"a\"\ninstalled_version = \"1\"\n").is_err());
        assert!(parse("[[app]]\nname = \"A\"\nasset = \"x.AppImage\"\n").is_err());
        assert!(parse("ignored = []\n").is_err());
        assert!(parse("[[app]]\nname = \"A\"\ngithub = \"o/r\"\nrpm_repo = \"https://x\"\ninstalled_rpm = \"a\"\n").is_err());
        assert!(parse(&format!("{ok}github = \"o/r/\"\n")).is_err());
        assert!(parse(&format!("{ok}github = \"o/r\"\nasset = \" \"\n")).is_err());
        assert!(parse(&format!("{ok}github = \"o/r\"\nasset = \"x86_64.tar.gz\"\n")).is_ok());
    }

    #[test]
    fn checks_against_a_given_latest_version() {
        let state = State::new();
        let status = |app: App, latest: &str| app.check_with(&state, || Ok((latest.to_string(), None))).status;
        let app = |installed: &str, exact: bool| App {
            name: "A".into(),
            installed_version: Some(installed.into()),
            github: Some("o/r".into()),
            exact,
            ..Default::default()
        };
        assert_eq!(status(app("beta-2.0", true), "beta-2.0"), Status::UpToDate);
        assert_eq!(status(app("2.0", true), "beta-2.0"), Status::Update);
        assert_eq!(status(app("1.0", false), "t3code-v1.0"), Status::UpToDate);
        assert_eq!(status(app("1.1", false), "v1.0"), Status::UpToDate);
        // An RPM repo's "v" tag against a version that didn't come from RPM.
        let rpm = App { rpm_repo: Some("https://x".into()), rpm_name: Some("terminal".into()), github: None, ..app("0.2026.12.02", false) };
        assert_eq!(status(rpm, "v0.2026.12.09"), Status::Update);
        assert!(!app("beta-2.0", true).same_version("vbeta-2.0", "beta-2.0"));
        assert_eq!(app("beta-2.0", true).normalize("beta-2.0"), "beta-2.0");
        assert_eq!(app("1", false).normalize("t3code-v0.1.15"), "0.1.15");
        // A missing app keeps the full build ID as its latest version (and it's what `version_in` searches for).
        let missing = |exact| App { name: "A".into(), github: Some("o/r".into()), exact, ..Default::default() };
        let latest = |app: App| app.check_with(&state, || Ok(("build-2026.12.09".into(), None))).latest;
        assert_eq!(latest(missing(true)).as_deref(), Some("build-2026.12.09"));
        assert_eq!(latest(missing(false)).as_deref(), Some("2026.12.09"));
    }

    #[test]
    fn toggles_ignore_and_keeps_comments() {
        let off = set_ignored(DEFAULT_CONFIG, "Firefox", true).unwrap();
        assert!(off.contains("# Names or Flatpak IDs to leave out of the report.\nignore = [\"Firefox\"]\n"), "{off}");
        // Only that line changed.
        let changed: Vec<(&str, &str)> = DEFAULT_CONFIG.lines().zip(off.lines()).filter(|(a, b)| a != b).collect();
        assert_eq!(changed, vec![("ignore = []", "ignore = [\"Firefox\"]")]);
        assert_eq!(off.lines().count(), DEFAULT_CONFIG.lines().count());
        let two = set_ignored(&off, "org.gimp.GIMP", true).unwrap();
        assert!(two.contains("ignore = [\"Firefox\", \"org.gimp.GIMP\"]"), "{two}");
        assert_eq!(set_ignored(&two, "firefox", true).unwrap(), two, "already ignored, any case");
        assert_eq!(parse(&two).unwrap().ignore, vec!["Firefox", "org.gimp.GIMP"]);
        // Ticking both again gives back the file exactly.
        let back = set_ignored(&set_ignored(&two, "FIREFOX", false).unwrap(), "org.gimp.GIMP", false).unwrap();
        assert_eq!(back, DEFAULT_CONFIG);
        // A list written over several lines, with its own comments, keeps them.
        let multi = "# top\nignore = [\n  \"a\", # why a\n  \"b\",\n]\n";
        let out = set_ignored(multi, "a", false).unwrap();
        assert!(out.starts_with("# top\nignore = [") && out.contains("\"b\""), "{out}");
        assert_eq!(parse(&set_ignored(multi, "c", true).unwrap()).unwrap().ignore, vec!["a", "b", "c"]);
        // No `ignore` key yet.
        assert_eq!(parse(&set_ignored("# hi\n", "x", true).unwrap()).unwrap().ignore, vec!["x"]);
        assert!(set_ignored("ignore = [", "x", true).is_err(), "a broken file isn't touched");
    }

    #[test]
    fn saves_through_symlinks_and_refuses_bad_files() {
        let dir = std::env::temp_dir().join(format!("housekeeper-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dotfiles")).unwrap();
        let real = dir.join("dotfiles/sources.toml");
        std::fs::write(&real, DEFAULT_CONFIG).unwrap();
        let link = dir.join("sources.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let text = set_ignored(DEFAULT_CONFIG, "Firefox", true).unwrap();
        save_text_to(&link, &text).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link stays a link");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), text);
        assert!(save_text_to(&link, "ignore = 3\n").is_err());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), text, "a file Housekeeper can't read is never saved");
        assert_eq!(std::fs::read_dir(dir.join("dotfiles")).unwrap().count(), 1, "no temp files left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn appends_apps_by_the_same_rules() {
        let app = App {
            name: "Foo".into(),
            installed_appimage: Some("~/Applications/Foo.AppImage".into()),
            github: Some("foo/foo".into()),
            asset: Some("x86_64.AppImage".into()),
            ..Default::default()
        };
        let out = add_app(DEFAULT_CONFIG, &app).unwrap();
        assert!(out.starts_with(DEFAULT_CONFIG), "everything before is kept as it was");
        assert_eq!(
            &out[DEFAULT_CONFIG.len()..],
            "\n[[app]]\nname = \"Foo\"\ninstalled_appimage = \"~/Applications/Foo.AppImage\"\ngithub = \"foo/foo\"\nasset = \"x86_64.AppImage\"\n"
        );
        let cfg = parse(&out).unwrap();
        assert_eq!(cfg.app.last().unwrap().name, "Foo");
        // The same checks as a hand-written entry.
        assert!(add_app(&out, &App { name: "foo".into(), ..app.clone() }).unwrap_err().contains("two apps are called"));
        let bad = App { github: Some("https://github.com/foo/foo".into()), ..app.clone() };
        assert!(add_app(DEFAULT_CONFIG, &bad).unwrap_err().contains("owner/repo"));
        let json = App { github: None, asset: None, json_url: Some("https://x/v.json".into()), json_pointer: Some("version".into()), ..app.clone() };
        assert!(add_app(DEFAULT_CONFIG, &json).unwrap_err().contains("json_pointer must start with /"));
        let nowhere = App { name: "Bar".into(), github: Some("a/b".into()), ..Default::default() };
        assert!(add_app(DEFAULT_CONFIG, &nowhere).unwrap_err().contains("installed_*"));
        // Into a file with no apps yet.
        let first = add_app("ignore = []\n", &app).unwrap();
        assert_eq!(parse(&first).unwrap().app.len(), 1);
        assert_eq!(parse(&add_app("", &app).unwrap()).unwrap().app.len(), 1);
        // A second app goes below the first, and a comment at the end stays above the new entry.
        let second = add_app(&out, &App { name: "Bar".into(), ..app.clone() }).unwrap();
        assert!(second.starts_with(&out) && second[out.len()..].starts_with("\n[[app]]\nname = \"Bar\"\n"), "{second}");
        let noted = format!("{out}\n# my note");
        let third = add_app(&noted, &App { name: "Bar".into(), ..app.clone() }).unwrap();
        assert!(third.starts_with(&format!("{noted}\n\n[[app]]\nname = \"Bar\"\n")), "{third}");
    }

    /// The starter file with its commented-out examples switched on, as its text says to do it.
    fn with_examples(text: &str) -> String {
        let code = |l: &str| l.strip_prefix('#').filter(|r| !r.is_empty() && !r.starts_with(' ')).map(String::from);
        text.lines().map(|l| code(l).unwrap_or_else(|| l.into()) + "\n").collect()
    }

    #[test]
    fn starter_file_tracks_nothing_and_its_examples_work() {
        let start = parse(DEFAULT_CONFIG).unwrap();
        assert!(start.app.is_empty() && start.ignore.is_empty());
        let names = |text: &str| parse(text).unwrap().app.into_iter().map(|a| a.name).collect::<Vec<_>>();
        assert_eq!(names(&with_examples(DEFAULT_CONFIG)), ["LocalSend", "Firefox", "kubectl"]);
        // They still work once an app was added and another ignored.
        let app = App { name: "Foo".into(), installed_rpm: Some("foo".into()), github: Some("foo/foo".into()), ..Default::default() };
        let used = set_ignored(&add_app(DEFAULT_CONFIG, &app).unwrap(), "Bar", true).unwrap();
        assert_eq!(names(&used), ["Foo"]);
        assert_eq!(names(&with_examples(&used)), ["LocalSend", "Firefox", "kubectl", "Foo"]);
    }

    #[test]
    fn reads_batched_rpm_output() {
        let out = "bash\t0\t5.3.15\t2.fc45\npackage nosuchpkg is not installed\nkernel\t0\t6.1\t1\nkernel\t0\t6.2\t1\n";
        let (map, ok) = parse_rpm_batch(&["bash", "nosuchpkg", "kernel"], out, "", false);
        assert!(ok);
        assert_eq!(map["bash"], vec![("0".into(), "5.3.15".into(), "2.fc45".into())]);
        assert_eq!(map["kernel"].len(), 2);
        assert!(!map.contains_key("nosuchpkg"));
        // A name RPM answers under another name, or any other complaint: look each one up instead.
        assert!(!parse_rpm_batch(&["glibc.x86_64"], "glibc\t0\t2.44\t2\n", "", true).1);
        assert!(!parse_rpm_batch(&["bash"], "", "error: rpmdb open failed\n", false).1);
        assert!(parse_rpm_batch(&["a"], "", "package a is not installed\n", false).1);
        assert_eq!(batch_rpm_versions(&[]), (HashMap::new(), true));
    }

    #[test]
    fn reads_versions_from_a_local_env() {
        let mut env = LocalEnv { flatpaks_loaded: true, rpms_loaded: true, ..Default::default() };
        env.flatpaks.insert("org.x.Fast".into(), Some("1.2".into()));
        env.flatpaks.insert("org.x.NoVer".into(), None);
        env.rpms.insert("terminal".into(), vec![("0".into(), "1.0".into(), "1".into()), ("1".into(), "0.9".into(), "2".into())]);
        let mut state = State::new();
        state.insert("nover".into(), Recorded::Version("3.0".into()));
        let found = |app: App| app.presence_with_env(&state, &env).map(|f| (f.kind, f.version));
        let fp = |name: &str, id: &str| App { name: name.into(), installed_flatpak: Some(id.into()), ..Default::default() };
        assert_eq!(found(fp("Fast", "org.x.Fast")), Some(("flatpak file", Some("1.2".into()))));
        assert_eq!(found(fp("NoVer", "org.x.NoVer")), Some(("flatpak file", Some("3.0".into()))));
        // Not in the list: not installed, and the next installed_* key is tried.
        let next = App { installed_version: None, installed_file: Some("/nonexistent/housekeeper-v".into()), ..fp("Gone", "org.x.Gone") };
        assert!(found(next).is_none());
        let rpm = |repo: Option<&str>| App { name: "Terminal".into(), installed_rpm: Some("terminal".into()), rpm_repo: repo.map(Into::into), rpm_name: Some("terminal".into()), ..Default::default() };
        assert_eq!(found(rpm(None)), Some(("rpm", Some("1.0".into()))));
        assert_eq!(found(rpm(Some("https://x"))), Some(("rpm", Some("1:0.9-2".into()))));
        let missing = App { installed_rpm: Some("nope".into()), ..rpm(None) };
        assert!(found(missing).is_none());
        // With a local env, the check gives the same answer as without one.
        let app = App { name: "A".into(), installed_version: Some("1.0".into()), ..Default::default() };
        let (a, b) = (app.check_with_env(&state, &env), app.check(&state));
        assert_eq!((a.status, a.installed, a.note), (b.status, b.installed, b.note));
    }

    #[test]
    fn takes_over_the_old_settings_once() {
        let base = std::env::temp_dir().join(format!("housekeeper-adopt-{}", std::process::id()));
        let (old, new) = (base.join("upcheck"), base.join("housekeeper"));
        adopt(&old, &new).unwrap();
        assert!(!new.exists(), "nothing to take over");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("sources.toml"), "mine").unwrap();
        adopt(&old, &new).unwrap();
        let read = |d: &std::path::Path| std::fs::read_to_string(d.join("sources.toml")).unwrap();
        assert_eq!((read(&old), read(&new)), ("mine".into(), "mine".into()));
        std::fs::write(new.join("sources.toml"), "changed").unwrap();
        adopt(&old, &new).unwrap();
        assert_eq!(read(&new), "changed", "never twice");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 2, "no half copy left");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn quotes_names() {
        assert_eq!(shell_word("Firefox"), "firefox");
        assert_eq!(shell_word("My App"), "'my app'");
        assert_eq!(shell_word("Bob's App"), r"'bob'\''s app'");
    }
}
