//! What the window knows and does, without drawing anything: tasks, jobs, the "Add app"
//! form, text helpers, and running commands. Kept apart from the GPUI view so it can be tested.

use crate::config::{self, App};
use crate::model::{Action, Row, Status};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One update to run: the row's name, the shell command, and whether it needs root.
#[derive(Clone)]
pub struct Work {
    pub name: String,
    pub cmd: String,
    pub admin: bool,
}

/// What a check found, plus what sources.toml says, for the "Manage apps" page.
pub struct Checked {
    pub rows: Vec<Row>,
    pub ignore: Vec<String>,
    pub tracked: Vec<Tracked>,
    /// Icons for names in the ignore list that have no row (lowercase name, icon).
    pub ignored_icons: Vec<(String, PathBuf)>,
}

/// One `[[app]]` entry in sources.toml.
#[derive(Clone)]
pub struct Tracked {
    pub name: String,
    pub kind: String,
    /// Its Flatpak ID, which the ignore list may name instead.
    pub flatpak: Option<String>,
    /// Only looked up when the app is ignored (otherwise its row has it).
    pub icon: Option<PathBuf>,
}

/// One line of the "Manage apps" list.
pub struct Entry {
    pub name: String,
    pub kind: String,
    pub icon: Option<PathBuf>,
    pub checked: bool,
    pub tracked: bool,
    /// Another name the ignore list may use for it (a Flatpak ID).
    pub alt: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Updates,
    Manage,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Place {
    #[default]
    AppImage,
    Flatpak,
    Rpm,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Source {
    #[default]
    Github,
    Json,
}

/// The "Add app" form.
#[derive(Default)]
pub struct AppForm {
    pub name: String,
    pub place: Place,
    pub path: String,
    pub flatpak: String,
    pub rpm: String,
    pub source: Source,
    pub repo: String,
    pub asset: String,
    pub url: String,
    pub pointer: String,
}

impl AppForm {
    /// The `[[app]]` entry this form describes, or what is still missing.
    pub fn app(&self) -> Result<App, String> {
        let field = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let name = field(&self.name).ok_or("Give the app a name.")?;
        let mut app = App { name, ..Default::default() };
        match self.place {
            Place::AppImage => app.installed_appimage = Some(field(&self.path).ok_or("Choose the AppImage file.")?),
            Place::Flatpak => app.installed_flatpak = Some(field(&self.flatpak).ok_or("Enter the Flatpak ID, such as com.example.App.")?),
            Place::Rpm => app.installed_rpm = Some(field(&self.rpm).ok_or("Enter the RPM package name.")?),
        }
        match self.source {
            Source::Github => {
                let repo = field(&self.repo).ok_or("Enter the GitHub repository as owner/repo.")?;
                // A pasted repository address works too.
                let short = repo
                    .strip_prefix("https://github.com/")
                    .or_else(|| repo.strip_prefix("github.com/"))
                    .map(|r| r.trim_end_matches('/').trim_end_matches(".git").to_string())
                    .unwrap_or(repo);
                app.github = Some(short);
                app.asset = field(&self.asset);
            }
            Source::Json => {
                app.json_url = Some(field(&self.url).ok_or("Enter the address of the JSON file.")?);
                app.json_pointer = Some(field(&self.pointer).ok_or("Enter where the version is in the JSON, such as /version.")?);
            }
        }
        Ok(app)
    }
}

/// A config error about one app, said without the app's name in front.
pub fn form_error(e: &str, name: &str) -> String {
    let e = e.strip_prefix(&format!("{name}: ")).unwrap_or(e);
    // The form's words for sources.toml's keys.
    let mut e = e.to_string();
    for (key, words) in [
        ("installed_appimage and installed_file need", "the AppImage file needs"),
        ("installed_appimage", "the AppImage file"),
        ("json_pointer", "the version location"),
        ("json_url", "the JSON address"),
        ("github", "the repository"),
        ("asset", "the file ending"),
    ] {
        e = e.replace(key, words);
    }
    let mut c = e.chars();
    let e = c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default();
    if e.ends_with('.') { e } else { format!("{e}.") }
}

#[derive(Clone, PartialEq)]
pub enum Job {
    Queued,
    Running,
    Done,
    /// A plain-language reason for the row, and where the full output starts in the log.
    Failed { reason: &'static str, log_at: usize },
    Launched,
}

impl Job {
    pub fn active(&self) -> bool {
        matches!(self, Job::Queued | Job::Running)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum LogKind {
    Done,
    Failed,
    Output,
}

/// What the window keeps from a check, with sources.toml's ignore list and `[[app]]` entries.
pub fn snapshot(cfg: &config::Config, rows: Vec<Row>) -> Checked {
    let off = |n: &str| cfg.ignore.iter().any(|i| i.trim().eq_ignore_ascii_case(n.trim()));
    let tracked = cfg
        .app
        .iter()
        .map(|a| {
            let ignored = off(&a.name) || a.installed_flatpak.as_deref().is_some_and(off);
            Tracked {
                name: a.name.clone(),
                kind: a.configured_kind().to_string(),
                flatpak: a.installed_flatpak.clone(),
                // Ignored apps have no row to carry an icon.
                icon: if ignored { crate::icons::for_app(a) } else { None },
            }
        })
        .collect();
    let names: Vec<&str> = cfg.app.iter().map(|a| a.name.as_str()).collect();
    Checked { rows, ignored_icons: ignored_icons(&cfg.ignore, &names), ignore: cfg.ignore.clone(), tracked }
}

/// Icons for ignored names that aren't `[[app]]` entries: a Flatpak ID, or an installed app's name.
pub fn ignored_icons(ignore: &[String], apps: &[&str]) -> Vec<(String, PathBuf)> {
    ignore
        .iter()
        .map(|i| i.trim())
        .filter(|i| !i.is_empty() && !apps.iter().any(|a| a.eq_ignore_ascii_case(i)))
        .filter_map(|i| crate::icons::flatpak(i, true).or_else(|| crate::icons::by_name(i)).map(|p| (i.to_lowercase(), p)))
        .collect()
}

/// sources.toml's modified time.
pub fn config_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(config::config_path()).and_then(|m| m.modified()).ok()
}

/// A path under the home folder written with `~/`, as sources.toml's examples are.
pub fn tilde(path: &str) -> String {
    let home = crate::util::home();
    match Path::new(path).strip_prefix(&home) {
        Ok(rest) if home != Path::new("/") => format!("~/{}", rest.display()),
        _ => path.to_string(),
    }
}

/// Editors for sources.toml, in order of preference, with a known install path for those
/// that may not be on PATH when the window starts from the menu. `xdg-open` is the last resort.
pub const EDITORS: [(&str, Option<&str>); 8] = [
    ("cursor", None),
    ("antigravity", Some("/home/linuxbrew/.linuxbrew/bin/antigravity")),
    ("zed", None),
    ("code", None),
    ("kate", None),
    ("kwrite", None),
    ("gnome-text-editor", None),
    ("xdg-open", None),
];

/// The first editor found: (program to run, name to show).
pub fn pick_editor(on_path: impl Fn(&str) -> bool, exists: impl Fn(&str) -> bool) -> Option<(String, &'static str)> {
    EDITORS.iter().find_map(|(name, known)| {
        if on_path(name) {
            Some((name.to_string(), *name))
        } else {
            known.filter(|k| exists(k)).map(|k| (k.to_string(), *name))
        }
    })
}

/// Open a file in the first editor found, detached so it outlives the window.
pub fn open_in_editor(path: &Path) -> Result<&'static str, String> {
    use std::os::unix::process::CommandExt;
    let (prog, name) = pick_editor(crate::util::have, |p| Path::new(p).is_file()).ok_or("No text editor found. Open sources.toml yourself.")?;
    let mut child = Command::new(&prog)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("Couldn't start {name}: {e}"))?;
    // Reap it when it exits, so it never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(if name == "xdg-open" { "your default editor" } else { name })
}

/// The letter tile's colour for an app with no icon (0xRRGGBB), by where it came from.
pub fn kind_color(kind: &str) -> u32 {
    let k = kind.to_lowercase();
    if k.starts_with("flatpak") {
        0x2f6fdb
    } else if k.starts_with("appimage") {
        0x7c4ddb
    } else if k.starts_with("system") {
        0x0d7d72
    } else if k.starts_with("brew") {
        0xb83fb0
    } else if k.starts_with("rpm") {
        0xc2523a
    } else if k.starts_with("distrobox") {
        0x4f7a1f
    } else {
        0x5a6675
    }
}

/// "flatpak user" → "Flatpak · user", "appimage, may self-update" → "AppImage · updates itself when opened".
pub fn kind_label(kind: &str) -> String {
    let (base, extra) = match kind.split_once(", ") {
        Some((b, e)) => (b, Some(e)),
        None => (kind, None),
    };
    let mut words = base.splitn(2, ' ');
    let head = words.next().unwrap_or_default();
    let rest = words.next();
    let name = match head {
        "flatpak" => "Flatpak".to_string(),
        "appimage" => "AppImage".to_string(),
        "brew" => "Homebrew".to_string(),
        "rpm" => "RPM".to_string(),
        "system" => "System image".to_string(),
        "distrobox" => "Distrobox".to_string(),
        "app" => "App".to_string(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    };
    let mut out = name;
    if let Some(r) = rest {
        out.push_str(" · ");
        out.push_str(r);
    }
    if let Some(e) = extra {
        out.push_str(" · ");
        out.push_str(if e == "may self-update" { "updates itself when opened" } else { e });
    }
    out
}

/// Flatpak runtimes and containers report a count ("3 updates"), not a version.
pub fn is_count(row: &Row) -> bool {
    let latest = row.latest.as_deref().unwrap_or("");
    row.installed.is_none() && (latest.ends_with(" update") || latest.ends_with(" updates"))
}

/// Shorten two long versions so the part that changed stays visible:
/// "2026.12.07.1821-8ccc24e8" / "2026.12.08.1245-89e405e2b" → "…07.1821-8ccc24e8" / "…08.1245-89e405e2b".
pub fn short_pair(a: &str, b: &str, max: usize) -> (String, String) {
    if a.chars().count() <= max && b.chars().count() <= max {
        return (a.to_string(), b.to_string());
    }
    let (a, b) = strip_common(a, b);
    (elide_middle(&a, max), elide_middle(&b, max))
}

/// Drop the start two versions share, cutting after a separator so no number is split.
pub fn strip_common(a: &str, b: &str) -> (String, String) {
    let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let cut = a.chars().take(common).collect::<Vec<_>>().iter().rposition(|c| matches!(c, '.' | '-' | '+' | '_' | '~')).map(|i| i + 1).unwrap_or(0);
    let trim = |s: &str| -> String {
        if cut >= 4 { format!("…{}", s.chars().skip(cut).collect::<String>()) } else { s.to_string() }
    };
    (trim(a), trim(b))
}

/// The reason an update failed, in plain words. The full output stays in the log.
pub fn failure_reason(output: &str) -> &'static str {
    let o = output.to_lowercase();
    if o.contains("password prompt was cancelled") {
        return "the password prompt was cancelled";
    }
    // upcheck's own download checks first: they name the problem exactly.
    if o.contains("different kind of processor") {
        return "the download is for a different processor";
    } else if o.contains("the download is damaged") {
        return "the download was damaged";
    } else if o.contains("the download is not an appimage") {
        return "the download isn't an AppImage";
    } else if o.contains("checking the download") && o.contains("took longer") {
        return "checking the download took too long";
    } else if o.contains("the download is empty") {
        return "the download was empty";
    } else if o.contains("7z isn't installed") {
        return "7z is needed to check the download";
    }
    if ["error: 404", "error: 410", "404 not found", "410 gone"].iter().any(|s| o.contains(s)) {
        "the download link is broken"
    } else if o.contains("curl: (22)") || o.contains("403 forbidden") {
        "the server refused the download"
    } else if ["curl: (6)", "curl: (7)", "curl: (18)", "curl: (28)", "curl: (56)", "could not resolve", "unreachable", "timed out"].iter().any(|s| o.contains(s)) {
        "couldn't reach the server"
    } else if o.contains("permission denied") {
        "permission denied"
    } else if o.contains("no space left") {
        "the disk is full"
    } else {
        "something went wrong"
    }
}

pub fn elide_middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let head = (max - 1) / 2;
    let tail = max - 1 - head;
    let h: String = s.chars().take(head).collect();
    let t: String = s.chars().skip(n - tail).collect();
    format!("{h}…{t}")
}

pub fn or_unknown(s: &str) -> &str {
    if s.is_empty() { "unknown" } else { s }
}

pub fn elide(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max - 1).collect();
        format!("{cut}…")
    }
}

// ── Running things ────────────────────────────────────────────────────────────

/// Point `upcheck ...` commands at this binary, which may not be on PATH when launched from a menu.
pub fn with_self(cmd: &str) -> String {
    match (cmd.strip_prefix("upcheck "), std::env::current_exe()) {
        (Some(rest), Ok(exe)) => format!("'{}' {rest}", exe.display()),
        _ => cmd.to_string(),
    }
}

pub fn run_shell(cmd: &str) -> (bool, String) {
    match Command::new("sh").arg("-c").arg(format!("{{ {cmd}\n}} 2>&1")).stdin(Stdio::null()).output() {
        Ok(out) => (out.status.success(), clean_output(&String::from_utf8_lossy(&out.stdout))),
        Err(e) => (false, e.to_string()),
    }
}

/// Drop blank lines and curl's progress-bar lines.
pub fn clean_output(text: &str) -> String {
    text.split(['\n', '\r'])
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#') && !l.trim_end().ends_with('%'))
        .collect::<Vec<_>>()
        .join("\n")
}

pub const CANCELLED: &str = "The password prompt was cancelled, so nothing was changed.";

/// Run several root commands under one `pkexec`, so the user types the password once.
/// Markers around each command split the output and exit status back out per command.
pub fn run_admin(cmds: &[String]) -> Vec<(bool, String)> {
    let mut script = String::new();
    for (i, c) in cmds.iter().enumerate() {
        // A newline before "}": a `# comment` at the end of the command must not swallow it.
        script.push_str(&format!("echo '@@upcheck-job {i}'\n{{ {c}\n}} 2>&1\necho \"@@upcheck-rc {i} $?\"\n"));
    }
    match Command::new("pkexec").args(["sh", "-c", &script]).stdin(Stdio::null()).output() {
        Ok(out) => split_admin(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr), cmds.len()),
        Err(e) => vec![(false, format!("couldn't ask for the password: could not start pkexec: {e}")); cmds.len()],
    }
}

pub fn split_admin(stdout: &str, stderr: &str, n: usize) -> Vec<(bool, String)> {
    let mut text = vec![String::new(); n];
    let mut rc: Vec<Option<bool>> = vec![None; n];
    let mut at = None;
    for line in stdout.lines() {
        if let Some(i) = line.strip_prefix("@@upcheck-job ").and_then(|i| i.trim().parse::<usize>().ok()).filter(|i| *i < n) {
            at = Some(i);
        } else if let Some(rest) = line.strip_prefix("@@upcheck-rc ") {
            let mut it = rest.split_whitespace().map(|x| x.parse::<i32>().ok());
            if let (Some(Some(i)), Some(Some(code))) = (it.next(), it.next()) {
                if let Some(slot) = rc.get_mut(i as usize) {
                    *slot = Some(code == 0);
                }
            }
            at = None;
        } else if let Some(i) = at {
            text[i].push_str(line);
            text[i].push('\n');
        }
    }
    (0..n)
        .map(|i| match rc[i] {
            Some(ok) => (ok, clean_output(&text[i])),
            // Never started: the prompt was dismissed or refused, or an earlier command stopped the script.
            None if rc.iter().all(Option::is_none) => (false, format!("{CANCELLED}\n{}", stderr.trim())),
            None => (false, "Didn't run.".to_string()),
        })
        .collect()
}

pub fn open_terminal(cmd: &str) -> Result<(), String> {
    // A newline, not ";": a `# comment` at the end of the command must not swallow the pause.
    let script = format!("{cmd}\necho; printf 'Finished. Press Enter to close...'; read -r _");
    let candidates: [(&str, &[&str]); 5] = [
        ("konsole", &["-e", "sh", "-c"]),
        ("ptyxis", &["--", "sh", "-c"]),
        ("gnome-terminal", &["--", "sh", "-c"]),
        ("kgx", &["-e", "sh", "-c"]),
        ("xterm", &["-e", "sh", "-c"]),
    ];
    for (term, args) in candidates {
        if crate::util::have(term) {
            return Command::new(term)
                .args(args)
                .arg(&script)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string());
        }
    }
    Err(format!("no terminal app found. Run this yourself: {cmd}"))
}

pub fn now() -> String {
    Command::new("date")
        .arg("+%H:%M")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

pub fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// What a row's button does when no job is showing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ButtonKind {
    Update,
    Install,
    Retry,
    Terminal,
    Open,
}

/// The button a row offers when no job is showing. `failed` makes it "Retry".
pub fn button_view(row: &Row, failed: bool) -> Option<(ButtonKind, String)> {
    let install = row.status == Status::NotInstalled;
    let verb = if install { "Install" } else { "Update" };
    match row.action() {
        Action::Run(_) | Action::Admin(_) if failed => Some((ButtonKind::Retry, "Retry".into())),
        Action::Run(_) | Action::Admin(_) => Some((if install { ButtonKind::Install } else { ButtonKind::Update }, verb.into())),
        Action::Terminal(_) => Some((ButtonKind::Terminal, format!("{verb} in terminal"))),
        Action::Open(_) => Some((ButtonKind::Open, "Open download page".into())),
        Action::None => None,
    }
}

/// The note shown under a row. Fix text with no button (e.g. "Restart to finish") is an
/// instruction, so it shows as the note.
pub fn row_note(row: &Row) -> Option<String> {
    row.note.clone().or_else(|| row.fix.clone().filter(|_| matches!(row.action(), Action::None)))
}

/// The first letter of a name, for an app with no icon.
pub fn letter(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

/// The config error banner's title: plain words, with the line number when the message has one.
pub fn error_title(msg: &str) -> String {
    let line = msg.split("line ").nth(1).map(|s| s.chars().take_while(char::is_ascii_digit).collect::<String>()).filter(|n| !n.is_empty());
    match line {
        Some(n) => format!("Your tracked apps file has a mistake on line {n}"),
        None => "Your tracked apps file has a mistake".to_string(),
    }
}

/// How a row's versions read: a pill for an update, plain text otherwise.
#[derive(Clone, PartialEq, Debug)]
pub enum Versions {
    /// "installed → latest", both shortened to fit.
    Pair(String, String),
    /// One version, with an optional muted word in front ("New", "Latest").
    Single { label: Option<&'static str>, text: String, accent: bool, pill: bool },
    None,
}

/// What the version column shows for a row, and the full text for its tooltip.
/// `max` is how many characters one version may take; `done` means its update just ran.
/// In a `narrow` window a long pair becomes "New <latest>", so the name keeps its room.
pub fn versions(row: &Row, max: usize, done: bool, narrow: bool) -> (Versions, String) {
    let installed = row.installed.as_deref().unwrap_or("");
    let latest = row.latest.as_deref().unwrap_or("");
    let count = is_count(row);
    match row.status {
        // A count ("3 updates") once updated: the action column already says "Updated".
        Status::Update if done && count => (Versions::None, String::new()),
        // Just updated or installed: the new version, plain, until the re-check confirms it.
        Status::Update | Status::NotInstalled if done => {
            let what = if row.status == Status::NotInstalled { "Installed" } else { "Updated to" };
            (Versions::Single { label: None, text: elide(latest, max), accent: false, pill: false }, format!("{what} {latest}"))
        }
        // A count ("3 updates") is not a version: no "New", nothing to compare.
        Status::Update if count => (Versions::Single { label: None, text: elide(latest, max), accent: true, pill: true }, latest.to_string()),
        Status::Update => {
            let full = format!("Installed: {}\nLatest: {}", or_unknown(installed), or_unknown(latest));
            if installed.is_empty() {
                return (Versions::Single { label: Some("New"), text: elide(latest, max), accent: true, pill: true }, full);
            }
            if narrow && installed.chars().count() + latest.chars().count() > 16 {
                // Without the start both share, cut at the end so what changed stays visible.
                // "New" only when the whole version still fits beside it.
                let (_, b) = strip_common(installed, latest);
                let label = (b.chars().count() <= max).then_some("New");
                return (Versions::Single { label, text: elide(&b, max), accent: true, pill: true }, full);
            }
            let (a, b) = short_pair(installed, latest, max);
            (Versions::Pair(a, b), full)
        }
        Status::NotInstalled | Status::Unknown if !latest.is_empty() => {
            (Versions::Single { label: Some("Latest"), text: elide(latest, max), accent: false, pill: false }, format!("Latest: {latest}"))
        }
        Status::UpToDate | Status::NoSource if !installed.is_empty() => {
            (Versions::Single { label: None, text: elide(installed, max), accent: false, pill: false }, format!("Installed: {installed}"))
        }
        _ => (Versions::None, String::new()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_download_check_failures() {
        let r = super::failure_reason;
        assert_eq!(r("Error: the download is an AppImage for a different kind of processor, not x86_64."), "the download is for a different processor");
        assert_eq!(r("Error: the download is damaged: its files don't read back whole"), "the download was damaged");
        assert_eq!(r("Error: checking the download: 7z took longer than 600s"), "checking the download took too long");
        assert_eq!(r("curl: (6) Could not resolve host"), "couldn't reach the server");
        assert_eq!(r("curl: (28) Operation too slow"), "couldn't reach the server");
        assert_eq!(r("Error: the download is empty"), "the download was empty");
        assert_eq!(r(super::CANCELLED), "the password prompt was cancelled");
    }

    #[test]
    fn add_app_form_builds_entries() {
        use super::{AppForm, Place, Source};
        let mut f = AppForm { name: " Foo ".into(), path: "~/Applications/Foo.AppImage".into(), repo: "https://github.com/foo/bar.git".into(), ..Default::default() };
        let app = f.app().unwrap();
        assert_eq!((app.name.as_str(), app.github.as_deref(), app.asset.as_deref()), ("Foo", Some("foo/bar"), None));
        assert_eq!(app.installed_appimage.as_deref(), Some("~/Applications/Foo.AppImage"));
        f.place = Place::Flatpak;
        assert_eq!(f.app().unwrap_err(), "Enter the Flatpak ID, such as com.example.App.");
        f.flatpak = "com.foo.Bar".into();
        f.source = Source::Json;
        f.url = "https://foo/v.json".into();
        assert!(f.app().unwrap_err().contains("/version"));
        f.pointer = "/v".into();
        let app = f.app().unwrap();
        assert_eq!((app.installed_flatpak.as_deref(), app.installed_appimage.as_deref(), app.github.as_deref()), (Some("com.foo.Bar"), None, None));
        assert!(crate::config::add_app(crate::config::DEFAULT_CONFIG, &app).is_ok());
        assert_eq!(AppForm::default().app().unwrap_err(), "Give the app a name.");
        assert_eq!(super::form_error("Foo: github should be \"owner/repo\", not a URL", "Foo"), "The repository should be \"owner/repo\", not a URL.");
    }

    #[test]
    fn picks_editors_in_order() {
        let none = |_: &str| false;
        assert_eq!(super::pick_editor(|p| p == "kate" || p == "zed", none).map(|e| e.1), Some("zed"));
        // Not on PATH, but at its known place.
        let at = super::pick_editor(|p| p == "kate", |p| p.ends_with("/antigravity")).unwrap();
        assert_eq!(at, ("/home/linuxbrew/.linuxbrew/bin/antigravity".to_string(), "antigravity"));
        assert_eq!(super::pick_editor(|p| p == "xdg-open", none).map(|e| e.1), Some("xdg-open"));
        assert_eq!(super::pick_editor(none, none), None);
        let home = crate::util::home();
        assert_eq!(super::tilde(&home.join("Applications/A.AppImage").display().to_string()), "~/Applications/A.AppImage");
        assert_eq!(super::tilde("/opt/A.AppImage"), "/opt/A.AppImage");
    }

    #[test]
    fn splits_one_password_run_per_command() {
        let out = "@@upcheck-job 0\nok line\n@@upcheck-rc 0 0\n@@upcheck-job 1\nboom\n@@upcheck-rc 1 3\n";
        let r = super::split_admin(out, "", 2);
        assert_eq!(r, vec![(true, "ok line".to_string()), (false, "boom".to_string())]);
        let cancelled = super::split_admin("", "Error executing command as another user: Not authorized", 2);
        assert!(cancelled.iter().all(|(ok, t)| !ok && t.starts_with(super::CANCELLED)));
    }

    #[test]
    fn counts_never_say_new() {
        use crate::model::Row;
        let mut r = Row::new("Runtimes", "flatpak");
        r.latest = Some("3 updates".into());
        r.status = crate::model::Status::Update;
        let (v, _) = super::versions(&r, 18, false, false);
        assert_eq!(v, super::Versions::Single { label: None, text: "3 updates".into(), accent: true, pill: true });
        let r = Row::new("x", "y").versions("1.0", "1.1", false);
        assert_eq!(super::versions(&r, 18, false, false).0, super::Versions::Pair("1.0".into(), "1.1".into()));
        let long = Row::new("x", "y").versions("2026.12.07.1821-8ccc24e8", "2026.12.08.1245-89e405e2b", true);
        assert!(matches!(super::versions(&long, 12, false, true).0, super::Versions::Single { label: None, .. }));
        assert!(matches!(super::versions(&r, 12, false, true).0, super::Versions::Pair(..)));
        assert_eq!(super::letter("  7zip"), "7");
        assert_eq!(super::error_title("sources.toml line 12: expected"), "Your tracked apps file has a mistake on line 12");
        let fix = Row::new("System", "system").fix("Restart the computer to finish installing 45.1.");
        assert_eq!(super::row_note(&fix).as_deref(), Some("Restart the computer to finish installing 45.1."));
    }
}
