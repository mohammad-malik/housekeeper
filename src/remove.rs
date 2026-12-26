//! Uninstalling: what an app consists of, and the command that takes it off this computer.
//! Files go to the trash, never straight off the disk, so a mistake can be put back.

use crate::config::App;
use crate::icons::desktop_value;
use crate::model::{Row, Status};
use crate::util::{expand, home, run, shell_quote};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What to take away to uninstall a row's app.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Removal {
    Flatpak { id: String, branch: Option<String>, user: bool },
    AppImage { path: PathBuf },
    /// A package layered on the system image.
    Rpm { package: String },
}

/// What a question about uninstalling has to say.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub removal: Removal,
    /// What goes, one line each.
    pub goes: Vec<String>,
    /// The folder with the app's settings and saved data, where Housekeeper knows it for certain.
    pub data: Option<PathBuf>,
}

impl Removal {
    /// The shell command that uninstalls it. `data` is a settings folder to move to the trash too.
    pub fn command(&self, data: Option<&Path>) -> String {
        match self {
            Removal::Flatpak { id, branch, user } => {
                let scope = if *user { "--user" } else { "--system" };
                let app = branch.as_ref().map_or(id.clone(), |b| format!("{id}//{b}"));
                let then = data.map(|d| format!(" && gio trash {}", shell_quote(&d.to_string_lossy()))).unwrap_or_default();
                format!("flatpak uninstall {scope} -y {}{then}", shell_quote(&app))
            }
            Removal::AppImage { path } => format!("housekeeper uninstall --yes {}", shell_quote(&path.to_string_lossy())),
            Removal::Rpm { package } => format!("rpm-ostree uninstall {}", shell_quote(package)),
        }
    }

    pub fn plan(&self) -> Plan {
        let mut data = None;
        let goes = match self {
            Removal::Flatpak { id, .. } => {
                data = Some(home().join(".var/app").join(id)).filter(|d| d.is_dir());
                vec!["Flatpak removes the app. You can install it again later.".into()]
            }
            Removal::AppImage { path } => {
                let parts = Parts::of(path, &home());
                let mut goes = vec![format!("To the trash, where you can put it back: {}", tilde(path))];
                if !parts.entries.is_empty() {
                    let names: Vec<String> = parts.entries.iter().map(|(_, n)| n.clone()).collect();
                    goes.push(match &names[..] {
                        [_] => "Its menu entry goes too.".into(),
                        _ => format!("Its menu entries go too: {}", names.join(", ")),
                    });
                }
                if parts.old.is_some() {
                    goes.push("So does the previous version Housekeeper kept.".into());
                }
                goes
            }
            Removal::Rpm { .. } => vec!["It is part of the system until you restart the computer. Then it is gone.".into()],
        };
        Plan { removal: self.clone(), goes, data }
    }
}

fn tilde(path: &Path) -> String {
    // On an atomic system /home is a link to /var/home, and paths come in both forms.
    let homes = [Some(home()), home().canonicalize().ok()];
    let inside = homes.into_iter().flatten().find_map(|h| path.strip_prefix(h).ok().map(|p| format!("~/{}", p.display())));
    inside.unwrap_or_else(|| path.display().to_string())
}

/// How a tracked app is uninstalled, going by how the check found it. RPMs are left to
/// `note_restart`, which knows whether the package is layered or part of the system image.
pub fn tracked(app: &App, row: &Row) -> Option<Removal> {
    if row.status == Status::NotInstalled {
        return None;
    }
    match row.kind.as_str() {
        "flatpak file" => {
            let id = app.installed_flatpak.clone()?;
            // The user's own copy wins, as it does when Flatpak starts the app.
            let own = crate::util::xdg_dir("XDG_DATA_HOME", "~/.local/share").join("flatpak/app").join(&id).is_dir();
            (own || Path::new("/var/lib/flatpak/app").join(&id).is_dir()).then_some(Removal::Flatpak { id, branch: None, user: own })
        }
        "appimage" => Some(expand(app.installed_appimage.as_deref()?)).filter(|p| p.is_file()).map(|path| Removal::AppImage { path }),
        _ => None,
    }
}

/// Everything on disk that belongs to one AppImage.
#[derive(Debug, Default)]
struct Parts {
    /// The file, and the link to it where that is what Housekeeper was given.
    app: Vec<PathBuf>,
    /// The version kept by `housekeeper get`.
    old: Option<PathBuf>,
    /// Menu, desktop and start-at-login entries that run it, with their names.
    entries: Vec<(PathBuf, String)>,
    /// Icons only those entries use, and links to the app in the user's program folders.
    rest: Vec<PathBuf>,
}

impl Parts {
    fn of(path: &Path, home: &Path) -> Parts {
        let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let same = |p: &Path| p == path || p.canonicalize().is_ok_and(|p| p == real);
        let files = |dir: &str| -> Vec<PathBuf> { std::fs::read_dir(home.join(dir)).into_iter().flatten().flatten().map(|e| e.path()).collect() };
        let mut app = vec![path.to_path_buf()];
        // Never through a linked folder: that is the same file under another name.
        if path.is_symlink() {
            app.push(real.clone());
        }
        let mut old = real.clone().into_os_string();
        old.push(".old");
        let old = Some(PathBuf::from(old)).filter(|p| p.is_file());

        let (mut entries, mut icons, mut others) = (vec![], vec![], vec![]);
        for file in [".local/share/applications", ".config/autostart", "Desktop"].into_iter().flat_map(files) {
            if file.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let icon = desktop_value(&text, "Icon").map(PathBuf::from);
            let runs = desktop_value(&text, "Exec").and_then(|e| crate::scan::exec_program(&e));
            if runs.is_some_and(|p| Path::new(&p).is_absolute() && same(Path::new(&p))) {
                let name = desktop_value(&text, "Name").unwrap_or_else(|| file.file_stem().unwrap_or_default().to_string_lossy().into_owned());
                entries.push((file, name));
                icons.extend(icon);
            } else {
                others.extend(icon);
            }
        }
        entries.sort();
        let own_icons = home.join(".local/share/icons");
        icons.sort();
        icons.dedup();
        let mut rest: Vec<PathBuf> = icons.into_iter().filter(|i| i.starts_with(&own_icons) && i.is_file() && !others.contains(i)).collect();
        rest.extend([".local/bin", "bin"].into_iter().flat_map(files).filter(|p| p.is_symlink() && p != path && same(p)));
        Parts { app, old, entries, rest }
    }

    fn all(self) -> impl Iterator<Item = PathBuf> {
        self.app.into_iter().chain(self.old).chain(self.entries.into_iter().map(|(p, _)| p)).chain(self.rest)
    }
}

/// Move an AppImage and what belongs to it to the trash. The app goes first: if that fails,
/// nothing else is touched.
pub fn appimage(path: &Path) -> Result<(), String> {
    appimage_in(path, &home(), |p| run(60, "gio", &["trash", "--", &p.to_string_lossy()]).map(drop))
}

fn appimage_in(path: &Path, home: &Path, trash: impl Fn(&Path) -> Result<(), String>) -> Result<(), String> {
    if !crate::scan::is_appimage(path) || !path.is_file() {
        return Err(format!("{} is not an AppImage file", path.display()));
    }
    // An absolute path, so entries that name the app in full are found.
    let path = &std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut failed = vec![];
    for (i, part) in Parts::of(path, home).all().enumerate() {
        match trash(&part) {
            Ok(()) => println!("Moved to the trash: {}", part.display()),
            Err(e) if i == 0 => return Err(e),
            // Something that tidies up menu entries by itself may have been quicker.
            Err(_) if part.symlink_metadata().is_err() => {}
            Err(e) => failed.push(e),
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("the app is in the trash, but this was left behind: {}", failed.join("; "))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up home folder, removed at the end.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Home {
            let dir = std::env::temp_dir().join(format!("housekeeper-remove-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Home(dir.canonicalize().unwrap())
        }

        fn file(&self, path: &str, text: &str) -> PathBuf {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Two apps side by side: Good (to uninstall) and Other (to leave alone).
    fn two_apps(h: &Home) -> (PathBuf, Vec<PathBuf>, Vec<PathBuf>) {
        let good = h.file("Applications/My Good.AppImage", "good");
        let other = h.file("Applications/Other.AppImage", "other");
        let old = h.file("Applications/My Good.AppImage.old", "older");
        let icon = h.file(".local/share/icons/appimage-launchers/good.png", "png");
        let shared = h.file(".local/share/icons/shared.png", "png");
        let outside = h.file("Pictures/mine.png", "png");
        let entry = |exec: String, icon: &Path, name: &str| format!("[Desktop Entry]\nName={name}\nExec={exec}\nIcon={}\n", icon.display());
        let menu = h.file(".local/share/applications/good.desktop", &entry(format!("\"{}\" %U", good.display()), &icon, "Good"));
        let game = h.file(".local/share/applications/game.desktop", &entry(format!("env A=1 \"{}\" --play", good.display()), &shared, "A Game"));
        let start = h.file(".config/autostart/good.desktop", &entry(format!("\"{}\"", good.display()), &outside, "Good"));
        let theirs = h.file(".local/share/applications/other.desktop", &entry(other.display().to_string(), &shared, "Other"));
        std::fs::create_dir_all(h.0.join(".local/bin")).unwrap();
        let link = h.0.join(".local/bin/good");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        let script = h.file(".local/bin/run-good", "#!/bin/sh\n");
        (good.clone(), vec![good, old, menu, game, start, icon, link], vec![other, shared, outside, theirs, script])
    }

    #[test]
    fn an_appimage_goes_with_what_belongs_to_it_and_nothing_else() {
        let h = Home::new("all");
        let (good, goes, stays) = two_apps(&h);
        appimage_in(&good, &h.0, |p| std::fs::remove_file(p).map_err(|e| e.to_string())).unwrap();
        for p in goes {
            assert!(p.symlink_metadata().is_err(), "{} should be gone", p.display());
        }
        for p in stays {
            assert!(p.exists(), "{} should stay", p.display());
        }
    }

    #[test]
    fn nothing_is_touched_when_the_app_itself_cant_go() {
        let h = Home::new("stuck");
        let (good, goes, _) = two_apps(&h);
        let tried = std::cell::Cell::new(0);
        let e = appimage_in(&good, &h.0, |_| {
            tried.set(tried.get() + 1);
            Err("permission denied".into())
        });
        assert_eq!((e, tried.get()), (Err("permission denied".into()), 1));
        assert!(goes.iter().all(|p| p.symlink_metadata().is_ok()));
    }

    #[test]
    fn only_appimage_files_are_taken() {
        let h = Home::new("kind");
        let text = h.file("notes.txt", "keep");
        std::fs::create_dir_all(h.0.join("Folder.AppImage")).unwrap();
        for p in [text, h.0.join("Folder.AppImage"), h.0.join("gone.AppImage")] {
            assert!(appimage_in(&p, &h.0, |_| panic!("must not trash anything")).is_err(), "{}", p.display());
        }
    }

    #[test]
    fn commands_name_exactly_one_app() {
        let f = Removal::Flatpak { id: "org.a.B".into(), branch: Some("stable".into()), user: false };
        assert_eq!(f.command(None), "flatpak uninstall --system -y org.a.B//stable");
        let own = Removal::Flatpak { id: "org.a.B".into(), branch: None, user: true };
        assert_eq!(own.command(Some(Path::new("/h/.var/app/org.a.B"))), "flatpak uninstall --user -y org.a.B && gio trash /h/.var/app/org.a.B");
        let a = Removal::AppImage { path: "/h/It's here.AppImage".into() };
        assert_eq!(a.command(None), r"housekeeper uninstall --yes '/h/It'\''s here.AppImage'");
        assert_eq!(Removal::Rpm { package: "example-terminal".into() }.command(None), "rpm-ostree uninstall example-terminal");
    }
}
