//! One result line per app.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Update,
    NotInstalled,
    Unknown,
    NoSource,
    Error,
    UpToDate,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Row {
    pub name: String,
    /// Where the app came from: flatpak, appimage, brew, rpm, system...
    pub kind: String,
    pub installed: Option<String>,
    pub latest: Option<String>,
    pub status: Status,
    /// A command or link that applies the update.
    pub fix: Option<String>,
    pub note: Option<String>,
    /// A page that says what changed in the latest version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<String>,
    /// The check ran but couldn't confirm everything (e.g. a container's package lists were stale):
    /// its updates are real, but more may be waiting. Counts as a failed check in the summary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// The app's icon file (PNG or SVG), for the window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<std::path::PathBuf>,
    /// How to uninstall it; `None` when Housekeeper can't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove: Option<crate::remove::Removal>,
    /// The window's sidebar category; filled in by the window (see `category.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

impl Row {
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Row {
        Row {
            name: name.into(),
            kind: kind.into(),
            installed: None,
            latest: None,
            status: Status::Unknown,
            fix: None,
            note: None,
            news: None,
            partial: false,
            icon: None,
            remove: None,
            category: None,
        }
    }

    pub fn error(name: impl Into<String>, kind: impl Into<String>, msg: impl Into<String>) -> Row {
        let mut r = Row::new(name, kind);
        r.status = Status::Error;
        r.note = Some(msg.into());
        r
    }

    /// Set installed and latest versions and work out the status.
    /// With `exact`, any difference counts as an update (for build IDs with hashes).
    pub fn versions(self, installed: &str, latest: &str, exact: bool) -> Row {
        let order = crate::util::compare(installed, latest);
        self.versions_by(installed, latest, exact, order)
    }

    /// Like `versions`, with the order worked out by the caller (e.g. RPM's rules).
    pub fn versions_by(mut self, installed: &str, latest: &str, exact: bool, order: Option<Ordering>) -> Row {
        use crate::util::{has_number, shown, strip_v};
        // Build IDs are shown as they are; other versions without a name prefix or build metadata.
        let show = |v: &str| shown(v, exact);
        self.installed = Some(show(installed));
        self.latest = Some(show(latest));
        self.status = if exact {
            // Build IDs: only a leading "v" is ignored, so "beta-2.0" and "stable-2.0" differ.
            if strip_v(installed) == strip_v(latest) { Status::UpToDate } else { Status::Update }
        } else if !has_number(latest) {
            // A tag like "continuous" can't be ordered, and the same text may hide a new build:
            // never call it current or out of date.
            self.status = Status::Error;
            self.note = Some(format!(
                "the latest version \"{}\" has no number, so Housekeeper can't tell whether it changed. \
                 If it is a build ID that changes with every release, track the app in sources.toml with `exact = true`.",
                latest.trim()
            ));
            return self;
        } else {
            match order {
                Some(Ordering::Less) => Status::Update,
                Some(_) => Status::UpToDate,
                None => Status::Update, // formats differ: flag it rather than hide it
            }
        };
        self
    }

    pub fn fix(mut self, fix: impl Into<String>) -> Row {
        self.fix = Some(fix.into());
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Row {
        self.note = Some(note.into());
        self
    }

    /// The update is already downloaded and only needs a restart (see `system::restart_text`).
    pub fn needs_restart(&self) -> bool {
        self.status == Status::Update && self.fix.as_deref().is_some_and(|f| f.starts_with("Restart the computer"))
    }

    /// Uninstalled already, but still here until a restart.
    pub fn leaving(&self) -> bool {
        self.needs_restart() && self.latest.is_none()
    }

    /// What a button for this row should do, worked out from its fix text.
    pub fn action(&self) -> Action {
        let Some(fix) = self.fix.as_deref().map(str::trim).filter(|f| !f.is_empty()) else { return Action::None };
        let url = fix.split_whitespace().find(|w| w.starts_with("https://")).map(|u| u.trim_end_matches(['.', ',']));
        let prose = fix.starts_with(|c: char| c.is_ascii_uppercase());
        if fix.starts_with("https://") || prose {
            return url.map(|u| Action::Open(u.to_string())).unwrap_or(Action::None);
        }
        // ujust recipes and firmware updates can ask questions, so they get a terminal.
        if fix.starts_with("ujust") || fix.starts_with("fwupdmgr") {
            return Action::Terminal(fix.to_string());
        }
        // rpm-ostree asks polkit itself (on Bazzite the desktop user needs no password),
        // so a leading sudo isn't needed and it runs in the window.
        if let Some(rest) = fix.strip_prefix("sudo ").map(str::trim_start).filter(|r| r.starts_with("rpm-ostree")) {
            return Action::Run(rest.to_string());
        }
        // Anything else that needs root runs in the window behind one password prompt.
        if fix.contains("sudo ") {
            return Action::Admin(fix.replace("sudo ", ""));
        }
        Action::Run(fix.to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Run in the background (no password needed).
    Run(String),
    /// Needs root: run in the background as root, after one password prompt (pkexec).
    Admin(String),
    /// May ask questions: run in a terminal window.
    Terminal(String),
    /// Open a download page.
    Open(String),
    None,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_fix(f: &str) -> Action {
        Row::new("x", "y").fix(f).action()
    }

    #[test]
    fn picks_actions() {
        assert_eq!(with_fix("housekeeper get demomusic"), Action::Run("housekeeper get demomusic".into()));
        let file = "housekeeper get '/home/me/My Apps/App.AppImage'";
        assert_eq!(with_fix(file), Action::Run(file.into()));
        assert_eq!(with_fix("flatpak update --user -y a.b"), Action::Run("flatpak update --user -y a.b".into()));
        assert_eq!(with_fix("ujust update"), Action::Terminal("ujust update".into()));
        assert_eq!(with_fix("sudo rpm-ostree update --install x"), Action::Run("rpm-ostree update --install x".into()));
        assert_eq!(with_fix("rpm-ostree upgrade"), Action::Run("rpm-ostree upgrade".into()));
        assert_eq!(with_fix("distrobox upgrade box"), Action::Run("distrobox upgrade box".into()));
        assert_eq!(with_fix("sudo dnf upgrade -y x"), Action::Admin("dnf upgrade -y x".into()));
        assert_eq!(with_fix("Restart the computer to finish installing 45.20261207."), Action::None);
        assert_eq!(
            with_fix("Re-run the Nightly installer: https://github.com/a/b"),
            Action::Open("https://github.com/a/b".into())
        );
        assert_eq!(with_fix("Open the app. If it doesn't, download: https://x.y/z."), Action::Open("https://x.y/z".into()));
    }

    #[test]
    fn exact_ignores_v_prefix() {
        assert_eq!(Row::new("x", "y").versions("v1.2", "1.2", true).status, Status::UpToDate);
        assert_eq!(Row::new("x", "y").versions("1.2-abc", "1.2-abd", true).status, Status::Update);
        assert_eq!(Row::new("x", "y").versions("older build", "1.2", false).status, Status::Update);
        assert_eq!(Row::new("x", "y").versions("1.0", "continuous", false).status, Status::Error);
        assert_eq!(Row::new("x", "y").versions("continuous", "continuous", true).status, Status::UpToDate);
        assert_eq!(Row::new("x", "y").versions("continuous", "continuous", false).status, Status::Error);
        assert_eq!(Row::new("x", "y").versions("beta-2.0", "stable-2.0", true).status, Status::Update);
        let r = Row::new("x", "y").versions("beta-2.0", "beta-2.0", true);
        assert_eq!((r.status, r.latest.as_deref()), (Status::UpToDate, Some("beta-2.0")));
        assert_eq!(Row::new("x", "y").versions("1.0", "t3code-v1.1", false).latest.as_deref(), Some("1.1"));
        // The caller's order wins (RPM: dropping a "v" is a real change).
        let r = Row::new("x", "y").versions_by("v1.0-1", "1.0-1", false, Some(Ordering::Less));
        assert_eq!(r.status, Status::Update);
    }
}
