//! Housekeeper: one command that checks every app on this machine for updates.

mod appimage;
mod category;
mod config;
mod gui;
mod icons;
mod model;
mod remove;
mod scan;
mod system;
mod upstream;
mod util;

use config::{App, Config};
use model::{Row, Status};
use remove::Removal;
use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use util::expand;

const HELP: &str = "\
Housekeeper: check every app on this machine for updates

USAGE
  housekeeper               Check everything; show what needs updating
  housekeeper gui           Open the window version
  housekeeper --all         Also list every up-to-date app with its version
  housekeeper --distrobox   Also check inside stopped Distrobox containers (starts them)
  housekeeper --json        Print results as JSON
  housekeeper get <name>    Download and install the latest release of a tracked app
  housekeeper get <file.AppImage>
                            Replace an AppImage with its newest GitHub release
  housekeeper uninstall <name or file.AppImage>
                            Uninstall a Flatpak, AppImage or layered RPM; asks first
                            (--yes: don't ask; --data: a Flatpak's settings go too)
  housekeeper mark <name> <version>
                            Record the installed version of an app Housekeeper can't read
  housekeeper config        Show where the sources file is (created on first run)
  housekeeper --version     Show the version

Put quotes around names with spaces: housekeeper mark 'My App' 1.2.3

Niche apps (no auto-update, installed from a file, custom website) go in
sources.toml. Set GITHUB_TOKEN to lift GitHub's limit of 60 API calls an hour
(only `get` uses the API; checks read the public release page).

Exit status: 0 when every check ran, 2 when some couldn't be checked, 1 on errors.
";

struct Opts {
    all: bool,
    json: bool,
    distrobox: bool,
}

fn main() {
    config::adopt_old_files();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arity = |n: usize, usage: &str| -> Result<(), String> {
        if args.len() == n { Ok(()) } else { Err(format!("usage: {usage}  (put quotes around names with spaces)")) }
    };
    let result: Result<i32, String> = match args.first().map(String::as_str) {
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(0)
        }
        Some("-V" | "--version") => arity(1, "housekeeper --version").map(|_| {
            println!("housekeeper {}", env!("CARGO_PKG_VERSION"));
            0
        }),
        Some("get") => arity(2, "housekeeper get <name or AppImage file>").and_then(|_| config::load()).and_then(|c| get(&c, &args[1])).map(|_| 0),
        Some("uninstall") => uninstall(&args[1..]).map(|_| 0),
        Some("mark") => arity(3, "housekeeper mark <name> <version>")
            .and_then(|_| config::load())
            .and_then(|c| mark(&c, &args[1], &args[2]))
            .map(|_| 0),
        Some("gui") => arity(1, "housekeeper gui").and_then(|_| gui::run()).map(|_| 0),
        Some("config") => arity(1, "housekeeper config").and_then(|_| config::load()).map(|_| {
            println!("{}", config::config_path().display());
            0
        }),
        _ => {
            let unknown: Vec<&String> =
                args.iter().filter(|a| !["--all", "-a", "--json", "--distrobox"].contains(&a.as_str())).collect();
            if let Some(a) = unknown.first() {
                Err(format!("unknown option {a}. Run `housekeeper --help`."))
            } else {
                let has = |f: &str| args.iter().any(|a| a == f);
                let opts = Opts { all: has("--all") || has("-a"), json: has("--json"), distrobox: has("--distrobox") };
                config::load().map(|c| check(&c, &opts))
            }
        }
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("housekeeper: {e}");
            std::process::exit(1);
        }
    }
}

/// Run every check in parallel and return rows sorted by status, then name.
pub fn collect(cfg: &Config, distrobox: bool) -> Vec<Row> {
    collect_streaming(cfg, distrobox, |_| {})
}

/// Lowercased names and Flatpak IDs to leave out.
fn ignore_set(cfg: &Config) -> HashSet<String> {
    cfg.ignore.iter().map(|s| s.trim().to_lowercase()).collect()
}

/// The tracked apps that aren't ignored by name or Flatpak ID.
fn tracked<'a>(cfg: &'a Config, ignore: &'a HashSet<String>) -> impl Iterator<Item = &'a App> + 'a {
    cfg.app.iter().filter(move |a| {
        !ignore.contains(&a.name.to_lowercase())
            && !a.installed_flatpak.as_ref().is_some_and(|id| ignore.contains(&id.to_lowercase()))
    })
}

/// Check tracked apps in parallel, one thread each, handing each row to `on_row` as it is ready.
/// Installed RPMs are read in one `rpm -q` for all of them, the first time an app needs it,
/// while every app is already asking upstream for its latest version.
fn check_apps(apps: &[&App], state: &config::State, on_row: impl Fn(&Row) + Sync) -> Vec<Row> {
    let pkgs: Vec<&str> = {
        let mut seen = HashSet::new();
        apps.iter().filter_map(|a| a.installed_rpm.as_deref()).filter(|p| seen.insert(*p)).collect()
    };
    let rpm_env = std::sync::OnceLock::new();
    let rpms = || {
        rpm_env.get_or_init(|| {
            let (rpms, rpms_loaded) = config::batch_rpm_versions(&pkgs);
            config::LocalEnv { rpms, rpms_loaded, ..Default::default() }
        })
    };
    let none = config::LocalEnv::default();
    std::thread::scope(|s| {
        let jobs: Vec<_> = apps
            .iter()
            .map(|app| {
                let (rpms, none, on_row) = (&rpms, &none, &on_row);
                let job = s.spawn(move || {
                    let mut row = if app.installed_rpm.is_some() { app.check_lazy(state, rpms) } else { app.check_with_env(state, none) };
                    row.icon = icons::for_app(app);
                    row.remove = remove::tracked(app, &row);
                    on_row(&row);
                    row
                });
                (app, job)
            })
            .collect();
        jobs.into_iter()
            .map(|(app, job)| {
                job.join().unwrap_or_else(|_| {
                    let row = Row::error(&app.name, "housekeeper", "this check crashed");
                    on_row(&row);
                    row
                })
            })
            .collect()
    })
}

/// Layered RPMs installed into a deployment that's waiting for a restart don't show in `rpm -q` yet.
/// If a package is already staged in the next deployment, turn its fix into a restart instruction
/// (hiding the Update button, which would fail against the staged deployment); otherwise note that
/// a restart is pending.
fn note_restart(rows: &mut [Row], staged: &system::StagedState, apps: &[App]) {
    for r in rows.iter_mut().filter(|r| r.kind == "rpm" && r.status != Status::NotInstalled) {
        let Some(pkg) = apps.iter().find(|a| a.name.eq_ignore_ascii_case(&r.name)).and_then(|a| a.installed_rpm.as_deref()) else {
            continue;
        };
        if staged.removed.contains(pkg) {
            (r.status, r.latest, r.note, r.news) = (Status::Update, None, None, None);
            r.fix = Some("Restart the computer to finish uninstalling it.".into());
            continue;
        }
        // One that came with the system image can't be uninstalled this way.
        r.remove = staged.layered.contains(pkg).then(|| Removal::Rpm { package: pkg.to_string() });
        if r.status != Status::Update {
            continue;
        }
        // Already layered from its repo: `rpm-ostree upgrade` updates it. A fix written for
        // switching from a local RPM file (`--uninstall $(rpm -q ...)`) would now fail.
        if staged.repo_rpms.contains(pkg) {
            r.fix = Some("sudo rpm-ostree upgrade".into());
        }
        if !staged.pending {
            continue;
        }
        // The row shows versions without a leading "v" (some RPMs have one), so compare without it.
        // The version the next boot will have, when known exactly; else whether the package changed.
        let ready = match (&staged.staged_versions, r.latest.as_deref()) {
            (Some(versions), Some(latest)) => versions.get(pkg).is_some_and(|v| util::rpm_compare(&util::strip_v(v), &util::strip_v(latest)).is_ge()),
            (Some(_), None) => false,
            (None, _) => staged.staged_rpms.contains(pkg),
        };
        if ready {
            r.fix = Some(match r.latest.as_deref() {
                Some(v) => format!("Restart the computer to finish installing {v}. It is already staged for the next boot."),
                None => "Restart the computer to finish installing the update. It is already staged for the next boot.".into(),
            });
        } else {
            let n = "A system update is waiting for a restart. If you already ran the fix, restart first.";
            r.note = Some(r.note.take().map_or(n.to_string(), |old| format!("{old} {n}")));
        }
    }
}

/// `collect`, also handing each group of rows to `on_batch` as soon as it is checked (icons set,
/// ignored names left out), so a window can show them before the slowest check is done.
/// The rows returned at the end are the finished report: notes added, names made unique, sorted.
pub fn collect_streaming(cfg: &Config, distrobox: bool, on_batch: impl Fn(Vec<Row>) + Send + Sync) -> Vec<Row> {
    let claimed_flatpaks: HashSet<String> = cfg.app.iter().filter_map(|a| a.installed_flatpak.clone()).collect();
    let claimed_files: HashSet<PathBuf> = cfg
        .app
        .iter()
        .filter_map(|a| a.installed_appimage.as_deref())
        .map(|p| expand(p).canonicalize().unwrap_or_else(|_| expand(p)))
        .collect();
    let ignore = ignore_set(cfg);
    let dirs = scan::appimage_dirs(&cfg.appimage_dirs);
    let (state, state_error) = match config::load_state() {
        Ok(s) => (s, None),
        Err(e) => (config::State::new(), Some(Row::error("Housekeeper saved versions", "housekeeper", e))),
    };
    let apps: Vec<&App> = tracked(cfg, &ignore).collect();
    let shown = |r: &Row| !ignore.contains(&r.name.to_lowercase());
    let emit = |rows: Vec<Row>| -> Vec<Row> {
        let batch: Vec<Row> = rows.iter().filter(|r| shown(r)).cloned().collect();
        if !batch.is_empty() {
            on_batch(batch);
        }
        rows
    };
    let staged_state = std::sync::Mutex::new(system::StagedState::default());

    let mut rows: Vec<Row> = std::thread::scope(|s| {
        let emit = &emit;
        let staged_state = &staged_state;
        let jobs = vec![
            ("Flatpak", s.spawn(|| emit(generic_icons(system::flatpak_with_installed(&claimed_flatpaks, &ignore).0)))),
            (
                "System image",
                s.spawn(|| {
                    // One `rpm-ostree status` answers both questions.
                    let (rows, staged) = system::rpm_ostree_with_pending();
                    if let Ok(mut slot) = staged_state.lock() {
                        *slot = staged;
                    }
                    emit(generic_icons(rows))
                }),
            ),
            ("Homebrew", s.spawn(|| emit(generic_icons(system::brew())))),
            ("AppImages", s.spawn(|| emit(system::appimages(&dirs, scan::launcher_appimages(), &claimed_files, &ignore)))),
            ("Distrobox", s.spawn(|| emit(generic_icons(system::distrobox(distrobox))))),
            ("Containers", s.spawn(|| emit(generic_icons(scan::containers())))),
            ("Firmware", s.spawn(|| emit(generic_icons(scan::firmware())))),
            ("Rust", s.spawn(|| emit(generic_icons(scan::rustup())))),
            ("npm", s.spawn(|| emit(generic_icons(scan::npm())))),
            ("Proton", s.spawn(|| emit(generic_icons(scan::proton())))),
            ("Other programs", s.spawn(|| emit(generic_icons(scan::unknown_programs(&cfg.app))))),
        ];
        let tracked = s.spawn(|| check_apps(&apps, &state, |r| drop(emit(vec![r.clone()]))));
        // A crashed check shows up as an error instead of silently vanishing.
        let mut rows: Vec<Row> = jobs
            .into_iter()
            .flat_map(|(name, j)| j.join().unwrap_or_else(|_| emit(vec![Row::error(name, "housekeeper", "this check crashed")])))
            .collect();
        rows.extend(tracked.join().unwrap_or_else(|_| emit(vec![Row::error("Tracked apps", "housekeeper", "this check crashed")])));
        rows
    });
    let staged = staged_state.into_inner().unwrap_or_default();
    note_restart(&mut rows, &staged, &cfg.app);
    if state_error.is_some() {
        // `mark` can't help until the saved-versions file is fixed.
        for r in rows.iter_mut().filter(|r| r.status == Status::Unknown) {
            r.note = Some("installed version unknown, and the saved-versions file is damaged (see below).".into());
        }
        for r in rows.iter_mut().filter(|r| r.status == Status::Error) {
            if let Some(n) = r.note.as_mut().filter(|n| n.contains("`housekeeper mark")) {
                n.push_str(" First fix the saved-versions file (see below).");
            }
        }
    }
    rows.extend(state_error);
    rows.retain(|r| !ignore.contains(&r.name.to_lowercase()));
    unique_names(&mut rows);
    // Names made unique ("Firefox (user)") can be ignored too, as the window shows them.
    rows.retain(|r| !ignore.contains(&r.name.to_lowercase()));
    rows.sort_by(|a, b| a.status.cmp(&b.status).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    rows
}

/// Check only the named tracked apps again (any case), e.g. right after one was updated.
/// Ignored apps are left out. Asks about a pending restart only if one of them is an installed RPM.
pub fn recheck_tracked_apps(cfg: &Config, names: &[String]) -> Vec<Row> {
    let wanted: HashSet<String> = names.iter().map(|n| n.trim().to_lowercase()).collect();
    let ignore = ignore_set(cfg);
    let apps: Vec<&App> = tracked(cfg, &ignore).filter(|a| wanted.contains(&a.name.to_lowercase())).collect();
    if apps.is_empty() {
        return vec![];
    }
    let state = config::load_state().unwrap_or_default();
    let mut rows = check_apps(&apps, &state, |_| {});
    if rows.iter().any(|r| r.kind == "rpm" && r.status != Status::NotInstalled) {
        let staged = system::staged_state();
        note_restart(&mut rows, &staged, &cfg.app);
    }
    rows
}

/// A stand-in icon for rows that are not one app (the system image, runtimes, Homebrew, containers).
fn generic_icons(mut rows: Vec<Row>) -> Vec<Row> {
    for r in rows.iter_mut().filter(|r| r.icon.is_none()) {
        r.icon = icons::generic(&r.kind);
    }
    rows
}

/// The same app installed twice (per user and system-wide, or two branches) gets two rows.
/// Give each its own name, so the window tracks each one's update separately:
/// first by where it is ("Firefox (system)"), then by number ("Firefox (user) 2").
fn unique_names(rows: &mut [Row]) {
    let count = |rows: &[Row]| {
        let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for r in rows {
            *seen.entry(r.name.to_lowercase()).or_default() += 1;
        }
        seen
    };
    let seen = count(rows);
    for r in rows.iter_mut().filter(|r| seen[&r.name.to_lowercase()] > 1) {
        let place = r.kind.strip_prefix("flatpak ").unwrap_or(&r.kind);
        r.name = format!("{} ({place})", r.name);
    }
    let seen = count(rows);
    let mut nth: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for r in rows.iter_mut().filter(|r| seen[&r.name.to_lowercase()] > 1) {
        let n = nth.entry(r.name.to_lowercase()).or_default();
        *n += 1;
        if *n > 1 {
            r.name = format!("{} {n}", r.name);
        }
    }
}

/// Print the report. Returns the exit code: 0 when every check ran, 2 when some couldn't.
fn check(cfg: &Config, opts: &Opts) -> i32 {
    let tty = std::io::stderr().is_terminal() && !opts.json;
    if tty {
        eprint!("Checking every app on this machine...");
    }
    let rows = collect(cfg, opts.distrobox);
    if tty {
        eprint!("\r\x1b[2K");
    }
    let text = if opts.json {
        serde_json::to_string_pretty(&rows).unwrap_or_default() + "\n"
    } else {
        let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        report(&rows, opts.all, &Paint(color))
    };
    // A closed pipe (`housekeeper | head`) is not worth a panic.
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|_| out.flush());
    exit_code(&rows)
}

/// 0 when every app was fully checked; 2 when one couldn't be (a failed or partial check,
/// an unknown installed version, or no update source), matching the headline.
fn exit_code(rows: &[Row]) -> i32 {
    let gap = |r: &Row| r.partial || matches!(r.status, Status::Error | Status::Unknown | Status::NoSource);
    if rows.iter().any(gap) { 2 } else { 0 }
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

fn report(rows: &[Row], all: bool, p: &Paint) -> String {
    let mut out: Vec<String> = vec![];
    let width = rows.iter().map(|r| r.name.chars().count()).max().unwrap_or(10).clamp(10, 30);
    let pick = |s: Status| rows.iter().filter(move |r| r.status == s).collect::<Vec<_>>();
    let v = |s: &Option<String>| s.clone().unwrap_or_else(|| "?".into());
    let line = |out: &mut Vec<String>, r: &Row, versions: String| {
        out.push(format!("  {:<width$}  {}  {}", r.name, versions, p.dim(&format!("({})", r.kind))));
        if let Some(n) = &r.note {
            out.push(format!("  {:<width$}  {}", "", p.dim(n)));
        }
        if let Some(f) = &r.fix {
            out.push(format!("  {:<width$}  {} {}", "", p.cyan("→"), f));
        }
    };

    let updates = pick(Status::Update);
    let (failed, unknown, sourceless) = (pick(Status::Error).len(), pick(Status::Unknown).len(), pick(Status::NoSource).len());
    if !updates.is_empty() {
        out.push(p.yellow(&p.bold(&format!("Updates available ({})", updates.len()))));
        for r in &updates {
            let to = if r.leaving() { "uninstalled".to_string() } else { v(&r.latest) };
            line(&mut out, r, format!("{} → {}", v(&r.installed), p.bold(&to)));
        }
    } else if failed + unknown + sourceless > 0 {
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut gaps = vec![];
        if failed > 0 {
            gaps.push(plural(failed, "check failed", "checks failed"));
        }
        if unknown > 0 {
            gaps.push(plural(unknown, "app has an unknown version", "apps have an unknown version"));
        }
        if sourceless > 0 {
            gaps.push(plural(sourceless, "app has no update source", "apps have no update source"));
        }
        let gaps = match gaps.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => gaps.join(""),
        };
        out.push(p.yellow(&p.bold(&format!("No updates found, but {gaps} (see below)."))));
    } else if rows.is_empty() {
        out.push(p.bold("No apps found. Add the ones you want checked to sources.toml."));
    } else {
        out.push(p.green(&p.bold("Everything is up to date.")));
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
        out.push(format!("\n{}", p.bold(&format!("{title} ({})", list.len()))));
        for r in list {
            match status {
                Status::Error => {
                    let installed = r.installed.as_deref().map(|i| format!("{i}  ")).unwrap_or_default();
                    out.push(format!("  {:<width$}  {installed}{}", r.name, p.red(r.note.as_deref().unwrap_or(""))));
                }
                Status::NotInstalled | Status::Unknown => line(&mut out, r, format!("latest {}", v(&r.latest))),
                _ => line(&mut out, r, v(&r.installed)),
            }
        }
    }

    let ok = pick(Status::UpToDate);
    if !ok.is_empty() {
        out.push(format!("\n{}", p.bold(&format!("Up to date ({})", ok.len()))));
        if all {
            for r in ok {
                let installed = r.installed.as_deref().unwrap_or("—");
                out.push(format!("  {:<width$}  {installed}  {}", r.name, p.dim(&format!("({})", r.kind))));
                if let Some(n) = &r.note {
                    out.push(format!("  {:<width$}  {}", "", p.dim(n)));
                }
            }
        } else {
            let names: Vec<&str> = ok.iter().map(|r| r.name.as_str()).collect();
            out.push(format!("  {}", p.dim(&wrap(&names.join(", "), 76).join("\n  "))));
            out.push(format!("  {}", p.dim("Run `housekeeper --all` to see versions.")));
        }
    }
    out.join("\n") + "\n"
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

fn find_app<'a>(cfg: &'a Config, name: &str) -> Result<&'a App, String> {
    let wanted = name.trim().to_lowercase();
    cfg.app.iter().find(|a| a.name.to_lowercase() == wanted).ok_or_else(|| {
        let names: Vec<&str> = cfg.app.iter().map(|a| a.name.as_str()).collect();
        let tracked = if names.is_empty() { "none yet".into() } else { names.join(", ") };
        format!("no app called \"{name}\" in {}. Tracked apps: {tracked}", config::config_path().display())
    })
}

/// `housekeeper uninstall`: ask, then take the app off this computer.
fn uninstall(args: &[String]) -> Result<(), String> {
    let (flags, names): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| a.starts_with("--"));
    if let Some(f) = flags.iter().find(|f| !["--yes", "--data"].contains(&f.as_str())) {
        return Err(format!("unknown option {f}. Run `housekeeper --help`."));
    }
    let [name] = names[..] else {
        return Err("usage: housekeeper uninstall [--yes] [--data] <name or AppImage file>  (put quotes around names with spaces)".into());
    };
    let has = |f: &str| flags.iter().any(|a| *a == f);
    let file = Path::new(name);
    let removal = if scan::is_appimage(file) && file.is_file() {
        Removal::AppImage { path: std::path::absolute(file).map_err(|e| format!("{name}: {e}"))? }
    } else {
        let rows = collect(&config::load()?, false);
        let row = rows
            .into_iter()
            .find(|r| r.name.eq_ignore_ascii_case(name.trim()) || matches!(&r.remove, Some(Removal::Flatpak { id, .. }) if id.eq_ignore_ascii_case(name.trim())))
            .ok_or_else(|| format!("no app called \"{name}\". `housekeeper --all` lists them."))?;
        row.remove.ok_or_else(|| format!("Housekeeper can't uninstall {} ({})", row.name, row.kind))?
    };
    let plan = removal.plan();
    if has("--data") && plan.data.is_none() {
        return Err(format!("Housekeeper doesn't know a settings folder for {name}. Leave out --data to uninstall the app alone."));
    }
    let data = plan.data.as_deref().filter(|_| has("--data"));
    if !has("--yes") {
        println!("{}", plan.goes.join("\n"));
        match (&plan.data, data) {
            (_, Some(d)) => println!("To the trash as well: {}", d.display()),
            (Some(d), None) => println!("Its settings stay in {}", d.display()),
            _ => {}
        }
        print!("Uninstall {name}? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        if !["y", "yes"].contains(&answer.trim().to_lowercase().as_str()) {
            println!("Nothing was changed.");
            return Ok(());
        }
    }
    if let Removal::AppImage { path } = &removal {
        return remove::appimage(path);
    }
    let done = std::process::Command::new("sh").arg("-c").arg(removal.command(data)).status().map_err(|e| e.to_string())?;
    if done.success() { Ok(()) } else { Err(format!("couldn't uninstall {name}")) }
}

/// Record the installed version of a tracked app, tied to its AppImage file if it has one.
fn mark(cfg: &Config, name: &str, version: &str) -> Result<(), String> {
    let app = find_app(cfg, name)?;
    let version = app.normalize(version);
    if version.is_empty() {
        return Err("the version can't be empty".into());
    }
    if !app.exact && !util::has_number(&version) {
        return Err(format!("\"{version}\" has no number, so Housekeeper couldn't compare it. Use the version the app shows, e.g. 1.2.3."));
    }
    let file = app.installed_appimage.as_deref().map(expand).filter(|p| p.is_file());
    config::save_state_version(&app.name, &version, file.as_deref())?;
    println!("Recorded {} as version {version}.", app.name);
    // Say so when Housekeeper reads a different version itself, since that one wins.
    let state = config::load_state()?;
    match app.detected_version(&state) {
        None => println!("Note: {} isn't installed where sources.toml says, so this has no effect yet.", app.name),
        Some(Some(v)) if !app.same_version(&v, &version) => println!(
            "Note: Housekeeper reads version {v} from the app itself, and that takes priority over this record."
        ),
        _ => {}
    }
    Ok(())
}

/// Download the newest release asset of a tracked app and install it.
fn get(cfg: &Config, name: &str) -> Result<(), String> {
    let app = match find_app(cfg, name) {
        Ok(app) => app,
        // Not a tracked app but an AppImage file: update it from the GitHub repo it names inside.
        Err(_) if name.to_lowercase().ends_with(".appimage") && expand(name).is_file() => return get_appimage_file(&expand(name)),
        Err(e) => return Err(e),
    };
    // An apt repository lists the one file to download; elsewhere `asset` picks it.
    let suffix = app.asset.clone().or_else(|| app.apt_repo.as_ref().map(|_| ".deb".to_string()));
    let (Some(repo), Some(suffix)) = (app.github.as_ref().or(app.gitea.as_ref()).or(app.apt_repo.as_ref()), &suffix) else {
        return Err(format!(
            "{} has no `github` and `asset` in sources.toml, so Housekeeper can't download it.{}",
            app.name,
            app.fix.as_deref().map(|f| format!(" To update: {f}")).unwrap_or_default()
        ));
    };
    // One `get` per app at a time: the file swap and its record must belong together.
    let cache = config::cache_dir();
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    clean_stale(&cache);
    let safe: String = app.name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let lock_path = cache.join(format!("get-{safe}.lock"));
    let lock = std::fs::File::create(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    if lock.try_lock().is_err() {
        println!("Another `housekeeper get {}` is running; waiting for it...", config::shell_word(&app.name));
        lock.lock().map_err(|e| format!("couldn't lock {}: {e}", lock_path.display()))?;
    }

    // Fail before downloading if the result couldn't be recorded or found again.
    let state = config::load_state()?;
    let release = app.release()?;
    // Same decision as the report: only an app the check calls up to date is left alone.
    // A file it can't read, an unknown version or a different build gets the download.
    let now = app.check_with(&state, || Ok((release.version.clone(), Some(release.page.clone()))));
    if now.status == Status::UpToDate {
        let installed = now.installed.as_deref().unwrap_or("?");
        let latest = now.latest.as_deref().unwrap_or("?");
        if app.same_version(installed, latest) {
            println!("{} is already on {latest}. Nothing to do.", app.name);
        } else {
            println!("{} is on {installed}, newer than the latest release ({latest}). Nothing to do.", app.name);
        }
        return Ok(());
    }
    config::check_state_writable()?;
    let version = app.normalize(&release.version);
    let suffix_l = suffix.to_lowercase();
    let matching: Vec<&upstream::Asset> = release.assets.iter().filter(|a| a.name.to_lowercase().ends_with(&suffix_l)).collect();
    // Several match (one per processor): take ours.
    let asset = (matching.len() > 1)
        .then(|| pick_appimage(&release.assets, std::env::consts::ARCH).ok().filter(|p| matching.iter().any(|m| m.name == p.name)))
        .flatten()
        .or(matching.first().copied())
        .ok_or_else(|| format!("release {} of {repo} has no file ending in \"{suffix}\"", release.version))?;
    let file = Path::new(&asset.name).file_name().ok_or("the release file has no name")?;
    let lower = asset.name.to_lowercase();
    let kind = if lower.ends_with(".flatpak") {
        "flatpak"
    } else if lower.ends_with(".appimage") {
        "appimage"
    } else if lower.ends_with(".deb") && app.installed_link.is_some() {
        "deb"
    } else {
        "other"
    };
    let target = match (kind, &app.installed_appimage) {
        ("deb", _) => app.installed_link.as_deref().map(expand),
        // Install over the real file if the configured path is a symlink to it.
        ("appimage", Some(p)) => Some(std::fs::canonicalize(expand(p)).unwrap_or_else(|_| expand(p))),
        ("appimage", None) => {
            return Err(format!(
                "{} has no installed_appimage in sources.toml, so Housekeeper wouldn't find the AppImage after \
                 installing it. Add e.g. installed_appimage = \"~/Applications/{}\"",
                app.name,
                file.to_string_lossy()
            ));
        }
        _ => None,
    };

    if let Some(t) = &target {
        util::writable_dir(t.parent().ok_or("bad install path")?)?;
    }

    // A folder per run, so two `get`s at once never share a file.
    let work = cache.join(format!("get-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = get_into(app, &version, asset, file, kind, target.as_deref(), &work);
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn get_into(
    app: &App,
    version: &str,
    asset: &upstream::Asset,
    file: &std::ffi::OsStr,
    kind: &str,
    target: Option<&Path>,
    work: &Path,
) -> Result<(), String> {
    let tmp = fetch(&app.name, version, asset, file, kind, work)?;
    match (kind, target) {
        ("flatpak", _) => {
            let scope = flatpak_scope(app.installed_flatpak.as_deref());
            // Parallel `housekeeper get` downloads can finish together; serialize only the Flatpak install step per scope.
            let fp_lock_path = config::cache_dir().join(format!("flatpak-install-{}.lock", &scope[2..]));
            let _fp_lock = std::fs::File::create(&fp_lock_path).ok().map(|f| {
                let _ = f.lock();
                f
            });
            println!("Installing with Flatpak ({})...", &scope[2..]);
            let tmp_s = tmp.to_str().ok_or("cache path is not valid UTF-8")?;
            let status = std::process::Command::new("flatpak")
                .args(["install", scope, "-y", "--reinstall", "--bundle", tmp_s])
                .status()
                .map_err(|e| format!("could not start flatpak: {e}"))?;
            if !status.success() {
                return Err("flatpak install failed".into());
            }
            // Flatpak itself knows the installed version; the record is only a fallback.
            if let Err(e) = config::save_state_version(&app.name, version, None) {
                eprintln!("Warning: installed, but couldn't record the version ({e}).");
            }
        }
        ("appimage", Some(target)) => {
            // The download is no longer needed: move it into place rather than copy it.
            let swap = replace_file_inner(&tmp, target, true)?;
            if let Err(e) = config::save_state_version(&app.name, version, Some(target)) {
                // Without the record the new file would look like the old version: undo the swap.
                return Err(format!("couldn't record the new version ({e}); {}", swap.undo(target)));
            }
            if let Some(b) = swap.keep() {
                println!("Old version kept at {}", b.display());
            }
            println!("Installed {}", target.display());
        }
        ("deb", Some(link)) => install_deb(&tmp, link, version, work)?,
        _ => {
            let keep = config::cache_dir().join(file);
            std::fs::rename(&tmp, &keep).map_err(|e| format!("{}: {e}", keep.display()))?;
            println!("Saved to {}. Housekeeper can't install this kind of file; install it by hand.", keep.display());
            return Ok(());
        }
    }
    println!("{} is now {version}.", app.name);
    Ok(())
}

/// Unpack a .deb beside the installed copy, then point `link` at it. The folder holding the
/// installed copy has its version in its name (`claude-desktop-3.6556.2`); the new one gets the new
/// version. The old folder stays, so an open app keeps working and the link can be moved back.
fn install_deb(deb: &Path, link: &Path, version: &str, work: &Path) -> Result<(), String> {
    let failed = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    // The link's own target, not the final file: a package may link inside itself.
    let target = std::fs::read_link(link).map_err(|e| failed(link, e))?;
    let (old_dir, inside, new_name) = versioned_dir(&target, version).ok_or_else(|| {
        format!("{} doesn't point into a folder with a version in its name, so Housekeeper can't tell where to install", link.display())
    })?;
    let parent = old_dir.parent().ok_or("bad install path")?;
    util::writable_dir(parent)?;
    let new_dir = parent.join(&new_name);
    let deb = deb.to_str().ok_or("cache path is not valid UTF-8")?;

    println!("Unpacking...");
    let member = util::run(30, "ar", &["t", deb])?.lines().map(str::trim).find(|l| l.starts_with("data.tar")).ok_or("the .deb has no files in it")?.to_string();
    let data = work.join("data.tar");
    let out = std::fs::File::create(&data).map_err(|e| failed(&data, e))?;
    let status = std::process::Command::new("ar").args(["p", deb, &member]).stdout(out).status().map_err(|e| format!("could not start ar: {e}"))?;
    if !status.success() {
        return Err("couldn't read the .deb".into());
    }
    let staging = parent.join(format!(".{new_name}.housekeeper-{}", std::process::id()));
    std::fs::create_dir_all(&staging).map_err(|e| failed(&staging, e))?;
    let place = || -> Result<(), String> {
        util::run(300, "tar", &["-xf", &data.to_string_lossy(), "--no-same-owner", "-C", &staging.to_string_lossy()])?;
        if !staging.join(&inside).is_file() {
            return Err(format!("the new version has no {}, so nothing was changed", inside.display()));
        }
        if new_dir.exists() {
            return Err(format!("{} already exists. Move it away and try again.", new_dir.display()));
        }
        std::fs::rename(&staging, &new_dir).map_err(|e| failed(&new_dir, e))?;
        // A new link renamed over the old one: there is never a moment without it.
        let tmp = link.with_file_name(format!(".housekeeper-link-{}", std::process::id()));
        std::os::unix::fs::symlink(new_dir.join(&inside), &tmp).and_then(|_| std::fs::rename(&tmp, link)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_dir_all(&new_dir);
            failed(link, e)
        })
    };
    if let Err(e) = place() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    println!("Installed {}", new_dir.display());
    println!("Old version kept at {}. Close and reopen the app to use the new one.", old_dir.display());
    Ok(())
}

/// Split ".../app-1.2/usr/bin/app" at the folder named with a version:
/// (".../app-1.2", "usr/bin/app", "app-<version>").
fn versioned_dir(target: &Path, version: &str) -> Option<(PathBuf, PathBuf, String)> {
    let dir = target.ancestors().skip(1).find(|d| d.file_name().is_some_and(|n| appimage::version_in_name(&n.to_string_lossy()).is_some()))?;
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let new = name.replace(&appimage::version_in_name(&name)?, version);
    (dir.is_absolute() && new != name && !version.contains('/')).then(|| (dir.to_path_buf(), target.strip_prefix(dir).unwrap_or(target).to_path_buf(), new))
}

/// Download a release file into `work` and check it. Returns where it landed.
fn fetch(name: &str, version: &str, asset: &upstream::Asset, file: &std::ffi::OsStr, kind: &str, work: &Path) -> Result<PathBuf, String> {
    let tmp = work.join(file);
    println!("Downloading {name} {version} ({})", asset.name);
    let downloaded_sha = util::download_to_with_sha256(&asset.url, &tmp)?;
    verify_with_sha(&tmp, asset.sha256.as_deref(), Some(&downloaded_sha), kind)?;
    match (&asset.sha256, kind) {
        (Some(_), _) => println!("Checksum matches the published one."),
        (None, "appimage") => println!("The release lists no checksum for this file, so only its contents were checked."),
        (None, "flatpak") => println!("The release lists no checksum for this file; Flatpak checks the bundle as it installs."),
        (None, _) => println!("The release lists no checksum for this file, so Housekeeper could not verify it."),
    }
    Ok(tmp)
}

/// Update an AppImage that isn't in sources.toml, from the GitHub repo it names inside
/// (an Electron app's app-update.yml). Installs over the file itself; nothing is recorded,
/// since the new file states its own version.
fn get_appimage_file(path: &Path) -> Result<(), String> {
    // Install over the real file if this is a symlink to it.
    let target = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let info = appimage::inspect(&target);
    let name = info.name.clone().unwrap_or_else(|| target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    if let Some(e) = &info.error {
        return Err(format!("couldn't read {}: {e}", target.display()));
    }
    let repo = info.github.ok_or_else(|| {
        format!(
            "{} names no GitHub repo inside, so Housekeeper can't tell where to download it. \
             Add it to sources.toml with `github`, `asset` and `installed_appimage`.",
            target.display()
        )
    })?;
    util::writable_dir(target.parent().ok_or("bad install path")?)?;

    let cache = config::cache_dir();
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    clean_stale(&cache);
    // One `get` per file at a time.
    let safe: String = target.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let lock_path = cache.join(format!("get-file{safe}.lock"));
    let lock = std::fs::File::create(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    if lock.try_lock().is_err() {
        println!("Another `housekeeper get` for {} is running; waiting for it...", target.display());
        lock.lock().map_err(|e| format!("couldn't lock {}: {e}", lock_path.display()))?;
    }

    let release = upstream::github(&repo)?;
    let version = util::clean(&release.version);
    if let Some(installed) = &info.version {
        if matches!(util::compare(installed, &version), Some(std::cmp::Ordering::Equal | std::cmp::Ordering::Greater)) {
            println!("{name} is already on {installed} (latest release: {version}). Nothing to do.");
            return Ok(());
        }
    }
    let asset = pick_appimage(&release.assets, std::env::consts::ARCH)
        .map_err(|e| format!("release {} of {repo}: {e}", release.version))?;
    let file = Path::new(&asset.name).file_name().ok_or("the release file has no name")?;

    let work = cache.join(format!("get-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = (|| -> Result<(), String> {
        let tmp = fetch(&name, &version, asset, file, "appimage", &work)?;
        let swap = replace_file_inner(&tmp, &target, true)?;
        if let Some(b) = swap.keep() {
            println!("Old version kept at {}", b.display());
        }
        println!("Installed {}", target.display());
        println!("{name} is now {version}.");
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// The release's AppImage for this processor: the only one, or the only one named for it.
fn pick_appimage<'a>(assets: &'a [upstream::Asset], arch: &str) -> Result<&'a upstream::Asset, String> {
    const ARCHES: &[(&str, &[&str])] = &[
        ("x86_64", &["x86_64", "x86-64", "amd64", "x64"]),
        ("aarch64", &["aarch64", "arm64"]),
        ("arm", &["armhf", "armv7", "arm32"]),
        ("x86", &["i386", "i686"]),
    ];
    let words = |a: &str| ARCHES.iter().find(|(k, _)| *k == a).map(|(_, w)| *w).unwrap_or(&[]);
    let mine = words(arch);
    let others: Vec<&str> = ARCHES.iter().filter(|(k, _)| *k != arch).flat_map(|(_, w)| w.iter().copied()).collect();
    // A name with our own processor in it is never another's (e.g. "x86_64" is not "x86").
    let names_mine = |n: &str| mine.iter().any(|w| n.contains(w));
    let names_other = |n: &str| !names_mine(n) && others.iter().any(|w| n.contains(w));
    let images: Vec<&upstream::Asset> = assets
        .iter()
        .filter(|a| a.name.to_lowercase().ends_with(".appimage"))
        .filter(|a| !names_other(&a.name.to_lowercase()))
        .collect();
    let named: Vec<&upstream::Asset> = images.iter().copied().filter(|a| names_mine(&a.name.to_lowercase())).collect();
    match (images.as_slice(), named.as_slice()) {
        ([], _) => Err(format!("it has no AppImage for {arch}")),
        ([one], _) | (_, [one]) => Ok(one),
        _ => Err(format!(
            "it has several AppImages ({}), so Housekeeper can't tell which one is yours. \
             Add the app to sources.toml with the `asset` ending to download.",
            images.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Check a download: its SHA-256 when GitHub lists one; for an AppImage, its header
/// (a runnable ELF program marked as an AppImage) and that every file inside reads back whole.
#[cfg_attr(not(test), allow(dead_code))]
fn verify(path: &Path, sha256: Option<&str>, kind: &str) -> Result<(), String> {
    verify_with_sha(path, sha256, None, kind)
}

/// `verify`, with the SHA-256 already worked out while downloading (`None`: read the file for it).
fn verify_with_sha(path: &Path, sha256: Option<&str>, downloaded_sha: Option<&str>, kind: &str) -> Result<(), String> {
    let mut head = [0u8; 20];
    let n = std::fs::File::open(path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if n == 0 {
        return Err("the download is empty".into());
    }
    // An AppImage is an ELF program with "AI" and its type (1 or 2) at byte 8,
    // and an executable or shared-object ELF type (2 or 3, little-endian) at byte 16.
    let elf_type = u16::from_le_bytes([head[16], head[17]]);
    if kind == "appimage"
        && (n < head.len() || head[..4] != *b"\x7fELF" || head[8..10] != *b"AI" || !matches!(head[10], 1 | 2) || !matches!(elf_type, 2 | 3))
    {
        return Err("the download is not an AppImage".into());
    }
    // Built for this computer's processor (the ELF machine at byte 18), so it can run here.
    if kind == "appimage" {
        if let Some(want) = host_machine() {
            if u16::from_le_bytes([head[18], head[19]]) != want || head[5] != 1 {
                return Err(format!(
                    "the download is an AppImage for a different kind of processor, not {arch}. \
                     Set a longer `asset` ending in sources.toml, such as \"{arch}.AppImage\".",
                    arch = std::env::consts::ARCH
                ));
            }
        }
    }
    if let Some(want) = sha256 {
        let got = match downloaded_sha {
            Some(h) => h.to_string(),
            None => util::sha256(path)?,
        };
        if got != want {
            return Err(format!("the download is damaged: SHA-256 is {got}, the release lists {want}"));
        }
    }
    if kind == "appimage" {
        appimage::validate(path)?;
    }
    Ok(())
}

/// This computer's ELF machine number, for the processors Housekeeper knows.
fn host_machine() -> Option<u16> {
    match std::env::consts::ARCH {
        "x86_64" => Some(0x3e),
        "aarch64" => Some(0xb7),
        "x86" => Some(0x03),
        "arm" => Some(0x28),
        "riscv64" => Some(0xf3),
        _ => None,
    }
}

/// Install a Flatpak bundle where the app already is; for a new app, per user.
fn flatpak_scope(id: Option<&str>) -> &'static str {
    match id {
        Some(id) if util::run(20, "flatpak", &["info", "--system", id]).is_ok()
            && util::run(20, "flatpak", &["info", "--user", id]).is_err() =>
        {
            "--system"
        }
        _ => "--user",
    }
}

/// Remove download folders left by `get` runs that were interrupted more than a day ago.
fn clean_stale(cache: &Path) {
    let day = std::time::Duration::from_secs(24 * 3600);
    for entry in std::fs::read_dir(cache).into_iter().flatten().flatten() {
        let old = entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age > day);
        if old && entry.file_name().to_string_lossy().starts_with("get-") && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// A finished file swap, until it is kept or undone.
struct Swap {
    /// The replaced file, now at `<name>.old`.
    backup: Option<PathBuf>,
    /// An earlier `<name>.old`, set aside until the swap is kept.
    earlier: Option<(PathBuf, PathBuf)>,
}

impl Swap {
    /// Keep the new file: the earlier backup is no longer needed.
    fn keep(self) -> Option<PathBuf> {
        if let Some((aside, _)) = &self.earlier {
            let _ = std::fs::remove_file(aside);
        }
        self.backup
    }

    /// Put everything back as it was. Returns what happened, for the error message.
    fn undo(self, target: &Path) -> &'static str {
        let undone = match &self.backup {
            Some(b) => std::fs::rename(b, target).is_ok(),
            None => std::fs::remove_file(target).is_ok(),
        };
        if let Some((aside, old)) = &self.earlier {
            let _ = std::fs::rename(aside, old);
        }
        match (undone, self.backup.is_some()) {
            (true, true) => "the old file is back in place",
            (true, false) => "the new file was removed",
            (false, _) => "the new file was left in place",
        }
    }
}

/// Put `new` at `target` without ever leaving `target` missing or half-written:
/// copy next to it, make it executable, keep the old file as `.old`, then rename into place.
#[cfg_attr(not(test), allow(dead_code))]
fn replace_file(new: &Path, target: &Path) -> Result<Swap, String> {
    replace_file_inner(new, target, false)
}

/// `replace_file`. With `move_new`, `new` is moved next to `target` instead of copied
/// (instant on the same filesystem; copied when it is on another one), so it is gone afterwards.
fn replace_file_inner(new: &Path, target: &Path, move_new: bool) -> Result<Swap, String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = target.parent().ok_or("bad install path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = target.file_name().ok_or("bad install path")?.to_string_lossy().into_owned();
    let staging = dir.join(format!(".{name}.housekeeper-{}", std::process::id()));
    let stage = || -> std::io::Result<()> {
        if !move_new || std::fs::rename(new, &staging).is_err() {
            std::fs::copy(new, &staging)?;
        }
        std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755))?;
        std::fs::File::open(&staging)?.sync_all()
    };
    if let Err(e) = stage() {
        let _ = std::fs::remove_file(&staging);
        return Err(format!("couldn't write {}: {e}", staging.display()));
    }
    let backup = target.exists().then(|| dir.join(format!("{name}.old")));
    let mut earlier = None;
    if let Some(b) = &backup {
        // Set an earlier backup aside rather than delete it, in case this swap is undone.
        if b.symlink_metadata().is_ok() {
            let aside = dir.join(format!(".{name}.old.housekeeper-{}", std::process::id()));
            if let Err(e) = std::fs::rename(b, &aside) {
                let _ = std::fs::remove_file(&staging);
                return Err(format!("couldn't move {} aside: {e}", b.display()));
            }
            earlier = Some((aside, b.clone()));
        }
        // A hard link keeps the old file at `target` until the rename below replaces it.
        if std::fs::hard_link(target, b).is_err() {
            if let Err(e) = std::fs::copy(target, b) {
                let _ = std::fs::remove_file(b);
                let _ = std::fs::remove_file(&staging);
                if let Some((aside, old)) = &earlier {
                    let _ = std::fs::rename(aside, old);
                }
                return Err(format!("couldn't back up {}: {e}", target.display()));
            }
        }
    }
    let swap = Swap { backup, earlier };
    if let Err(e) = std::fs::rename(&staging, target) {
        let _ = std::fs::remove_file(&staging);
        if let Some(b) = &swap.backup {
            let _ = std::fs::remove_file(b);
        }
        if let Some((aside, old)) = &swap.earlier {
            let _ = std::fs::rename(aside, old);
        }
        return Err(format!("couldn't replace {}: {e}", target.display()));
    }
    Ok(swap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, status: Status) -> Row {
        let mut r = Row::new(name, "x");
        r.status = status;
        r
    }

    #[test]
    fn finds_the_versioned_folder() {
        let (old, inside, new) = versioned_dir(Path::new("/h/.local/opt/claude-desktop-3.6556.2/usr/bin/claude-desktop"), "19.1.7").unwrap();
        assert_eq!(old, Path::new("/h/.local/opt/claude-desktop-3.6556.2"));
        assert_eq!((inside.to_str().unwrap(), new.as_str()), ("usr/bin/claude-desktop", "claude-desktop-19.1.7"));
        assert!(versioned_dir(Path::new("/usr/bin/app"), "2.0").is_none());
        assert!(versioned_dir(Path::new("/o/app-2.0/bin/app"), "2.0").is_none(), "already that version");
    }

    #[test]
    fn picks_the_appimage_for_this_processor() {
        let a = |names: &[&str]| -> Vec<upstream::Asset> {
            names.iter().map(|n| upstream::Asset { name: n.to_string(), url: String::new(), sha256: None }).collect()
        };
        let pick = |names: &[&str], arch: &str| pick_appimage(&a(names), arch).map(|x| x.name.clone());
        // The only AppImage, even with no processor in its name.
        assert_eq!(pick(&["app_unpacked.zip", "App_v0.2.4_linux.AppImage"], "x86_64").unwrap(), "App_v0.2.4_linux.AppImage");
        // One per processor: ours.
        assert_eq!(pick(&["App-arm64.AppImage", "App-x86_64.AppImage"], "x86_64").unwrap(), "App-x86_64.AppImage");
        assert_eq!(pick(&["App-arm64.AppImage", "App-x86_64.AppImage"], "aarch64").unwrap(), "App-arm64.AppImage");
        // Another processor's only build is refused.
        assert!(pick(&["App-aarch64.AppImage"], "x86_64").is_err());
        // Two that can't be told apart: ask for an `asset` ending.
        assert!(pick(&["App.AppImage", "App-debug.AppImage"], "x86_64").is_err());
        assert!(pick(&["App.zip"], "x86_64").is_err());
    }

    #[test]
    fn restart_only_when_the_next_boot_has_the_latest() {
        let apps = vec![App { name: "Example Editor".into(), installed_rpm: Some("example-editor".into()), ..Default::default() }];
        let row = || {
            let mut r = Row::new("Example Editor", "rpm").versions("26.1201.41126-1", "26.1204.51411-1", false);
            r.fix = Some("sudo rpm-ostree update --uninstall $(rpm -q example-editor) --install example-editor".into());
            r
        };
        let staged = |v: &str| system::StagedState {
            pending: true,
            staged_rpms: ["example-editor".to_string()].into(),
            staged_versions: Some([("example-editor".to_string(), v.to_string())].into()),
            repo_rpms: ["example-editor".to_string()].into(),
            ..Default::default()
        };
        // The next boot has the latest: restart.
        let mut rows = vec![row()];
        note_restart(&mut rows, &staged("26.1204.51411-1"), &apps);
        assert!(rows[0].fix.as_deref().unwrap().starts_with("Restart the computer to finish installing 26.1204.51411-1"));
        // Switched to the repo but staged at the old version: still an update, by rpm-ostree upgrade.
        let mut rows = vec![row()];
        note_restart(&mut rows, &staged("26.1201.41126-1"), &apps);
        assert_eq!(rows[0].fix.as_deref(), Some("sudo rpm-ostree upgrade"));
        // An RPM whose version starts with "v", which the row leaves out.
        let terminal = vec![App { name: "Example Terminal".into(), installed_rpm: Some("example-terminal".into()), ..Default::default() }];
        let next = system::StagedState {
            pending: true,
            staged_versions: Some([("example-terminal".to_string(), "v0.2026.12.16.08.18.stable_00-1".to_string())].into()),
            ..Default::default()
        };
        let mut rows = vec![Row::new("Example Terminal", "rpm").versions("v0.2026.12.02.08.21.stable_02-1", "v0.2026.12.16.08.18.stable_00-1", false)];
        note_restart(&mut rows, &next, &terminal);
        assert!(rows[0].fix.as_deref().unwrap().starts_with("Restart the computer"), "{:?}", rows[0].fix);
        // Nothing pending, still from a local file: the configured fix stays.
        let mut rows = vec![row()];
        note_restart(&mut rows, &system::StagedState::default(), &apps);
        assert!(rows[0].fix.as_deref().unwrap().contains("--uninstall"));
    }

    #[test]
    fn an_uninstalled_rpm_waits_for_a_restart() {
        let apps = vec![App { name: "Example Terminal".into(), installed_rpm: Some("example-terminal".into()), ..Default::default() }];
        let terminal = || vec![Row::new("Example Terminal", "rpm").versions("1.0-1", "1.0-1", false)];
        let has = |layered: &[&str], removed: &[&str]| system::StagedState {
            pending: !removed.is_empty(),
            layered: layered.iter().map(|p| p.to_string()).collect(),
            removed: removed.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        };
        let mut rows = terminal();
        note_restart(&mut rows, &has(&["example-terminal"], &[]), &apps);
        assert_eq!((rows[0].status, &rows[0].remove), (Status::UpToDate, &Some(Removal::Rpm { package: "example-terminal".into() })));
        let mut rows = terminal();
        note_restart(&mut rows, &has(&[], &["example-terminal"]), &apps);
        assert!(rows[0].leaving() && rows[0].remove.is_none());
        // Part of the system image: no way to uninstall it here.
        let mut rows = terminal();
        note_restart(&mut rows, &has(&["gtk3-devel"], &[]), &apps);
        assert!(!rows[0].leaving() && rows[0].remove.is_none());
    }

    #[test]
    fn headline_admits_failed_checks() {
        let p = Paint(false);
        let ok = report(&[row("A", Status::UpToDate)], false, &p);
        assert!(ok.starts_with("Everything is up to date."));
        let failed = report(&[row("A", Status::UpToDate), row("B", Status::Error)], false, &p);
        assert!(failed.starts_with("No updates found, but 1 check failed"));
        let update = report(&[row("A", Status::Update), row("B", Status::Error)], false, &p);
        assert!(update.starts_with("Updates available (1)"));
    }

    #[test]
    fn replaces_files_safely() {
        let dir = std::env::temp_dir().join(format!("housekeeper-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (new, target) = (dir.join("download"), dir.join("App-1.0.AppImage"));
        let machine = host_machine().unwrap_or(0).to_le_bytes();
        let image = |tail: &[u8]| [b"\x7fELF\x02\x01\x01\x00AI\x02\0\0\0\0\0\x02\x00".as_slice(), &machine, tail].concat();
        // First install: nothing to back up; undo removes it.
        std::fs::write(&new, image(b"one")).unwrap();
        let swap = replace_file(&new, &target).unwrap();
        assert_eq!(swap.undo(&target), "the new file was removed");
        assert!(!target.exists());
        assert_eq!(replace_file(&new, &target).unwrap().keep(), None);
        // Second: the old file becomes `.old`.
        std::fs::write(&new, image(b"two")).unwrap();
        let backup = replace_file(&new, &target).unwrap().keep().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), image(b"two"));
        assert_eq!(std::fs::read(&backup).unwrap(), image(b"one"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        // An undone swap restores both the file and the earlier backup.
        std::fs::write(&new, image(b"three")).unwrap();
        let swap = replace_file(&new, &target).unwrap();
        assert_eq!(swap.undo(&target), "the old file is back in place");
        assert_eq!(std::fs::read(&target).unwrap(), image(b"two"));
        assert_eq!(std::fs::read(&backup).unwrap(), image(b"one"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "no leftover temp files");
        // Downloads: an AppImage needs its header and a whole image; a checksum must match.
        if util::have("7z") {
            std::fs::write(&new, image(b"no image after the header")).unwrap();
            let err = verify(&new, None, "appimage").unwrap_err();
            assert!(err.contains("damaged"), "a header alone isn't enough: {err}");
        }
        let mut no_type = image(b"x");
        no_type[16] = 0;
        std::fs::write(&new, no_type).unwrap();
        assert_eq!(verify(&new, None, "appimage").unwrap_err(), "the download is not an AppImage");
        if host_machine().is_some() {
            let mut other = image(b"x");
            other[18] ^= 0x40;
            std::fs::write(&new, other).unwrap();
            assert!(verify(&new, None, "appimage").unwrap_err().contains("different kind of processor"));
        }
        std::fs::write(&new, b"\x7fELF\x02\x01\x01\x00\x00\x00\x00 plain program").unwrap();
        assert!(verify(&new, None, "appimage").is_err());
        std::fs::write(&new, b"<html>").unwrap();
        assert!(verify(&new, None, "appimage").is_err());
        assert!(verify(&new, Some("00"), "other").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_duplicate_rows_apart() {
        let r = |name: &str, kind: &str| Row::new(name, kind);
        let mut rows = vec![r("Firefox", "flatpak user"), r("Firefox", "flatpak system"), r("Gimp", "flatpak user"), r("Gimp", "flatpak user"), r("Zed", "appimage")];
        unique_names(&mut rows);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Firefox (user)", "Firefox (system)", "Gimp (user)", "Gimp (user) 2", "Zed"]);
    }

    #[test]
    fn exit_code_flags_incomplete_checks() {
        assert_eq!(exit_code(&[row("A", Status::UpToDate), row("B", Status::Update), row("C", Status::NotInstalled)]), 0);
        for s in [Status::Error, Status::Unknown, Status::NoSource] {
            assert_eq!(exit_code(&[row("A", Status::UpToDate), row("B", s)]), 2);
        }
        let mut partial = row("A", Status::Update);
        partial.partial = true;
        assert_eq!(exit_code(&[partial]), 2);
    }

    #[test]
    fn headline_admits_unknown_versions() {
        let p = Paint(false);
        let text = report(&[row("A", Status::UpToDate), row("B", Status::Unknown), row("C", Status::Error)], false, &p);
        assert!(text.starts_with("No updates found, but 1 check failed and 1 app has an unknown version"));
        let text = report(&[row("A", Status::UpToDate), row("B", Status::NoSource)], false, &p);
        assert!(text.starts_with("No updates found, but 1 app has no update source"));
        let all = [row("B", Status::Unknown), row("C", Status::Error), row("D", Status::NoSource)];
        assert!(report(&all, false, &p).starts_with("No updates found, but 1 check failed, 1 app has an unknown version and 1 app has no update source"));
    }
}
