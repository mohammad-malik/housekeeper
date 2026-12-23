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
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Tracked {
    pub name: String,
    pub kind: String,
    /// Its Flatpak ID, which the ignore list may name instead.
    pub flatpak: Option<String>,
    /// Only looked up when the app is ignored (otherwise its row has it).
    pub icon: Option<PathBuf>,
}

/// What the window showed at its last finished check, kept on disk so the next start
/// draws the list at once while a fresh check runs.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct GuiCache {
    pub rows: Vec<Row>,
    pub ignore: Vec<String>,
    pub tracked: Vec<Tracked>,
    pub ignored_icons: Vec<(String, PathBuf)>,
    pub checked_at: Option<String>,
}

fn gui_cache_path() -> PathBuf {
    config::cache_dir().join("gui-cache.json")
}

/// The list from the last run, if there is one that still reads.
/// A missing, damaged or older-format file just means a cold start.
pub fn load_gui_cache() -> Option<GuiCache> {
    let bytes = std::fs::read(gui_cache_path()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Keep the list for the next start. Best effort: a cache that can't be written costs only speed.
pub fn save_gui_cache(cache: &GuiCache) {
    if let Ok(bytes) = serde_json::to_vec(cache) {
        let _ = crate::util::write_cache_atomic(&gui_cache_path(), &bytes);
    }
}

/// Which updates may run at the same time. Updates in the same lane share a lock (a Flatpak
/// installation, rpm-ostree, Homebrew), so they run one after another; lanes run side by side.
/// Each `upcheck get` download is a lane of its own: it locks per app.
pub fn job_domain(cmd: &str) -> String {
    // First: `with_self` turns `upcheck get x` into `'<path to upcheck>' get x`, and that path
    // could hold any word below.
    if cmd.contains(" get ") {
        return format!("get:{cmd}");
    }
    if cmd.contains("flatpak update --user") {
        "flatpak-user".into()
    } else if cmd.contains("flatpak update --system") {
        "flatpak-system".into()
    } else if cmd.contains("flatpak") {
        "flatpak".into()
    } else if cmd.contains("rpm-ostree") {
        "rpm-ostree".into()
    } else if cmd.contains("brew ") {
        "brew".into()
    } else if cmd.contains("distrobox ") {
        "distrobox".into()
    } else {
        format!("other:{cmd}")
    }
}

/// Rows in the order a check returns them: by status, then name (any case).
pub fn sort_rows(rows: &mut [Row]) {
    rows.sort_by_cached_key(|r| (r.status, r.name.to_lowercase()));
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
    All,
    /// A position in `category::ALL`.
    Category(usize),
    Activity,
    Manage,
}

/// Where an app stands: which step of the home page it sits in, and its "Next step" in the table.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    /// Has something to press: update, retry, open a page.
    Ready,
    Running,
    /// Downloaded; a restart finishes it.
    Restart,
    /// Updated today.
    Done,
    /// A newer version is out, but not to be installed yet.
    Waiting,
    /// An update only the user should decide on (Secure Boot's list).
    Choice,
    /// upcheck can't compare versions.
    Manual,
    /// This check failed.
    Broken,
    UpToDate,
    Missing,
    Skipped,
}

impl Stage {
    pub fn held(self) -> bool {
        matches!(self, Stage::Waiting | Stage::Choice | Stage::Manual | Stage::Broken)
    }

    /// Counts as an update still to come.
    pub fn pending(self) -> bool {
        matches!(self, Stage::Ready | Stage::Running | Stage::Restart | Stage::Waiting | Stage::Choice)
    }
}

/// `skipped` is the version the user skipped; `done_today` says its update ran here today.
pub fn stage_of(row: &Row, act: &Action, job: Option<&Job>, skipped: Option<&str>, done_today: bool) -> Stage {
    match job {
        Some(Job::Queued | Job::Running) => return Stage::Running,
        Some(Job::Done) => return Stage::Done,
        _ => {}
    }
    match row.status {
        Status::Update if row.needs_restart() => Stage::Restart,
        Status::Update if skipped.is_some() && skipped == row.latest.as_deref() => Stage::Skipped,
        Status::Update if *act != Action::None => Stage::Ready,
        Status::Update if row.fix.is_some() => Stage::Choice,
        Status::Update if row.note.is_some() => Stage::Waiting,
        Status::Update | Status::Unknown | Status::NoSource => Stage::Manual,
        Status::Error => Stage::Broken,
        Status::NotInstalled => Stage::Missing,
        Status::UpToDate if row.partial => Stage::Broken,
        Status::UpToDate if done_today => Stage::Done,
        Status::UpToDate => Stage::UpToDate,
    }
}

/// The status buttons above the table.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    All,
    Updates,
    Restart,
    You,
    UpToDate,
}

impl Filter {
    pub const EACH: [(Filter, &'static str); 5] =
        [(Filter::All, "All"), (Filter::Updates, "Updates"), (Filter::Restart, "Needs restart"), (Filter::You, "Needs you"), (Filter::UpToDate, "Up to date")];

    pub fn fits(self, s: Stage) -> bool {
        match self {
            Filter::All => true,
            Filter::Updates => s.pending(),
            Filter::Restart => s == Stage::Restart,
            Filter::You => matches!(s, Stage::Choice | Stage::Manual | Stage::Broken),
            Filter::UpToDate => matches!(s, Stage::UpToDate | Stage::Done),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Name,
    Category,
    Source,
    Installed,
    Next,
}

/// The user's choices the window keeps between starts, apart from sources.toml.
#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
#[serde(default)]
pub struct Saved {
    /// App name to the version the user skipped.
    pub skipped: std::collections::BTreeMap<String, String>,
    /// App name to the category the user picked.
    pub categories: std::collections::BTreeMap<String, String>,
    /// (name, day) of updates that ran here; only today's are kept.
    pub done: Vec<(String, String)>,
}

fn saved_path() -> PathBuf {
    crate::util::xdg_dir("XDG_STATE_HOME", "~/.local/state").join("upcheck/window.json")
}

pub fn load_saved() -> Saved {
    std::fs::read(saved_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_saved(s: &Saved) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    crate::util::write_cache_atomic(&saved_path(), &bytes).map_err(|e| format!("{}: {e}", saved_path().display()))
}

/// Today as YYYY-MM-DD, local time.
pub fn today() -> String {
    jiff::Zoned::now().date().to_string()
}

/// The first web address in a row's note or fix text.
pub fn link_in(row: &Row) -> Option<String> {
    [row.fix.as_deref(), row.note.as_deref()]
        .into_iter()
        .flatten()
        .flat_map(str::split_whitespace)
        .find_map(|w| w.find("https://").map(|i| w[i..].trim_end_matches(['.', ',', ')', ';']).to_string()))
}

/// Two versions for "installed → new": the installed one, the start both share, and what changed.
/// Long ones are cut at the end, but never so far that the change itself is hidden.
pub fn version_parts(a: &str, b: &str, max: usize) -> (String, String, String) {
    let same = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let cut = b.chars().take(same).collect::<Vec<_>>().iter().rposition(|c| matches!(c, '.' | '-' | '+' | '_' | '~')).map_or(0, |i| i + 1);
    let (prefix, changed): (String, String) = (b.chars().take(cut).collect(), b.chars().skip(cut).collect());
    if b.chars().count() <= max {
        return (elide(a, max), prefix, changed);
    }
    if cut + 6 <= max {
        return (elide(a, max), prefix, elide(&changed, max - cut));
    }
    // The shared start alone fills the room: drop it from both.
    let old: String = a.chars().skip(cut).collect();
    (format!("…{}", elide(&old, max - 1)), "…".into(), elide(&changed, max - 1))
}

/// Where an app came from, in a word or two.
pub fn source_label(kind: &str) -> &'static str {
    let first = kind.split([' ', ',']).next().unwrap_or("");
    match first.to_ascii_lowercase().as_str() {
        "flatpak" => "Flatpak",
        "appimage" => "AppImage",
        "brew" => "Homebrew",
        "rpm" => "System package",
        "system" => "System image",
        "firmware" => "Firmware",
        "distrobox" => "Distrobox",
        "container" => "Container",
        "rustup" => "Rustup",
        "npm" => "npm",
        "proton" => "Steam tool",
        "upcheck" => "upcheck",
        _ => "Direct download",
    }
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

/// Format log entries (or a slice covering one entry) as plain text for the clipboard.
pub fn format_log(entries: &[(LogKind, String, String)]) -> String {
    let mut out = String::new();
    for (kind, time, line) in entries {
        if !out.is_empty() {
            out.push('\n');
        }
        match kind {
            LogKind::Done | LogKind::Failed => {
                if !time.is_empty() {
                    out.push_str(time);
                    out.push_str("  ");
                }
                out.push_str(line);
            }
            LogKind::Output => {
                out.push_str("  ");
                out.push_str(line);
            }
        }
    }
    out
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
        .map(last_frame)
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#') && !l.trim_end().ends_with('%'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A line without terminal codes. An animated line that redraws itself keeps only its last frame.
fn last_frame(line: &str) -> String {
    let mut out = String::new();
    let mut parts = line.split("\x1b[");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        // Parameters, then one letter that says what the code does: D, G, J and K redraw the line.
        let end = part.find(|c: char| c.is_ascii_alphabetic());
        if end.is_some_and(|i| matches!(part.as_bytes()[i], b'D' | b'G' | b'J' | b'K')) {
            out.clear();
        }
        out.push_str(end.map_or("", |i| &part[i + 1..]));
    }
    out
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

/// The local time as HH:MM, worked out in-process (no `date` to start).
pub fn now() -> String {
    jiff::Zoned::now().strftime("%H:%M").to_string()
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

/// The button a row offers when no job is showing, given its action. `failed` makes it "Retry".
pub fn button_for(row: &Row, act: &Action, failed: bool) -> Option<(ButtonKind, String)> {
    let install = row.status == Status::NotInstalled;
    let verb = if install { "Install" } else { "Update" };
    match act {
        Action::Run(_) | Action::Admin(_) if failed => Some((ButtonKind::Retry, "Retry".into())),
        Action::Run(_) | Action::Admin(_) => Some((if install { ButtonKind::Install } else { ButtonKind::Update }, verb.into())),
        Action::Terminal(_) => Some((ButtonKind::Terminal, format!("{verb} in terminal"))),
        Action::Open(_) => Some((ButtonKind::Open, "Open download page".into())),
        Action::None => None,
    }
}

/// The note shown under a row. Fix text with no button (e.g. "Restart to finish") is an
/// instruction, so it shows as the note.
pub fn row_note_for(row: &Row, act: &Action) -> Option<String> {
    row.note.clone().or_else(|| row.fix.clone().filter(|_| matches!(act, Action::None)))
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

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_the_last_frame_of_animated_output() {
        let raw = "From 1 → 2\n\x1b[?25l│\n◒  Upgrading\x1b[999D\x1b[J◐  Upgrading.\x1b[999D\x1b[J◇  Upgrade complete\n\x1b[31mred\x1b[0m\n";
        assert_eq!(super::clean_output(raw), "From 1 → 2\n│\n◇  Upgrade complete\nred");
    }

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
    fn small_text_helpers() {
        use crate::model::Row;
        assert_eq!(super::letter("  7zip"), "7");
        assert_eq!(super::error_title("sources.toml line 12: expected"), "Your tracked apps file has a mistake on line 12");
        let fix = Row::new("System", "system").fix("Restart the computer to finish installing 45.1.");
        assert_eq!(super::row_note_for(&fix, &fix.action()).as_deref(), Some("Restart the computer to finish installing 45.1."));
        let r = Row::new("DemoGame", "app").note("Look for news at https://example.com/.");
        assert_eq!(super::link_in(&r).as_deref(), Some("https://example.com/"));
        assert_eq!(super::link_in(&Row::new("x", "app").note("nothing here")), None);
        assert_eq!((super::source_label("flatpak user"), super::source_label("appimage, may self-update"), super::source_label("app")), ("Flatpak", "AppImage", "Direct download"));
    }

    #[test]
    fn versions_always_show_what_changed() {
        let v = |a: &str, b: &str, m: usize| super::version_parts(a, b, m);
        let s = |x: &str, y: &str, z: &str| (x.to_string(), y.to_string(), z.to_string());
        assert_eq!(v("19.39161.7", "19.56994.1", 18), s("19.39161.7", "19.", "56994.1"));
        assert_eq!(v("20160809", "20260707", 18), s("20160809", "", "20260707"), "no separator: the whole version");
        assert_eq!(v("0.2026.12.02.08.21.stable_02-1", "0.2026.12.16.08.18.stable_00-1", 18), s("0.2026.12.02.08.2…", "0.2026.12.", "16.08.1…"));
        // Only the very end differs: the shared start goes, not the change.
        assert_eq!(v("2026.12.21.2130-8e0c24c29", "2026.12.21.2130-8e0c24d00", 18), s("…8e0c24c29", "…", "8e0c24d00"));
        assert_eq!(v("1.0", "1.0", 18), s("1.0", "1.", "0"));
    }

    #[test]
    fn stages_follow_status_job_and_choices() {
        use super::{Filter, Job, Stage, stage_of};
        use crate::model::Row;
        let at = |r: &Row, job: Option<&Job>, skip: Option<&str>, done: bool| stage_of(r, &r.action(), job, skip, done);
        let up = Row::new("a", "app").versions("1", "2", false).fix("upcheck get a");
        assert_eq!(at(&up, None, None, false), Stage::Ready);
        assert_eq!(at(&up, None, Some("2"), false), Stage::Skipped);
        assert_eq!(at(&up, None, Some("1.5"), false), Stage::Ready, "a newer version than the skipped one shows again");
        assert_eq!(at(&up, Some(&Job::Queued), Some("2"), false), Stage::Running);
        assert_eq!(at(&up, Some(&Job::Failed { reason: "x", log_at: 0 }), None, false), Stage::Ready);
        assert_eq!(at(&up, Some(&Job::Done), None, true), Stage::Done);
        // An update that ran today but still needs a restart isn't done.
        let re = Row::new("os", "system").versions("1", "2", false).fix("Restart the computer to finish installing 2.");
        assert_eq!(at(&re, None, None, true), Stage::Restart);
        let dbx = Row::new("UEFI dbx", "firmware").versions("1", "2", false).fix("When you are sure, run `fwupdmgr update` in a terminal.");
        assert_eq!(at(&dbx, None, None, false), Stage::Choice);
        let wait = Row::new("Discord", "app").versions("1", "2", false).note("Not approved yet.");
        assert_eq!(at(&wait, None, None, false), Stage::Waiting);
        let ok = Row::new("b", "app").versions("2", "2", false);
        assert_eq!((at(&ok, None, None, false), at(&ok, None, None, true)), (Stage::UpToDate, Stage::Done));
        let mut partial = ok.clone();
        partial.partial = true;
        assert_eq!(at(&partial, None, None, false), Stage::Broken, "never call a half-checked app up to date");
        assert!(Filter::You.fits(Stage::Choice) && !Filter::You.fits(Stage::Waiting) && Filter::Updates.fits(Stage::Waiting));
    }

    #[test]
    fn saved_choices_survive_missing_fields() {
        let s: super::Saved = serde_json::from_str(r#"{"skipped":{"Warp":"2"}}"#).unwrap();
        assert_eq!((s.skipped["Warp"].as_str(), s.categories.len(), s.done.len()), ("2", 0, 0));
    }

    #[test]
    fn now_is_hours_and_minutes() {
        let t = super::now();
        let b = t.as_bytes();
        assert_eq!(b.len(), 5, "{t:?}");
        assert_eq!(b[2], b':');
        assert!([0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit()), "{t:?}");
    }

    #[test]
    fn job_lanes() {
        use super::job_domain;
        assert_eq!(job_domain("flatpak update --user -y org.mozilla.firefox"), "flatpak-user");
        assert_eq!(job_domain("flatpak update --system -y com.valvesoftware.Steam"), "flatpak-system");
        assert_eq!(job_domain("flatpak install -y foo"), "flatpak");
        assert_eq!(job_domain("rpm-ostree upgrade"), "rpm-ostree");
        assert_eq!(job_domain("brew upgrade btop"), "brew");
        assert_eq!(job_domain("distrobox upgrade --all"), "distrobox");
        assert_eq!(job_domain("ujust update"), "other:ujust update");
        // Each download is its own lane, before upcheck's path is put in and after.
        let (a, b) = (job_domain("upcheck get demomusic"), job_domain("upcheck get demochat"));
        assert!(a.starts_with("get:") && a != b);
        assert!(job_domain("'/opt/flatpak-tools/upcheck' get demomusic").starts_with("get:"));
        assert!(job_domain("'/usr/bin/upcheck' get demomusic").starts_with("get:"));
    }

    #[test]
    fn gui_cache_round_trips() {
        use crate::model::Row;
        let c = super::GuiCache {
            rows: vec![Row::new("A", "appimage").versions("1", "2", false)],
            ignore: vec!["B".into()],
            tracked: vec![super::Tracked { name: "A".into(), kind: "appimage".into(), flatpak: None, icon: None }],
            ignored_icons: vec![("b".into(), "/x.png".into())],
            checked_at: Some("07:42".into()),
        };
        let back: super::GuiCache = serde_json::from_slice(&serde_json::to_vec(&c).unwrap()).unwrap();
        assert_eq!((back.rows.len(), back.rows[0].status, back.checked_at.as_deref()), (1, crate::model::Status::Update, Some("07:42")));
        assert_eq!((back.ignore, back.tracked[0].name.as_str(), back.ignored_icons.len()), (vec!["B".to_string()], "A", 1));
    }
}
