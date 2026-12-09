//! sources.toml: the apps upcheck can't find an update source for by itself,
//! plus a small state file that remembers versions upcheck installed.

use crate::appimage;
use crate::model::{Row, Status};
use crate::upstream;
use crate::util::{expand, run};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Deserialize, Default)]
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
    let base = std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| expand("~/.config"));
    base.join("upcheck/sources.toml")
}

fn state_path() -> PathBuf {
    let base = std::env::var("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|_| expand("~/.local/state"));
    base.join("upcheck/installed.json")
}

pub const DEFAULT_CONFIG: &str = include_str!("../sources.toml");

/// Load the config, writing the default one on first run.
pub fn load() -> Result<Config, String> {
    let path = config_path();
    if !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, DEFAULT_CONFIG).map_err(|e| e.to_string())?;
        eprintln!("Created {}", path.display());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub type State = BTreeMap<String, String>;

pub fn load_state() -> State {
    std::fs::read(state_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_state_version(name: &str, version: &str) -> Result<(), String> {
    let mut state = load_state();
    state.insert(name.to_lowercase(), version.to_string());
    let path = state_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

enum Presence {
    Missing,
    /// Installed; version if known.
    Found(Option<String>),
}

impl App {
    fn presence(&self, state: &State) -> Presence {
        let remembered = || state.get(&self.name.to_lowercase()).cloned();
        if let Some(v) = &self.installed_version {
            return Presence::Found(Some(v.clone()));
        }
        if let Some(id) = &self.installed_flatpak {
            if let Ok(info) = run(20, "flatpak", &["info", id]) {
                let v = info.lines().find_map(|l| l.trim().strip_prefix("Version:")).map(|v| v.trim().to_string());
                return Presence::Found(v.or_else(remembered));
            }
        }
        if let Some(p) = &self.installed_appimage {
            let path = expand(p);
            if path.exists() {
                return Presence::Found(appimage::inspect(&path).version.or_else(remembered));
            }
        }
        if let Some(pkg) = &self.installed_rpm {
            if let Ok(v) = run(20, "rpm", &["-q", "--qf", "%{VERSION}", pkg]) {
                return Presence::Found(Some(v.trim().to_string()));
            }
        }
        if let Some(p) = &self.installed_file {
            if let Ok(v) = std::fs::read_to_string(expand(p)) {
                return Presence::Found(Some(v.trim().to_string()));
            }
        }
        Presence::Missing
    }

    fn kind(&self) -> &'static str {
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
            let r = upstream::github(repo)?;
            return Ok((r.version, Some(r.page)));
        }
        if let (Some(url), Some(ptr)) = (&self.json_url, &self.json_pointer) {
            return Ok((upstream::json(url, ptr)?, None));
        }
        if let (Some(repo), Some(name)) = (&self.rpm_repo, self.rpm_name.as_ref().or(self.installed_rpm.as_ref())) {
            return Ok((upstream::rpm_repo(repo, name)?, None));
        }
        Err("no update source set (add github, json_url or rpm_repo)".into())
    }

    pub fn can_get(&self) -> bool {
        self.github.is_some() && self.asset.is_some()
    }

    pub fn check(&self, state: &State) -> Row {
        let mut row = Row::new(&self.name, self.kind());
        let has_source = self.github.is_some() || self.json_url.is_some() || self.rpm_repo.is_some();
        if !has_source {
            row.status = Status::NoSource;
            row.note = self.note.clone().or(Some("no update source set in sources.toml".into()));
            if let Presence::Found(v) = self.presence(state) {
                row.installed = v;
            }
            return row;
        }
        let presence = self.presence(state);
        let (latest, page) = match self.latest() {
            Ok(l) => l,
            Err(e) => return Row::error(&self.name, self.kind(), e),
        };
        let presence = match (presence, &self.version_in, &self.installed_appimage) {
            (Presence::Found(None), Some(inner), Some(file)) => {
                let found = appimage::contains(&expand(file), inner, latest.as_bytes());
                Presence::Found(Some(if found { latest.clone() } else { "older build".into() }))
            }
            (p, _, _) => p,
        };
        let get_cmd = format!("upcheck get {}", shell_word(&self.name));
        row = match presence {
            Presence::Missing => {
                row.status = Status::NotInstalled;
                row.latest = Some(crate::util::clean(&latest));
                row.fix = Some(if self.can_get() { get_cmd.clone() } else { page.clone().unwrap_or_default() })
                    .filter(|f| !f.is_empty());
                row
            }
            Presence::Found(None) => {
                row.status = Status::Unknown;
                row.latest = Some(crate::util::clean(&latest));
                row.note = Some(format!(
                    "installed version unknown. Run `{}` once, or `upcheck mark {} <version>`.",
                    if self.can_get() { get_cmd.as_str() } else { "upcheck get" },
                    shell_word(&self.name)
                ));
                row
            }
            Presence::Found(Some(v)) => row.versions(&v, &latest, self.exact),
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

/// Quote a name for the shell if it has spaces.
pub fn shell_word(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        s.to_lowercase()
    } else {
        format!("'{}'", s.to_lowercase())
    }
}
