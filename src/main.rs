//! upcheck: one command that checks every app on this machine for updates.

mod appimage;
mod config;
mod gui;
mod icons;
mod model;
mod system;
mod upstream;
mod util;

use config::{App, Config};
use model::{Row, Status};
use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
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

Put quotes around names with spaces: upcheck mark 'Demo VPN' 1.1.3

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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arity = |n: usize, usage: &str| -> Result<(), String> {
        if args.len() == n { Ok(()) } else { Err(format!("usage: {usage}  (put quotes around names with spaces)")) }
    };
    let result: Result<i32, String> = match args.first().map(String::as_str) {
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            Ok(0)
        }
        Some("get") => arity(2, "upcheck get <name>").and_then(|_| config::load()).and_then(|c| get(&c, &args[1])).map(|_| 0),
        Some("mark") => arity(3, "upcheck mark <name> <version>")
            .and_then(|_| config::load())
            .and_then(|c| mark(&c, &args[1], &args[2]))
            .map(|_| 0),
        Some("gui") => arity(1, "upcheck gui").and_then(|_| gui::run()).map(|_| 0),
        Some("config") => arity(1, "upcheck config").and_then(|_| config::load()).map(|_| {
            println!("{}", config::config_path().display());
            0
        }),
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
    match result {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("upcheck: {e}");
            std::process::exit(1);
        }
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
    let ignore: HashSet<String> = cfg.ignore.iter().map(|s| s.trim().to_lowercase()).collect();
    let dirs: Vec<PathBuf> = cfg.appimage_dirs.iter().map(|d| expand(d)).collect();
    let (state, state_error) = match config::load_state() {
        Ok(s) => (s, None),
        Err(e) => (config::State::new(), Some(Row::error("upcheck saved versions", "upcheck", e))),
    };

    let (mut rows, restart_pending): (Vec<Row>, bool) = std::thread::scope(|s| {
        let mut jobs = vec![
            ("Flatpak", s.spawn(|| generic_icons(system::flatpak(&claimed_flatpaks, &ignore)))),
            ("System image", s.spawn(|| generic_icons(system::rpm_ostree()))),
            ("Homebrew", s.spawn(|| generic_icons(system::brew()))),
            ("AppImages", s.spawn(|| system::appimages(&dirs, &claimed_files, &ignore))),
        ];
        if distrobox {
            jobs.push(("Distrobox", s.spawn(|| generic_icons(system::distrobox()))));
        }
        let pending = s.spawn(system::restart_pending);
        let ignored = |a: &&App| {
            ignore.contains(&a.name.to_lowercase())
                || a.installed_flatpak.as_ref().is_some_and(|id| ignore.contains(&id.to_lowercase()))
        };
        for app in cfg.app.iter().filter(|a| !ignored(a)) {
            let state = &state;
            jobs.push((app.name.as_str(), s.spawn(move || {
                let mut row = app.check(state);
                row.icon = icons::for_app(app);
                vec![row]
            })));
        }
        // A crashed check shows up as an error instead of silently vanishing.
        let rows = jobs
            .into_iter()
            .flat_map(|(name, j)| j.join().unwrap_or_else(|_| vec![Row::error(name, "upcheck", "this check crashed")]))
            .collect();
        (rows, pending.join().unwrap_or(false))
    });
    // Layered RPMs installed into a deployment that's waiting for a restart don't show in `rpm -q` yet.
    if restart_pending {
        for r in rows.iter_mut().filter(|r| r.kind == "rpm" && r.status == Status::Update) {
            let n = "A system update is waiting for a restart. If you already ran the fix, restart first.";
            r.note = Some(r.note.take().map_or(n.to_string(), |old| format!("{old} {n}")));
        }
    }
    if state_error.is_some() {
        // `mark` can't help until the saved-versions file is fixed.
        for r in rows.iter_mut().filter(|r| r.status == Status::Unknown) {
            r.note = Some("installed version unknown, and the saved-versions file is damaged (see below).".into());
        }
        for r in rows.iter_mut().filter(|r| r.status == Status::Error) {
            if let Some(n) = r.note.as_mut().filter(|n| n.contains("`upcheck mark")) {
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
        eprint!("Checking Flatpak, system, Homebrew, AppImages and {} tracked apps...", cfg.app.len());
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
    // A closed pipe (`upcheck | head`) is not worth a panic.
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
            line(&mut out, r, format!("{} → {}", v(&r.installed), p.bold(&v(&r.latest))));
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
            out.push(format!("  {}", p.dim("Run `upcheck --all` to see versions.")));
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
        format!("no app called \"{name}\" in {}. Tracked apps: {}", config::config_path().display(), names.join(", "))
    })
}

/// Record the installed version of a tracked app, tied to its AppImage file if it has one.
fn mark(cfg: &Config, name: &str, version: &str) -> Result<(), String> {
    let app = find_app(cfg, name)?;
    let version = app.normalize(version);
    if version.is_empty() {
        return Err("the version can't be empty".into());
    }
    if !app.exact && !util::has_number(&version) {
        return Err(format!("\"{version}\" has no number, so upcheck couldn't compare it. Use the version the app shows, e.g. 1.2.3."));
    }
    let file = app.installed_appimage.as_deref().map(expand).filter(|p| p.is_file());
    config::save_state_version(&app.name, &version, file.as_deref())?;
    println!("Recorded {} as version {version}.", app.name);
    // Say so when upcheck reads a different version itself, since that one wins.
    let state = config::load_state()?;
    match app.detected_version(&state) {
        None => println!("Note: {} isn't installed where sources.toml says, so this has no effect yet.", app.name),
        Some(Some(v)) if !app.same_version(&v, &version) => println!(
            "Note: upcheck reads version {v} from the app itself, and that takes priority over this record."
        ),
        _ => {}
    }
    Ok(())
}

/// Download the newest release asset of a tracked app and install it.
fn get(cfg: &Config, name: &str) -> Result<(), String> {
    let app = find_app(cfg, name)?;
    let (Some(repo), Some(suffix)) = (&app.github, &app.asset) else {
        return Err(format!(
            "{} has no `github` and `asset` in sources.toml, so upcheck can't download it.{}",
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
        println!("Another `upcheck get {}` is running; waiting for it...", config::shell_word(&app.name));
        lock.lock().map_err(|e| format!("couldn't lock {}: {e}", lock_path.display()))?;
    }

    // Fail before downloading if the result couldn't be recorded or found again.
    let state = config::load_state()?;
    let release = upstream::github(repo)?;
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
    let asset = release
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().ends_with(&suffix_l))
        .ok_or_else(|| format!("release {} of {repo} has no file ending in \"{suffix}\"", release.version))?;
    let file = Path::new(&asset.name).file_name().ok_or("the release file has no name")?;
    let lower = asset.name.to_lowercase();
    let kind = if lower.ends_with(".flatpak") {
        "flatpak"
    } else if lower.ends_with(".appimage") {
        "appimage"
    } else {
        "other"
    };
    let target = match (kind, &app.installed_appimage) {
        // Install over the real file if the configured path is a symlink to it.
        ("appimage", Some(p)) => Some(std::fs::canonicalize(expand(p)).unwrap_or_else(|_| expand(p))),
        ("appimage", None) => {
            return Err(format!(
                "{} has no installed_appimage in sources.toml, so upcheck wouldn't find the AppImage after \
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
    let tmp = work.join(file);
    println!("Downloading {} {version} ({})", app.name, asset.name);
    util::download_to(&asset.url, &tmp)?;
    verify(&tmp, asset.sha256.as_deref(), kind)?;
    match (&asset.sha256, kind) {
        (Some(_), _) => println!("Checksum matches the one GitHub lists."),
        (None, "appimage") => println!("GitHub lists no checksum for this file, so only its contents were checked."),
        (None, "flatpak") => println!("GitHub lists no checksum for this file; Flatpak checks the bundle as it installs."),
        (None, _) => println!("GitHub lists no checksum for this file, so upcheck could not verify it."),
    }

    match (kind, target) {
        ("flatpak", _) => {
            let scope = flatpak_scope(app.installed_flatpak.as_deref());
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
            let swap = replace_file(&tmp, target)?;
            if let Err(e) = config::save_state_version(&app.name, version, Some(target)) {
                // Without the record the new file would look like the old version: undo the swap.
                return Err(format!("couldn't record the new version ({e}); {}", swap.undo(target)));
            }
            if let Some(b) = swap.keep() {
                println!("Old version kept at {}", b.display());
            }
            println!("Installed {}", target.display());
        }
        _ => {
            let keep = config::cache_dir().join(file);
            std::fs::rename(&tmp, &keep).map_err(|e| format!("{}: {e}", keep.display()))?;
            println!("Saved to {}. upcheck can't install this kind of file; install it by hand.", keep.display());
            return Ok(());
        }
    }
    println!("{} is now {version}.", app.name);
    Ok(())
}

/// Check a download: its SHA-256 when GitHub lists one; for an AppImage, its header
/// (a runnable ELF program marked as an AppImage) and that every file inside reads back whole.
fn verify(path: &Path, sha256: Option<&str>, kind: &str) -> Result<(), String> {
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
        let got = util::sha256(path)?;
        if got != want {
            return Err(format!("the download is damaged: SHA-256 is {got}, GitHub lists {want}"));
        }
    }
    if kind == "appimage" {
        appimage::validate(path)?;
    }
    Ok(())
}

/// This computer's ELF machine number, for the processors upcheck knows.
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
fn replace_file(new: &Path, target: &Path) -> Result<Swap, String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = target.parent().ok_or("bad install path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let name = target.file_name().ok_or("bad install path")?.to_string_lossy().into_owned();
    let staging = dir.join(format!(".{name}.upcheck-{}", std::process::id()));
    let stage = || -> std::io::Result<()> {
        std::fs::copy(new, &staging)?;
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
            let aside = dir.join(format!(".{name}.old.upcheck-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("upcheck-replace-{}", std::process::id()));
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
