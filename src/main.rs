//! upcheck: one command that checks every app on this machine for updates.

mod appimage;
mod config;
mod gui;
mod model;
mod system;
mod upstream;
mod util;

use config::{App, Config};
use model::{Row, Status};
use std::collections::HashSet;
use std::io::IsTerminal;
use std::path::PathBuf;
use util::expand;

const HELP: &str = "\
upcheck: check every app on this machine for updates

USAGE
  upcheck                 Check everything; show what needs updating
  upcheck gui             Open the window version
  upcheck --all           Also list every up-to-date app with its version
  upcheck --distrobox     Also check inside Distrobox containers (starts them)
  upcheck --json          Print results as JSON
  upcheck get <name>      Download and install the latest release of a tracked app
  upcheck mark <name> <version>
                          Record the installed version of an app upcheck can't read
  upcheck config          Show where the sources file is (created on first run)

Niche apps (no auto-update, installed from a file, custom website) go in
sources.toml. Set GITHUB_TOKEN to lift GitHub's limit of 60 checks an hour.
";

struct Opts {
    all: bool,
    json: bool,
    distrobox: bool,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(())
        }
        Some("get") => match args.get(1) {
            Some(name) => config::load().and_then(|c| get(&c, name)),
            None => Err("usage: upcheck get <name>".into()),
        },
        Some("mark") => match (args.get(1), args.get(2)) {
            (Some(name), Some(v)) => config::save_state_version(name, v).map(|_| println!("Recorded {name} as version {v}.")),
            _ => Err("usage: upcheck mark <name> <version>".into()),
        },
        Some("gui") => gui::run(),
        Some("config") => config::load().map(|_| println!("{}", config::config_path().display())),
        _ => {
            let unknown: Vec<&String> =
                args.iter().filter(|a| !["--all", "-a", "--json", "--distrobox"].contains(&a.as_str())).collect();
            if let Some(a) = unknown.first() {
                Err(format!("unknown option {a}. Run `upcheck --help`."))
            } else {
                let has = |f: &str| args.iter().any(|a| a == f);
                let opts = Opts { all: has("--all") || has("-a"), json: has("--json"), distrobox: has("--distrobox") };
                config::load().map(|c| check(&c, &opts))
            }
        }
    };
    if let Err(e) = result {
        eprintln!("upcheck: {e}");
        std::process::exit(1);
    }
}

/// Run every check in parallel and return rows sorted by status, then name.
pub fn collect(cfg: &Config, distrobox: bool) -> Vec<Row> {
    let claimed_flatpaks: HashSet<String> = cfg.app.iter().filter_map(|a| a.installed_flatpak.clone()).collect();
    let claimed_files: HashSet<PathBuf> = cfg
        .app
        .iter()
        .filter_map(|a| a.installed_appimage.as_deref())
        .map(|p| expand(p).canonicalize().unwrap_or_else(|_| expand(p)))
        .collect();
    let ignore: HashSet<String> = cfg.ignore.iter().map(|s| s.to_lowercase()).collect();
    let dirs: Vec<PathBuf> = cfg.appimage_dirs.iter().map(|d| expand(d)).collect();
    let state = config::load_state();

    let mut rows: Vec<Row> = std::thread::scope(|s| {
        let mut jobs = vec![
            s.spawn(|| system::flatpak(&claimed_flatpaks, &ignore)),
            s.spawn(system::rpm_ostree),
            s.spawn(system::brew),
            s.spawn(|| system::appimages(&dirs, &claimed_files, &ignore)),
        ];
        if distrobox {
            jobs.push(s.spawn(system::distrobox));
        }
        for app in &cfg.app {
            let state = &state;
            jobs.push(s.spawn(move || vec![app.check(state)]));
        }
        jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
    });
    rows.sort_by(|a, b| a.status.cmp(&b.status).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    rows
}

fn check(cfg: &Config, opts: &Opts) {
    let tty = std::io::stderr().is_terminal() && !opts.json;
    if tty {
        eprint!("Checking Flatpak, system, Homebrew, AppImages and {} tracked apps...", cfg.app.len());
    }
    let rows = collect(cfg, opts.distrobox);
    if tty {
        eprint!("\r\x1b[2K");
    }
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&rows).unwrap_or_default());
    } else {
        print_report(&rows, opts.all);
    }
}

struct Paint(bool);

impl Paint {
    fn wrap(&self, code: &str, s: &str) -> String {
        if self.0 { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() }
    }
    fn bold(&self, s: &str) -> String { self.wrap("1", s) }
    fn dim(&self, s: &str) -> String { self.wrap("2", s) }
    fn green(&self, s: &str) -> String { self.wrap("32", s) }
    fn yellow(&self, s: &str) -> String { self.wrap("33", s) }
    fn cyan(&self, s: &str) -> String { self.wrap("36", s) }
    fn red(&self, s: &str) -> String { self.wrap("31", s) }
}

fn print_report(rows: &[Row], all: bool) {
    let p = Paint(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    let width = rows.iter().map(|r| r.name.chars().count()).max().unwrap_or(10).clamp(10, 30);
    let pick = |s: Status| rows.iter().filter(move |r| r.status == s).collect::<Vec<_>>();
    let line = |r: &Row, versions: String| {
        println!("  {:<width$}  {}  {}", r.name, versions, p.dim(&format!("({})", r.kind)));
        if let Some(n) = &r.note {
            println!("  {:<width$}  {}", "", p.dim(n));
        }
        if let Some(f) = &r.fix {
            println!("  {:<width$}  {} {}", "", p.cyan("→"), f);
        }
    };
    let v = |s: &Option<String>| s.clone().unwrap_or_else(|| "?".into());

    let updates = pick(Status::Update);
    if updates.is_empty() {
        println!("{}", p.green(&p.bold("Everything is up to date.")));
    } else {
        println!("{}", p.yellow(&p.bold(&format!("Updates available ({})", updates.len()))));
        for r in &updates {
            line(r, format!("{} → {}", v(&r.installed), p.bold(&v(&r.latest))));
        }
    }

    let sections = [
        (Status::NotInstalled, "Tracked but not installed"),
        (Status::Unknown, "Installed version unknown"),
        (Status::NoSource, "No update source (add to sources.toml)"),
        (Status::Error, "Couldn't check"),
    ];
    for (status, title) in sections {
        let list = pick(status);
        if list.is_empty() {
            continue;
        }
        println!("\n{}", p.bold(&format!("{title} ({})", list.len())));
        for r in list {
            let versions = match status {
                Status::NotInstalled | Status::Unknown => format!("latest {}", v(&r.latest)),
                Status::NoSource => v(&r.installed),
                _ => String::new(),
            };
            if status == Status::Error {
                println!("  {:<width$}  {}", r.name, p.red(r.note.as_deref().unwrap_or("")));
            } else {
                line(r, versions);
            }
        }
    }

    let ok = pick(Status::UpToDate);
    if !ok.is_empty() {
        println!("\n{}", p.bold(&format!("Up to date ({})", ok.len())));
        if all {
            for r in ok {
                println!("  {:<width$}  {}  {}", r.name, r.installed.as_deref().unwrap_or("—"), p.dim(&format!("({})", r.kind)));
            }
        } else {
            let names: Vec<&str> = ok.iter().map(|r| r.name.as_str()).collect();
            println!("  {}", p.dim(&wrap(&names.join(", "), 76).join("\n  ")));
            println!("  {}", p.dim("Run `upcheck --all` to see versions."));
        }
    }
}

fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let cur = lines.last_mut().expect("never empty");
        if !cur.is_empty() && cur.len() + word.len() + 1 > max {
            lines.push(word.to_string());
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
    }
    lines
}

/// Download the newest release asset of a tracked app and install it.
fn get(cfg: &Config, name: &str) -> Result<(), String> {
    let wanted = name.to_lowercase();
    let app: &App = cfg
        .app
        .iter()
        .find(|a| a.name.to_lowercase() == wanted)
        .ok_or_else(|| format!("no app called \"{name}\" in {}", config::config_path().display()))?;
    let (Some(repo), Some(suffix)) = (&app.github, &app.asset) else {
        return Err(format!(
            "{} has no `github` and `asset` in sources.toml, so upcheck can't download it.{}",
            app.name,
            app.fix.as_deref().map(|f| format!(" To update: {f}")).unwrap_or_default()
        ));
    };
    let release = upstream::github(repo)?;
    let suffix_l = suffix.to_lowercase();
    let (file, url) = release
        .assets
        .iter()
        .find(|(n, _)| n.to_lowercase().ends_with(&suffix_l))
        .ok_or_else(|| format!("release {} of {repo} has no file ending in \"{suffix}\"", release.version))?;

    let cache = expand("~/.cache/upcheck");
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let tmp = cache.join(file);
    println!("Downloading {} {} ({file})", app.name, release.version);
    util::download_to(url, &tmp)?;

    let lower = file.to_lowercase();
    if lower.ends_with(".flatpak") {
        println!("Installing with Flatpak...");
        let tmp_s = tmp.to_string_lossy();
        let ok = std::process::Command::new("flatpak")
            .args(["install", "--user", "-y", "--reinstall", "--bundle", &tmp_s])
            .status()
            .map_err(|e| e.to_string())?
            .success();
        let _ = std::fs::remove_file(&tmp);
        if !ok {
            return Err("flatpak install failed".into());
        }
    } else if lower.ends_with(".appimage") {
        let target = match &app.installed_appimage {
            Some(p) => expand(p),
            None => expand(cfg.appimage_dirs.first().map(String::as_str).unwrap_or("~/Applications")).join(file),
        };
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        if target.exists() {
            let backup = target.with_extension("AppImage.old");
            std::fs::rename(&target, &backup).map_err(|e| format!("couldn't back up {}: {e}", target.display()))?;
            println!("Old version kept at {}", backup.display());
        }
        std::fs::copy(&tmp, &target).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&tmp);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        println!("Installed {}", target.display());
    } else {
        println!("Saved to {}. Install it by hand.", tmp.display());
    }
    config::save_state_version(&app.name, &release.version)?;
    println!("{} is now {}.", app.name, release.version);
    Ok(())
}
