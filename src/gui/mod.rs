//! The window version of Housekeeper: the same checks, with a button per app.
//!
//! Built on GPUI and gpui-component. This file holds the window's state and what it does;
//! `view.rs` draws the frame, sidebar and header, `board.rs` the Updates page, `table.rs` the
//! app table and the details panel, `pages.rs` Activity and Manage apps. `logic.rs` holds the
//! parts that don't need a window.

mod board;
mod demo;
mod logic;
mod motion;
mod pages;
mod table;
#[cfg(test)]
mod tests;
mod view;

use crate::config;
use crate::model::{Action, Row, Status};
use crate::remove::{Plan, Removal};
use gpui_kit::base::motion::{Transition, TransitionState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use logic::*;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The key context the window's shortcuts live in.
const CONTEXT: &str = "Housekeeper";

actions!(Housekeeper, [CheckAgain, Back, LineUp, LineDown, PageUp, PageDown, ScrollTop, ScrollBottom, ZoomIn, ZoomOut, ZoomReset, Quit]);

thread_local! {
    /// How large the window draws now.
    static ZOOM: std::cell::Cell<f32> = const { std::cell::Cell::new(1.) };
}

/// Pixels at the present zoom. This stands in for GPUI's own `px` all through the window.
fn px(v: f32) -> Pixels {
    gpui_kit::px(v * ZOOM.get())
}

// The Lucide icons the window uses beyond gpui-kit's default set.
gpui_kit::assets::icon_assets!(ExtraIcons, [ScrollText, Download, Clock, LayoutGrid, Gamepad2, Globe, Code, Play, FileText, Wrench, Cpu, Activity, SlidersHorizontal, Power, Eye, Hand]);

/// gpui-kit's default icons plus `ExtraIcons`.
struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match gpui_kit::assets::Assets.load(path) {
            Ok(Some(bytes)) => Ok(Some(bytes)),
            _ => ExtraIcons.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut all = gpui_kit::assets::Assets.list(path)?;
        all.extend(ExtraIcons.list(path)?);
        Ok(all)
    }
}

pub fn run() -> Result<(), String> {
    // `HOUSEKEEPER_GUI_SIZE=WxH` is a debug/screenshot override.
    let (w, h) = std::env::var("HOUSEKEEPER_GUI_SIZE")
        .ok()
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))))
        .unwrap_or((1240.0, 800.0));
    gpui_kit::application().with_assets(Icons).run(move |cx: &mut App| {
        gpui_kit::init(cx);
        bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // Closing the window ends the program.
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("Housekeeper".into()), ..Default::default() }),
            app_id: Some("housekeeper".into()),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(gpui_kit::px(w), gpui_kit::px(h)), cx))),
            window_min_size: Some(size(gpui_kit::px(440.), gpui_kit::px(440.))),
            window_decorations: Some(WindowDecorations::Server),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            apply_theme(window, cx);
            cx.new(|cx| Gui::new(window, cx))
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}

/// The window's keyboard shortcuts.
fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f5", CheckAgain, Some(CONTEXT)),
        KeyBinding::new("ctrl-r", CheckAgain, Some(CONTEXT)),
        KeyBinding::new("escape", Back, Some(CONTEXT)),
        KeyBinding::new("up", LineUp, Some(CONTEXT)),
        KeyBinding::new("down", LineDown, Some(CONTEXT)),
        KeyBinding::new("pageup", PageUp, Some(CONTEXT)),
        KeyBinding::new("pagedown", PageDown, Some(CONTEXT)),
        KeyBinding::new("home", ScrollTop, Some(CONTEXT)),
        KeyBinding::new("end", ScrollBottom, Some(CONTEXT)),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
    // With and without Shift, and on the number pad.
    cx.bind_keys(["ctrl-=", "ctrl-+", "ctrl-shift-=", "ctrl-shift-+", "ctrl-add"].map(|k| KeyBinding::new(k, ZoomIn, None)));
    cx.bind_keys(["ctrl--", "ctrl-subtract"].map(|k| KeyBinding::new(k, ZoomOut, None)));
    cx.bind_keys([KeyBinding::new("ctrl-0", ZoomReset, None)]);
}

/// What a demo check finds: fake rows (minus ignored ones), or a config error for `=error`.
fn demo_checked(mode: &str, ignore: &[String]) -> Result<Checked, String> {
    if mode == "error" {
        return Err("sources.toml line 12: expected `=` after key `github`".to_string());
    }
    let mut rows = if mode == "showcase" { demo::showcase() } else { demo::rows() };
    rows.retain(|r| !ignore.iter().any(|i| i.eq_ignore_ascii_case(&r.name)));
    Ok(Checked { rows, ignored_icons: ignored_icons(ignore, &[]), ignore: ignore.to_vec(), tracked: demo::tracked() })
}

/// Follow the desktop's light or dark preference (the colour-scheme portal setting, which Plasma
/// sets from its colour scheme). `HOUSEKEEPER_THEME=light|dark` overrides it for screenshots.
fn apply_theme(window: &mut Window, cx: &mut App) {
    let mode = match std::env::var("HOUSEKEEPER_THEME").as_deref() {
        Ok("light") => ThemeMode::Light,
        Ok("dark") => ThemeMode::Dark,
        _ => match window.appearance() {
            WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
            _ => ThemeMode::Dark,
        },
    };
    Theme::change(mode, Some(window), cx);
    // The built-in choice can land on a font with a single weight, which draws no bold.
    // Noto Sans is the KDE desktop's own font.
    static NOTO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *NOTO.get_or_init(|| cx.text_system().all_font_names().iter().any(|n| n == "Noto Sans")) {
        Theme::global_mut(cx).font_family = "Noto Sans".into();
    }
}

enum Msg {
    Checked(Result<Checked, String>),
    /// Rows from one part of check `seq` (Flatpak, Homebrew, one tracked app...), as soon as it's done.
    CheckBatch { seq: u64, rows: Vec<Row> },
    /// Fresh rows for a few tracked apps, checked again after their updates ran.
    Rechecked(Vec<Row>),
    /// A file chosen in the AppImage picker.
    Picked(String),
    JobStarted { name: String },
    /// The newest line a running update printed.
    JobLine { name: String, line: String },
    JobDone { name: String, ok: bool, output: String },
}

/// The "Add app" form: its choices, and a text field per value.
struct Form {
    place: Place,
    source: Source,
    name: Entity<InputState>,
    path: Entity<InputState>,
    flatpak: Entity<InputState>,
    rpm: Entity<InputState>,
    repo: Entity<InputState>,
    asset: Entity<InputState>,
    url: Entity<InputState>,
    pointer: Entity<InputState>,
    error: Option<String>,
}

impl Form {
    fn new(window: &mut Window, cx: &mut Context<Gui>) -> Form {
        let mut field = |hint: &str| {
            let hint = hint.to_string();
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            // Enter in any field adds the app.
            cx.subscribe_in(&state, window, |this: &mut Gui, _, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.submit_form(window, cx);
                }
            })
            .detach();
            state
        };
        Form {
            place: Place::AppImage,
            source: Source::Github,
            name: field("As it should appear in the list"),
            path: field("~/Applications/App.AppImage"),
            flatpak: field("com.example.App"),
            rpm: field("package-name (as `rpm -q` knows it)"),
            repo: field("owner/repo"),
            asset: field("Optional, e.g. x86_64.AppImage, so Update can install it"),
            url: field("https://example.com/latest.json"),
            pointer: field("/version"),
            error: None,
        }
    }

    /// The plain values, to build the `[[app]]` entry from.
    fn values(&self, cx: &App) -> AppForm {
        let v = |s: &Entity<InputState>| s.read(cx).value().to_string();
        AppForm {
            name: v(&self.name),
            place: self.place,
            path: v(&self.path),
            flatpak: v(&self.flatpak),
            rpm: v(&self.rpm),
            source: self.source,
            repo: v(&self.repo),
            asset: v(&self.asset),
            url: v(&self.url),
            pointer: v(&self.pointer),
        }
    }

    fn inputs(&self) -> [&Entity<InputState>; 8] {
        [&self.name, &self.path, &self.flatpak, &self.rpm, &self.repo, &self.asset, &self.url, &self.pointer]
    }
}

/// What `Manage apps` built its list from: a revision, plus lengths as a backstop for direct edits.
type EntriesKey = (u64, usize, usize, usize, usize);

enum JobUnit {
    One(Work),
    AdminBatch(Vec<Work>),
}

/// Per-domain background queue: independent lanes run in parallel, while jobs sharing a lane
/// (e.g. two Flatpak user updates or two password-prompted admin updates) queue behind each other.
#[derive(Clone, Default)]
struct JobQueue {
    lanes: Arc<Mutex<HashMap<String, VecDeque<JobUnit>>>>,
}

impl JobQueue {
    /// Take a job that hasn't started off its queue; false when it already has.
    fn cancel(&self, name: &str) -> bool {
        let mut map = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
        for q in map.values_mut() {
            if let Some(i) = q.iter().position(|u| matches!(u, JobUnit::One(w) if w.name == name)) {
                q.remove(i);
                return true;
            }
            for unit in q.iter_mut() {
                if let JobUnit::AdminBatch(works) = unit
                    && let Some(i) = works.iter().position(|w| w.name == name)
                {
                    works.remove(i);
                    return true;
                }
            }
        }
        false
    }

    fn enqueue(&self, lane: String, unit: JobUnit, tx: async_channel::Sender<Msg>, demo: bool) {
        let mut map = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(q) = map.get_mut(&lane) {
            q.push_back(unit);
            return;
        }
        let mut q = VecDeque::new();
        q.push_back(unit);
        map.insert(lane.clone(), q);
        drop(map);

        let lanes = self.lanes.clone();
        std::thread::spawn(move || loop {
            let next = {
                let mut map = lanes.lock().unwrap_or_else(|e| e.into_inner());
                match map.get_mut(&lane).and_then(VecDeque::pop_front) {
                    Some(unit) => Some(unit),
                    None => {
                        map.remove(&lane);
                        None
                    }
                }
            };
            let Some(unit) = next else { break };
            match unit {
                JobUnit::One(Work { name, cmd, .. }) => {
                    let _ = tx.send_blocking(Msg::JobStarted { name: name.clone() });
                    let mut said = String::new();
                    let live = |text: &str| {
                        if let Some(line) = live_line(text).filter(|l| *l != said) {
                            said.clone_from(&line);
                            let _ = tx.send_blocking(Msg::JobLine { name: name.clone(), line });
                        }
                    };
                    let (ok, output) = if demo { demo::job(&name) } else { {
                        // Left from an earlier try, it would stop this one at once.
                        let stop = stop_file(&name);
                        let _ = std::fs::remove_file(&stop);
                        let done = run_shell(&cmd, &stop, live);
                        let _ = std::fs::remove_file(&stop);
                        done
                    } };
                    let _ = tx.send_blocking(Msg::JobDone { name, ok, output });
                }
                // Every job in it was cancelled: don't ask for a password for nothing.
                JobUnit::AdminBatch(admin) if admin.is_empty() => {}
                JobUnit::AdminBatch(admin) => {
                    for t in &admin {
                        let _ = tx.send_blocking(Msg::JobStarted { name: t.name.clone() });
                    }
                    let cmds: Vec<String> = admin.iter().map(|t| t.cmd.clone()).collect();
                    let results = if demo { admin.iter().map(|t| demo::job(&t.name)).collect() } else {
                        let mut said = String::new();
                        run_admin(&cmds, |i, text| {
                            if let Some((t, line)) = admin.get(i).zip(live_line(text).filter(|l| *l != said)) {
                                said.clone_from(&line);
                                let _ = tx.send_blocking(Msg::JobLine { name: t.name.clone(), line });
                            }
                        })
                    };
                    for (t, (ok, output)) in admin.into_iter().zip(results) {
                        let _ = tx.send_blocking(Msg::JobDone { name: t.name, ok, output });
                    }
                }
            }
        });
    }
}

/// Something the window asks before it does it.
#[derive(Clone)]
enum Question {
    Restart,
    /// Uninstall this app?
    Remove(String, Plan),
}

pub struct Gui {
    focus: FocusHandle,
    tx: async_channel::Sender<Msg>,
    rows: Vec<Row>,
    error: Option<String>,
    checking: bool,
    /// A setting changed during a check: run again when it ends.
    recheck_queued: bool,
    containers: bool,
    jobs: HashMap<String, Job>,
    /// The newest line each running update printed.
    live: HashMap<String, String>,
    /// The last 30 days, kept on disk.
    log: Vec<LogLine>,
    /// The log entry asked for (an index into `log`); it stays in view while set.
    log_focus: Option<usize>,
    /// The log's length before an entry was added above what is being read, and frames left to measure it.
    log_keep: Option<(Pixels, u8)>,
    checked_at: Option<String>,
    /// `HOUSEKEEPER_GUI_DEMO=1` (or `=showcase`, `=states`, `=log`, `=checking`, `=error`, `=clean`): fake rows and jobs.
    /// Nothing is run or installed.
    demo: Option<String>,
    view: Page,
    /// From sources.toml at the last check.
    ignore: Vec<String>,
    tracked: Vec<Tracked>,
    /// Kind and icon of every app seen this session (by lowercase name), so an app keeps
    /// its icon in "Manage apps" after unticking it removes its row.
    seen: HashMap<String, (String, Option<PathBuf>)>,
    /// The last change made on "Manage apps": (failed, message).
    manage_note: Option<(bool, String)>,
    /// "Search apps": any text shows the table of matches, whatever the page.
    search: Entity<InputState>,
    /// The app whose details are open, and the table's keyboard row, by name.
    sel: Option<String>,
    cursor: Option<String>,
    /// Ticked rows of the table.
    picks: BTreeSet<String>,
    /// The table's order (and whether it runs backwards) and filters.
    sort: (Sort, bool),
    status_filter: Filter,
    source_filter: Option<&'static str>,
    /// Skipped versions, chosen categories and today's finished updates.
    saved: Saved,
    today: String,
    /// The question showing; its harmless button gets the keys.
    question: Option<Question>,
    last_question: Option<Question>,
    /// "Move its settings to the trash too" is ticked.
    remove_data: bool,
    later_focus: FocusHandle,
    /// Apps whose job is to uninstall them, not to update them.
    removing: HashSet<String>,
    /// A short message at the bottom of the window, and the timer that removes it.
    toast: Option<(String, Task<()>)>,
    /// The message and the question as last shown, how far in view they are, and the same for the details.
    last_toast: String,
    toast_in: TransitionState<f32>,
    question_in: TransitionState<f32>,
    details_in: TransitionState<f32>,
    /// The app in the details, kept while they close, and whether they take the page's place.
    last_sel: Option<String>,
    details_over: bool,
    /// When the page last changed, from which one, and how far the new one is in view.
    turn: Option<std::time::Instant>,
    turn_from: Page,
    turned: f32,
    /// Where the sidebar's lines were last drawn, by label.
    nav_bounds: std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<Pixels>>>>,
    glide: Option<motion::Glide>,
    places: std::rc::Rc<std::cell::RefCell<motion::Places>>,
    form: Option<Form>,
    /// kdialog or zenity is there to pick an AppImage file.
    picker: bool,
    /// sources.toml's modified time when last read or written, to notice edits made in an editor.
    config_mtime: Option<std::time::SystemTime>,
    /// An editor was opened on sources.toml: watch the file and check again when it's saved.
    watch: Option<Task<()>>,
    scroll: ScrollHandle,
    log_scroll: ScrollHandle,
    /// Where each row was last drawn (`row:` or `entry:` plus its name), to scroll it into view.
    row_bounds: std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// A row to scroll into view, and frames to wait until the layout it needs is drawn.
    reveal: Option<(String, u8)>,
    /// A row to keep at this height while details open or close, and frames to wait for the new layout.
    hold: Option<(String, Pixels, u8)>,
    /// A focus handle per row (same keys as `row_bounds`), so a focused control inside is noticed.
    row_focus: std::cell::RefCell<HashMap<String, FocusHandle>>,
    /// The row holding keyboard focus at the last frame.
    focused_row: Option<String>,
    /// Rows drawn in the current frame, so handles of rows that went away are dropped.
    drawn_rows: std::cell::RefCell<std::collections::HashSet<String>>,
    /// Counts checks, so rows streamed from an older one are dropped.
    check_gen: u64,
    /// Apps whose update finished in the current batch, to check only them again when they're all tracked.
    completed_in_batch: Vec<String>,
    /// Live per-domain job queue so new updates can start in parallel or queue while others run.
    queue: JobQueue,
    /// Rows taken off the list by unticking, by lowercase name: ticking the app again puts them back at once.
    stashed: HashMap<String, Vec<Row>>,
    /// Icons for ignored names with no row, kept to save with the list.
    ignored_icons: Vec<(String, PathBuf)>,
    /// Bumped whenever rows, ignore, tracked or seen change, so `Manage apps` rebuilds its list only then.
    rev: u64,
    entries_cache: std::cell::RefCell<Option<(EntriesKey, std::rc::Rc<Vec<Entry>>)>>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Gui {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Gui {
        let demo = std::env::var("HOUSEKEEPER_GUI_DEMO").ok().filter(|v| !v.is_empty() && v != "0");
        let view = std::env::var("HOUSEKEEPER_GUI_VIEW").ok();
        Self::build(demo, view.as_deref(), window, cx)
    }

    /// The window in demo mode `demo` (if any), opened on debug view `view` (if any).
    fn build(demo: Option<String>, view: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Gui {
        let (tx, rx) = async_channel::unbounded::<Msg>();
        // Work runs on plain threads (a check or an update can block for minutes); their
        // messages arrive here, on the window's thread.
        let receiver = cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                if this.update(cx, |gui, cx| gui.receive(msg, cx)).is_err() {
                    break;
                }
            }
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search apps"));
        let subscriptions = vec![
            cx.observe_window_appearance(window, |_, window, cx| apply_theme(window, cx)),
            cx.subscribe(&search, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.reset_table();
                    this.scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                }
            }),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut gui = Gui {
            focus,
            tx,
            rows: vec![],
            error: None,
            checking: false,
            recheck_queued: false,
            containers: false,
            jobs: HashMap::new(),
            live: HashMap::new(),
            log: vec![],
            log_focus: None,
            log_keep: None,
            checked_at: None,
            demo,
            view: Page::Updates,
            ignore: vec![],
            tracked: vec![],
            seen: HashMap::new(),
            manage_note: None,
            search,
            sel: None,
            cursor: None,
            picks: BTreeSet::new(),
            sort: (Sort::Name, false),
            status_filter: Filter::All,
            source_filter: None,
            saved: Saved::default(),
            today: today(),
            question: None,
            last_question: None,
            remove_data: false,
            later_focus: cx.focus_handle(),
            removing: HashSet::new(),
            toast: None,
            last_toast: String::new(),
            toast_in: Default::default(),
            question_in: Default::default(),
            details_in: Default::default(),
            last_sel: None,
            details_over: false,
            turn: None,
            turn_from: Page::Updates,
            turned: 1.,
            nav_bounds: Default::default(),
            glide: None,
            places: Default::default(),
            form: None,
            picker: crate::util::have("kdialog") || crate::util::have("zenity"),
            config_mtime: None,
            watch: None,
            scroll: ScrollHandle::new(),
            log_scroll: ScrollHandle::new(),
            row_bounds: Default::default(),
            reveal: None,
            hold: None,
            row_focus: Default::default(),
            focused_row: None,
            drawn_rows: Default::default(),
            check_gen: 0,
            completed_in_batch: vec![],
            queue: JobQueue::default(),
            stashed: HashMap::new(),
            ignored_icons: vec![],
            rev: 0,
            entries_cache: Default::default(),
            _tasks: vec![receiver],
            _subscriptions: subscriptions,
        };
        // Debug/screenshot: open on "Manage apps" (`manage`), with the form filled in (`add`) or showing an error (`add-error`).
        match view {
            Some("manage") => gui.view = Page::Manage,
            Some("all") => gui.view = Page::All,
            Some("activity") => gui.view = Page::Activity,
            Some("details") => {
                gui.view = Page::All;
                gui.sel = Some("DemoMusic".into());
                gui.cursor = gui.sel.clone();
            }
            // The keyboard's row, ticked rows, and a held back app's details.
            Some("cursor") => gui.cursor = Some("Firefox".into()),
            Some("ticked") => {
                gui.view = Page::All;
                gui.picks = ["Firefox", "DemoMusic"].map(String::from).into();
                gui.cursor = Some("DemoMusic".into());
            }
            Some("held") => {
                gui.sel = Some("UEFI dbx".into());
                gui.cursor = gui.sel.clone();
            }
            Some(v) if v.starts_with("details:") => {
                gui.view = Page::All;
                gui.sel = Some(v[8..].to_string());
                gui.cursor = gui.sel.clone();
            }
            Some("category") => gui.view = Page::Category(2),
            Some("restart") => gui.ask_restart(window, cx),
            Some(v) if v.starts_with("uninstall:") => {
                gui.select(&v[10..], cx);
                // The rows come with the first check; the question is for a picture of it now.
                if let Some(removal) = demo_checked(gui.demo.as_deref().unwrap_or_default(), &[]).ok().and_then(|c| c.rows.into_iter().find(|r| r.name == v[10..])).and_then(|r| r.remove) {
                    let mut plan = removal.plan();
                    plan.data = matches!(removal, Removal::Flatpak { .. }).then(PathBuf::new);
                    gui.ask(Question::Remove(v[10..].to_string(), plan), window, cx);
                }
            }
            Some(v @ ("add" | "add-error")) => {
                gui.view = Page::Manage;
                let f = Form::new(window, cx);
                let set = |s: &Entity<InputState>, text: &str, window: &mut Window, cx: &mut Context<Self>| {
                    let text = text.to_string();
                    s.update(cx, |s, cx| s.set_value(text, window, cx));
                };
                set(&f.name, "Obsidian", window, cx);
                set(&f.path, "~/Applications/Obsidian.AppImage", window, cx);
                set(&f.repo, if v == "add-error" { "https://gitlab.com/obsidian/releases" } else { "obsidianmd/obsidian-releases" }, window, cx);
                set(&f.asset, "AppImage", window, cx);
                gui.form = Some(f);
                if v == "add-error" {
                    let values = gui.form.as_ref().map(|f| f.values(cx)).unwrap_or_default();
                    let err = values.app().and_then(|a| config::add_app(config::DEFAULT_CONFIG, &a).map_err(|e| form_error(&e, &a.name))).err();
                    if let Some(f) = gui.form.as_mut() {
                        f.error = err;
                    }
                }
            }
            _ => {}
        }
        if gui.demo.is_some() {
            gui.ignore = vec!["Bottles".into()];
        } else {
            gui.saved = load_saved();
            gui.log = load_log(&log_path());
        }
        if gui.demo.is_none() && let Some(c) = load_gui_cache() {
            // The list from last time, drawn in the first frame while the check runs.
            // (Demos never read or write it, so they always look the same.)
            gui.learn(&c.rows, &c.tracked, c.ignored_icons.clone());
            gui.rows = c.rows;
            gui.ignore = c.ignore;
            gui.tracked = c.tracked;
            gui.ignored_icons = c.ignored_icons;
            gui.checked_at = c.checked_at;
        }
        gui.start_check(cx);
        gui
    }

    /// Remember each app's kind and icon, so "Manage apps" keeps them once its row is gone.
    fn learn(&mut self, rows: &[Row], tracked: &[Tracked], ignored_icons: Vec<(String, PathBuf)>) {
        for r in rows.iter().filter(|r| r.kind != "housekeeper") {
            self.seen.insert(r.name.to_lowercase(), (r.kind.clone(), r.icon.clone()));
        }
        for t in tracked.iter().filter(|t| t.icon.is_some()) {
            self.seen.entry(t.name.to_lowercase()).or_insert((t.kind.clone(), None)).1 = t.icon.clone();
        }
        for (name, icon) in ignored_icons {
            self.seen.entry(name).or_insert((String::new(), None)).1.get_or_insert(icon);
        }
        self.rev += 1;
    }

    /// Save the list for the next start, off the window's thread. Never in a demo.
    fn save_cache(&self) {
        if self.demo.is_some() || self.checked_at.is_none() {
            return;
        }
        let cache = GuiCache {
            rows: self.rows.clone(),
            ignore: self.ignore.clone(),
            tracked: self.tracked.clone(),
            ignored_icons: self.ignored_icons.clone(),
            checked_at: self.checked_at.clone(),
        };
        std::thread::spawn(move || save_gui_cache(&cache));
    }

    /// Is `name` on the window's ignore list?
    fn ignored(&self, name: &str) -> bool {
        self.ignore.iter().any(|i| i.trim().eq_ignore_ascii_case(name.trim()))
    }

    /// Keep running jobs, and failures or terminal hand-offs for apps that still need it.
    fn settle_jobs(&mut self) {
        let rows = &self.rows;
        self.jobs.retain(|name, j| match j {
            Job::Queued | Job::Running => true,
            Job::Failed { .. } | Job::Launched => rows.iter().any(|r| &r.name == name && matches!(r.status, Status::Update | Status::NotInstalled)),
            Job::Done => false,
        });
    }

    fn send(&self) -> async_channel::Sender<Msg> {
        self.tx.clone()
    }

    fn start_check(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            self.recheck_queued = true;
            return;
        }
        self.checking = true;
        cx.notify();
        if self.demo.is_none() {
            self.config_mtime = config_mtime();
        }
        self.check_gen += 1;
        let (tx, boxes, demo, seq) = (self.send(), self.containers, self.demo.clone(), self.check_gen);
        let demo_ignore = self.ignore.clone();
        std::thread::spawn(move || {
            let result = if let Some(mode) = demo {
                // `=checking` holds the checking state long enough to look at it. Tests hand the
                // window their own results: a late reply from this thread would fail them.
                std::thread::sleep(Duration::from_secs(if mode == "checking" || cfg!(test) { 600 } else { 2 }));
                demo_checked(&mode, &demo_ignore)
            } else {
                config::load().map(|cfg| {
                    // Each part's rows show as soon as that part is done.
                    let stream = tx.clone();
                    let mut rows = crate::collect_streaming(&cfg, boxes, move |mut rows| {
                        crate::category::fill(&mut rows);
                        let _ = stream.send_blocking(Msg::CheckBatch { seq, rows });
                    });
                    crate::category::fill(&mut rows);
                    snapshot(&cfg, rows)
                })
            };
            let _ = tx.send_blocking(Msg::Checked(result));
        });
    }

    /// Check one app again, after its last check failed. One Housekeeper found by itself has no check
    /// of its own, so that runs them all.
    fn check_one(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.checking || self.busy() {
            return;
        }
        if self.demo.is_none() && self.tracked.iter().any(|t| t.name.eq_ignore_ascii_case(name)) {
            self.start_recheck(vec![name.to_string()], cx);
        } else {
            self.check_again(cx);
        }
    }

    /// Check only these tracked apps again (right after their updates ran): a moment, not a full check.
    fn start_recheck(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        if self.checking {
            self.recheck_queued = true;
            return;
        }
        self.checking = true;
        // Rows still streaming from an older check no longer belong.
        self.check_gen += 1;
        cx.notify();
        self.config_mtime = config_mtime();
        let tx = self.send();
        std::thread::spawn(move || {
            let msg = match config::load() {
                Ok(cfg) => {
                    let mut rows = crate::recheck_tracked_apps(&cfg, &names);
                    crate::category::fill(&mut rows);
                    Msg::Rechecked(rows)
                }
                Err(e) => Msg::Checked(Err(e)),
            };
            let _ = tx.send_blocking(msg);
        });
    }

    /// "Check again" from the user: also forget finished, failed and terminal states.
    fn check_again(&mut self, cx: &mut Context<Self>) {
        self.jobs.retain(|_, j| j.active());
        self.start_check(cx);
    }

    /// Run or queue background actions, then check again when all active updates finish.
    /// Independent domains (see `job_domain`) run in parallel; jobs sharing a domain queue behind
    /// each other. Admin items run together behind one password prompt in the `"admin"` lane.
    fn start_jobs(&mut self, items: Vec<Work>, window: &mut Window, cx: &mut Context<Self>) {
        let items: Vec<Work> = items
            .into_iter()
            .filter(|t| !self.jobs.get(&t.name).is_some_and(Job::active))
            .collect();
        if items.is_empty() {
            return;
        }
        // The button that started this goes away; keep the keys working.
        window.focus(&self.focus, cx);
        if !self.busy() {
            self.completed_in_batch.clear();
        }
        for t in &items {
            self.jobs.insert(t.name.clone(), Job::Queued);
        }
        cx.notify();
        let (tx, demo) = (self.send(), self.demo.is_some());
        let (admin, user): (Vec<Work>, Vec<Work>) = items.into_iter().partition(|t| t.admin);
        if !admin.is_empty() {
            self.queue.enqueue("admin".into(), JobUnit::AdminBatch(admin), tx.clone(), demo);
        }
        for w in user {
            let lane = job_domain(&w.cmd);
            self.queue.enqueue(lane, JobUnit::One(w), tx.clone(), demo);
        }
    }

    fn receive(&mut self, msg: Msg, cx: &mut Context<Self>) {
        let mut recheck = false;
        match msg {
            Msg::Picked(path) => {
                if let Some(f) = self.form.as_mut() {
                    f.place = Place::AppImage;
                    let (state, text) = (f.path.clone(), tilde(&path));
                    // Setting a field's text needs the window.
                    if let Some(window) = cx.windows().first().copied() {
                        let _ = window.update(cx, |_, window, cx| state.update(cx, |s, cx| s.set_value(text, window, cx)));
                    }
                }
            }
            Msg::CheckBatch { seq, rows } if seq == self.check_gen && self.checking => {
                // An app unticked during the check stays off the list.
                let rows: Vec<Row> = rows.into_iter().filter(|r| !self.ignored(&r.name)).collect();
                if self.checked_at.is_none() {
                    // First check: each part's apps appear as soon as it's done.
                    self.learn(&rows, &[], vec![]);
                    self.rows.extend(rows);
                    sort_rows(&mut self.rows);
                } else {
                    // The list from before stays in place; its rows just freshen up.
                    for r in rows {
                        if let Some(slot) = self.rows.iter_mut().find(|x| x.name == r.name && x.kind == r.kind) {
                            *slot = r;
                        }
                    }
                    self.rev += 1;
                }
            }
            Msg::CheckBatch { .. } => {}
            Msg::Rechecked(rows) => {
                self.checking = false;
                self.learn(&rows, &[], vec![]);
                let rows: Vec<Row> = rows.into_iter().filter(|r| !self.ignored(&r.name)).collect();
                for r in rows {
                    match self.rows.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&r.name)) {
                        Some(slot) => *slot = r,
                        None => self.rows.push(r),
                    }
                }
                sort_rows(&mut self.rows);
                self.settle_jobs();
                self.checked_at = Some(now());
                self.save_cache();
                if std::mem::take(&mut self.recheck_queued) {
                    recheck = true;
                }
            }
            Msg::Checked(result) => {
                self.checking = false;
                match result {
                    Ok(Checked { mut rows, ignore, tracked, ignored_icons }) => {
                        self.learn(&rows, &tracked, ignored_icons.clone());
                        self.ignored_icons = ignored_icons;
                        // A change made during this check is checked again next; keep showing it until then.
                        if !self.recheck_queued {
                            self.ignore = ignore;
                        } else {
                            rows.retain(|r| !self.ignored(&r.name));
                        }
                        self.tracked = tracked;
                        self.rows = rows;
                        self.settle_jobs();
                        self.error = None;
                        self.checked_at = Some(now());
                        self.save_cache();
                        if matches!(self.demo.as_deref(), Some("states" | "log")) && self.log.is_empty() {
                            demo::preset(&mut self.jobs, &mut self.log);
                            self.live.insert("DemoMusic".into(), "Downloading 12.6 of 20.1 MB, 62%".into());
                            // `=log` shows the window as "Show log" on the failed row leaves it.
                            if self.demo.as_deref() == Some("log") {
                                let failed = self.jobs.iter().find_map(|(n, j)| match j {
                                    Job::Failed { log_at, .. } => Some((n.clone(), *log_at)),
                                    _ => None,
                                });
                                if let Some((_, at)) = failed {
                                    self.view = Page::Activity;
                                    self.show_log(Some(at));
                                }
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
            Msg::JobLine { name, line } => {
                self.live.insert(name, line);
            }
            // Stopped on request: the row is as it was.
            Msg::JobDone { name, ok: false, output } if output.ends_with(crate::util::STOPPED) => {
                self.live.remove(&name);
                self.jobs.remove(&name);
                self.say(format!("{name} stopped. Nothing was changed."), cx);
                if !self.busy() && !self.completed_in_batch.is_empty() {
                    self.completed_in_batch.clear();
                    recheck = true;
                }
            }
            Msg::JobDone { name, ok, output } => {
                self.completed_in_batch.push(name.clone());
                self.live.remove(&name);
                let removed = self.removing.remove(&name);
                let install = self.rows.iter().any(|r| r.name == name && r.status == Status::NotInstalled);
                let word = match (ok, install) {
                    (true, true) => "installed",
                    (true, false) => "updated",
                    (false, true) => "failed to install",
                    (false, false) => "failed to update",
                };
                let kind = if ok { LogKind::Done } else { LogKind::Failed };
                let log_at = self.log.len();
                // Which version it was before is what matters when an app breaks later.
                let row = self.rows.iter().find(|r| r.name == name && !is_count(r));
                let versions = match row.map(|r| (r.installed.as_deref(), r.latest.as_deref())) {
                    Some((Some(a), Some(b))) if !install => format!(" from {a} to {b}"),
                    Some((None, Some(b))) if !install => format!(" to {b}"),
                    _ => String::new(),
                };
                let line = match (removed, ok, row.and_then(|r| r.installed.as_deref())) {
                    (true, true, Some(v)) => format!("{name} {v} uninstalled"),
                    (true, true, None) => format!("{name} uninstalled"),
                    (true, false, _) => format!("{name} failed to uninstall"),
                    _ => format!("{name} {word}{versions}"),
                };
                self.log.push((kind, stamp(), line));
                // What a success printed only says it again.
                if !ok {
                    self.log.extend(output.lines().map(|l| (LogKind::Output, String::new(), l.to_string())));
                }
                if self.demo.is_none() {
                    save_log(&log_path(), &self.log);
                }
                // The newest entry is on top. Someone reading further down keeps their place.
                if self.view == Page::Activity && (self.log_focus.is_some() || self.log_scroll.offset().y < px(0.)) {
                    self.log_keep = Some((self.log_scroll.max_offset().y, 3));
                }
                if ok && !removed {
                    self.today = today();
                    let (day, done) = (self.today.clone(), (name.clone(), self.today.clone()));
                    self.saved.done.retain(|d| d.1 == day && d.0 != name);
                    self.saved.done.push(done);
                    self.store_saved();
                }
                let job = if ok { Job::Done } else { Job::Failed { reason: failure_reason(&output), log_at } };
                if removed {
                    self.jobs.remove(&name);
                    self.gone(&name, ok, cx);
                } else {
                    self.jobs.insert(name, job);
                }
                if !self.busy() {
                    let names = std::mem::take(&mut self.completed_in_batch);
                    let tracked = |n: &String| self.tracked.iter().any(|t| t.name.eq_ignore_ascii_case(n));
                    // Only tracked apps ran: check just those again, not every app.
                    if self.demo.is_none() && !names.is_empty() && names.iter().all(tracked) {
                        self.start_recheck(names, cx);
                    } else {
                        recheck = true;
                    }
                }
            }
        }
        if recheck {
            self.start_check(cx);
        }
        cx.notify();
    }

    /// An uninstall ended: say so, and take the app off the list until the check that follows.
    fn gone(&mut self, name: &str, ok: bool, cx: &mut Context<Self>) {
        if !ok {
            return self.say(format!("{name} couldn't be uninstalled. Activity shows why."), cx);
        }
        let how = self.rows.iter().find(|r| r.name == name).and_then(|r| r.remove.clone());
        match how {
            // The check turns this row into "Restart to finish".
            Some(Removal::Rpm { .. }) => return self.say(format!("{name} is gone after a restart"), cx),
            Some(Removal::AppImage { .. }) => self.say(format!("{name} is uninstalled. It is in the trash."), cx),
            _ => self.say(format!("{name} is uninstalled"), cx),
        }
        self.picks.remove(name);
        self.rows.retain(|r| r.name != name);
        self.rev += 1;
    }

    /// The updates running right now, in list order.
    fn running(&self) -> Vec<&Row> {
        self.rows.iter().filter(|r| self.jobs.get(&r.name) == Some(&Job::Running)).collect()
    }

    fn busy(&self) -> bool {
        self.jobs.values().any(Job::active)
    }

    /// "Show log" on a failed row: open Activity at its entry.
    fn show_row_log(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Activity, window, cx);
        self.show_log(Some(at));
    }

    /// The focus handle of a row (`row:` or `entry:` plus the app's name, or `form:` plus a
    /// part of the Add app form).
    fn row_handle(&self, key: &str, cx: &mut App) -> FocusHandle {
        self.drawn_rows.borrow_mut().insert(key.to_string());
        self.row_focus.borrow_mut().entry(key.to_string()).or_insert_with(|| cx.focus_handle()).clone()
    }

    /// When Tab moves focus into a row, scroll that row into view, so Space never acts on
    /// something off screen. A mouse press never scrolls: the row would move under the
    /// pointer and the click would land elsewhere. Called while drawing.
    fn follow_focus(&mut self, window: &mut Window, cx: &mut App) {
        // Forget rows the last frame did not draw (another page, a filtered or removed app).
        let drawn = self.drawn_rows.take();
        self.row_focus.borrow_mut().retain(|k, _| drawn.contains(k));
        self.row_bounds.borrow_mut().retain(|k, _| drawn.contains(k));
        let rows = self.row_focus.borrow();
        // A press on a row's empty space focuses the row itself, which holds no shortcuts.
        let row_itself = rows.values().any(|h| h.is_focused(window));
        let now = rows.iter().find(|(_, h)| h.contains_focused(window, cx)).map(|(k, _)| k.clone());
        drop(rows);
        if row_itself || window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
            self.focused_row = None;
            return;
        }
        if now != self.focused_row {
            if let Some(key) = &now
                && self.reveal.is_none()
                && window.last_input_was_keyboard()
            {
                // The row's place is known from the frame just drawn.
                self.reveal = Some((key.clone(), 0));
            }
            self.focused_row = now;
        }
    }

    /// Scroll the list so a row is fully visible, once the layout it needs is drawn.
    /// Called while drawing; asks for another frame until the row's place is known.
    fn reveal_row(&mut self, window: &mut Window, cx: &App) {
        let Some((name, frames)) = self.reveal.take() else { return };
        if frames > 0 {
            self.reveal = Some((name, frames - 1));
            window.request_animation_frame();
            return;
        }
        let Some(row) = self.row_bounds.borrow().get(&name).copied() else { return };
        let view = self.scroll.bounds();
        let mut y = self.scroll.offset().y;
        if row.bottom() > view.bottom() {
            y -= row.bottom() - view.bottom();
        }
        // The top wins when the row is taller than the list.
        let top = row.top() + (y - self.scroll.offset().y);
        if top < view.top() {
            y += view.top() - top;
        }
        let y = y.clamp(-self.scroll.max_offset().y, px(0.));
        if y != self.scroll.offset().y {
            let list = self.scroll.clone();
            self.glide_to(&list, y, cx);
            window.request_animation_frame();
        }
    }

    /// Details opening or closing lays the page out again: remember where `name` is now.
    fn hold_place(&mut self, name: &str) {
        let key = format!("row:{name}");
        let top = self.row_bounds.borrow().get(&key).map(|b| b.top());
        self.hold = top.map(|t| (key, t, 1));
    }

    /// Scroll so the held row is back under the pointer, as far as the page can scroll.
    /// Called while drawing. While the details slide (`moving`) every frame lays the page out again.
    fn hold_row(&mut self, moving: bool, window: &mut Window) {
        let Some((key, top, frames)) = self.hold.take() else { return };
        if frames > 0 {
            self.hold = Some((key, top, frames - 1));
            window.request_animation_frame();
            return;
        }
        let Some(row) = self.row_bounds.borrow().get(&key).copied() else { return };
        if moving {
            self.hold = Some((key, top, 1));
        }
        let was = self.scroll.offset().y;
        let y = (was + top - row.top()).clamp(-self.scroll.max_offset().y, px(0.));
        if (y - was).abs() >= px(1.) {
            self.scroll.set_offset(point(px(0.), y));
            window.request_animation_frame();
        }
    }

    fn close_details(&mut self) {
        if let Some(name) = self.sel.take() {
            self.hold_place(&name);
        }
    }

    /// Put the activity log at the entry starting at `at` when given, else at the newest, on top.
    fn show_log(&mut self, at: Option<usize>) {
        self.log_focus = at;
        match at {
            // Each entry (heading plus its output) is one child of the log's list.
            Some(i) => self.log_scroll.scroll_to_top_of_item(self.log[i + 1..].iter().filter(|(k, _, _)| *k != LogKind::Output).count() + self.running().len().min(1)),
            None => self.log_scroll.set_offset(point(px(0.), px(0.))),
        }
    }

    /// Once a new entry on top has been measured, move down by its height.
    fn keep_log_place(&mut self, window: &mut Window) {
        let Some((before, frames)) = self.log_keep.take() else { return };
        let grown = self.log_scroll.max_offset().y - before;
        if grown != px(0.) {
            let y = self.log_scroll.offset().y - grown;
            self.log_scroll.set_offset(point(px(0.), y.min(px(0.))));
        } else if frames > 0 {
            self.log_keep = Some((before, frames - 1));
            window.request_animation_frame();
        }
    }

    // ── What the pages show ───────────────────────────────────────────────────

    fn done_today(&self, name: &str) -> bool {
        self.saved.done.iter().any(|(n, day)| n == name && *day == self.today)
    }

    fn stage(&self, r: &Row) -> Stage {
        // One being uninstalled stays where it is on the page.
        let job = self.jobs.get(&r.name).filter(|_| !self.removing.contains(&r.name));
        stage_of(r, &r.action(), job, self.saved.skipped.get(&r.name).map(String::as_str), self.done_today(&r.name))
    }

    /// Position in `category::ALL`: the user's choice, else the one worked out for the app.
    fn category(&self, r: &Row) -> usize {
        let named = |c: &String| crate::category::index(c);
        self.saved.categories.get(&r.name).and_then(named).or_else(|| r.category.as_ref().and_then(named)).unwrap_or(5)
    }

    /// The search text, trimmed and in lowercase.
    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    /// All apps, a category and search results share the table.
    fn is_table(&self, cx: &App) -> bool {
        // On "Manage apps" the search narrows that page's own list.
        matches!(self.view, Page::All | Page::Category(_)) || (self.view != Page::Manage && !self.query(cx).is_empty())
    }

    /// The table's rows before its status buttons are applied, with each row's stage.
    fn pool(&self, cx: &App) -> Vec<(&Row, Stage)> {
        let q = self.query(cx);
        self.rows
            .iter()
            .filter(|r| match self.view {
                // A search looks through every app.
                _ if !q.is_empty() => {
                    r.name.to_lowercase().contains(&q)
                        || crate::category::ALL[self.category(r)].to_lowercase().contains(&q)
                        || source_label(&r.kind).to_lowercase().contains(&q)
                }
                Page::Category(c) => self.category(r) == c,
                _ => true,
            })
            .filter(|r| self.source_filter.is_none_or(|s| source_label(&r.kind) == s))
            .map(|r| (r, self.stage(r)))
            .collect()
    }

    /// The rows on screen, with their stage, in no particular order.
    fn shown(&self, cx: &App) -> Vec<(&Row, Stage)> {
        if self.is_table(cx) {
            self.pool(cx).into_iter().filter(|(_, s)| self.status_filter.fits(*s)).collect()
        } else {
            self.rows.iter().map(|r| (r, self.stage(r))).collect()
        }
    }

    /// The table's groups, each sorted: title, a hint, rows. Empty ones are left out.
    fn groups(&self, cx: &App) -> Vec<(&'static str, &'static str, Vec<(&Row, Stage)>)> {
        let mut rows = self.shown(cx);
        let (by, back) = self.sort;
        rows.sort_by_cached_key(|(r, s)| {
            let key = match by {
                Sort::Name => String::new(),
                Sort::Category => crate::category::ALL[self.category(r)].to_lowercase(),
                Sort::Source => source_label(&r.kind).to_lowercase(),
                Sort::Installed => r.installed.clone().unwrap_or_default().to_lowercase(),
                Sort::Next => next_step(*s).to_string(),
            };
            (key, r.name.to_lowercase())
        });
        if back {
            rows.reverse();
        }
        let part = |fits: &dyn Fn(Stage) -> bool| -> Vec<(&Row, Stage)> { rows.iter().filter(|(_, s)| fits(*s)).copied().collect() };
        // A running or just finished update keeps its place, so no button moves under the pointer.
        let updates = rows.iter().filter(|(r, s)| self.in_updates(r, *s)).copied().collect();
        let done = rows.iter().filter(|(r, s)| *s == Stage::Done && !self.in_updates(r, *s)).copied().collect();
        let mut out = vec![
            ("Updates", "", updates),
            ("Restart to finish", "", part(&|s| s == Stage::Restart)),
            ("Held back", "Update all skips these", part(&Stage::held)),
            ("Not checked", "", [part(&|s| s == Stage::Broken), part(&|s| s == Stage::Manual)].concat()),
            ("Updated today", "", done),
            ("Skipped", "Until the next version", part(&|s| s == Stage::Skipped)),
            ("Up to date", "", part(&|s| s == Stage::UpToDate)),
            ("Not installed", "", part(&|s| s == Stage::Missing)),
        ];
        out.retain(|(_, _, l)| !l.is_empty());
        out
    }

    /// Listed under "Updates": to install, installing, or installed and waiting for the check
    /// that confirms it once every update has ended.
    fn in_updates(&self, r: &Row, s: Stage) -> bool {
        s.pending() || (s == Stage::Done && r.status != Status::UpToDate)
    }

    /// Start every ready update on screen.
    fn update_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.is_table(cx) || self.view == Page::Updates;
        let work = self.background(&self.shown(cx));
        // A broken config makes every `housekeeper get` fail.
        if page && !work.is_empty() && !self.checking && self.error.is_none() {
            self.start_jobs(work, window, cx);
        }
    }

    /// What "Update all" runs: every ready update on screen that runs here and hasn't been tried.
    fn background(&self, shown: &[(&Row, Stage)]) -> Vec<Work> {
        shown.iter().filter(|(r, s)| *s == Stage::Ready && !self.jobs.contains_key(&r.name)).filter_map(|(r, _)| task_for(r)).collect()
    }

    /// The ticked rows that have an update to run here.
    fn picked_work(&self) -> Vec<Work> {
        self.rows.iter().filter(|r| self.picks.contains(&r.name) && self.stage(r) == Stage::Ready).filter_map(task_for).collect()
    }

    // ── Choices ───────────────────────────────────────────────────────────────

    fn reset_table(&mut self) {
        self.sel = None;
        self.cursor = None;
        self.picks.clear();
        self.status_filter = Filter::All;
        self.source_filter = None;
    }

    fn store_saved(&mut self) {
        if self.demo.is_none()
            && let Err(e) = save_saved(&self.saved)
        {
            self.log.push((LogKind::Failed, stamp(), "Couldn't save your choices".into()));
            self.log.push((LogKind::Output, String::new(), e));
        }
    }

    fn select(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.sel.is_none() {
            self.hold_place(name);
        }
        self.sel = Some(name.to_string());
        self.cursor = Some(name.to_string());
        cx.notify();
    }

    /// Can this row be ticked? Only what "Update" can install has a box.
    fn can_pick(&self, r: &Row) -> bool {
        self.stage(r) == Stage::Ready
    }

    fn toggle_pick(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.picks.remove(name) && self.rows.iter().any(|r| r.name == name && self.can_pick(r)) {
            self.picks.insert(name.to_string());
        }
        cx.notify();
    }

    fn set_category(&mut self, name: &str, category: usize, cx: &mut Context<Self>) {
        self.saved.categories.insert(name.to_string(), crate::category::ALL[category].to_string());
        self.store_saved();
        cx.notify();
    }

    /// Skip the version on offer (the app shows up again with the next one), or take that back.
    fn set_skipped(&mut self, name: &str, skip: bool, cx: &mut Context<Self>) {
        if skip {
            let Some(v) = self.rows.iter().find(|r| r.name == name).and_then(|r| r.latest.clone()) else { return };
            self.saved.skipped.insert(name.to_string(), v);
            self.jobs.remove(name);
            self.sel = None;
            self.say(format!("{name} is skipped until its next version"), cx);
        } else {
            self.saved.skipped.remove(name);
        }
        self.store_saved();
        cx.notify();
    }

    fn cancel_job(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.queue.cancel(name) {
            self.jobs.remove(name);
            self.removing.remove(name);
        }
        cx.notify();
    }

    /// Ask a running download to stop. It answers with `JobDone`.
    fn stop_job(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.demo.is_none()
            && let Err(e) = std::fs::write(stop_file(name), "")
        {
            self.say(format!("Couldn't stop {name}: {e}"), cx);
        }
        cx.notify();
    }

    /// Show a short message for a few seconds.
    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |g, cx| {
                g.toast = None;
                cx.notify();
            });
        });
        self.last_toast.clone_from(&text);
        self.toast = Some((text, timer));
        cx.notify();
    }

    /// "Restart": ask first.
    fn ask_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(Question::Restart, window, cx);
    }

    fn ask(&mut self, question: Question, window: &mut Window, cx: &mut Context<Self>) {
        self.last_question = Some(question.clone());
        self.question = Some(question);
        self.remove_data = false;
        window.focus(&self.later_focus, cx);
        cx.notify();
    }

    /// "Uninstall…": say what goes, and ask first.
    fn ask_remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking || self.jobs.get(name).is_some_and(Job::active) {
            return;
        }
        let Some(row) = self.rows.iter().find(|r| r.name == name) else { return };
        let Some(removal) = &row.remove else { return };
        let mut plan = removal.plan();
        // Installed twice, both copies share one settings folder.
        let id = |r: &Row| if let Some(Removal::Flatpak { id, .. }) = &r.remove { Some(id.clone()) } else { None };
        if self.rows.iter().filter(|r| id(r).is_some() && id(r) == id(row)).count() > 1 {
            plan.data = None;
        }
        self.ask(Question::Remove(name.to_string(), plan), window, cx);
    }

    fn remove_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Question::Remove(name, plan)) = self.question.clone() else { return };
        self.close_question(window, cx);
        if self.jobs.get(&name).is_some_and(Job::active) {
            return;
        }
        let cmd = plan.removal.command(plan.data.as_deref().filter(|_| self.remove_data));
        self.removing.insert(name.clone());
        self.start_jobs(vec![Work { name, cmd: with_self(&cmd), admin: false }], window, cx);
    }

    fn close_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.question = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn restart_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_question(window, cx);
        // An update cut off halfway could leave an app broken.
        if self.busy() {
            return self.say("Restart when the updates have finished".into(), cx);
        }
        if self.demo.is_some() {
            return self.say("Demo: nothing restarted".into(), cx);
        }
        if let Err(e) = Command::new("systemctl").arg("reboot").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            self.say(format!("Couldn't restart: {e}"), cx);
        }
    }

    /// Run a row's button: update in the background, open a terminal, or open a page.
    fn act(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let name = row.name.clone();
        match row.action() {
            Action::Run(_) | Action::Admin(_) => {
                if let Some(t) = task_for(row) {
                    self.start_jobs(vec![t], window, cx);
                }
            }
            Action::Terminal(cmd) => {
                // The button gives way to "Opened in terminal"; keep the keys working.
                // (`start_jobs` does the same for updates; "Open download page" stays put.)
                window.focus(&self.focus, cx);
                let opened = if self.demo.is_some() { Ok(()) } else { open_terminal(&cmd) };
                match opened {
                    Ok(()) => {
                        self.jobs.insert(name, Job::Launched);
                    }
                    Err(e) => {
                        let log_at = self.log.len();
                        self.log.push((LogKind::Failed, stamp(), format!("{name} couldn't open a terminal")));
                        self.log.push((LogKind::Output, String::new(), e));
                        self.jobs.insert(name, Job::Failed { reason: "couldn't open a terminal", log_at });
                    }
                }
            }
            Action::Open(url) => {
                if self.demo.is_none() {
                    let _ = Command::new("xdg-open").arg(&url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
                }
            }
            Action::None => {}
        }
        cx.notify();
    }

    /// Open sources.toml in a text editor, and check again whenever it is saved.
    fn edit_raw(&mut self, cx: &mut Context<Self>) {
        cx.notify();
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
                self.config_mtime = config_mtime();
                self.manage_note = Some((false, format!("Opened sources.toml in {editor}. The list updates when you save it.")));
                // While the editor has it open, check again each time it is saved.
                self.watch.get_or_insert_with(|| {
                    cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor().timer(Duration::from_millis(400)).await;
                            let alive = this.update(cx, |gui, cx| {
                                let now = config_mtime();
                                if now != gui.config_mtime && !gui.busy() {
                                    gui.config_mtime = now;
                                    gui.start_check(cx);
                                }
                            });
                            if alive.is_err() {
                                break;
                            }
                        }
                    })
                });
            }
            Err(e) => self.manage_note = Some((true, e)),
        }
    }

    /// `entries()`, built again only when what it reads has changed (not on every frame).
    fn entries_cached(&self) -> std::rc::Rc<Vec<Entry>> {
        let key = (self.rev, self.rows.len(), self.ignore.len(), self.tracked.len(), self.seen.len());
        let mut cache = self.entries_cache.borrow_mut();
        match &*cache {
            Some((k, e)) if *k == key => e.clone(),
            _ => {
                let e = std::rc::Rc::new(self.entries());
                *cache = Some((key, e.clone()));
                e
            }
        }
    }

    /// Every app Housekeeper knows about: rows from the last check, `[[app]]` entries and the ignore list.
    fn entries(&self) -> Vec<Entry> {
        let off = |n: &str| self.ignore.iter().any(|i| i.trim().eq_ignore_ascii_case(n.trim()));
        let seen = |n: &str| self.seen.get(&n.to_lowercase()).cloned().unwrap_or_default();
        let mut out: Vec<Entry> = vec![];
        let mut have = std::collections::HashSet::new();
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
            out.push(Entry { name: t.name.clone(), kind, icon, checked, alt: t.flatpak.clone() });
        }
        for r in self.rows.iter().filter(|r| r.kind != "housekeeper") {
            if have.insert(r.name.to_lowercase()) {
                out.push(Entry { name: r.name.clone(), kind: r.kind.clone(), icon: r.icon.clone(), checked: !off(&r.name), alt: None });
            }
        }
        for name in self.ignore.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) {
            if have.insert(name.to_lowercase()) {
                let (kind, icon) = seen(name);
                out.push(Entry { name: name.to_string(), kind, icon, checked: false, alt: None });
            }
        }
        out.sort_by_key(|e| e.name.to_lowercase());
        out
    }

    /// Tick (check again) or untick (add to `ignore`) an app and save sources.toml.
    /// Unticking just takes the app off the list; ticking puts back what it showed and checks again.
    fn set_checked(&mut self, name: &str, alt: Option<String>, on: bool, cx: &mut Context<Self>) {
        let names: Vec<String> = if on { std::iter::once(name.to_string()).chain(alt).collect() } else { vec![name.to_string()] };
        let before = self.ignore.clone();
        self.rev += 1;
        if on {
            self.ignore.retain(|i| !names.iter().any(|n| i.trim().eq_ignore_ascii_case(n)));
        } else {
            self.ignore.push(name.to_string());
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
                self.manage_note = Some((false, format!("{name} {what}.")));
                if self.demo.is_none() {
                    self.config_mtime = config_mtime();
                }
                let key = name.to_lowercase();
                if on {
                    // Back on the list at once, as last seen, while the check confirms it.
                    for r in self.stashed.remove(&key).unwrap_or_default() {
                        if !self.rows.iter().any(|x| x.name == r.name) {
                            self.rows.push(r);
                        }
                    }
                    sort_rows(&mut self.rows);
                    self.start_check(cx);
                } else {
                    let (gone, keep): (Vec<Row>, Vec<Row>) = std::mem::take(&mut self.rows).into_iter().partition(|r| r.name.eq_ignore_ascii_case(name));
                    self.rows = keep;
                    if !gone.is_empty() {
                        self.stashed.insert(key, gone);
                    }
                    // A check under way read the old list: check again when it ends.
                    if self.checking {
                        self.recheck_queued = true;
                    }
                    self.save_cache();
                }
            }
            Err(err) => {
                self.ignore = before;
                self.manage_note = Some((true, format!("Couldn't save the change: {err}")));
            }
        }
        cx.notify();
    }

    /// Switch page: back at the top, with the keys on the window (the pressed control is gone).
    fn set_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page != Page::Manage {
            self.form = None;
        }
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.reset_table();
        if page != self.view {
            self.turn = Some(cx.background_executor().now());
            self.turn_from = self.view;
        }
        self.glide = None;
        self.view = page;
        self.scroll.set_offset(point(px(0.), px(0.)));
        if page == Page::Activity {
            self.show_log(None);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Close the "Add app" form, keeping the keys working.
    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = Form::new(window, cx);
        f.name.update(cx, |s, cx| s.focus(window, cx));
        self.form = Some(f);
        cx.notify();
    }

    fn submit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let demo = self.demo.is_some();
        let Some(values) = self.form.as_ref().map(|f| f.values(cx)) else { return };
        cx.notify();
        let app = match values.app() {
            Ok(a) => a,
            Err(e) => {
                if let Some(f) = self.form.as_mut() {
                    f.error = Some(e);
                }
                self.reveal_form_error();
                return;
            }
        };
        // The demo checks the entry against the default file and saves nothing.
        let text = if demo { Ok(config::DEFAULT_CONFIG.to_string()) } else { config::read_text() };
        let result = text.and_then(|t| config::add_app(&t, &app)).and_then(|t| if demo { Ok(()) } else { config::save_text(&t) });
        match result {
            Ok(()) => {
                self.close_form(window, cx);
                self.manage_note = Some((false, format!("Added {}. Checking it now.", app.name)));
                if !demo {
                    self.config_mtime = config_mtime();
                }
                self.start_check(cx);
            }
            Err(e) => {
                if let Some(f) = self.form.as_mut() {
                    f.error = Some(form_error(&e, &app.name));
                }
                self.reveal_form_error();
            }
        }
    }

    /// The form's error sits just above its buttons: scroll them into view, once the error is
    /// drawn, so pressing Enter in a small window never seems to do nothing.
    fn reveal_form_error(&mut self) {
        self.reveal = Some(("form:actions".into(), 2));
    }

    /// Ask for an AppImage file in the desktop's own file dialog, without blocking the window.
    fn pick_appimage(&self) {
        let (tx, start) = (self.send(), crate::util::home().join("Applications"));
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
                        let _ = tx.send_blocking(Msg::Picked(path));
                    }
                }
                return;
            }
        });
    }

    /// Is the user typing in a text field?
    fn typing(&self, window: &Window, cx: &App) -> bool {
        let focused = |s: &Entity<InputState>| s.read(cx).focus_handle(cx).contains_focused(window, cx);
        focused(&self.search) || self.form.as_ref().is_some_and(|f| f.inputs().into_iter().any(focused))
    }

    // ── Keyboard ──────────────────────────────────────────────────────────────

    fn on_check_again(&mut self, _: &CheckAgain, _: &mut Window, cx: &mut Context<Self>) {
        if !self.checking && !self.busy() {
            self.check_again(cx);
        }
    }

    /// Escape steps back one thing at a time: a question, a text field, the details, the search,
    /// the form, then the page.
    fn on_back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.question.is_some() {
            self.close_question(window, cx);
        } else if self.search.read(cx).focus_handle(cx).contains_focused(window, cx) {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            window.focus(&self.focus, cx);
            cx.notify();
        } else if self.typing(window, cx) {
            window.focus(&self.focus, cx);
            cx.notify();
        } else if self.sel.is_some() {
            self.close_details();
            window.focus(&self.focus, cx);
            cx.notify();
        } else if self.is_table(cx) && !self.picks.is_empty() {
            self.picks.clear();
            cx.notify();
        } else if !self.query(cx).is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            cx.notify();
        } else if self.form.is_some() {
            self.close_form(window, cx);
        } else if self.view != Page::Updates {
            self.set_page(Page::Updates, window, cx);
        }
    }

    /// Keys without a modifier. Text fields and focused buttons keep theirs.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform || self.question.is_some() || self.typing(window, cx) {
            return;
        }
        if k.key == "/" {
            self.search.update(cx, |s, cx| s.focus(window, cx));
            // Or the slash itself lands in the field.
            cx.stop_propagation();
            window.prevent_default();
            return cx.notify();
        }
        // Holding the key down must not start what a finished update brings up next.
        if k.key == "a" && !e.is_held {
            return self.update_all(window, cx);
        }
        let table = self.is_table(cx);
        if !table && self.view != Page::Updates {
            return;
        }
        let on_window = self.focus.is_focused(window);
        match k.key.as_str() {
            "u" => {
                let work = if self.picks.is_empty() {
                    let row = self.rows.iter().find(|r| Some(&r.name) == self.cursor.as_ref());
                    row.filter(|r| self.stage(r) == Stage::Ready).and_then(task_for).into_iter().collect()
                } else {
                    self.picked_work()
                };
                if !work.is_empty() && !self.checking && self.error.is_none() {
                    self.picks.clear();
                    self.start_jobs(work, window, cx);
                }
            }
            "space" if on_window && table => {
                if let Some(name) = self.cursor.clone() {
                    self.toggle_pick(&name, cx);
                }
            }
            "enter" if on_window => {
                if let Some(name) = self.cursor.clone() {
                    if self.sel.as_ref() == Some(&name) {
                        self.close_details();
                        cx.notify();
                    } else {
                        self.select(&name, cx);
                    }
                }
            }
            _ => {}
        }
    }

    /// Move the keyboard's row, keeping open details on it.
    fn move_cursor(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = |(r, _): &(&Row, Stage)| r.name.clone();
        let names: Vec<String> = if self.is_table(cx) {
            self.groups(cx).iter().flat_map(|(_, _, l)| l.iter().map(name)).collect()
        } else {
            self.board_groups(cx).iter().flat_map(|(_, l)| l.iter().map(name)).collect()
        };
        if names.is_empty() {
            return self.scroll_px(px(if down { 40. } else { -40. }), cx);
        }
        let at = self.cursor.as_ref().and_then(|c| names.iter().position(|n| n == c));
        let next = match (at, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(names.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        let name = names[next].clone();
        if self.sel.is_some() {
            self.sel = Some(name.clone());
        }
        self.reveal = Some((format!("row:{name}"), 0));
        self.cursor = Some(name);
        // Leaves the search field, so Space and Enter act on the row.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Scroll the activity log by `dy` (positive scrolls down).
    fn scroll_log(&mut self, dy: Pixels, cx: &mut Context<Self>) {
        let (list, max) = (self.log_scroll.clone(), self.log_scroll.max_offset().y);
        let y = (self.heading(&list) - dy).clamp(-max, px(0.));
        self.glide_to(&list, y, cx);
        // Scrolling by hand means following no particular entry.
        if dy > px(0.) && y == -max {
            self.log_focus = None;
        }
        cx.notify();
    }

    /// The Activity page is on screen (search results cover any page).
    fn log_shown(&self, cx: &App) -> bool {
        self.view == Page::Activity && !self.is_table(cx)
    }

    /// Up and Down move through the apps, or scroll the page.
    fn on_line(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let searching = self.search.read(cx).focus_handle(cx).contains_focused(window, cx);
        if self.question.is_some() || (self.typing(window, cx) && !searching) {
            return cx.propagate();
        }
        let step = if down { 40. } else { -40. };
        if self.is_table(cx) || (self.view == Page::Updates && !searching) {
            self.move_cursor(down, window, cx);
        } else if self.log_shown(cx) {
            self.scroll_log(px(step), cx);
        } else {
            // The Add app form's choices use the arrows themselves.
            cx.propagate();
        }
    }

    fn on_line_up(&mut self, _: &LineUp, window: &mut Window, cx: &mut Context<Self>) {
        self.on_line(false, window, cx);
    }

    fn on_line_down(&mut self, _: &LineDown, window: &mut Window, cx: &mut Context<Self>) {
        self.on_line(true, window, cx);
    }

    /// Page Up and Down scroll the page on screen.
    fn on_page(&mut self, pages: f32, cx: &mut Context<Self>) {
        if self.log_shown(cx) {
            let page = self.log_scroll.bounds().size.height * 0.85;
            self.scroll_log(page * pages, cx);
        } else {
            self.scroll_by(pages, cx);
        }
    }

    fn scroll_by(&mut self, pages: f32, cx: &mut Context<Self>) {
        self.scroll_px(self.scroll.bounds().size.height * 0.85 * pages, cx);
    }

    fn scroll_px(&mut self, dy: Pixels, cx: &mut Context<Self>) {
        let (list, max) = (self.scroll.clone(), self.scroll.max_offset().y);
        let y = (self.heading(&list) - dy).clamp(-max, px(0.));
        self.glide_to(&list, y, cx);
        cx.notify();
    }

    // Both go on from the size on screen, which a small window holds down.
    fn on_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        let now = ZOOM.get();
        let next = next_zoom(now, true).min(most_zoom(window));
        if next < now + 0.01 {
            return self.say(format!("Zoom {:.0}% is the largest that fits", now * 100.), cx);
        }
        self.set_zoom(Some(next), cx);
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.set_zoom(Some(next_zoom(ZOOM.get(), false)), cx);
    }

    fn on_zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        self.set_zoom(None, cx);
    }

    /// The size asked for.
    fn zoom(&self) -> f32 {
        self.saved.zoom.filter(|z| z.is_finite()).unwrap_or(1.).clamp(0.75, 2.5)
    }

    fn set_zoom(&mut self, zoom: Option<f32>, cx: &mut Context<Self>) {
        self.saved.zoom = zoom.filter(|z| *z != 1.);
        self.store_saved();
        self.say(format!("Zoom {:.0}%", self.zoom() * 100.), cx);
    }

    /// Draw at the size asked for, or as near as leaves the smallest layout room. Called while drawing.
    fn apply_zoom(&mut self, window: &mut Window, cx: &mut App) {
        let (zoom, was) = (self.zoom().min(most_zoom(window)), ZOOM.get());
        let em = gpui_kit::px(16. * zoom);
        // A change of theme sets its own size again.
        if zoom == was && Theme::global(cx).font_size == em {
            return;
        }
        ZOOM.set(zoom);
        let theme = Theme::global_mut(cx);
        theme.font_size = em;
        theme.mono_font_size = gpui_kit::px(13. * zoom);
        window.set_rem_size(em);
        // What was on top stays there.
        self.glide = None;
        self.hold = None;
        for list in [&self.scroll, &self.log_scroll] {
            list.set_offset(point(px(0.), list.offset().y * (zoom / was)));
        }
    }

    fn on_page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.on_page(-1.0, cx);
    }

    fn on_page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.on_page(1.0, cx);
    }

    fn on_top(&mut self, _: &ScrollTop, window: &mut Window, cx: &mut Context<Self>) {
        if !self.typing(window, cx) {
            self.on_page(-1.0e5, cx);
        }
    }

    fn on_bottom(&mut self, _: &ScrollBottom, window: &mut Window, cx: &mut Context<Self>) {
        if !self.typing(window, cx) {
            self.on_page(1.0e5, cx);
        }
    }
}

/// The largest zoom that leaves the smallest layout room in the window.
fn most_zoom(window: &Window) -> f32 {
    (window.viewport_size().width / gpui_kit::px(440.)).clamp(1., 2.5)
}

/// The table's "Next step", before a job or an action makes it more exact.
fn next_step(s: Stage) -> &'static str {
    match s {
        Stage::Ready => "Ready to install",
        Stage::Running => "Updating",
        Stage::Restart => "Restart to finish",
        Stage::Done => "Updated today",
        Stage::Yourself => "Do it yourself",
        Stage::Waiting => "Waiting",
        Stage::Choice => "Boot risk",
        Stage::Manual => "Check it yourself",
        Stage::Broken => "Couldn't check",
        Stage::UpToDate => "Up to date",
        Stage::Missing => "Not installed",
        Stage::Skipped => "Version skipped",
    }
}

/// The background task a row's button runs, if it runs here.
fn task_for(r: &Row) -> Option<Work> {
    match r.action() {
        Action::Run(cmd) => Some(Work { name: r.name.clone(), cmd: with_self(&cmd), admin: false }),
        Action::Admin(cmd) => Some(Work { name: r.name.clone(), cmd, admin: true }),
        _ => None,
    }
}
