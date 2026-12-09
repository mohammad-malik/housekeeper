//! The window version of upcheck: the same checks, with a button per app.
//!
//! Built on GPUI and gpui-component. This file holds the window's state and what it does;
//! `view.rs` draws it, `logic.rs` holds the parts that don't need a window.

mod demo;
mod logic;
#[cfg(test)]
mod tests;
mod view;

use crate::config;
use crate::model::{Action, Row, Status};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use logic::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// The key context the window's shortcuts live in.
const CONTEXT: &str = "Upcheck";

actions!(upcheck, [CheckAgain, Back, LineUp, LineDown, PageUp, PageDown, ScrollTop, ScrollBottom, Quit]);

// The two Lucide icons the window uses beyond gpui-kit's default set.
gpui_kit::assets::icon_assets!(ExtraIcons, [Download, Clock]);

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
    // `UPCHECK_GUI_SIZE=WxH` is a debug/screenshot override.
    let (w, h) = std::env::var("UPCHECK_GUI_SIZE")
        .ok()
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))))
        .unwrap_or((880.0, 700.0));
    gpui_kit::application().with_assets(Icons).run(move |cx: &mut App| {
        gpui_kit::init(cx);
        bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // Closing the window ends the program.
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some("upcheck".into()), ..Default::default() }),
            app_id: Some("upcheck".into()),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx))),
            window_min_size: Some(size(px(600.), px(440.))),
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
}

/// What a demo check finds: fake rows (minus ignored ones), or a config error for `=error`.
fn demo_checked(mode: &str, ignore: &[String]) -> Result<Checked, String> {
    if mode == "error" {
        return Err("sources.toml line 12: expected `=` after key `github`".to_string());
    }
    let mut rows = demo::rows();
    rows.retain(|r| !ignore.iter().any(|i| i.eq_ignore_ascii_case(&r.name)));
    Ok(Checked { rows, ignored_icons: ignored_icons(ignore, &[]), ignore: ignore.to_vec(), tracked: demo::tracked() })
}

/// Follow the desktop's light or dark preference (the colour-scheme portal setting, which Plasma
/// sets from its colour scheme). `UPCHECK_THEME=light|dark` overrides it for screenshots.
fn apply_theme(window: &mut Window, cx: &mut App) {
    let mode = match std::env::var("UPCHECK_THEME").as_deref() {
        Ok("light") => ThemeMode::Light,
        Ok("dark") => ThemeMode::Dark,
        _ => match window.appearance() {
            WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
            _ => ThemeMode::Dark,
        },
    };
    Theme::change(mode, Some(window), cx);
}

enum Msg {
    Checked(Result<Checked, String>),
    /// A file chosen in the AppImage picker.
    Picked(String),
    JobStarted { name: String },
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

pub struct Gui {
    focus: FocusHandle,
    tx: async_channel::Sender<Msg>,
    rows: Vec<Row>,
    error: Option<String>,
    checking: bool,
    /// A setting changed during a check: run again when it ends.
    recheck_queued: bool,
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
    checked_at: Option<String>,
    /// `UPCHECK_GUI_DEMO=1` (or `=states`, `=log`, `=checking`, `=error`, `=clean`): fake rows and jobs.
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
    filter: Entity<InputState>,
    form: Option<Form>,
    /// kdialog or zenity is there to pick an AppImage file.
    picker: bool,
    /// sources.toml's modified time when last read or written, to notice edits made in an editor.
    config_mtime: Option<std::time::SystemTime>,
    /// An editor was opened on sources.toml: watch the file and check again when it's saved.
    watch: Option<Task<()>>,
    scroll: ScrollHandle,
    log_scroll: ScrollHandle,
    /// Focus inside the activity bar (its button), so the keys scroll the log.
    log_handle: FocusHandle,
    /// The Activity toggle, focused when the log opens so Page Up and Down scroll it at once.
    activity_focus: FocusHandle,
    /// Where each row was last drawn (`row:` or `entry:` plus its name), to scroll it into view.
    row_bounds: std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// A row to scroll into view, and frames to wait until the layout it needs is drawn.
    reveal: Option<(String, u8)>,
    /// A focus handle per row (same keys as `row_bounds`), so a focused control inside is noticed.
    row_focus: std::cell::RefCell<HashMap<String, FocusHandle>>,
    /// The row holding keyboard focus at the last frame.
    focused_row: Option<String>,
    /// Rows drawn in the current frame, so handles of rows that went away are dropped.
    drawn_rows: std::cell::RefCell<std::collections::HashSet<String>>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Gui {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Gui {
        let demo = std::env::var("UPCHECK_GUI_DEMO").ok().filter(|v| !v.is_empty() && v != "0");
        let view = std::env::var("UPCHECK_GUI_VIEW").ok();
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
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let subscriptions = vec![
            cx.observe_window_appearance(window, |_, window, cx| apply_theme(window, cx)),
            cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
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
            show_ok: None,
            jobs: HashMap::new(),
            batch: (0, 0),
            log: vec![],
            log_open: false,
            log_focus: None,
            checked_at: None,
            demo,
            view: Page::Updates,
            ignore: vec![],
            tracked: vec![],
            seen: HashMap::new(),
            manage_note: None,
            filter,
            form: None,
            picker: crate::util::have("kdialog") || crate::util::have("zenity"),
            config_mtime: None,
            watch: None,
            scroll: ScrollHandle::new(),
            log_scroll: ScrollHandle::new(),
            log_handle: cx.focus_handle(),
            activity_focus: cx.focus_handle(),
            row_bounds: Default::default(),
            reveal: None,
            row_focus: Default::default(),
            focused_row: None,
            drawn_rows: Default::default(),
            _tasks: vec![receiver],
            _subscriptions: subscriptions,
        };
        // Debug/screenshot: open on "Manage apps" (`manage`), with the form filled in (`add`) or showing an error (`add-error`).
        match view {
            Some("manage") => gui.view = Page::Manage,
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
        }
        gui.start_check(cx);
        gui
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
        let (tx, boxes, demo) = (self.send(), self.containers, self.demo.clone());
        let demo_ignore = self.ignore.clone();
        std::thread::spawn(move || {
            let result = if let Some(mode) = demo {
                // `=checking` holds the checking state long enough to look at it.
                std::thread::sleep(Duration::from_secs(if mode == "checking" { 600 } else { 2 }));
                demo_checked(&mode, &demo_ignore)
            } else {
                config::load().map(|cfg| {
                    let rows = crate::collect(&cfg, boxes);
                    snapshot(&cfg, rows)
                })
            };
            let _ = tx.send_blocking(Msg::Checked(result));
        });
    }

    /// "Check again" from the user: also forget finished, failed and terminal states.
    fn check_again(&mut self, cx: &mut Context<Self>) {
        self.jobs.retain(|_, j| j.active());
        self.start_check(cx);
    }

    /// Run background actions one after another, then check again.
    /// Items that need root (`admin`) run first, together, behind a single password prompt.
    fn start_jobs(&mut self, items: Vec<Work>, window: &mut Window, cx: &mut Context<Self>) {
        // The button that started this goes away; keep the keys working.
        window.focus(&self.focus, cx);
        if !self.busy() {
            self.batch = (0, 0);
        }
        self.batch.1 += items.len();
        for t in &items {
            self.jobs.insert(t.name.clone(), Job::Queued);
        }
        cx.notify();
        let (tx, demo) = (self.send(), self.demo.is_some());
        std::thread::spawn(move || {
            let (admin, user): (Vec<Work>, Vec<Work>) = items.into_iter().partition(|t| t.admin);
            if !admin.is_empty() {
                for t in &admin {
                    let _ = tx.send_blocking(Msg::JobStarted { name: t.name.clone() });
                }
                let cmds: Vec<String> = admin.iter().map(|t| t.cmd.clone()).collect();
                let results = if demo { admin.iter().map(|t| demo::job(&t.name)).collect() } else { run_admin(&cmds) };
                for (t, (ok, output)) in admin.into_iter().zip(results) {
                    let _ = tx.send_blocking(Msg::JobDone { name: t.name, ok, output });
                }
            }
            for Work { name, cmd, .. } in user {
                let _ = tx.send_blocking(Msg::JobStarted { name: name.clone() });
                let (ok, output) = if demo { demo::job(&name) } else { run_shell(&cmd) };
                let _ = tx.send_blocking(Msg::JobDone { name, ok, output });
            }
        });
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
                            // `=log` shows the window as "Show log" on the failed row leaves it.
                            if self.demo.as_deref() == Some("log") {
                                let failed = self.jobs.iter().find_map(|(n, j)| match j {
                                    Job::Failed { log_at, .. } => Some((n.clone(), *log_at)),
                                    _ => None,
                                });
                                if let Some((name, at)) = failed {
                                    self.show_row_log(&name, at);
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
                // Follow new lines only while the open log sits at its end, so someone reading
                // further up (or at a "Show log" entry) keeps their place.
                let at_end = self.log_scroll.offset().y <= -self.log_scroll.max_offset().y + px(1.);
                if self.log_open && at_end {
                    self.log_focus = None;
                    self.log_scroll.scroll_to_bottom();
                }
                let job = if ok { Job::Done } else { Job::Failed { reason: failure_reason(&output), log_at } };
                self.jobs.insert(name, job);
                if !self.busy() {
                    recheck = true;
                }
            }
        }
        if recheck {
            self.start_check(cx);
        }
        cx.notify();
    }

    fn busy(&self) -> bool {
        self.jobs.values().any(Job::active)
    }

    /// "Show log" on a failed row: open the log at its entry, and keep the row in view.
    fn show_row_log(&mut self, name: &str, at: usize) {
        self.show_log(Some(at));
        self.reveal = Some((format!("row:{name}"), 2));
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
    fn reveal_row(&mut self, window: &mut Window) {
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
            self.scroll.set_offset(point(px(0.), y));
            window.request_animation_frame();
        }
    }

    /// Open the activity log, at the entry starting at `at` when given, else at the end.
    fn show_log(&mut self, at: Option<usize>) {
        self.log_open = true;
        self.log_focus = at;
        match at {
            // Each entry (heading plus its output) is one child of the log's list.
            Some(i) => self.log_scroll.scroll_to_top_of_item(self.log[..i].iter().filter(|(k, _, _)| *k != LogKind::Output).count()),
            None => self.log_scroll.scroll_to_bottom(),
        }
    }

    /// Updates "Update all" would run: every update that runs here.
    fn background(&self) -> Vec<Work> {
        self.rows
            .iter()
            .filter(|r| r.status == Status::Update && !self.jobs.contains_key(&r.name))
            .filter_map(|r| task_for(r))
            .collect()
    }

    /// The one app left to act on, when the header has no primary button for it.
    fn solo(&self, background: &[Work]) -> Option<String> {
        let actionable: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| matches!(r.status, Status::Update | Status::NotInstalled) && !self.jobs.contains_key(&r.name) && !matches!(r.action(), Action::None))
            .collect();
        if self.error.is_some() {
            None
        } else if background.len() == 1 {
            Some(background[0].name.clone())
        } else if background.is_empty() && actionable.len() == 1 {
            Some(actionable[0].name.clone())
        } else {
            None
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
                        self.log.push((LogKind::Failed, now(), format!("{name} couldn't open a terminal")));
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
                            cx.background_executor().timer(Duration::from_millis(1500)).await;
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

    /// Every app upcheck knows about: rows from the last check, `[[app]]` entries and the ignore list.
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
    fn set_checked(&mut self, name: &str, alt: Option<String>, on: bool, cx: &mut Context<Self>) {
        let names: Vec<String> = if on { std::iter::once(name.to_string()).chain(alt).collect() } else { vec![name.to_string()] };
        let before = self.ignore.clone();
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
                self.start_check(cx);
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
        if page == Page::Updates {
            self.form = None;
        }
        self.view = page;
        self.scroll.set_offset(point(px(0.), px(0.)));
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
        focused(&self.filter) || self.form.as_ref().is_some_and(|f| f.inputs().into_iter().any(focused))
    }

    // ── Keyboard ──────────────────────────────────────────────────────────────

    fn on_check_again(&mut self, _: &CheckAgain, _: &mut Window, cx: &mut Context<Self>) {
        if !self.checking && !self.busy() {
            self.check_again(cx);
        }
    }

    /// Escape leaves a text field first, then closes the form, then leaves "Manage apps".
    fn on_back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            window.focus(&self.focus, cx);
            cx.notify();
        } else if self.view == Page::Manage {
            if self.form.is_some() {
                self.close_form(window, cx);
            } else {
                self.set_page(Page::Updates, window, cx);
            }
        }
    }

    /// The activity log is on screen and open.
    fn log_shown(&self) -> bool {
        self.log_open && !self.log.is_empty()
    }

    /// Scroll the activity log by `dy` (positive scrolls down).
    fn scroll_log(&mut self, dy: Pixels, cx: &mut Context<Self>) {
        let max = self.log_scroll.max_offset().y;
        let y = (self.log_scroll.offset().y - dy).clamp(-max, px(0.));
        self.log_scroll.set_offset(point(px(0.), y));
        // Scrolling by hand means following no particular entry.
        if dy > px(0.) && y == -max {
            self.log_focus = None;
        }
        cx.notify();
    }

    /// Up and Down scroll the open activity log, a line at a time.
    fn on_line(&mut self, lines: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.log_shown() && !self.typing(window, cx) {
            self.scroll_log(px(40. * lines), cx);
        } else {
            cx.propagate();
        }
    }

    fn on_line_up(&mut self, _: &LineUp, window: &mut Window, cx: &mut Context<Self>) {
        self.on_line(-1.0, window, cx);
    }

    fn on_line_down(&mut self, _: &LineDown, window: &mut Window, cx: &mut Context<Self>) {
        self.on_line(1.0, window, cx);
    }

    /// Page Up and Down scroll the log when the activity bar has focus, else the list.
    fn on_page(&mut self, pages: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.log_shown() && self.log_handle.contains_focused(window, cx) {
            let page = self.log_scroll.bounds().size.height * 0.85;
            self.scroll_log(page * pages, cx);
        } else {
            self.scroll_by(pages, cx);
        }
    }

    fn scroll_by(&mut self, pages: f32, cx: &mut Context<Self>) {
        let page = self.scroll.bounds().size.height * 0.85;
        let max = self.scroll.max_offset().y;
        let y = (self.scroll.offset().y - page * pages).clamp(-max, px(0.));
        self.scroll.set_offset(point(px(0.), y));
        cx.notify();
    }

    fn on_page_up(&mut self, _: &PageUp, window: &mut Window, cx: &mut Context<Self>) {
        self.on_page(-1.0, window, cx);
    }

    fn on_page_down(&mut self, _: &PageDown, window: &mut Window, cx: &mut Context<Self>) {
        self.on_page(1.0, window, cx);
    }

    fn on_top(&mut self, _: &ScrollTop, window: &mut Window, cx: &mut Context<Self>) {
        if !self.typing(window, cx) {
            self.scroll_by(-1.0e5, cx);
        }
    }

    fn on_bottom(&mut self, _: &ScrollBottom, window: &mut Window, cx: &mut Context<Self>) {
        if !self.typing(window, cx) {
            self.scroll_by(1.0e5, cx);
        }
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
