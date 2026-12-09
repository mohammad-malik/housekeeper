//! The window version of upcheck: the same checks, with a button per app.

use crate::config::{self, App};
use crate::model::{Action, Row, Status};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Layout, Margin, Pos2, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, TextStyle, Theme, Ui, UiBuilder, Vec2, pos2, text::LayoutJob, vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

pub fn run() -> Result<(), String> {
    // `UPCHECK_GUI_SIZE=WxH` is a debug/screenshot override.
    let size = std::env::var("UPCHECK_GUI_SIZE")
        .ok()
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?])))
        .unwrap_or([880.0, 700.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Check for Updates")
            .with_app_id("upcheck")
            .with_inner_size(size)
            .with_min_inner_size([600.0, 440.0]),
        ..Default::default()
    };
    eframe::run_native(
        "upcheck",
        options,
        Box::new(|cc| {
            setup_style(&cc.egui_ctx);
            // PNG and SVG app icons, read from disk.
            egui_extras::install_image_loaders(&cc.egui_ctx);
            // Debug/screenshot override; normally the window follows the system theme.
            match std::env::var("UPCHECK_THEME").as_deref() {
                Ok("light") => cc.egui_ctx.set_theme(Theme::Light),
                Ok("dark") => cc.egui_ctx.set_theme(Theme::Dark),
                _ => {}
            }
            Ok(Box::new(Gui::new()))
        }),
    )
    .map_err(|e| e.to_string())
}

// ── Look ──────────────────────────────────────────────────────────────────────

/// Colours for one theme. Everything the window paints comes from here.
#[derive(Clone, Copy)]
struct Pal {
    bg: Color32,
    header: Color32,
    card: Color32,
    card_hover: Color32,
    border: Color32,
    /// Outline of secondary buttons; stronger than `border` so they read as controls.
    btn_border: Color32,
    chip: Color32,
    text: Color32,
    dim: Color32,
    faint: Color32,
    /// Fill for the primary button and the update badge.
    accent: Color32,
    accent_hover: Color32,
    /// Text drawn on `accent`.
    on_accent: Color32,
    /// Icons drawn on the bright ok/err tiles.
    on_status: Color32,
    /// Accent used as text on cards (darker in light mode for contrast).
    accent_fg: Color32,
    ok: Color32,
    err: Color32,
    err_soft: Color32,
    link: Color32,
    log_bg: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const DARK: Pal = Pal {
    bg: hex(0x1a1c20),
    header: hex(0x212429),
    card: hex(0x25292f),
    card_hover: hex(0x2b3037),
    border: hex(0x343a42),
    btn_border: hex(0x6b7480),
    chip: hex(0x30353d),
    text: hex(0xe9ebee),
    dim: hex(0xa7aeb8),
    faint: hex(0x8e96a1),
    accent: hex(0xf5a524),
    accent_hover: hex(0xf8b84e),
    on_accent: hex(0x241700),
    on_status: hex(0x111418),
    accent_fg: hex(0xf7b54c),
    ok: hex(0x4fc98e),
    err: hex(0xf47067),
    err_soft: hex(0x3a2326),
    link: hex(0x74b9ff),
    log_bg: hex(0x15171a),
};

const LIGHT: Pal = Pal {
    bg: hex(0xf3f4f6),
    header: hex(0xffffff),
    card: hex(0xffffff),
    card_hover: hex(0xf9fafb),
    border: hex(0xdfe3e8),
    btn_border: hex(0x8a929d),
    chip: hex(0xeef0f3),
    text: hex(0x1b1f24),
    dim: hex(0x56606c),
    faint: hex(0x646c76),
    accent: hex(0xf59e0b),
    accent_hover: hex(0xf7ae32),
    on_accent: hex(0x241700),
    on_status: hex(0xffffff),
    accent_fg: hex(0x9a4406),
    ok: hex(0x15803d),
    err: hex(0xc62828),
    err_soft: hex(0xfdecec),
    link: hex(0x0b63c5),
    log_bg: hex(0xf6f7f9),
};

fn pal(ui: &Ui) -> Pal {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

const MEDIUM: &str = "medium";
const SEMIBOLD: &str = "semibold";

fn font(size: f32, family: &str) -> FontId {
    let family = match family {
        "" => FontFamily::Proportional,
        name => FontFamily::Name(name.into()),
    };
    FontId::new(size, family)
}

/// Fonts, type scale, spacing and colours for both themes, set once at start-up.
fn setup_style(ctx: &egui::Context) {
    // Use the desktop's Noto Sans (KDE's default) when it is there, in three weights.
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let dir = "/usr/share/fonts/google-noto";
    for (family, file) in [(None, "NotoSans-Regular"), (Some(MEDIUM), "NotoSans-Medium"), (Some(SEMIBOLD), "NotoSans-SemiBold")] {
        let mut list = fallback.clone();
        if let Ok(bytes) = std::fs::read(format!("{dir}/{file}.ttf")) {
            fonts.font_data.insert(file.into(), egui::FontData::from_owned(bytes).into());
            list.insert(0, file.into());
        }
        match family {
            None => {
                fonts.families.insert(FontFamily::Proportional, list.clone());
                if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
                    mono.push(file.into());
                }
            }
            Some(name) => {
                fonts.families.insert(FontFamily::Name(name.into()), list);
            }
        }
    }
    ctx.set_fonts(fonts);

    for (theme, p) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Heading, font(21.0, SEMIBOLD)),
                (TextStyle::Body, font(14.0, "")),
                (TextStyle::Button, font(14.0, MEDIUM)),
                (TextStyle::Small, font(12.0, "")),
                (TextStyle::Monospace, FontId::monospace(12.5)),
            ]
            .into();
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.button_padding = vec2(12.0, 6.0);
            s.spacing.interact_size.y = 24.0;
            s.spacing.icon_width = 18.0;
            s.spacing.icon_width_inner = 10.0;
            s.spacing.icon_spacing = 8.0;
            s.spacing.tooltip_width = 360.0;
            // A thin scroll handle that stays faintly visible at rest, so it's clear the list goes on,
            // and widens on hover. Its room is kept free, so it never covers a card.
            let sc = &mut s.spacing.scroll;
            *sc = egui::style::ScrollStyle::floating();
            sc.bar_width = 8.0;
            sc.floating_width = 4.0;
            sc.floating_allocated_width = 12.0;
            sc.dormant_handle_opacity = 0.3;
            sc.active_handle_opacity = 0.5;
            sc.interact_handle_opacity = 0.7;
            sc.active_background_opacity = 0.0;
            sc.interact_background_opacity = 0.4;

            let v = &mut s.visuals;
            v.panel_fill = p.bg;
            v.window_fill = p.header;
            v.window_stroke = Stroke::new(1.0, p.border);
            v.extreme_bg_color = p.log_bg;
            v.faint_bg_color = p.card;
            v.hyperlink_color = p.link;
            v.warn_fg_color = p.accent_fg;
            v.error_fg_color = p.err;
            v.weak_text_color = Some(p.dim);
            v.selection.bg_fill = p.link.gamma_multiply(0.35);
            v.selection.stroke = Stroke::new(2.0, p.link);
            v.window_corner_radius = CornerRadius::same(10);
            // Paused controls stay readable on white.
            if theme == Theme::Light {
                v.disabled_alpha = 0.6;
            }
            v.menu_corner_radius = CornerRadius::same(8);
            let w = &mut v.widgets;
            w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
            w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
            w.noninteractive.bg_fill = p.card;
            for (state, fill) in [(&mut w.inactive, p.chip), (&mut w.hovered, p.card_hover), (&mut w.active, p.chip)] {
                state.bg_fill = fill;
                state.weak_bg_fill = fill;
                state.corner_radius = CornerRadius::same(6);
                state.fg_stroke = Stroke::new(1.5, p.text);
            }
            w.inactive.bg_stroke = Stroke::new(1.0, p.faint.gamma_multiply(0.8));
            w.hovered.bg_stroke = Stroke::new(1.0, p.faint);
            w.active.bg_stroke = Stroke::new(2.0, p.link);
        });
    }
}

// ── State ─────────────────────────────────────────────────────────────────────

/// One update to run: the row's name, the shell command, and whether it needs root.
#[derive(Clone)]
struct Task {
    name: String,
    cmd: String,
    admin: bool,
}

/// What a check found, plus what sources.toml says, for the "Manage apps" page.
struct Checked {
    rows: Vec<Row>,
    ignore: Vec<String>,
    tracked: Vec<Tracked>,
    /// Icons for names in the ignore list that have no row (lowercase name, icon).
    ignored_icons: Vec<(String, PathBuf)>,
}

/// One `[[app]]` entry in sources.toml.
#[derive(Clone)]
struct Tracked {
    name: String,
    kind: String,
    /// Its Flatpak ID, which the ignore list may name instead.
    flatpak: Option<String>,
    /// Only looked up when the app is ignored (otherwise its row has it).
    icon: Option<PathBuf>,
}

/// One line of the "Manage apps" list.
struct Entry {
    name: String,
    kind: String,
    icon: Option<PathBuf>,
    checked: bool,
    tracked: bool,
    /// Another name the ignore list may use for it (a Flatpak ID).
    alt: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Updates,
    Manage,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Place {
    #[default]
    AppImage,
    Flatpak,
    Rpm,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Source {
    #[default]
    Github,
    Json,
}

/// The "Add app" form.
#[derive(Default)]
struct AppForm {
    name: String,
    place: Place,
    path: String,
    flatpak: String,
    rpm: String,
    source: Source,
    repo: String,
    asset: String,
    url: String,
    pointer: String,
    error: Option<String>,
}

impl AppForm {
    /// The `[[app]]` entry this form describes, or what is still missing.
    fn app(&self) -> Result<App, String> {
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
fn form_error(e: &str, name: &str) -> String {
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

enum Msg {
    Checked(Result<Checked, String>),
    /// A file chosen in the AppImage picker.
    Picked(String),
    JobStarted { name: String },
    JobDone { name: String, ok: bool, output: String },
}

#[derive(Clone, PartialEq)]
enum Job {
    Queued,
    Running,
    Done,
    /// A plain-language reason for the row, and where the full output starts in the log.
    Failed { reason: &'static str, log_at: usize },
    Launched,
}

impl Job {
    fn active(&self) -> bool {
        matches!(self, Job::Queued | Job::Running)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum LogKind {
    Done,
    Failed,
    Output,
}

struct Gui {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    rows: Vec<Row>,
    error: Option<String>,
    checking: bool,
    /// A setting changed during a check: run again when it ends.
    recheck_queued: bool,
    started: bool,
    containers: bool,
    /// None until the user opens or closes "Up to date"; then their choice.
    show_ok: Option<bool>,
    jobs: HashMap<String, Job>,
    /// Jobs finished and started in the current batch, for "2 of 5".
    batch: (usize, usize),
    /// Kind, time (HH:MM) and text of each line.
    log: Vec<(LogKind, String, String)>,
    log_open: bool,
    /// The log entry asked for (an index into `log`); the log stops following new lines while set.
    log_focus: Option<usize>,
    /// Scroll to `log_focus` on the next frame.
    log_scroll: bool,
    /// The log's list was drawn last frame, so it knows its height and can scroll anywhere.
    log_ready: bool,
    /// The row whose log was opened: kept in view once the log panel has taken its room.
    row_scroll_next: Option<String>,
    row_scroll: Option<String>,
    /// The one app "Update all" would run: its own button becomes the primary one.
    solo: Option<String>,
    checked_at: Option<String>,
    /// `UPCHECK_GUI_DEMO=1` (or `=states`, `=log`, `=checking`, `=error`, `=clean`): fake rows and jobs.
    /// Nothing is run or installed.
    demo: Option<String>,
    /// `UPCHECK_GUI_SHOT=file.ppm`: save the window to a file once the check is done, then quit.
    shot: Option<String>,
    /// When the window first had something to show, so the screenshot waits for it to settle.
    shot_ready_at: Option<f64>,
    view: View,
    /// From sources.toml at the last check.
    ignore: Vec<String>,
    tracked: Vec<Tracked>,
    /// Kind and icon of every app seen this session (by lowercase name), so an app keeps
    /// its icon in "Manage apps" after unticking it removes its row.
    seen: HashMap<String, (String, Option<PathBuf>)>,
    /// The last change made on "Manage apps": (failed, message).
    manage_note: Option<(bool, String)>,
    filter: String,
    form: Option<AppForm>,
    /// kdialog or zenity is there to pick an AppImage file.
    picker: bool,
    /// sources.toml's modified time when last read or written, to notice edits made in an editor.
    config_mtime: Option<std::time::SystemTime>,
    /// An editor was opened on sources.toml: watch the file and check again when it's saved.
    watch_config: bool,
    last_poll: f64,
}

impl Gui {
    fn new() -> Gui {
        let (tx, rx) = channel();
        let mut gui = Gui {
            tx,
            rx,
            rows: vec![],
            error: None,
            checking: false,
            recheck_queued: false,
            started: false,
            containers: false,
            show_ok: None,
            jobs: HashMap::new(),
            batch: (0, 0),
            log: vec![],
            log_open: false,
            log_focus: None,
            log_scroll: false,
            log_ready: false,
            row_scroll_next: None,
            row_scroll: None,
            solo: None,
            checked_at: None,
            demo: std::env::var("UPCHECK_GUI_DEMO").ok().filter(|v| !v.is_empty() && v != "0"),
            shot: std::env::var("UPCHECK_GUI_SHOT").ok().filter(|v| !v.is_empty()),
            shot_ready_at: None,
            view: View::Updates,
            ignore: vec![],
            tracked: vec![],
            seen: HashMap::new(),
            manage_note: None,
            filter: String::new(),
            form: None,
            picker: crate::util::have("kdialog") || crate::util::have("zenity"),
            config_mtime: None,
            watch_config: false,
            last_poll: 0.0,
        };
        // Debug/screenshot: open on "Manage apps" (`manage`), with the form filled in (`add`) or showing an error (`add-error`).
        match std::env::var("UPCHECK_GUI_VIEW").as_deref() {
            Ok("manage") => gui.view = View::Manage,
            Ok(v @ ("add" | "add-error")) => {
                gui.view = View::Manage;
                let mut f = AppForm {
                    name: "Obsidian".into(),
                    path: "~/Applications/Obsidian.AppImage".into(),
                    repo: "obsidianmd/obsidian-releases".into(),
                    asset: "AppImage".into(),
                    ..Default::default()
                };
                if v == "add-error" {
                    f.repo = "https://gitlab.com/obsidian/releases".into();
                    f.error = f.app().and_then(|a| config::add_app(config::DEFAULT_CONFIG, &a).map_err(|e| form_error(&e, &a.name))).err();
                }
                gui.form = Some(f);
            }
            _ => {}
        }
        if gui.demo.is_some() {
            gui.ignore = vec!["Bottles".into()];
        }
        gui
    }

    fn start_check(&mut self, ctx: &egui::Context) {
        if self.checking {
            self.recheck_queued = true;
            return;
        }
        self.checking = true;
        if self.demo.is_none() {
            self.config_mtime = config_mtime();
        }
        let (tx, ctx, boxes, demo) = (self.tx.clone(), ctx.clone(), self.containers, self.demo.clone());
        let demo_ignore = self.ignore.clone();
        std::thread::spawn(move || {
            let result = if let Some(mode) = demo {
                // `=checking` holds the checking state long enough to look at it.
                std::thread::sleep(std::time::Duration::from_secs(if mode == "checking" { 60 } else { 2 }));
                if mode == "error" {
                    Err("sources.toml line 12: expected `=` after key `github`".to_string())
                } else {
                    let mut rows = demo::rows();
                    rows.retain(|r| !demo_ignore.iter().any(|i| i.eq_ignore_ascii_case(&r.name)));
                    Ok(Checked { rows, ignored_icons: ignored_icons(&demo_ignore, &[]), ignore: demo_ignore, tracked: demo::tracked() })
                }
            } else {
                config::load().map(|cfg| {
                    let rows = crate::collect(&cfg, boxes);
                    snapshot(&cfg, rows)
                })
            };
            let _ = tx.send(Msg::Checked(result));
            ctx.request_repaint();
        });
    }

    /// "Check again" from the user: also forget finished, failed and terminal states.
    fn check_again(&mut self, ctx: &egui::Context) {
        self.jobs.retain(|_, j| j.active());
        self.start_check(ctx);
    }

    /// Run background actions one after another, then check again.
    /// Items that need root (`admin`) run first, together, behind a single password prompt.
    fn start_jobs(&mut self, ctx: &egui::Context, items: Vec<Task>) {
        if !self.jobs.values().any(Job::active) {
            self.batch = (0, 0);
        }
        self.batch.1 += items.len();
        for t in &items {
            self.jobs.insert(t.name.clone(), Job::Queued);
        }
        let (tx, ctx, demo) = (self.tx.clone(), ctx.clone(), self.demo.is_some());
        std::thread::spawn(move || {
            let (admin, user): (Vec<Task>, Vec<Task>) = items.into_iter().partition(|t| t.admin);
            if !admin.is_empty() {
                for t in &admin {
                    let _ = tx.send(Msg::JobStarted { name: t.name.clone() });
                }
                ctx.request_repaint();
                let cmds: Vec<String> = admin.iter().map(|t| t.cmd.clone()).collect();
                let results = if demo { admin.iter().map(|t| demo::job(&t.name)).collect() } else { run_admin(&cmds) };
                for (t, (ok, output)) in admin.into_iter().zip(results) {
                    let _ = tx.send(Msg::JobDone { name: t.name, ok, output });
                }
                ctx.request_repaint();
            }
            for Task { name, cmd, .. } in user {
                let _ = tx.send(Msg::JobStarted { name: name.clone() });
                ctx.request_repaint();
                let (ok, output) = if demo { demo::job(&name) } else { run_shell(&cmd) };
                let _ = tx.send(Msg::JobDone { name, ok, output });
                ctx.request_repaint();
            }
        });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let mut recheck = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Picked(path) => {
                    if let Some(f) = self.form.as_mut() {
                        f.path = tilde(&path);
                        f.place = Place::AppImage;
                    }
                }
                Msg::Checked(result) => {
                    self.checking = false;
                    match result {
                        Ok(Checked { rows, ignore, tracked, ignored_icons }) => {
                            for r in rows.iter().filter(|r| r.kind != "upcheck") {
                                self.seen.insert(r.name.to_lowercase(), (r.kind.clone(), r.icon.clone()));
                            }
                            for t in tracked.iter().filter(|t| t.icon.is_some()) {
                                self.seen.entry(t.name.to_lowercase()).or_insert((t.kind.clone(), None)).1 = t.icon.clone();
                            }
                            for (name, icon) in ignored_icons {
                                self.seen.entry(name).or_insert((String::new(), None)).1.get_or_insert(icon);
                            }
                            // A change made during this check is checked again next; keep showing it until then.
                            if !self.recheck_queued {
                                self.ignore = ignore;
                            }
                            self.tracked = tracked;
                            // Keep running jobs, and failures or terminal hand-offs for apps that still need it.
                            self.jobs.retain(|name, j| match j {
                                Job::Queued | Job::Running => true,
                                Job::Failed { .. } | Job::Launched => {
                                    rows.iter().any(|r| &r.name == name && matches!(r.status, Status::Update | Status::NotInstalled))
                                }
                                Job::Done => false,
                            });
                            self.rows = rows;
                            self.error = None;
                            self.checked_at = Some(now());
                            if matches!(self.demo.as_deref(), Some("states" | "log")) && self.log.is_empty() {
                                demo::preset(&mut self.jobs, &mut self.log, &mut self.batch);
                                // `=log` shows the log as "Show log" leaves it: open at the failure.
                                if self.demo.as_deref() == Some("log") {
                                    self.log_open = true;
                                    self.log_focus = self.log.iter().position(|(k, _, _)| *k == LogKind::Failed);
                                    self.log_scroll = true;
                                }
                            }
                        }
                        Err(e) => self.error = Some(e),
                    }
                    if std::mem::take(&mut self.recheck_queued) {
                        recheck = true;
                    }
                }
                Msg::JobStarted { name } => {
                    self.jobs.insert(name, Job::Running);
                }
                Msg::JobDone { name, ok, output } => {
                    self.batch.0 += 1;
                    let install = self.rows.iter().any(|r| r.name == name && r.status == Status::NotInstalled);
                    let word = match (ok, install) {
                        (true, true) => "installed",
                        (true, false) => "updated",
                        (false, true) => "failed to install",
                        (false, false) => "failed to update",
                    };
                    let kind = if ok { LogKind::Done } else { LogKind::Failed };
                    let log_at = self.log.len();
                    self.log.push((kind, now(), format!("{name} {word}")));
                    self.log.extend(output.lines().map(|l| (LogKind::Output, String::new(), l.to_string())));
                    let job = if ok { Job::Done } else { Job::Failed { reason: failure_reason(&output), log_at } };
                    self.jobs.insert(name, job);
                    if !self.jobs.values().any(Job::active) {
                        recheck = true;
                    }
                }
            }
        }
        if recheck {
            self.start_check(ctx);
        }
    }

    /// Debug: write the window to `UPCHECK_GUI_SHOT` (PPM) a moment after the first check, then exit.
    fn maybe_screenshot(&mut self, ctx: &egui::Context) {
        let delay: f64 = std::env::var("UPCHECK_GUI_SHOT_AFTER").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let t = ctx.input(|i| i.time);
        if self.checked_at.is_some() || self.error.is_some() || self.demo.as_deref() == Some("checking") {
            self.shot_ready_at.get_or_insert(t);
        }
        // Half a second after the content arrives, so panels have settled at their final size.
        let ready = self.shot_ready_at.is_some_and(|at| t > at + 0.5) && t > delay + 0.5;
        if !ready {
            if self.shot.is_some() {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
            return;
        }
        if let Some(path) = self.shot.take() {
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                for c in img.pixels() {
                    out.extend_from_slice(&[c.r(), c.g(), c.b()]);
                }
                let _ = std::fs::write(&path, out);
                std::process::exit(0);
            });
            ctx.request_repaint();
        }
    }

    fn busy(&self) -> bool {
        self.jobs.values().any(Job::active)
    }

    // ── Header ────────────────────────────────────────────────────────────────

    fn header(&mut self, ui: &mut Ui, background: &[Task]) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        let open = |r: &&Row| self.jobs.get(&r.name) != Some(&Job::Done);
        let pending = self.rows.iter().filter(|r| r.status == Status::Update).filter(open).count();
        let missing = self.rows.iter().filter(|r| r.status == Status::NotInstalled).filter(open).count();
        // Apps whose update status we couldn't confirm.
        let unverified = self.rows.iter().filter(|r| r.partial || matches!(r.status, Status::Error | Status::Unknown | Status::NoSource)).count();
        let first_check = self.checking && self.rows.is_empty() && self.error.is_none();
        let busy = self.busy();
        // Re-checking right after updates ran: confirming they took.
        let verifying = self.checking && !first_check && !busy && self.jobs.values().any(|j| *j == Job::Done);
        let rechecking = self.checking && !first_check && !busy && !verifying;
        let failed = self.jobs.values().filter(|j| matches!(j, Job::Failed { .. })).count();
        let is_install = |name: &str| self.rows.iter().any(|r| r.name == name && r.status == Status::NotInstalled);
        let current = self.jobs.iter().find(|(_, j)| **j == Job::Running).map(|(n, _)| n.clone()).unwrap_or_default();
        let doing = if is_install(&current) { "Installing" } else { "Updating" };
        let (done, all) = self.batch;
        // While a batch runs, the tile is a ring that fills as apps finish.
        let progress = (busy && all > 1).then(|| done as f32 / all as f32);

        // Tile, title and subtitle for the current state.
        let (tile_fill, tile_icon, icon_color) = if first_check || verifying || rechecking {
            (p.chip, Icon::Spinner, p.dim)
        } else if busy {
            (p.accent, Icon::Spinner, p.on_accent)
        } else if self.error.is_some() {
            (p.err, Icon::Alert, p.on_status)
        } else if pending > 0 {
            (p.accent, Icon::Download, p.on_accent)
        } else if missing > 0 {
            (p.chip, Icon::Plus, p.dim)
        } else if unverified > 0 {
            (p.chip, Icon::Check, p.dim)
        } else {
            (p.ok, Icon::Check, p.on_status)
        };
        let title = if first_check {
            "Checking for updates…".to_string()
        } else if busy {
            if all > 1 { "Updating apps…".to_string() } else { format!("{doing}…") }
        } else if verifying {
            "Verifying updates…".to_string()
        } else if rechecking {
            "Checking again…".to_string()
        } else if self.error.is_some() {
            "Couldn't check for updates".to_string()
        } else if pending > 0 {
            format!("Update{} available", if pending == 1 { "" } else { "s" })
        } else if missing > 0 {
            format!("{} not installed", plural(missing, "app"))
        } else if unverified > 0 {
            "No updates found".to_string()
        } else {
            "Everything is up to date".to_string()
        };
        let total = self.rows.len();
        let t = self.checked_at.clone().unwrap_or_default();
        let subtitle = if busy {
            format!("{doing} {}…", elide(&current, 22))
        } else if verifying {
            "Making sure the new versions are in place".to_string()
        } else if rechecking {
            "Looking at every app again".to_string()
        } else if first_check {
            "Looking at Flatpak, the system image, Homebrew, AppImages and tracked apps".to_string()
        } else if self.error.is_some() {
            if self.checked_at.is_some() { format!("The list below is from {t}.") } else { "Nothing was checked.".to_string() }
        } else if unverified > 0 {
            format!("{} of {} checked at {t}", total - unverified, plural(total, "app"))
        } else if pending == 0 && missing == 0 {
            format!("Last checked at {t}")
        } else {
            format!("{} checked at {t}", plural(total, "app"))
        };
        // Failures stay in the header, in red and first, so a long line can't push them out of view.
        let mut sub = LayoutJob::default();
        let plain = egui::TextFormat { font_id: font(13.0, ""), color: p.dim, ..Default::default() };
        if failed > 0 {
            let what = match self.jobs.iter().find(|(_, j)| matches!(j, Job::Failed { .. })) {
                Some((n, _)) if failed == 1 && is_install(n) => "1 install failed".to_string(),
                _ => format!("{} failed", plural(failed, "update")),
            };
            sub.append(&what, 0.0, egui::TextFormat { font_id: font(13.0, MEDIUM), color: p.err, ..Default::default() });
            sub.append("  ·  ", 0.0, plain.clone());
        }
        sub.append(&subtitle, 0.0, plain);
        let n = background.len();
        // One app to run: its row's own button is the primary one, so the header needs none.
        // A broken config makes every `upcheck get` fail, so offer no update buttons over its stale rows.
        let header_primary = n > 1 && !busy && self.error.is_none();

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
            ui.painter().rect_filled(rect, 12.0, tile_fill);
            if let Some(f) = progress {
                let c = rect.center();
                ui.painter().circle_stroke(c, 11.0, Stroke::new(3.0, icon_color.gamma_multiply(0.3)));
                let a0 = -std::f32::consts::FRAC_PI_2;
                let pts: Vec<Pos2> = (0..=40).map(|i| a0 + std::f32::consts::TAU * f.max(0.04) * i as f32 / 40.0).map(|a| c + vec2(a.cos(), a.sin()) * 11.0).collect();
                ui.painter().add(egui::Shape::line(pts, Stroke::new(3.0, icon_color)));
            } else {
                paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(22.0)), tile_icon, icon_color, 2.2);
            }
            ui.add_space(6.0);

            // Buttons on the right, title takes the rest.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let narrow = ctx.content_rect().width() < if header_primary || busy { 740.0 } else { 680.0 };
                // What goes on the right, left to right.
                let count = progress.map(|_| format!("{} of {all}", (done + 1).min(all)));
                let check = (!first_check).then(|| {
                    let (icon, label, kind) =
                        if self.checking { (Icon::Spinner, "Checking…", Kind::Busy) } else { (Icon::Refresh, "Check again", Kind::Secondary) };
                    // In a narrow window this button shrinks to its icon so the title keeps room.
                    (icon, label, if narrow { "" } else { label }, kind)
                });
                let primary = header_primary.then(|| if n == pending { "Update all".to_string() } else { format!("Update {}", plural(n, "app")) });
                // Lay them out left to right inside a measured box, so Tab visits them in reading order.
                let gap = ui.spacing().item_spacing.x;
                let measure = |t: &str, f: FontId| ui.painter().layout_no_wrap(t.to_string(), f, p.text).size().x;
                let mut width = 0.0;
                if let Some(c) = &count {
                    width += measure(c, font(13.5, MEDIUM)) + gap;
                }
                if let Some((_, _, shown, kind)) = check {
                    width += button_width(ui, shown, kind) + gap;
                }
                if let Some(label) = &primary {
                    width += button_width(ui, label, Kind::Primary) + gap;
                }
                ui.allocate_ui_with_layout(vec2((width - gap).max(0.0), 46.0), Layout::left_to_right(Align::Center), |ui| {
                    if let Some(c) = count {
                        ui.label(RichText::new(c).font(font(13.5, MEDIUM)).color(p.dim));
                    }
                    if let Some((icon, label, shown, kind)) = check {
                        let r = button_for(ui, shown, label, Some(icon), kind, !busy);
                        let tip = if busy {
                            "Available when the updates finish."
                        } else if self.checking {
                            "Checking for updates…"
                        } else {
                            "Check every app again (F5)"
                        };
                        if r.on_hover_text(tip).clicked() {
                            self.check_again(&ctx);
                        }
                    }
                    if let Some(label) = primary {
                        let password = if background.iter().any(|t| t.admin) { " Asks for your password once." } else { "" };
                        let hover = if n == pending {
                            format!("Runs every update here, one after another.{password}")
                        } else {
                            let rest = pending.saturating_sub(n);
                            let others = if rest == 1 {
                                "The other one needs a download page or a terminal, so it keeps its own button.".to_string()
                            } else {
                                format!("The other {rest} need a download page or a terminal, so they keep their own buttons.")
                            };
                            format!("Runs {} here.{password} {others}", plural(n, "update"))
                        };
                        let r = button(ui, &label, Some(Icon::Download), Kind::Primary, !self.checking);
                        let r = if self.checking { r.on_hover_text("Available when the check finishes.") } else { r.on_hover_text(hover) };
                        if r.clicked() {
                            self.start_jobs(&ctx, background.to_vec());
                        }
                    }
                });
                ui.add_space(8.0);

                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::Label::new(RichText::new(title).font(font(21.0, SEMIBOLD)).color(p.text)).truncate());
                        live(ui, &r);
                        if pending > 0 && !first_check && !busy && self.error.is_none() {
                            count_badge(ui, pending, p.accent, p.on_accent, &plural(pending, "update"));
                        }
                    });
                    let r = ui.add(egui::Label::new(sub).truncate());
                    live(ui, &r);
                });
            });
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let r = ui.add_enabled(!busy, egui::Checkbox::new(&mut self.containers, RichText::new("Include Distrobox containers").color(p.dim)));
            let r = if busy {
                r.on_disabled_hover_text("Available when the updates finish.")
            } else {
                r.on_hover_text("Also checks the apps inside your Distrobox containers. Starts stopped containers, so the check takes longer.")
            };
            if r.changed() {
                self.start_check(&ctx);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = link_button(ui, "Manage apps", p.link, false, 13.5).on_hover_text("Choose which apps are checked, or add one");
                if r.clicked() {
                    self.view = View::Manage;
                }
            });
        });
    }

    /// Open sources.toml in a text editor, and check again whenever it is saved.
    fn edit_raw(&mut self) {
        if self.demo.is_some() {
            self.manage_note = Some((false, "Demo: no editor opened.".into()));
            return;
        }
        // Make sure the file is there (it is written on first run).
        if !config::config_path().exists() {
            let _ = config::load();
        }
        match open_in_editor(&config::config_path()) {
            Ok(editor) => {
                self.watch_config = true;
                self.config_mtime = config_mtime();
                self.manage_note = Some((false, format!("Opened sources.toml in {editor}. The list updates when you save it.")));
            }
            Err(e) => self.manage_note = Some((true, e)),
        }
    }

    /// While an editor has sources.toml open, check again each time it is saved.
    fn poll_config(&mut self, ctx: &egui::Context) {
        if !self.watch_config {
            return;
        }
        let t = ctx.input(|i| i.time);
        if t - self.last_poll >= 1.5 {
            self.last_poll = t;
            let now = config_mtime();
            if now != self.config_mtime && !self.busy() {
                self.config_mtime = now;
                self.start_check(ctx);
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(1500));
    }

    // ── Body ──────────────────────────────────────────────────────────────────

    fn body(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        ui.add_space(14.0);
        if let Some(e) = self.error.clone() {
            if error_banner(ui, &e) {
                self.edit_raw();
            }
            ui.add_space(12.0);
        }
        if self.checking && self.rows.is_empty() {
            if self.error.is_none() {
                skeleton(ui);
            }
            return;
        }
        if self.rows.is_empty() {
            return;
        }

        let rows = self.rows.clone();
        let attention = rows.iter().any(|r| r.status != Status::UpToDate);
        if !attention && self.error.is_none() {
            let sub = if rows.len() == 1 { "Your app has the latest version.".to_string() } else { format!("All {} apps have the latest version.", rows.len()) };
            empty_state(ui, Icon::Check, p.ok, p.on_status, &sub);
        }

        let sections = [
            (Status::Update, "Updates", ""),
            (Status::NotInstalled, "Not installed", ""),
            (Status::Unknown, "Installed version unknown", "upcheck can't read which version is installed."),
            (Status::NoSource, "No update source", "Add a source under “Manage apps” to check these."),
            (Status::Error, "Couldn't check", ""),
        ];
        let mut first = true;
        for (status, title, hint) in sections {
            let list: Vec<&Row> = rows.iter().filter(|r| r.status == status).collect();
            if list.is_empty() {
                continue;
            }
            if !first {
                ui.add_space(16.0);
            }
            first = false;
            // When every row says the same thing (say, a rate limit), say it once.
            let shared = list.len() > 1 && list[0].note.is_some() && list.iter().all(|r| r.note == list[0].note);
            let any_note = list.iter().any(|r| r.note.is_some());
            let (hint, hint_color) = match &list[0].note {
                // "No update source" always says how to add one.
                Some(n) if shared && status == Status::NoSource => (format!("{n} {hint}"), p.dim),
                Some(n) if shared => (n.clone(), p.dim),
                _ if any_note && status != Status::NoSource => (String::new(), p.dim),
                _ => (hint.to_string(), p.dim),
            };
            let count = if status == Status::Update { 0 } else { list.len() };
            section_header(ui, title, count, &hint, hint_color);
            // Rows with nothing to do are drawn smaller.
            let compact = status == Status::Error;
            // One action column per section, as wide as its widest button, so versions line up.
            // In a small window each row fits only what it shows now, so names and versions keep their room.
            let roomy = ui.available_width() - 28.0 >= 560.0;
            let slot = list.iter().map(|r| self.slot_width(ui, r, roomy)).fold(0.0, f32::max);
            for row in list {
                let slot = if roomy { slot } else { self.slot_width(ui, row, false) };
                self.row_ui(ui, row, compact, !shared, slot);
                ui.add_space(if compact { 4.0 } else { 6.0 });
            }
        }

        let ok: Vec<&Row> = rows.iter().filter(|r| r.status == Status::UpToDate).collect();
        if !ok.is_empty() {
            ui.add_space(if first { 4.0 } else { 16.0 });
            // Open by default when there's nothing else to look at.
            let open = self.show_ok.unwrap_or(!attention);
            // With nothing else to show, the header already says "up to date": don't say it again.
            let title = if attention { "Up to date" } else { "Your apps" };
            if collapsible_header(ui, title, ok.len(), open).clicked() {
                self.show_ok = Some(!open);
            }
            if open {
                ui.add_space(6.0);
                for row in ok {
                    self.row_ui(ui, row, true, false, 0.0);
                    ui.add_space(4.0);
                }
            }
        }
        ui.add_space(16.0);
    }

    fn row_ui(&mut self, ui: &mut Ui, row: &Row, compact: bool, show_note: bool, slot: f32) {
        let p = pal(ui);
        // A second line of text (note, failure, terminal hint) already adds weight at the bottom.
        let job = self.jobs.get(&row.name);
        // Fix text with no button (e.g. "Restart to finish") is an instruction: show it as the note.
        let note = row.note.clone().or_else(|| row.fix.clone().filter(|_| matches!(row.action(), Action::None)));
        let extra = (show_note && note.is_some()) || matches!(job, Some(Job::Failed { .. } | Job::Launched));
        let mut margin = if compact { Margin::symmetric(12, 7) } else { Margin::symmetric(14, 12) };
        if extra && !compact {
            margin.bottom = 7;
        }
        let mut card = egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(10.0)
            .inner_margin(margin)
            .begin(ui);
        {
            let ui = &mut card.content_ui;
            ui.set_width(ui.available_width());
            let narrow = ui.available_width() < 560.0;
            let badge = if compact { 26.0 } else { 38.0 };
            let name_font = font(if compact { 14.0 } else { 15.0 }, MEDIUM);
            let name_w = ui.painter().layout_no_wrap(row.name.clone(), name_font.clone(), p.text).size().x;
            let done = self.jobs.get(&row.name) == Some(&Job::Done);
            ui.horizontal(|ui| {
                kind_badge(ui, row, badge);
                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if slot > 0.0 {
                        // A fixed slot per section keeps versions and buttons in straight columns.
                        // `new_child` draws into it without moving this row's cursor again.
                        let (_, s) = ui.allocate_space(vec2(slot, badge));
                        let mut child = ui.new_child(UiBuilder::new().max_rect(s).layout(Layout::right_to_left(Align::Center)));
                        self.action_ui(&mut child, row);
                        ui.add_space(6.0);
                    }
                    // Versions get what the name doesn't need.
                    let room = ui.available_width() - name_w.min(if narrow { 160.0 } else { 150.0 }) - 24.0;
                    version_ui(ui, row, narrow, done, room);
                    ui.add_space(4.0);
                    let name = RichText::new(&row.name).font(name_font).color(p.text);
                    let kind = RichText::new(kind_label(&row.kind)).size(12.0).color(p.dim);
                    if compact {
                        // One line: name, then where it came from. A long name leaves room for the source.
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let cap = ui.available_width() * 0.65;
                            ui.scope(|ui| {
                                ui.set_max_width(cap);
                                ui.add(egui::Label::new(name).truncate());
                            });
                            ui.add(egui::Label::new(kind).truncate());
                        });
                    } else {
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add(egui::Label::new(name).truncate());
                            ui.add(egui::Label::new(kind).truncate());
                        });
                    }
                });
            });
            let indent = badge + 12.0;
            if let Some(note) = note.as_deref().filter(|_| show_note) {
                // A check that couldn't run is usually temporary (a rate limit, a timeout): calm grey, not red.
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    ui.add(egui::Label::new(RichText::new(note).size(12.5).color(p.dim)).wrap());
                });
            }
            match self.jobs.get(&row.name).cloned() {
                Some(Job::Failed { reason, log_at }) => {
                    ui.horizontal(|ui| {
                        ui.add_space(indent);
                        let what = if row.status == Status::NotInstalled { "Install failed" } else { "Update failed" };
                        let w = (ui.available_width() - 70.0).max(40.0);
                        ui.scope(|ui| {
                            ui.set_max_width(w);
                            ui.add(egui::Label::new(RichText::new(format!("{what}: {reason}")).size(12.5).color(p.err)).truncate());
                        });
                        let r = link_button(ui, "Show log", p.link, false, 12.5);
                        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, format!("Show the log for {}", row.name)));
                        if r.clicked() {
                            self.log_open = true;
                            self.log_focus = Some(log_at);
                            self.log_scroll = true;
                            self.row_scroll_next = Some(row.name.clone());
                        }
                    });
                }
                Some(Job::Launched) => {
                    let hint = if self.busy() {
                        "Finish in the terminal. The list refreshes when the other updates finish."
                    } else {
                        "Finish in the terminal, then press Check again."
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(indent);
                        ui.add(egui::Label::new(RichText::new(hint).size(12.5).color(p.dim)).wrap());
                    });
                }
                _ => {}
            }
        }
        let rect = card.content_ui.min_rect() + card.frame.inner_margin;
        if ui.rect_contains_pointer(rect) {
            card.frame.fill = p.card_hover;
            card.frame.stroke = Stroke::new(1.0, p.faint.gamma_multiply(0.5));
        }
        let r = card.end(ui);
        // Its log just opened below: keep the row in view.
        if self.row_scroll.as_deref() == Some(row.name.as_str()) {
            r.scroll_to_me(None);
        }
    }

    /// What the action column shows: icon, text, and a colour when it's a status rather than a button.
    fn action_view(&self, row: &Row, p: &Pal) -> Option<(Icon, String, Option<Color32>)> {
        if matches!(row.status, Status::UpToDate | Status::Error) {
            return None;
        }
        // A broken config makes these rows stale and every `upcheck get` fail: show only jobs already under way.
        if self.error.is_some() && !self.jobs.get(&row.name).is_some_and(Job::active) {
            return None;
        }
        let install = row.status == Status::NotInstalled;
        let status = |icon, text: &str, color| Some((icon, text.to_string(), Some(color)));
        match self.jobs.get(&row.name) {
            Some(Job::Queued) => status(Icon::Clock, "Waiting…", p.dim),
            Some(Job::Running) => status(Icon::Spinner, if install { "Installing…" } else { "Updating…" }, p.accent_fg),
            Some(Job::Done) => status(Icon::Check, if install { "Installed" } else { "Updated" }, p.ok),
            Some(Job::Launched) => status(Icon::Terminal, "Opened in terminal", p.dim),
            Some(Job::Failed { .. }) => button_view(row, true).map(|(i, t)| (i, t, None)),
            None => button_view(row, false).map(|(i, t)| (i, t, None)),
        }
    }

    /// Width of a row's action column: room for what it shows now and for its button,
    /// so the column doesn't jump as a job moves through its states.
    fn slot_width(&self, ui: &Ui, row: &Row, steady: bool) -> f32 {
        let p = pal(ui);
        let measure = |t: &str, f: FontId| ui.painter().layout_no_wrap(t.to_string(), f, p.text).size().x;
        let button = |t: &str| measure(t, font(14.0, SEMIBOLD)) + 50.0;
        let now = match self.action_view(row, &p) {
            Some((_, t, Some(_))) => measure(&t, font(13.5, MEDIUM)) + 22.0,
            Some((_, t, None)) => button(&t),
            None => return 0.0,
        };
        let idle = if steady { button_view(row, false).map_or(0.0, |(_, t)| button(&t)) } else { 0.0 };
        (now.max(idle) + 2.0).min(196.0)
    }

    /// The button (or job status) at the right end of a row.
    fn action_ui(&mut self, ui: &mut Ui, row: &Row) {
        let p = pal(ui);
        let Some((icon, label, status)) = self.action_view(row, &p) else { return };
        let name = &row.name;
        if let Some(color) = status {
            status_label(ui, icon, color, &label, &format!("{name} {}", label.to_lowercase()));
            return;
        }
        let busy = self.busy();
        let verb = if row.status == Status::NotInstalled { "Install" } else { "Update" };
        let hover = row.fix.clone().unwrap_or_default();
        // Screen readers get the full versions, which the pill may shorten.
        let versions = match (row.installed.as_deref(), row.latest.as_deref()) {
            (Some(a), Some(b)) => format!(" from {a} to {b}"),
            // A count ("3 updates") isn't a version.
            (None, Some(b)) if !is_count(row) => format!(", version {b}"),
            _ => String::new(),
        };
        // The one thing left to do gets the filled primary button, since the header shows none.
        let kind = if self.solo.as_deref() == Some(name.as_str()) { Kind::Primary } else { Kind::Secondary };
        match row.action() {
            action @ (Action::Run(_) | Action::Admin(_)) => {
                let task = match action {
                    Action::Admin(cmd) => Task { name: name.clone(), cmd, admin: true },
                    Action::Run(cmd) => Task { name: name.clone(), cmd: with_self(&cmd), admin: false },
                    _ => unreachable!(),
                };
                // A check under way may change this row, so wait for it.
                let wait = busy || self.checking;
                let r = button_for(ui, &label, &format!("{label} {name}{versions}"), Some(icon), kind, !wait);
                let r = if busy {
                    r.on_hover_text("Wait for the current update to finish.")
                } else if self.checking {
                    r.on_hover_text("Available when the check finishes.")
                } else {
                    let how = if task.admin { "Asks for your password, then runs here" } else { "Runs in the background" };
                    r.on_hover_text(format!("{how}:\n{hover}"))
                };
                if r.clicked() {
                    self.start_jobs(ui.ctx(), vec![task]);
                }
            }
            Action::Terminal(cmd) => {
                let r = button_for(ui, &label, &format!("{verb} {name}{versions} in a terminal"), Some(icon), kind, true)
                    .on_hover_text(format!("Opens a terminal, because this needs your password:\n{hover}"));
                if r.clicked() {
                    let opened = if self.demo.is_some() { Ok(()) } else { open_terminal(&cmd) };
                    match opened {
                        Ok(()) => {
                            self.jobs.insert(name.clone(), Job::Launched);
                        }
                        Err(e) => {
                            let log_at = self.log.len();
                            self.log.push((LogKind::Failed, now(), format!("{name} couldn't open a terminal")));
                            self.log.push((LogKind::Output, String::new(), e));
                            self.jobs.insert(name.clone(), Job::Failed { reason: "couldn't open a terminal", log_at });
                        }
                    }
                }
            }
            Action::Open(url) => {
                let r = button_for(ui, &label, &format!("Open the download page for {name}"), Some(icon), kind, true).on_hover_text(&hover);
                if r.clicked() && self.demo.is_none() {
                    let _ = Command::new("xdg-open").arg(&url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
                }
            }
            Action::None => {}
        }
    }

    // ── Activity log ──────────────────────────────────────────────────────────

    fn log_ui(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let last = self.log.iter().rev().find(|(k, _, _)| *k != LogKind::Output).cloned();
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
        // With the Activity bar focused, Up and Down scroll the log instead of moving focus.
        let mut nudge = 0.0;
        if r.has_focus() && self.log_open {
            ui.memory_mut(|m| m.set_focus_lock_filter(r.id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
            nudge = ui.input(|i| if i.key_pressed(egui::Key::ArrowUp) { 40.0 } else if i.key_pressed(egui::Key::ArrowDown) { -40.0 } else { 0.0 });
        }
        let summary = last.as_ref().map(|(_, _, t)| format!(". Latest: {t}")).unwrap_or_default();
        let label = format!("{} activity{summary}", if self.log_open { "Hide" } else { "Show" });
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        let hovered = r.hovered();
        if hovered {
            ui.painter().rect_filled(rect, 6.0, p.card_hover);
        }
        if r.has_focus() {
            ui.painter().rect_stroke(rect, 6.0, Stroke::new(2.0, p.link), StrokeKind::Inside);
        }
        let color = if hovered { p.text } else { p.dim };
        let chevron = Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(12.0));
        paint_icon(ui, chevron, if self.log_open { Icon::ChevronDown } else { Icon::ChevronRight }, color, 1.6);
        let painter = ui.painter();
        let g = painter.layout_no_wrap("Activity".into(), font(13.5, MEDIUM), color);
        let x = rect.left() + 26.0;
        let gw = g.size().x;
        painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, color);
        if !self.log_open {
            if let Some((kind, _, text)) = last {
                let c = if kind == LogKind::Failed { p.err } else { p.dim };
                let mut job = LayoutJob::simple_singleline(text, font(12.5, ""), c);
                job.wrap.max_width = (rect.right() - x - gw - 20.0).max(0.0);
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                let t = painter.layout_job(job);
                painter.galley(pos2(x + gw + 12.0, rect.center().y - t.size().y / 2.0), t, c);
            }
        }
        if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.log_open = !self.log_open;
            self.log_focus = None;
        }
        let was_ready = std::mem::replace(&mut self.log_ready, self.log_open);
        if self.log_open {
            ui.add_space(2.0);
            // Never take more than about a third of the window (less in a short one), so the list stays usable.
            let h = ui.ctx().content_rect().height();
            let max_h = (h * if h < 520.0 { 0.22 } else { 0.3 } - 50.0).clamp(74.0, 200.0);
            // A list drawn for the first time can't scroll yet: ask again next frame.
            let scroll = self.log_scroll;
            if was_ready {
                self.log_scroll = false;
            } else if scroll {
                ui.ctx().request_repaint();
            }
            let focus = self.log_focus;
            // Output lines start under the heading's text: past the time, the icon and their gaps.
            let indent = ui.painter().layout_no_wrap("00:00".into(), font(12.0, ""), p.dim).size().x + 6.0 + 14.0 + 6.0;
            egui::Frame::new()
                .fill(p.log_bg)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(8.0)
                .inner_margin(Margin { left: 12, right: 6, top: 8, bottom: 8 })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .max_height(max_h)
                        .auto_shrink([false, true])
                        .stick_to_bottom(focus.is_none())
                        .show(ui, |ui| {
                            if nudge != 0.0 {
                                ui.scroll_with_delta(vec2(0.0, nudge));
                            }
                            ui.spacing_mut().item_spacing.y = 1.0;
                            for (i, (kind, time, line)) in self.log.iter().enumerate() {
                                match kind {
                                    LogKind::Done | LogKind::Failed => {
                                        if i > 0 {
                                            ui.add_space(8.0);
                                        }
                                        let (icon, c) = if *kind == LogKind::Done { (Icon::Check, p.ok) } else { (Icon::Cross, p.err) };
                                        let r = ui
                                            .horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                ui.label(RichText::new(time).size(12.0).color(p.dim));
                                                let (rect, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                                                paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(12.0)), icon, c, 1.9);
                                                ui.add(egui::Label::new(RichText::new(line).font(font(13.5, MEDIUM)).color(c)).wrap());
                                            })
                                            .response;
                                        if scroll && focus == Some(i) {
                                            r.scroll_to_me(Some(Align::TOP));
                                        }
                                    }
                                    LogKind::Output => {
                                        ui.horizontal(|ui| {
                                            ui.add_space(indent);
                                            ui.add(egui::Label::new(RichText::new(line).monospace().color(p.dim)).wrap());
                                        });
                                    }
                                }
                            }
                        });
                });
            ui.add_space(4.0);
        }
    }
}

// ── Manage apps ───────────────────────────────────────────────────────────────

impl Gui {
    /// Every app upcheck knows about: rows from the last check, `[[app]]` entries and the ignore list.
    fn entries(&self) -> Vec<Entry> {
        let off = |n: &str| self.ignore.iter().any(|i| i.trim().eq_ignore_ascii_case(n.trim()));
        let seen = |n: &str| self.seen.get(&n.to_lowercase()).cloned().unwrap_or_default();
        let mut out: Vec<Entry> = vec![];
        let mut have: HashSet<String> = HashSet::new();
        for t in &self.tracked {
            let row = self.rows.iter().find(|r| r.name.eq_ignore_ascii_case(&t.name));
            let (kind, icon) = match row {
                Some(r) => (r.kind.clone(), r.icon.clone()),
                None => {
                    let (k, i) = seen(&t.name);
                    (if k.is_empty() { t.kind.clone() } else { k }, t.icon.clone().or(i))
                }
            };
            have.insert(t.name.to_lowercase());
            have.extend(t.flatpak.iter().map(|f| f.to_lowercase()));
            let checked = !off(&t.name) && !t.flatpak.as_deref().is_some_and(off);
            out.push(Entry { name: t.name.clone(), kind, icon, checked, tracked: true, alt: t.flatpak.clone() });
        }
        for r in self.rows.iter().filter(|r| r.kind != "upcheck") {
            if have.insert(r.name.to_lowercase()) {
                out.push(Entry { name: r.name.clone(), kind: r.kind.clone(), icon: r.icon.clone(), checked: !off(&r.name), tracked: false, alt: None });
            }
        }
        for name in self.ignore.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) {
            if have.insert(name.to_lowercase()) {
                let (kind, icon) = seen(name);
                out.push(Entry { name: name.to_string(), kind, icon, checked: false, tracked: false, alt: None });
            }
        }
        out.sort_by_key(|e| e.name.to_lowercase());
        out
    }

    /// Tick (check again) or untick (add to `ignore`) an app, save sources.toml, then check again.
    fn set_checked(&mut self, ctx: &egui::Context, e: &Entry, on: bool) {
        let names: Vec<String> = if on { std::iter::once(e.name.clone()).chain(e.alt.clone()).collect() } else { vec![e.name.clone()] };
        let before = self.ignore.clone();
        if on {
            self.ignore.retain(|i| !names.iter().any(|n| i.trim().eq_ignore_ascii_case(n)));
        } else {
            self.ignore.push(e.name.clone());
        }
        let saved = if self.demo.is_some() {
            Ok(())
        } else {
            config::read_text()
                .and_then(|mut text| {
                    for n in &names {
                        text = config::set_ignored(&text, n, !on)?;
                    }
                    Ok(text)
                })
                .and_then(|text| config::save_text(&text))
        };
        match saved {
            Ok(()) => {
                let what = if on { "is checked again" } else { "won't be checked. It's on the ignore list in sources.toml" };
                self.manage_note = Some((false, format!("{} {what}.", e.name)));
                if self.demo.is_none() {
                    self.config_mtime = config_mtime();
                }
                self.start_check(ctx);
            }
            Err(err) => {
                self.ignore = before;
                self.manage_note = Some((true, format!("Couldn't save the change: {err}")));
            }
        }
    }

    fn submit_form(&mut self, ctx: &egui::Context) {
        let demo = self.demo.is_some();
        let Some(form) = self.form.as_mut() else { return };
        let app = match form.app() {
            Ok(a) => a,
            Err(e) => {
                form.error = Some(e);
                return;
            }
        };
        // The demo checks the entry against the default file and saves nothing.
        let text = if demo { Ok(config::DEFAULT_CONFIG.to_string()) } else { config::read_text() };
        let result = text.and_then(|t| config::add_app(&t, &app)).and_then(|t| if demo { Ok(()) } else { config::save_text(&t) });
        match result {
            Ok(()) => {
                self.form = None;
                self.manage_note = Some((false, format!("Added {}. Checking it now.", app.name)));
                if !demo {
                    self.config_mtime = config_mtime();
                }
                self.start_check(ctx);
            }
            Err(e) => form.error = Some(form_error(&e, &app.name)),
        }
    }

    /// Ask for an AppImage file in the desktop's own file dialog, without blocking the window.
    fn pick_appimage(&self) {
        let (tx, start) = (self.tx.clone(), crate::util::home().join("Applications"));
        let start = if start.is_dir() { start } else { crate::util::home() };
        std::thread::spawn(move || {
            let dir = format!("{}/", start.display());
            let kde = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_uppercase().contains("KDE");
            let kdialog = ["kdialog", "--title", "Choose the AppImage", "--getopenfilename", &dir, "*.AppImage *.appimage|AppImages"];
            let zenity = ["zenity", "--file-selection", "--title=Choose the AppImage", &format!("--filename={dir}"), "--file-filter=AppImages | *.AppImage *.appimage"];
            let order: [&[&str]; 2] = if kde { [&kdialog, &zenity] } else { [&zenity, &kdialog] };
            for cmd in order {
                if !crate::util::have(cmd[0]) {
                    continue;
                }
                if let Ok(out) = Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output() {
                    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if out.status.success() && !path.is_empty() {
                        let _ = tx.send(Msg::Picked(path));
                    }
                }
                return;
            }
        });
    }

    fn manage_header(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
            let back = ui.put(Rect::from_center_size(rect.center(), Vec2::splat(34.0)), |ui: &mut Ui| {
                button_for(ui, "", "Back to updates", Some(Icon::ChevronLeft), Kind::Secondary, true)
            });
            if back.on_hover_text("Back to updates (Esc)").clicked() {
                self.view = View::Updates;
                self.form = None;
            }
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let path = config::config_path();
                let r = button_for(ui, "Edit raw…", "Edit sources.toml in a text editor", Some(Icon::External), Kind::Secondary, true)
                    .on_hover_text(format!("Opens {} in your text editor", path.display()));
                if r.clicked() {
                    self.edit_raw();
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(RichText::new("Manage apps").font(font(21.0, SEMIBOLD)).color(p.text)).truncate());
                    let sub = if self.checking { "Checking again…" } else { "Untick an app to stop checking it. Changes are saved to sources.toml." };
                    let r = ui.add(egui::Label::new(RichText::new(sub).font(font(13.0, "")).color(p.dim)).truncate());
                    live(ui, &r);
                });
            });
        });
    }

    fn manage_body(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        ui.add_space(14.0);
        if let Some((failed, note)) = self.manage_note.clone() {
            ui.horizontal(|ui| {
                let (icon, color) = if failed { (Icon::Alert, p.err) } else { (Icon::Check, p.ok) };
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(14.0)), icon, color, 1.9);
                let r = ui.add(egui::Label::new(RichText::new(note).size(13.0).color(if failed { p.err } else { p.dim })).wrap());
                live(ui, &r);
            });
            ui.add_space(10.0);
        }

        if self.form.is_some() {
            self.form_ui(ui, &ctx);
        } else if button(ui, "Add app", Some(Icon::Plus), Kind::Secondary, true)
            .on_hover_text("Track an app upcheck can't find by itself: an AppImage, Flatpak or RPM with a GitHub or JSON update source")
            .clicked()
        {
            self.form = Some(AppForm::default());
        }
        ui.add_space(18.0);

        let entries = self.entries();
        let on = entries.iter().filter(|e| e.checked).count();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Apps").font(font(13.5, SEMIBOLD)).color(p.dim));
            if !entries.is_empty() {
                count_badge(ui, entries.len(), p.border, p.dim, &plural(entries.len(), "app"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let hint = RichText::new("Filter").color(p.faint);
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(hint).desired_width(200.0))
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::SearchInput, true, "Filter apps"));
            });
        });
        let hint = if entries.is_empty() {
            String::new()
        } else {
            format!("{on} of {} checked. Ticked apps are checked; unticking one adds it to the ignore list.", entries.len())
        };
        if !hint.is_empty() {
            ui.add(egui::Label::new(RichText::new(hint).size(12.5).color(p.dim)).wrap());
        }
        ui.add_space(6.0);
        if entries.is_empty() {
            if self.checking {
                skeleton(ui);
            }
            return;
        }
        let want = self.filter.trim().to_lowercase();
        let shown: Vec<&Entry> = entries.iter().filter(|e| want.is_empty() || e.name.to_lowercase().contains(&want) || e.kind.to_lowercase().contains(&want)).collect();
        if shown.is_empty() {
            ui.label(RichText::new(format!("No apps match “{}”.", self.filter.trim())).color(p.dim));
        }
        for e in shown {
            if let Some(on) = entry_ui(ui, e) {
                self.set_checked(&ctx, e, on);
            }
            ui.add_space(4.0);
        }
        ui.add_space(16.0);
    }

    fn form_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let p = pal(ui);
        let picker = self.picker;
        let (mut submit, mut cancel, mut browse) = (false, false, false);
        let Some(f) = self.form.as_mut() else { return };
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(10.0)
            .inner_margin(Margin::symmetric(18, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Add an app").font(font(16.0, SEMIBOLD)).color(p.text));
                ui.label(RichText::new("Saved as a new [[app]] entry at the end of sources.toml.").size(12.5).color(p.dim));
                ui.add_space(10.0);
                let wide = (ui.available_width() - 150.0).clamp(200.0, 420.0);
                let mut enter = false;
                let mut text = |ui: &mut Ui, value: &mut String, hint: &str, label: &Response, width: f32| {
                    let r = ui.add(egui::TextEdit::singleline(value).hint_text(RichText::new(hint).color(p.faint)).desired_width(width)).labelled_by(label.id);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        enter = true;
                    }
                    r
                };
                let key = |ui: &mut Ui, t: &str| ui.label(RichText::new(t).font(font(13.5, MEDIUM)).color(p.dim));
                egui::Grid::new("add-app").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                    let l = key(ui, "Name");
                    text(ui, &mut f.name, "As it should appear in the list", &l, wide);
                    ui.end_row();

                    key(ui, "Installed as");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut f.place, Place::AppImage, "AppImage file");
                        ui.radio_value(&mut f.place, Place::Flatpak, "Flatpak");
                        ui.radio_value(&mut f.place, Place::Rpm, "RPM package");
                    });
                    ui.end_row();

                    match f.place {
                        Place::AppImage => {
                            let l = key(ui, "File");
                            ui.horizontal(|ui| {
                                let w = if picker { wide - 96.0 } else { wide };
                                text(ui, &mut f.path, "~/Applications/App.AppImage", &l, w);
                                if picker && button_for(ui, "Browse…", "Choose the AppImage file", None, Kind::Secondary, true).clicked() {
                                    browse = true;
                                }
                            });
                        }
                        Place::Flatpak => {
                            let l = key(ui, "Flatpak ID");
                            text(ui, &mut f.flatpak, "com.example.App", &l, wide);
                        }
                        Place::Rpm => {
                            let l = key(ui, "Package");
                            text(ui, &mut f.rpm, "package-name (as `rpm -q` knows it)", &l, wide);
                        }
                    }
                    ui.end_row();

                    key(ui, "Updates from");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut f.source, Source::Github, "GitHub releases");
                        ui.radio_value(&mut f.source, Source::Json, "A JSON file");
                    });
                    ui.end_row();

                    match f.source {
                        Source::Github => {
                            let l = key(ui, "Repository");
                            text(ui, &mut f.repo, "owner/repo", &l, wide);
                            ui.end_row();
                            let l = key(ui, "File ending");
                            text(ui, &mut f.asset, "Optional, e.g. x86_64.AppImage, so Update can install it", &l, wide);
                            ui.end_row();
                        }
                        Source::Json => {
                            let l = key(ui, "Address");
                            text(ui, &mut f.url, "https://example.com/latest.json", &l, wide);
                            ui.end_row();
                            let l = key(ui, "Version at");
                            text(ui, &mut f.pointer, "/version", &l, wide);
                            ui.end_row();
                        }
                    }
                });
                if enter {
                    submit = true;
                }
                if let Some(e) = &f.error {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                        paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(14.0)), Icon::Alert, p.err, 1.9);
                        let r = ui.add(egui::Label::new(RichText::new(e).size(13.0).color(p.err)).wrap());
                        live(ui, &r);
                    });
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if button(ui, "Add app", Some(Icon::Plus), Kind::Primary, true).clicked() {
                        submit = true;
                    }
                    if button(ui, "Cancel", None, Kind::Secondary, true).clicked() {
                        cancel = true;
                    }
                });
            });
        if browse {
            self.pick_appimage();
        }
        if cancel {
            self.form = None;
        } else if submit {
            self.submit_form(ctx);
        }
    }
}

/// One app in "Manage apps": checkbox, icon, name and where it comes from.
/// Returns the new ticked state when it was changed.
fn entry_ui(ui: &mut Ui, e: &Entry) -> Option<bool> {
    let p = pal(ui);
    let mut changed = None;
    let mut card = egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(12, 7))
        .begin(ui);
    {
        let ui = &mut card.content_ui;
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let mut on = e.checked;
            let r = ui.add(egui::Checkbox::without_text(&mut on));
            let state = if e.checked { "checked for updates" } else { "not checked" };
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, format!("{}, {state}", e.name)));
            if r.changed() {
                changed = Some(on);
            }
            app_icon(ui, &e.name, &e.kind, e.icon.as_deref(), 26.0, !e.checked);
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let tag = match (e.tracked, e.checked) {
                    (_, false) => Some("Ignored"),
                    (true, true) => Some("In sources.toml"),
                    _ => None,
                };
                if let Some(t) = tag {
                    egui::Frame::new().fill(p.chip).corner_radius(11.0).inner_margin(Margin::symmetric(9, 3)).show(ui, |ui| {
                        ui.label(RichText::new(t).size(12.0).color(p.dim));
                    });
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let color = if e.checked { p.text } else { p.dim };
                    let cap = ui.available_width() * 0.65;
                    let name = ui.scope(|ui| {
                        ui.set_max_width(cap);
                        ui.add(egui::Label::new(RichText::new(&e.name).font(font(14.0, MEDIUM)).color(color)).truncate().sense(Sense::click()))
                    });
                    // The name toggles too: a bigger target than the box.
                    if name.inner.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        changed = Some(!e.checked);
                    }
                    // An ignored name upcheck hasn't seen this session has no kind to show.
                    let kind = if e.kind.is_empty() { String::new() } else { kind_label(&e.kind) };
                    ui.add(egui::Label::new(RichText::new(kind).size(12.0).color(p.dim)).truncate());
                });
            });
        });
    }
    let rect = card.content_ui.min_rect() + card.frame.inner_margin;
    if ui.rect_contains_pointer(rect) {
        card.frame.fill = p.card_hover;
        card.frame.stroke = Stroke::new(1.0, p.faint.gamma_multiply(0.5));
    }
    card.end(ui);
    changed
}

/// What the window keeps from a check, with sources.toml's ignore list and `[[app]]` entries.
fn snapshot(cfg: &config::Config, rows: Vec<Row>) -> Checked {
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
fn ignored_icons(ignore: &[String], apps: &[&str]) -> Vec<(String, PathBuf)> {
    ignore
        .iter()
        .map(|i| i.trim())
        .filter(|i| !i.is_empty() && !apps.iter().any(|a| a.eq_ignore_ascii_case(i)))
        .filter_map(|i| crate::icons::flatpak(i, true).or_else(|| crate::icons::by_name(i)).map(|p| (i.to_lowercase(), p)))
        .collect()
}

/// sources.toml's modified time.
fn config_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(config::config_path()).and_then(|m| m.modified()).ok()
}

/// A path under the home folder written with `~/`, as sources.toml's examples are.
fn tilde(path: &str) -> String {
    let home = crate::util::home();
    match Path::new(path).strip_prefix(&home) {
        Ok(rest) if home != Path::new("/") => format!("~/{}", rest.display()),
        _ => path.to_string(),
    }
}

/// Editors for sources.toml, in order of preference, with a known install path for those
/// that may not be on PATH when the window starts from the menu. `xdg-open` is the last resort.
const EDITORS: [(&str, Option<&str>); 8] = [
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
fn pick_editor(on_path: impl Fn(&str) -> bool, exists: impl Fn(&str) -> bool) -> Option<(String, &'static str)> {
    EDITORS.iter().find_map(|(name, known)| {
        if on_path(name) {
            Some((name.to_string(), *name))
        } else {
            known.filter(|k| exists(k)).map(|k| (k.to_string(), *name))
        }
    })
}

/// Open a file in the first editor found, detached so it outlives the window.
fn open_in_editor(path: &Path) -> Result<&'static str, String> {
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

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.started {
            self.started = true;
            self.start_check(&ctx);
        }
        self.receive(&ctx);
        let p = pal(ui);

        // Page Up / Page Down / Home / End scroll the list.
        let page: f32 = ctx.input(|i| {
            if i.key_pressed(egui::Key::PageDown) {
                -1.0
            } else if i.key_pressed(egui::Key::PageUp) {
                1.0
            } else if i.key_pressed(egui::Key::Home) {
                1.0e5
            } else if i.key_pressed(egui::Key::End) {
                -1.0e5
            } else {
                0.0
            }
        });

        // F5 or Ctrl+R checks again.
        let refresh = ctx.input(|i| i.key_pressed(egui::Key::F5) || (i.modifiers.command && i.key_pressed(egui::Key::R)));
        if refresh && !self.checking && !self.busy() {
            self.check_again(&ctx);
        }
        // Escape closes the form, then leaves "Manage apps" (not while typing in a field).
        let typing = ctx.memory(|m| m.focused().is_some());
        if self.view == View::Manage && !typing && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.form.take().is_none() {
                self.view = View::Updates;
            }
        }
        self.poll_config(&ctx);

        let background: Vec<Task> = self
            .rows
            .iter()
            .filter(|r| r.status == Status::Update && !self.jobs.contains_key(&r.name))
            .filter_map(|r| match r.action() {
                Action::Run(cmd) => Some(Task { name: r.name.clone(), cmd: with_self(&cmd), admin: false }),
                Action::Admin(cmd) => Some(Task { name: r.name.clone(), cmd, admin: true }),
                _ => None,
            })
            .collect();
        // The one app left to act on, when the header has no primary button for it.
        let actionable: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| matches!(r.status, Status::Update | Status::NotInstalled) && !self.jobs.contains_key(&r.name) && !matches!(r.action(), Action::None))
            .collect();
        self.solo = if self.error.is_some() {
            None
        } else if background.len() == 1 {
            Some(background[0].name.clone())
        } else if background.is_empty() && actionable.len() == 1 {
            Some(actionable[0].name.clone())
        } else {
            None
        };
        self.row_scroll = self.row_scroll_next.take();

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(p.header).inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 12 }))
            .show(ui, |ui| {
                centered(ui, |ui| match self.view {
                    View::Updates => self.header(ui, &background),
                    View::Manage => self.manage_header(ui),
                })
            });

        if !self.log.is_empty() {
            egui::Panel::bottom("log")
                .frame(egui::Frame::new().fill(p.header).inner_margin(Margin { left: 22, right: 22, top: 6, bottom: 6 }))
                .show(ui, |ui| centered(ui, |ui| self.log_ui(ui)));
        }

        self.maybe_screenshot(&ctx);

        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            // The column is placed from the whole panel, exactly like the header's, so the cards'
            // edges match the header's whether or not a scroll bar shows. The bar sits in the right gutter.
            let panel = ui.max_rect().shrink2(vec2(22.0, 0.0));
            let width = panel.width().min(940.0);
            let left = panel.center().x - width / 2.0;
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if page != 0.0 {
                    let step = if page.abs() > 1.0 { page } else { page * ui.clip_rect().height() * 0.85 };
                    ui.scroll_with_delta(vec2(0.0, step));
                }
                let area = ui.available_rect_before_wrap();
                let column = Rect::from_x_y_ranges(left..=(left + width).min(area.right()), area.y_range());
                ui.scope_builder(UiBuilder::new().max_rect(column), |ui| match self.view {
                    View::Updates => self.body(ui),
                    View::Manage => self.manage_body(ui),
                });
            });
        });
    }
}

/// Lay out `add` in a column no wider than 940 px, centred, so long lines stay readable.
fn centered<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let full = ui.available_rect_before_wrap();
    let width = full.width().min(940.0);
    let rect = Rect::from_min_size(pos2(full.center().x - width / 2.0, full.top()), vec2(width, full.height()));
    ui.scope_builder(UiBuilder::new().max_rect(rect), add).inner
}

/// Width of a `button_for` with an icon, so a row of them can be laid out ahead of time.
fn button_width(ui: &Ui, text: &str, kind: Kind) -> f32 {
    if text.is_empty() {
        return 34.0;
    }
    let weight = if kind == Kind::Secondary { MEDIUM } else { SEMIBOLD };
    ui.painter().layout_no_wrap(text.to_string(), font(14.0, weight), Color32::WHITE).size().x + 22.0 + 28.0
}

/// Screen readers announce changes to this text without the user moving to it.
fn live(ui: &Ui, r: &Response) {
    ui.ctx().accesskit_node_builder(r.id, |n| n.set_live(egui::accesskit::Live::Polite));
}

/// The button a row offers when no job is showing: icon and label. `failed` makes it "Retry".
fn button_view(row: &Row, failed: bool) -> Option<(Icon, String)> {
    let install = row.status == Status::NotInstalled;
    let verb = if install { "Install" } else { "Update" };
    match row.action() {
        Action::Run(_) | Action::Admin(_) if failed => Some((Icon::Refresh, "Retry".into())),
        Action::Run(_) | Action::Admin(_) => Some((if install { Icon::Plus } else { Icon::Download }, verb.into())),
        Action::Terminal(_) => Some((Icon::Terminal, format!("{verb} in terminal"))),
        Action::Open(_) => Some((Icon::External, "Open download page".into())),
        Action::None => None,
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

// ── Pieces ────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Secondary,
    /// Work in progress (checking): neutral, not clickable.
    Busy,
}

fn button(ui: &mut Ui, text: &str, icon: Option<Icon>, kind: Kind, enabled: bool) -> Response {
    button_for(ui, text, text, icon, kind, enabled)
}

/// A rounded button with an optional icon. Primary is filled with the accent colour.
/// `name` is what screen readers hear, e.g. "Update Firefox" for a row's "Update".
fn button_for(ui: &mut Ui, text: &str, name: &str, icon: Option<Icon>, kind: Kind, enabled: bool) -> Response {
    let p = pal(ui);
    let enabled = enabled && kind != Kind::Busy;
    let dim = kind != Kind::Busy && !enabled;
    let amount = if ui.visuals().dark_mode { 0.45 } else { 0.6 };
    let fade = |c: Color32| if dim { c.gamma_multiply(amount) } else { c };
    let fg = fade(match kind {
        Kind::Primary => p.on_accent,
        Kind::Secondary => p.text,
        Kind::Busy => p.dim,
    });
    let weight = if kind == Kind::Secondary { MEDIUM } else { SEMIBOLD };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font(14.0, weight), fg);
    let icon_only = text.is_empty() && icon.is_some();
    let icon_w = if icon.is_some() && !icon_only { 22.0 } else { 0.0 };
    let pad = vec2(14.0, 7.0);
    let size = if icon_only {
        Vec2::splat(34.0)
    } else {
        vec2(galley.size().x + icon_w + pad.x * 2.0, (galley.size().y + pad.y * 2.0).max(34.0))
    };
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    // Work in progress is a status, not a dimmed button.
    let role = if kind == Kind::Busy { egui::Role::Label } else { egui::Role::Button };
    response.widget_info(|| egui::WidgetInfo::labeled(role, enabled || kind == Kind::Busy, name));
    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let (mut fill, stroke) = match kind {
            Kind::Primary => (if hovered { p.accent_hover } else { p.accent }, Stroke::NONE),
            Kind::Secondary => (if hovered { p.card_hover } else { p.chip }, Stroke::new(1.0, if hovered { p.faint } else { p.btn_border })),
            Kind::Busy => (p.chip, Stroke::new(1.0, p.border)),
        };
        if pressed {
            fill = fill.gamma_multiply(0.85);
        }
        let stroke = Stroke::new(stroke.width, fade(stroke.color));
        let painter = ui.painter();
        painter.rect(rect, 8.0, fade(fill), stroke, StrokeKind::Inside);
        if response.has_focus() {
            painter.rect_stroke(rect.expand(2.0), 10.0, Stroke::new(2.0, p.link), StrokeKind::Outside);
        }
        let mut x = rect.left() + pad.x;
        if let Some(icon) = icon {
            let at = if icon_only { rect.center() } else { pos2(x + 8.0, rect.center().y) };
            let r = Rect::from_center_size(at, Vec2::splat(15.0));
            paint_icon(ui, r, icon, fg, 1.7);
            x += icon_w;
        }
        ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    }
    if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response }
}

/// A text link. `external` adds a small "opens elsewhere" arrow.
fn link_button(ui: &mut Ui, text: &str, color: Color32, external: bool, size: f32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), font(size, MEDIUM), color);
    let size = vec2(galley.size().x + if external { 16.0 } else { 0.0 }, galley.size().y.max(28.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, text));
    let y = rect.center().y - galley.size().y / 2.0;
    let gw = galley.size().x;
    let gh = galley.size().y;
    let painter = ui.painter();
    painter.galley(pos2(rect.left(), y), galley, color);
    if response.hovered() {
        painter.line_segment([pos2(rect.left(), y + gh - 1.0), pos2(rect.left() + gw, y + gh - 1.0)], Stroke::new(1.0, color));
    }
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 4.0, Stroke::new(2.0, color), StrokeKind::Outside);
    }
    if external {
        paint_icon(ui, Rect::from_center_size(pos2(rect.left() + gw + 9.0, rect.center().y), Vec2::splat(10.0)), Icon::External, color, 1.4);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn count_badge(ui: &mut Ui, n: usize, fill: Color32, fg: Color32, name: &str) {
    let g = ui.painter().layout_no_wrap(n.to_string(), font(13.0, SEMIBOLD), fg);
    let size = vec2((g.size().x + 14.0).max(24.0), 22.0);
    let (rect, r) = ui.allocate_exact_size(size, Sense::hover());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
    ui.painter().rect_filled(rect, 11.0, fill);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
}

/// Section title, with a count when there is more than one row.
fn section_header(ui: &mut Ui, title: &str, n: usize, hint: &str, hint_color: Color32) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(font(13.5, SEMIBOLD)).color(p.dim));
        if n > 1 {
            count_badge(ui, n, p.border, p.dim, &plural(n, "app"));
        }
    });
    if !hint.is_empty() {
        ui.add(egui::Label::new(RichText::new(hint).size(12.5).color(hint_color)).wrap());
    }
    ui.add_space(4.0);
}

/// "Up to date" as a full-width bar that opens and closes the list.
fn collapsible_header(ui: &mut Ui, title: &str, n: usize, open: bool) -> Response {
    let p = pal(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    let label = format!("{} the {} that {} up to date", if open { "Hide" } else { "Show" }, plural(n, "app"), if n == 1 { "is" } else { "are" });
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let hovered = response.hovered();
    let painter = ui.painter();
    painter.rect(
        rect,
        10.0,
        if hovered { p.card_hover } else { p.card },
        Stroke::new(1.0, if hovered { p.faint.gamma_multiply(0.5) } else { p.border }),
        StrokeKind::Inside,
    );
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 12.0, Stroke::new(2.0, p.link), StrokeKind::Outside);
    }
    let c = pos2(rect.left() + 28.0, rect.center().y);
    painter.circle_filled(c, 12.0, p.ok.gamma_multiply(0.18));
    paint_icon(ui, Rect::from_center_size(c, Vec2::splat(12.0)), Icon::Check, p.ok, 1.8);
    let painter = ui.painter();
    let t = painter.layout_no_wrap(title.into(), font(15.0, SEMIBOLD), p.text);
    let tx = rect.left() + 52.0;
    let tw = t.size().x;
    painter.galley(pos2(tx, rect.center().y - t.size().y / 2.0), t, p.text);
    // Count pill after the title.
    let g = painter.layout_no_wrap(n.to_string(), font(13.0, SEMIBOLD), p.dim);
    let pill = Rect::from_min_size(pos2(tx + tw + 8.0, rect.center().y - 11.0), vec2((g.size().x + 14.0).max(24.0), 22.0));
    painter.rect_filled(pill, 11.0, p.chip);
    painter.galley(pill.center() - g.size() / 2.0, g, p.dim);
    let hint = painter.layout_no_wrap(if open { "Hide".into() } else { "Show".into() }, font(13.5, MEDIUM), p.dim);
    let hx = rect.right() - 36.0 - hint.size().x;
    painter.galley(pos2(hx, rect.center().y - hint.size().y / 2.0), hint, p.dim);
    let chev = Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), Vec2::splat(12.0));
    paint_icon(ui, chev, if open { Icon::ChevronDown } else { Icon::ChevronRight }, p.dim, 1.6);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn kind_badge(ui: &mut Ui, row: &Row, size: f32) {
    app_icon(ui, &row.name, &row.kind, row.icon.as_deref(), size, false);
}

/// The app's own icon when it has one that loads; otherwise a coloured square with its first
/// letter, the colour saying where it came from. `faded` for apps that aren't checked.
fn app_icon(ui: &mut Ui, name: &str, kind: &str, icon: Option<&Path>, size: f32, faded: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let alpha = if faded { 0.45 } else { 1.0 };
    if let Some(path) = icon {
        let img = egui::Image::new(format!("file://{}", path.display())).fit_to_exact_size(rect.size()).tint(Color32::WHITE.gamma_multiply(alpha));
        match img.load_for_size(ui.ctx(), rect.size()) {
            Ok(egui::load::TexturePoll::Ready { .. }) => {
                img.paint_at(ui, rect);
                return;
            }
            // Still loading: a quiet placeholder rather than a letter that flips to an icon.
            Ok(egui::load::TexturePoll::Pending { .. }) => {
                ui.painter().rect_filled(rect, size * 0.28, pal(ui).chip);
                return;
            }
            Err(_) => {}
        }
    }
    let fill = kind_color(kind).gamma_multiply(alpha);
    ui.painter().rect_filled(rect, size * 0.28, fill);
    let letter: String = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
    let fg = Color32::WHITE.gamma_multiply(alpha);
    let g = ui.painter().layout_no_wrap(letter, font(size * 0.46, SEMIBOLD), fg);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
}

fn kind_color(kind: &str) -> Color32 {
    let k = kind.to_lowercase();
    if k.starts_with("flatpak") {
        hex(0x2f6fdb)
    } else if k.starts_with("appimage") {
        hex(0x7c4ddb)
    } else if k.starts_with("system") {
        hex(0x0d7d72)
    } else if k.starts_with("brew") {
        hex(0xb83fb0)
    } else if k.starts_with("rpm") {
        hex(0xc2523a)
    } else if k.starts_with("distrobox") {
        hex(0x4f7a1f)
    } else {
        hex(0x5a6675)
    }
}

/// "flatpak user" → "Flatpak · user", "appimage, may self-update" → "AppImage · updates itself when opened".
fn kind_label(kind: &str) -> String {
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
fn is_count(row: &Row) -> bool {
    let latest = row.latest.as_deref().unwrap_or("");
    row.installed.is_none() && (latest.ends_with(" update") || latest.ends_with(" updates"))
}

/// Versions next to the action: a tinted "installed → latest" pill for updates, plain text otherwise.
/// Long build IDs drop the part both versions share; hover shows them in full.
/// `room` is the width it may take; long versions are shortened to fit.
fn version_ui(ui: &mut Ui, row: &Row, narrow: bool, done: bool, room: f32) {
    let p = pal(ui);
    let installed = row.installed.as_deref().unwrap_or("");
    let latest = row.latest.as_deref().unwrap_or("");
    // About 7.3 px a character at 13 px; the pill's padding and arrow take the rest.
    let chars = |extra: f32, n: f32| (((room - extra) / 7.3 / n).floor() as usize).clamp(6, if narrow { 14 } else { 18 });
    let fmt = |size: f32, fam: &str, color: Color32| egui::TextFormat { font_id: font(size, fam), color, valign: Align::Center, ..Default::default() };
    let count = is_count(row);
    let mut job = LayoutJob::default();
    let full;
    match row.status {
        // Just updated or installed: the new version, plain, until the re-check confirms it.
        // A count ("3 updates") once updated: the action column already says "Updated".
        Status::Update if done && count => return,
        Status::Update | Status::NotInstalled if done => {
            job.append(&elide(latest, chars(11.0, 1.0)), 0.0, fmt(13.0, "", p.dim));
            full = format!("{} {latest}", if row.status == Status::NotInstalled { "Installed" } else { "Updated to" });
        }
        Status::Update => {
            // A short pair fits even in a narrow window.
            let fits = !installed.is_empty() && (!narrow || installed.chars().count() + latest.chars().count() <= 16);
            if count {
                // A count ("3 updates"), not a version: no "New", nothing to compare.
                job.append(&elide(latest, chars(24.0, 1.0)), 0.0, fmt(13.0, SEMIBOLD, p.accent_fg));
            } else if fits {
                let (a, b) = short_pair(installed, latest, chars(36.0, 2.0));
                job.append(&a, 0.0, fmt(13.0, "", p.dim));
                job.append("→", 7.0, fmt(13.0, "", p.dim));
                job.append(&b, 7.0, fmt(13.0, SEMIBOLD, p.accent_fg));
            } else {
                // "New 1.2.3", without the start both share, cut at the end so what changed stays visible.
                let (_, b) = strip_common(installed, latest);
                // "New" only when the whole version still fits beside it; the amber pill says it otherwise.
                if b.chars().count() <= chars(54.0, 1.0) {
                    job.append("New", 0.0, fmt(12.5, "", p.dim));
                    job.append(&b, 6.0, fmt(13.0, SEMIBOLD, p.accent_fg));
                } else {
                    job.append(&elide(&b, chars(24.0, 1.0)), 0.0, fmt(13.0, SEMIBOLD, p.accent_fg));
                }
            }
            full = if count {
                latest.to_string()
            } else {
                format!("Installed: {}\nLatest: {}", or_unknown(installed), or_unknown(latest))
            };
            let fill = p.accent.gamma_multiply(if ui.visuals().dark_mode { 0.12 } else { 0.14 });
            egui::Frame::new()
                .fill(fill)
                .corner_radius(13.0)
                .inner_margin(Margin::symmetric(11, 5))
                .show(ui, |ui| ui.add(egui::Label::new(job).selectable(false)))
                .response
                .on_hover_text(full);
            return;
        }
        Status::NotInstalled | Status::Unknown if !latest.is_empty() => {
            job.append("Latest", 0.0, fmt(12.5, "", p.dim));
            job.append(&elide(latest, chars(60.0, 1.0)), 6.0, fmt(13.0, SEMIBOLD, p.text));
            full = format!("Latest: {latest}");
        }
        Status::UpToDate | Status::NoSource if !installed.is_empty() => {
            job.append(&elide(installed, chars(11.0, 1.0)), 0.0, fmt(13.0, "", p.dim));
            full = format!("Installed: {installed}");
        }
        _ => return,
    }
    // Same right inset as the text inside the update pill, so all versions end on one line.
    ui.add_space(11.0);
    ui.add(egui::Label::new(job).selectable(false)).on_hover_text(full);
}

/// Shorten two long versions so the part that changed stays visible:
/// "2026.12.07.1821-8ccc24e8" / "2026.12.08.1245-89e405e2b" → "…07.1821-8ccc24e8" / "…08.1245-89e405e2b".
fn short_pair(a: &str, b: &str, max: usize) -> (String, String) {
    if a.chars().count() <= max && b.chars().count() <= max {
        return (a.to_string(), b.to_string());
    }
    let (a, b) = strip_common(a, b);
    (elide_middle(&a, max), elide_middle(&b, max))
}

/// Drop the start two versions share, cutting after a separator so no number is split.
fn strip_common(a: &str, b: &str) -> (String, String) {
    let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let cut = a.chars().take(common).collect::<Vec<_>>().iter().rposition(|c| matches!(c, '.' | '-' | '+' | '_' | '~')).map(|i| i + 1).unwrap_or(0);
    let trim = |s: &str| -> String {
        if cut >= 4 { format!("…{}", s.chars().skip(cut).collect::<String>()) } else { s.to_string() }
    };
    (trim(a), trim(b))
}

/// The reason an update failed, in plain words. The full output stays in the log.
fn failure_reason(output: &str) -> &'static str {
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

fn elide_middle(s: &str, max: usize) -> String {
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

fn or_unknown(s: &str) -> &str {
    if s.is_empty() { "unknown" } else { s }
}

fn elide(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max - 1).collect();
        format!("{cut}…")
    }
}

/// Icon then text, whichever way the surrounding layout runs.
/// `name` is what screen readers hear, e.g. "Firefox updated".
fn status_label(ui: &mut Ui, icon: Icon, color: Color32, text: &str, name: &str) -> Response {
    let r = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let rtl = ui.layout().prefer_right_to_left();
        let label = |ui: &mut Ui| ui.label(RichText::new(text).font(font(13.5, MEDIUM)).color(color));
        if rtl {
            label(ui);
        }
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
        paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(14.0)), icon, color, 1.9);
        if !rtl {
            label(ui);
        }
    })
    .response;
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
    r
}

/// Grey placeholder rows while the first check runs, shaped like the real ones.
fn skeleton(ui: &mut Ui) {
    let p = pal(ui);
    let t = ui.input(|i| i.time) as f32;
    let pulse = 0.75 + 0.25 * (t * 2.5).sin();
    let bar = p.border.gamma_multiply(pulse);
    let w = ui.available_width();
    let painter = ui.painter().clone();
    let (head, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    painter.rect_filled(Rect::from_min_size(head.left_top() + vec2(0.0, 4.0), vec2(90.0, 12.0)), 6.0, bar);
    ui.add_space(4.0);
    for i in 0..4 {
        let (rect, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
        painter.rect(rect, 10.0, p.card, Stroke::new(1.0, p.border), StrokeKind::Inside);
        let badge = Rect::from_min_size(rect.left_top() + vec2(14.0, 13.0), Vec2::splat(38.0));
        painter.rect_filled(badge, 10.0, bar);
        let x = badge.right() + 12.0;
        let name_w = [150.0, 110.0, 180.0, 130.0][i];
        painter.rect_filled(Rect::from_min_size(pos2(x, rect.top() + 18.0), vec2(name_w, 12.0)), 6.0, bar);
        painter.rect_filled(Rect::from_min_size(pos2(x, rect.top() + 38.0), vec2(70.0, 9.0)), 5.0, bar);
        if rect.width() > 420.0 {
            painter.rect_filled(Rect::from_min_size(pos2(rect.right() - 14.0 - 120.0, rect.center().y - 13.0), vec2(120.0, 26.0)), 13.0, bar);
        }
        ui.add_space(6.0);
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// Big round icon with one line under it, for the all-clear state.
fn empty_state(ui: &mut Ui, icon: Icon, fill: Color32, fg: Color32, sub: &str) {
    let p = pal(ui);
    ui.add_space(36.0);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 32.0, fill);
        paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(28.0)), icon, fg, 3.0);
        ui.add_space(14.0);
        ui.label(RichText::new(sub).size(14.5).color(p.dim));
    });
    ui.add_space(28.0);
}

/// The check itself failed (say, a broken sources.toml). Returns true when "Edit tracked apps" is pressed.
fn error_banner(ui: &mut Ui, msg: &str) -> bool {
    let p = pal(ui);
    let mut edit = false;
    egui::Frame::new()
        .fill(p.err_soft)
        .stroke(Stroke::new(1.0, p.err.gamma_multiply(0.5)))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // No icon of its own: the header's red tile already says something is wrong.
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    // Plain words first, with the line number when the message has one.
                    let line = msg.split("line ").nth(1).map(|s| s.chars().take_while(char::is_ascii_digit).collect::<String>()).filter(|n| !n.is_empty());
                    let title = match line {
                        Some(n) => format!("Your tracked apps file has a mistake on line {n}"),
                        None => "Your tracked apps file has a mistake".to_string(),
                    };
                    ui.add(egui::Label::new(RichText::new(title).font(font(14.5, SEMIBOLD)).color(p.text)).wrap());
                    ui.label(RichText::new("Fix it, then press Check again.").size(12.5).color(p.dim));
                    ui.add_space(2.0);
                    // The exact message, for finding the mistake.
                    egui::Frame::new().fill(p.log_bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6.0).inner_margin(Margin::symmetric(8, 5)).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(msg).monospace().color(p.text)).wrap());
                    });
                    ui.add_space(4.0);
                    edit = button(ui, "Edit tracked apps", Some(Icon::External), Kind::Secondary, true).clicked();
                });
            });
        });
    edit
}

// ── Icons ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Icon {
    Refresh,
    Download,
    Plus,
    Terminal,
    External,
    Check,
    Cross,
    Alert,
    Clock,
    ChevronRight,
    ChevronDown,
    ChevronLeft,
    Spinner,
}

/// Simple line icons, drawn so they look the same everywhere and need no icon font.
fn paint_icon(ui: &Ui, rect: Rect, icon: Icon, color: Color32, width: f32) {
    let painter = ui.painter();
    let c = rect.center();
    let s = rect.width() / 2.0;
    let pt = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    let stroke = Stroke::new(width, color);
    let line = |pts: Vec<Pos2>| {
        painter.line(pts, stroke);
    };
    let arc = |from: f32, to: f32, r: f32| -> Vec<Pos2> {
        (0..=24).map(|i| from + (to - from) * i as f32 / 24.0).map(|a| pos2(c.x + r * s * a.cos(), c.y + r * s * a.sin())).collect()
    };
    match icon {
        Icon::Refresh => {
            let (a0, a1) = (0.35_f32, 0.35 + std::f32::consts::TAU * 0.8);
            line(arc(a0, a1, 0.78));
            let end = pos2(c.x + 0.78 * s * a1.cos(), c.y + 0.78 * s * a1.sin());
            let tangent = vec2(-a1.sin(), a1.cos());
            let normal = vec2(-tangent.y, tangent.x);
            let h = 0.42 * s;
            line(vec![end - tangent * h + normal * h * 0.9, end, end - tangent * h - normal * h * 0.9]);
        }
        Icon::Download => {
            line(vec![pt(0.0, -0.9), pt(0.0, 0.35)]);
            line(vec![pt(-0.5, -0.15), pt(0.0, 0.35), pt(0.5, -0.15)]);
            line(vec![pt(-0.85, 0.85), pt(0.85, 0.85)]);
        }
        Icon::Plus => {
            line(vec![pt(0.0, -0.8), pt(0.0, 0.8)]);
            line(vec![pt(-0.8, 0.0), pt(0.8, 0.0)]);
        }
        Icon::Terminal => {
            painter.rect_stroke(Rect::from_min_max(pt(-0.95, -0.8), pt(0.95, 0.8)), 2.0, stroke, StrokeKind::Middle);
            line(vec![pt(-0.55, -0.3), pt(-0.15, 0.0), pt(-0.55, 0.3)]);
            line(vec![pt(0.05, 0.35), pt(0.55, 0.35)]);
        }
        Icon::External => {
            line(vec![pt(0.05, -0.8), pt(-0.8, -0.8), pt(-0.8, 0.8), pt(0.8, 0.8), pt(0.8, -0.05)]);
            line(vec![pt(-0.1, 0.1), pt(0.85, -0.85)]);
            line(vec![pt(0.25, -0.85), pt(0.85, -0.85), pt(0.85, -0.25)]);
        }
        Icon::Check => line(vec![pt(-0.75, 0.05), pt(-0.22, 0.55), pt(0.75, -0.5)]),
        Icon::Cross => {
            line(vec![pt(-0.6, -0.6), pt(0.6, 0.6)]);
            line(vec![pt(0.6, -0.6), pt(-0.6, 0.6)]);
        }
        Icon::Alert => {
            line(vec![pt(0.0, -0.75), pt(0.0, 0.2)]);
            painter.circle_filled(pt(0.0, 0.68), width * 0.7, color);
        }
        Icon::Clock => {
            line(arc(0.0, std::f32::consts::TAU, 0.85));
            line(vec![pt(0.0, -0.5), pt(0.0, 0.0), pt(0.4, 0.25)]);
        }
        Icon::ChevronRight => line(vec![pt(-0.25, -0.6), pt(0.35, 0.0), pt(-0.25, 0.6)]),
        Icon::ChevronLeft => line(vec![pt(0.25, -0.6), pt(-0.35, 0.0), pt(0.25, 0.6)]),
        Icon::ChevronDown => line(vec![pt(-0.6, -0.25), pt(0.0, 0.35), pt(0.6, -0.25)]),
        Icon::Spinner => {
            let t = ui.input(|i| i.time) as f32;
            let start = t * 5.0;
            line(arc(start, start + std::f32::consts::TAU * 0.72, 0.8));
            ui.ctx().request_repaint();
        }
    }
}

// ── Running things ────────────────────────────────────────────────────────────

/// Point `upcheck ...` commands at this binary, which may not be on PATH when launched from a menu.
fn with_self(cmd: &str) -> String {
    match (cmd.strip_prefix("upcheck "), std::env::current_exe()) {
        (Some(rest), Ok(exe)) => format!("'{}' {rest}", exe.display()),
        _ => cmd.to_string(),
    }
}

fn run_shell(cmd: &str) -> (bool, String) {
    match Command::new("sh").arg("-c").arg(format!("{{ {cmd}\n}} 2>&1")).stdin(Stdio::null()).output() {
        Ok(out) => (out.status.success(), clean_output(&String::from_utf8_lossy(&out.stdout))),
        Err(e) => (false, e.to_string()),
    }
}

/// Drop blank lines and curl's progress-bar lines.
fn clean_output(text: &str) -> String {
    text.split(['\n', '\r'])
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#') && !l.trim_end().ends_with('%'))
        .collect::<Vec<_>>()
        .join("\n")
}

const CANCELLED: &str = "The password prompt was cancelled, so nothing was changed.";

/// Run several root commands under one `pkexec`, so the user types the password once.
/// Markers around each command split the output and exit status back out per command.
fn run_admin(cmds: &[String]) -> Vec<(bool, String)> {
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

fn split_admin(stdout: &str, stderr: &str, n: usize) -> Vec<(bool, String)> {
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

fn open_terminal(cmd: &str) -> Result<(), String> {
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

fn now() -> String {
    Command::new("date")
        .arg("+%H:%M")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Fake data for `UPCHECK_GUI_DEMO`, used to review the window's states. Runs nothing.
mod demo {
    use super::{Job, LogKind};
    use crate::model::{Row, Status};
    use std::collections::HashMap;

    pub fn rows() -> Vec<Row> {
        let mut rows = vec![
            Row::new("Bazzite system image", "system").versions("45.20261205", "45.20261207", false).fix("rpm-ostree upgrade"),
            Row::new("DemoMusic", "flatpak file").versions("0.17.3", "0.18.0", false).fix("upcheck get demomusic"),
            Row::new("Firefox", "flatpak user").versions("146.0", "146.0.1", false).fix("flatpak update --user -y org.mozilla.firefox"),
            Row::new("Broken Example", "appimage").versions("1.0.0", "1.1.0", false).fix("upcheck get broken-example"),
            Row::new("ARatherLongApplicationNameThatKeepsGoing", "app")
                .versions("2026.12.07.1821-8ccc24e8", "2026.12.08.1245-89e405e2b", true)
                .fix("upcheck get long-name"),
            Row::new("T3 Code (Beta)", "appimage, may self-update")
                .versions("0.1.14", "0.1.15", false)
                .fix("Open the app. If it doesn't, download: https://example.com/t3."),
            Row::new("DemoChat", "flatpak file").fix("upcheck get demochat"),
            Row::new("Mystery Tool", "appimage").note("Couldn't read the installed version from the file name."),
            Row::new("Hand-installed CLI", "app").note("Nothing to compare against yet."),
            Row::error("Some Repo App", "rpm", "repo.example.com: request timed out after 15 s"),
        ];
        rows[6].latest = Some("0.21.3".into());
        rows[6].status = Status::NotInstalled;
        rows[7].latest = Some("3.2.0".into());
        rows[8].installed = Some("1.4.2".into());
        rows[8].status = Status::NoSource;
        for (i, (n, k)) in [("Steam", "flatpak system"), ("Discord", "flatpak user"), ("OBS Studio", "flatpak system"), ("btop", "brew"), ("GIMP", "flatpak user"), ("Bottles", "flatpak user")]
            .iter()
            .enumerate()
        {
            let v = format!("{}.{}.0", i + 1, i * 3);
            rows.push(Row::new(*n, *k).versions(&v, &v, false));
        }
        if std::env::var("UPCHECK_GUI_DEMO").as_deref() == Ok("clean") {
            rows.retain(|r| r.status == Status::UpToDate);
        }
        // Real icons where this computer has an app by that name; letters for the made-up ones.
        for r in &mut rows {
            r.icon = crate::icons::by_name(&r.name).or_else(|| crate::icons::generic(&r.kind));
        }
        rows
    }

    /// `[[app]]` entries to go with the fake rows.
    pub fn tracked() -> Vec<super::Tracked> {
        let t = |name: &str, kind: &str| super::Tracked { name: name.into(), kind: kind.into(), flatpak: None, icon: None };
        vec![t("DemoMusic", "flatpak file"), t("DemoChat", "flatpak file"), t("Broken Example", "appimage"), t("Hand-installed CLI", "app")]
    }

    /// A fake background job: sleeps, then succeeds unless the name says "Broken".
    pub fn job(name: &str) -> (bool, String) {
        std::thread::sleep(std::time::Duration::from_secs(3));
        if name.contains("Broken") {
            (false, "Downloading broken-example-1.1.0.AppImage\ncurl: (22) The requested URL returned error: 404".into())
        } else {
            (true, format!("Installed the new version of {name}."))
        }
    }

    /// Show every job state at once, for screenshots.
    pub fn preset(jobs: &mut HashMap<String, Job>, log: &mut Vec<(LogKind, String, String)>, batch: &mut (usize, usize)) {
        jobs.insert("Bazzite system image".into(), Job::Launched);
        jobs.insert("DemoMusic".into(), Job::Running);
        jobs.insert("ARatherLongApplicationNameThatKeepsGoing".into(), Job::Queued);
        jobs.insert("Firefox".into(), Job::Done);
        *batch = (2, 4);
        log.push((LogKind::Done, "07:42".into(), "Firefox updated".into()));
        log.push((LogKind::Output, String::new(), "Installed the new version of Firefox.".into()));
        let log_at = log.len();
        jobs.insert("Broken Example".into(), Job::Failed { reason: super::failure_reason("curl: (22) The requested URL returned error: 404"), log_at });
        log.push((LogKind::Failed, "07:42".into(), "Broken Example failed to update".into()));
        log.push((LogKind::Output, String::new(), "Downloading broken-example-1.1.0.AppImage".into()));
        log.push((LogKind::Output, String::new(), "curl: (22) The requested URL returned error: 404".into()));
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
}
