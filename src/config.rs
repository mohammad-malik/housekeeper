//! sources.toml: the apps upcheck can't find an update source for by itself,
//! plus a small state file that remembers versions upcheck installed or was told.

use crate::appimage;
use crate::model::{Row, Status};
use crate::upstream;
use crate::util::{clean, expand, strip_v, xdg_dir};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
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

#[derive(Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub name: String,
    // Where it is installed. The first one found is used; none found = not installed.
    pub installed_flatpak: Option<String>,
    pub installed_appimage: Option<String>,
    pub installed_rpm: Option<String>,
    pub installed_file: Option<String>,
    pub installed_version: Option<String>,
    /// File inside the AppImage to search for the latest version string, for apps
    /// that don't state their version anywhere else, e.g. "usr/bin/EpicGamesLauncher".
    pub version_in: Option<String>,
    // Where new versions come from.
    pub github: Option<String>,
    /// Release file `upcheck get` downloads, matched by the end of its name, e.g. "x86_64.flatpak".
    pub asset: Option<String>,
    pub json_url: Option<String>,
    pub json_pointer: Option<String>,
    pub rpm_repo: Option<String>,
    pub rpm_name: Option<String>,
    /// Treat any difference as an update (for build IDs with hashes).
    #[serde(default)]
    pub exact: bool,
    pub fix: Option<String>,
    pub note: Option<String>,
}

pub fn config_path() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", "~/.config").join("upcheck/sources.toml")
}

fn state_path() -> PathBuf {
    xdg_dir("XDG_STATE_HOME", "~/.local/state").join("upcheck/installed.json")
}

pub fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", "~/.cache").join("upcheck")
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
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse(text: &str) -> Result<Config, String> {
    let cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    for app in &cfg.app {
        let n = &app.name;
        let problem = if n.trim().is_empty() {
            Some("an [[app]] has an empty name".to_string())
        } else if !seen.insert(n.to_lowercase()) {
            Some(format!("two apps are called \"{n}\""))
        } else if [&app.github, &app.json_url, &app.rpm_repo].iter().filter(|s| s.is_some()).count() > 1 {
            Some(format!("{n}: set only one of github, json_url and rpm_repo"))
        } else if app.json_url.is_some() != app.json_pointer.is_some() {
            Some(format!("{n}: json_url and json_pointer go together"))
        } else if app.rpm_repo.is_some() && app.rpm_name.is_none() && app.installed_rpm.is_none() {
            Some(format!("{n}: rpm_repo needs rpm_name or installed_rpm"))
        } else if app.asset.is_some() && app.github.is_none() {
            Some(format!("{n}: asset only works with github"))
        } else if app.version_in.is_some() && app.installed_appimage.is_none() {
            Some(format!("{n}: version_in only works with installed_appimage"))
        } else if app.github.as_deref().is_some_and(|g| {
            let parts: Vec<&str> = g.split('/').collect();
            parts.len() != 2 || parts.iter().any(|p| p.trim().is_empty() || p.contains(char::is_whitespace)) || g.contains(':')
        }) {
            Some(format!("{n}: github should be \"owner/repo\", not a URL"))
        } else if app.json_pointer.as_deref().is_some_and(|p| !p.starts_with('/')) {
            Some(format!("{n}: json_pointer must start with /, e.g. \"/version\""))
        } else if [&app.json_url, &app.rpm_repo].iter().any(|u| u.as_deref().is_some_and(|u| !u.starts_with("https://"))) {
            Some(format!("{n}: json_url and rpm_repo must be https:// addresses"))
        } else if [&app.installed_flatpak, &app.installed_appimage, &app.installed_rpm, &app.installed_file, &app.installed_version]
            .iter()
            .all(|k| k.is_none())
        {
            Some(format!("{n}: add an installed_* key so upcheck can find it"))
        } else if app.asset.as_deref().is_some_and(|a| a.to_lowercase().ends_with(".appimage")) && app.installed_appimage.is_none() {
            Some(format!("{n}: an AppImage asset needs installed_appimage, the path `upcheck get` installs to"))
        } else if app.asset.as_deref().is_some_and(|a| a.to_lowercase().ends_with(".flatpak")) && app.installed_flatpak.is_none() {
            Some(format!("{n}: a .flatpak asset needs installed_flatpak, so upcheck can find it after `upcheck get`"))
        } else if app.asset.as_deref().is_some_and(|a| a.trim().is_empty()) {
            Some(format!("{n}: asset is empty"))
        } else if app.installed_version.as_deref().is_some_and(|v| v.trim().is_empty()) {
            Some(format!("{n}: installed_version is empty"))
        } else if [&app.installed_appimage, &app.installed_file]
            .iter()
            .any(|p| p.as_deref().is_some_and(|p| !p.starts_with('/') && !p.starts_with("~/")))
        {
            Some(format!("{n}: installed_appimage and installed_file need a full path (starting with / or ~/)"))
        } else {
            None
        };
        if let Some(p) = problem {
            return Err(p);
        }
    }
    Ok(cfg)
}

/// A version upcheck remembers for an app.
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
    crate::util::writable_dir(dir).map_err(|e| format!("can't save upcheck's versions: {e}"))
}

/// Remember `version` for `name`, tied to `file` when given. Locked and written atomically,
/// so two `upcheck get` runs at once can't lose each other's entries.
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
        let failed = |kind, e: String| Some(Found { kind, error: Some(e), ..Default::default() });
        if let Some(v) = self.installed_version.as_deref().and_then(non_empty) {
            return Some(Found { kind: "app", version: Some(v), ..Default::default() });
        }
        if let Some(id) = &self.installed_flatpak {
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
        if let Some(p) = &self.installed_appimage {
            let path = expand(p);
            if path.is_file() {
                return Some(self.appimage_presence(state, path));
            }
        }
        if let Some(pkg) = &self.installed_rpm {
            match lookup("rpm", &["-q", "--qf", "%{EPOCHNUM}\t%{VERSION}\t%{RELEASE}\n", pkg]) {
                Ok(Some(out)) => {
                    // Compared with an RPM repo: the full epoch:version-release. Otherwise just the version.
                    let full = self.rpm_repo.is_some();
                    let v = out
                        .lines()
                        .filter_map(|l| {
                            let mut c = l.split('\t');
                            let (e, v, r) = (c.next(), c.next()?, c.next());
                            Some(if full { upstream::evr(e, v, r) } else { v.to_string() })
                        })
                        .max_by(|a, b| crate::util::rpm_compare(a, b));
                    return Some(Found { kind: "rpm", version: v, ..Default::default() });
                }
                Ok(None) => {}
                Err(e) => return failed("rpm", e),
            }
        }
        if let Some(p) = &self.installed_file {
            match std::fs::read_to_string(expand(p)) {
                Ok(v) => {
                    let version = non_empty(&v).or_else(|| self.remembered(state, None));
                    return Some(Found { kind: "app", version, ..Default::default() });
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return failed("app", format!("{p}: {e}")),
            }
        }
        None
    }

    /// Version of a tracked AppImage, most trustworthy source first:
    /// 1. a version the AppImage states itself (.desktop, package.json);
    /// 2. a version `upcheck get` / `mark` recorded for this exact file;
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
                "couldn't read {}: {e}. If the file is fine, record its version with `upcheck mark {} <version>`.",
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

    fn configured_kind(&self) -> &'static str {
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
        self.github.is_some() && self.asset.as_ref().is_some_and(installable)
    }

    /// The version upcheck would read for this app right now, without asking upstream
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
        self.check_with(state, || self.latest())
    }

    /// The check, with the latest version supplied by the caller (`get` already has it).
    pub fn check_with(&self, state: &State, latest: impl FnOnce() -> Result<(String, Option<String>), String>) -> Row {
        let has_source = self.github.is_some() || self.json_url.is_some() || self.rpm_repo.is_some();
        let found = self.presence(state);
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
        let mut found = found;
        if let Some(f) = &mut found {
            if let (Some(file), Some(inner)) = (&f.search, &self.version_in) {
                match appimage::contains(file, inner, &self.normalize(&latest), self.exact) {
                    Ok(true) => f.version = Some(latest.clone()),
                    // Not the latest. A version from the file name or an old record is still worth
                    // comparing (it may be newer than upstream); one equal to the latest is contradicted.
                    // Without one, upcheck only knows the build differs, not whether it's older.
                    Ok(false) => {
                        let differs = |v: &String| !self.same_version(v, &latest);
                        f.version = Some(f.version.take().filter(differs).unwrap_or_else(|| "different build".into()));
                    }
                    Err(e) => return failed(format!("couldn't search {inner}: {e}"), f.version.clone()),
                }
            }
        }
        let get_cmd = format!("upcheck get {}", shell_word(&self.name));
        row = match found {
            None => {
                row.status = Status::NotInstalled;
                row.latest = Some(self.normalize(&latest));
                row.fix = Some(if self.can_get() { get_cmd.clone() } else { page.clone().unwrap_or_default() })
                    .filter(|f| !f.is_empty());
                row
            }
            Some(Found { version: None, .. }) => {
                row.status = Status::Unknown;
                row.latest = Some(self.normalize(&latest));
                let mark = format!("`upcheck mark {} <version>`", shell_word(&self.name));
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
    fn reads_old_and_new_state() {
        let state: State =
            serde_json::from_str(r#"{"demo vpn": "1.1.3", "demoapp": {"version": "0.2.51", "size": 10, "modified": 20}}"#)
                .unwrap();
        assert_eq!(state["demo vpn"], Recorded::Version("1.1.3".into()));
        assert_eq!(state["demoapp"], Recorded::File { version: "0.2.51".into(), size: 10, modified: 20 });
    }

    #[test]
    fn damaged_state_is_an_error() {
        let dir = std::env::temp_dir().join(format!("upcheck-test-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("upcheck-fp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("DemoApp-0.2.50-linux-x64.AppImage");
        std::fs::write(&f, b"new build").unwrap();
        let (size, modified) = fingerprint(&f).unwrap();
        let app = App { name: "DemoApp".into(), ..Default::default() };
        let mut state = State::new();
        state.insert("demoapp".into(), Recorded::File { version: "0.2.51".into(), size, modified });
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
        let rpm = App { rpm_repo: Some("https://x".into()), rpm_name: Some("warp".into()), github: None, ..app("0.2026.12.02", false) };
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
    fn quotes_names() {
        assert_eq!(shell_word("DemoMusic"), "demomusic");
        assert_eq!(shell_word("Demo VPN"), "'demo vpn'");
        assert_eq!(shell_word("Bob's App"), r"'bob'\''s app'");
    }
}
