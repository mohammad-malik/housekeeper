//! The window version of upcheck: the same checks, with a button per app.

use crate::config;
use crate::model::{Action, Row, Status};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Layout, Margin, Pos2, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, TextStyle, Theme, Ui, UiBuilder, Vec2, pos2, text::LayoutJob, vec2,
};
use std::collections::HashMap;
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
    btn_border: hex(0x4b525c),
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
    btn_border: hex(0xa3abb5),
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
            // A scroll bar that is always visible, so it's clear the list goes on.
            s.spacing.scroll = egui::style::ScrollStyle::solid();
            s.spacing.scroll.bar_width = 8.0;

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

enum Msg {
    Checked(Result<Vec<Row>, String>),
    JobStarted { name: String },
    JobDone { name: String, ok: bool, output: String },
}

#[derive(Clone, PartialEq)]
enum Job {
    Queued,
    Running,
    Done,
    /// Holds the last line of output, shown under the row.
    Failed(String),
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
    /// The app whose log entry was asked for; the log stops following new lines while set.
    log_focus: Option<String>,
    /// Scroll to `log_focus` on the next frame.
    log_scroll: bool,
    checked_at: Option<String>,
    /// `UPCHECK_GUI_DEMO=1` (or `=states`, `=log`, `=checking`, `=error`, `=clean`): fake rows and jobs.
    /// Nothing is run or installed.
    demo: Option<String>,
    /// `UPCHECK_GUI_SHOT=file.ppm`: save the window to a file once the check is done, then quit.
    shot: Option<String>,
}

impl Gui {
    fn new() -> Gui {
        let (tx, rx) = channel();
        Gui {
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
            checked_at: None,
            demo: std::env::var("UPCHECK_GUI_DEMO").ok().filter(|v| !v.is_empty() && v != "0"),
            shot: std::env::var("UPCHECK_GUI_SHOT").ok().filter(|v| !v.is_empty()),
        }
    }

    fn start_check(&mut self, ctx: &egui::Context) {
        if self.checking {
            self.recheck_queued = true;
            return;
        }
        self.checking = true;
        let (tx, ctx, boxes, demo) = (self.tx.clone(), ctx.clone(), self.containers, self.demo.clone());
        std::thread::spawn(move || {
            let result = if let Some(mode) = demo {
                // `=checking` holds the checking state long enough to look at it.
                std::thread::sleep(std::time::Duration::from_secs(if mode == "checking" { 60 } else { 2 }));
                if mode == "error" {
                    Err("sources.toml line 12: expected `=` after key `github`".to_string())
                } else {
                    Ok(demo::rows())
                }
            } else {
                config::load().map(|cfg| crate::collect(&cfg, boxes))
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
    fn start_jobs(&mut self, ctx: &egui::Context, items: Vec<(String, String)>) {
        if !self.jobs.values().any(Job::active) {
            self.batch = (0, 0);
        }
        self.batch.1 += items.len();
        for (name, _) in &items {
            self.jobs.insert(name.clone(), Job::Queued);
        }
        let (tx, ctx, demo) = (self.tx.clone(), ctx.clone(), self.demo.is_some());
        std::thread::spawn(move || {
            for (name, cmd) in items {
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
                Msg::Checked(result) => {
                    self.checking = false;
                    match result {
                        Ok(rows) => {
                            // Keep running jobs, and failures or terminal hand-offs for apps that still need it.
                            self.jobs.retain(|name, j| match j {
                                Job::Queued | Job::Running => true,
                                Job::Failed(_) | Job::Launched => {
                                    rows.iter().any(|r| &r.name == name && matches!(r.status, Status::Update | Status::NotInstalled))
                                }
                                Job::Done => false,
                            });
                            self.rows = rows;
                            self.error = None;
                            self.checked_at = Some(now());
                            if matches!(self.demo.as_deref(), Some("states" | "log")) && self.log.is_empty() {
                                demo::preset(&mut self.jobs, &mut self.log, &mut self.batch);
                                self.log_open = self.demo.as_deref() == Some("log");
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
                    self.log.push((kind, now(), format!("{name} {word}")));
                    self.log.extend(output.lines().map(|l| (LogKind::Output, String::new(), l.to_string())));
                    let job = if ok {
                        Job::Done
                    } else {
                        Job::Failed(output.lines().last().unwrap_or("no output").trim().to_string())
                    };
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
        let ready = (self.checked_at.is_some() || self.error.is_some() || self.demo.as_deref() == Some("checking"))
            && ctx.input(|i| i.time) > delay + 0.5;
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

    fn header(&mut self, ui: &mut Ui, background: &[(String, String)]) {
        let p = pal(ui);
        let ctx = ui.ctx().clone();
        let pending = self.rows.iter().filter(|r| r.status == Status::Update && self.jobs.get(&r.name) != Some(&Job::Done)).count();
        // Apps whose update status we couldn't confirm.
        let unverified = self.rows.iter().filter(|r| matches!(r.status, Status::Error | Status::Unknown | Status::NoSource)).count();
        let first_check = self.checking && self.rows.is_empty() && self.error.is_none();
        let busy = self.busy();

        // Tile, title and subtitle for the current state.
        let (tile_fill, tile_icon, icon_color) = if first_check {
            (p.chip, Icon::Spinner, p.dim)
        } else if self.error.is_some() {
            (p.err, Icon::Alert, p.on_status)
        } else if pending > 0 {
            (p.accent, Icon::Download, p.on_accent)
        } else if unverified > 0 {
            (p.chip, Icon::Check, p.dim)
        } else {
            (p.ok, Icon::Check, p.on_status)
        };
        let title = if first_check {
            "Checking for updates…".to_string()
        } else if self.error.is_some() {
            "Couldn't check for updates".to_string()
        } else if pending > 0 {
            format!("Update{} available", if pending == 1 { "" } else { "s" })
        } else if unverified > 0 {
            "No updates found".to_string()
        } else {
            "Everything is up to date".to_string()
        };
        let total = self.rows.len();
        let t = self.checked_at.clone().unwrap_or_default();
        let subtitle = if busy {
            let current = self.jobs.iter().find(|(_, j)| **j == Job::Running).map(|(n, _)| n.clone()).unwrap_or_default();
            let (done, all) = self.batch;
            if all > 1 {
                format!("Updating {current} ({} of {all})…", (done + 1).min(all))
            } else {
                format!("Updating {current}…")
            }
        } else if self.checking && !first_check {
            "Checking again…".to_string()
        } else if first_check {
            "Looking at Flatpak, the system image, Homebrew, AppImages and tracked apps".to_string()
        } else if self.error.is_some() {
            if self.checked_at.is_some() {
                format!("Your tracked apps file has a problem. The list below is from {t}.")
            } else {
                "Your tracked apps file has a problem".to_string()
            }
        } else if pending == 0 && unverified == 0 {
            format!("Last checked at {t}")
        } else if unverified > 0 {
            format!("{} of {} checked at {t}", total - unverified, plural(total, "app"))
        } else {
            format!("{} checked at {t}", plural(total, "app"))
        };

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
            ui.painter().rect_filled(rect, 12.0, tile_fill);
            paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(22.0)), tile_icon, icon_color, 2.2);
            ui.add_space(6.0);

            // Buttons on the right, title takes the rest.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let n = background.len();
                if busy {
                    button(ui, "Updating…", Some(Icon::Spinner), Kind::Busy, false);
                } else if n > 0 {
                    let label = if n == 1 {
                        format!("Update {}", elide(&background[0].0, 18))
                    } else if n == pending {
                        "Update all".to_string()
                    } else {
                        format!("Update {}", plural(n, "app"))
                    };
                    let hover = if n == pending {
                        "Runs every update in the background, one after another.".to_string()
                    } else {
                        let rest = pending - n;
                        let others = if rest == 1 {
                            "The other one needs a password or a download page, so it keeps its own button.".to_string()
                        } else {
                            format!("The other {rest} need a password or a download page, so they keep their own buttons.")
                        };
                        format!("Runs {} in the background. {others}", plural(n, "update"))
                    };
                    let r = button(ui, &label, Some(Icon::Download), Kind::Primary, !self.checking);
                    let r = if self.checking { r.on_hover_text("Available when the check finishes.") } else { r.on_hover_text(hover) };
                    if r.clicked() {
                        self.start_jobs(&ctx, background.to_vec());
                    }
                }
                // On the very first check the whole window says "checking", so no button is needed.
                if !first_check {
                    let (icon, label, kind) =
                        if self.checking { (Icon::Spinner, "Checking…", Kind::Busy) } else { (Icon::Refresh, "Check again", Kind::Secondary) };
                    // In a narrow window this button shrinks to its icon so the title keeps room.
                    let shown = if ctx.content_rect().width() < 680.0 { "" } else { label };
                    let r = button_for(ui, shown, label, Some(icon), kind, !busy);
                    let r = if busy { r.on_hover_text("Available when the updates finish.") } else { r.on_hover_text("Check every app again (F5)") };
                    if r.clicked() {
                        self.check_again(&ctx);
                    }
                }
                ui.add_space(8.0);

                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(title).font(font(21.0, SEMIBOLD)).color(p.text)).truncate());
                        if pending > 0 && !first_check && self.error.is_none() {
                            count_badge(ui, pending, p.accent, p.on_accent, &plural(pending, "update"));
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(subtitle).size(13.0).color(p.dim)).truncate());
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
            // While the error banner shows, its own button replaces this link.
            let show_link = self.error.is_none();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if show_link && link_button(ui, "Edit tracked apps", p.link, true).on_hover_text(format!("Opens {}", config::config_path().display())).clicked() {
                    self.open_config();
                }
            });
        });
    }

    fn open_config(&self) {
        if self.demo.is_none() {
            let _ = Command::new("xdg-open").arg(config::config_path()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        }
    }

    // ── Body ──────────────────────────────────────────────────────────────────

    fn body(&mut self, ui: &mut Ui) {
        let p = pal(ui);
        ui.add_space(14.0);
        if let Some(e) = self.error.clone() {
            if error_banner(ui, &e) {
                self.open_config();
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
            (Status::NoSource, "No update source", "Add a source under “Edit tracked apps” to check these."),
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
                Some(n) if shared => (n.as_str(), if status == Status::Error { p.err } else { p.dim }),
                _ if any_note && status != Status::NoSource => ("", p.dim),
                _ => (hint, p.dim),
            };
            let count = if status == Status::Update { 0 } else { list.len() };
            section_header(ui, title, count, hint, hint_color);
            // Rows with nothing to do are drawn smaller.
            let compact = status == Status::Error;
            for row in list {
                self.row_ui(ui, row, compact, !shared);
                ui.add_space(if compact { 4.0 } else { 6.0 });
            }
        }

        let ok: Vec<&Row> = rows.iter().filter(|r| r.status == Status::UpToDate).collect();
        if !ok.is_empty() {
            ui.add_space(if first { 4.0 } else { 16.0 });
            // Open by default when there's nothing else to look at.
            let open = self.show_ok.unwrap_or(!attention);
            if collapsible_header(ui, ok.len(), open).clicked() {
                self.show_ok = Some(!open);
            }
            if open {
                ui.add_space(6.0);
                for row in ok {
                    self.row_ui(ui, row, true, false);
                    ui.add_space(4.0);
                }
            }
        }
        ui.add_space(16.0);
    }

    fn row_ui(&mut self, ui: &mut Ui, row: &Row, compact: bool, show_note: bool) {
        let p = pal(ui);
        let margin = if compact { Margin::symmetric(12, 7) } else { Margin::symmetric(14, 12) };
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
            ui.horizontal(|ui| {
                kind_badge(ui, row, badge);
                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !compact {
                        // A fixed slot keeps versions and buttons in straight columns.
                        if narrow {
                            // Small window: the action takes only the room it needs, so names keep theirs.
                            ui.allocate_ui_with_layout(vec2(196.0, badge), Layout::right_to_left(Align::Center), |ui| self.action_ui(ui, row));
                        } else {
                            // `new_child` draws into the slot without moving this row's cursor again.
                            let (_, slot) = ui.allocate_space(vec2(196.0, badge));
                            let mut child = ui.new_child(UiBuilder::new().max_rect(slot).layout(Layout::right_to_left(Align::Center)));
                            self.action_ui(&mut child, row);
                        }
                        ui.add_space(6.0);
                    }
                    version_ui(ui, row, narrow, self.jobs.get(&row.name) == Some(&Job::Done));
                    ui.add_space(4.0);
                    let name = RichText::new(&row.name).font(font(if compact { 14.0 } else { 15.0 }, MEDIUM)).color(p.text);
                    let kind = RichText::new(kind_label(&row.kind)).size(12.0).color(p.dim);
                    if compact {
                        // One line: name, then where it came from.
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(name).truncate());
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
            if let Some(note) = row.note.as_deref().filter(|_| show_note) {
                let color = if row.status == Status::Error { p.err } else { p.dim };
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    ui.add(egui::Label::new(RichText::new(note).size(12.5).color(color)).wrap());
                });
            }
            match self.jobs.get(&row.name).cloned() {
                Some(Job::Failed(msg)) => {
                    ui.horizontal(|ui| {
                        ui.add_space(indent);
                        let w = (ui.available_width() - 80.0).max(40.0);
                        ui.scope(|ui| {
                            ui.set_max_width(w);
                            ui.add(egui::Label::new(RichText::new(format!("Update failed: {msg}")).size(12.5).color(p.err)).truncate());
                        });
                        let r = link_button(ui, "Show log", p.link, false);
                        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, format!("Show the log for {}", row.name)));
                        if r.clicked() {
                            self.log_open = true;
                            self.log_focus = Some(row.name.clone());
                            self.log_scroll = true;
                        }
                    });
                }
                Some(Job::Launched) => {
                    ui.horizontal(|ui| {
                        ui.add_space(indent);
                        ui.label(RichText::new("Finish in the terminal, then press Check again.").size(12.5).color(p.dim));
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
        card.end(ui);
    }

    /// The button (or job status) at the right end of a row.
    fn action_ui(&mut self, ui: &mut Ui, row: &Row) {
        let p = pal(ui);
        if matches!(row.status, Status::UpToDate | Status::Error) {
            return;
        }
        let busy = self.busy();
        let name = &row.name;
        match self.jobs.get(name).cloned() {
            Some(Job::Queued) => {
                status_label(ui, Icon::Clock, p.dim, "Waiting…");
                return;
            }
            Some(Job::Running) => {
                status_label(ui, Icon::Spinner, p.accent_fg, "Updating…");
                return;
            }
            Some(Job::Done) => {
                status_label(ui, Icon::Check, p.ok, if row.status == Status::NotInstalled { "Installed" } else { "Updated" });
                return;
            }
            Some(Job::Launched) => {
                status_label(ui, Icon::Terminal, p.dim, "Opened in terminal");
                return;
            }
            Some(Job::Failed(_)) | None => {}
        }
        let failed = matches!(self.jobs.get(name), Some(Job::Failed(_)));
        let install = row.status == Status::NotInstalled;
        let verb = if install { "Install" } else { "Update" };
        let hover = row.fix.clone().unwrap_or_default();
        // Screen readers get the full versions, which the pill may shorten.
        let versions = match (row.installed.as_deref(), row.latest.as_deref()) {
            (Some(a), Some(b)) => format!(" from {a} to {b}"),
            (None, Some(b)) => format!(", version {b}"),
            _ => String::new(),
        };
        match row.action() {
            Action::Run(cmd) => {
                let (label, icon) = if failed {
                    ("Retry", Icon::Refresh)
                } else if install {
                    ("Install", Icon::Plus)
                } else {
                    ("Update", Icon::Download)
                };
                let r = button_for(ui, label, &format!("{label} {name}{versions}"), Some(icon), Kind::Secondary, !busy);
                let r = if busy { r.on_hover_text("Wait for the current update to finish.") } else { r.on_hover_text(format!("Runs in the background:\n{hover}")) };
                if r.clicked() {
                    self.start_jobs(ui.ctx(), vec![(name.clone(), with_self(&cmd))]);
                }
            }
            Action::Terminal(cmd) => {
                let label = format!("{verb} in terminal");
                let r = button_for(ui, &label, &format!("{verb} {name}{versions} in a terminal"), Some(Icon::Terminal), Kind::Secondary, true)
                    .on_hover_text(format!("Opens a terminal, because this needs your password:\n{hover}"));
                if r.clicked() {
                    let opened = if self.demo.is_some() { Ok(()) } else { open_terminal(&cmd) };
                    match opened {
                        Ok(()) => {
                            self.jobs.insert(name.clone(), Job::Launched);
                        }
                        Err(e) => {
                            self.log.push((LogKind::Failed, now(), format!("{name}: {e}")));
                            self.log_open = true;
                        }
                    }
                }
            }
            Action::Open(url) => {
                let r = button_for(ui, "Open download page", &format!("Open the download page for {name}"), Some(Icon::External), Kind::Secondary, true)
                    .on_hover_text(&hover);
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
        if self.log_open {
            ui.add_space(2.0);
            // Never take more than about a third of the window, so the list stays usable.
            let max_h = (ui.ctx().content_rect().height() * 0.3 - 50.0).clamp(70.0, 200.0);
            let scroll = std::mem::take(&mut self.log_scroll);
            let focus = self.log_focus.clone();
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
                                        if scroll && focus.as_deref().is_some_and(|n| line.starts_with(&format!("{n} "))) {
                                            r.scroll_to_me(Some(Align::TOP));
                                        }
                                    }
                                    LogKind::Output => {
                                        ui.horizontal(|ui| {
                                            ui.add_space(62.0);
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

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.started {
            self.started = true;
            self.start_check(&ctx);
        }
        self.receive(&ctx);
        let p = pal(ui);

        // F5 or Ctrl+R checks again.
        let refresh = ctx.input(|i| i.key_pressed(egui::Key::F5) || (i.modifiers.command && i.key_pressed(egui::Key::R)));
        if refresh && !self.checking && !self.busy() {
            self.check_again(&ctx);
        }

        let background: Vec<(String, String)> = self
            .rows
            .iter()
            .filter(|r| r.status == Status::Update && !self.jobs.contains_key(&r.name))
            .filter_map(|r| match r.action() {
                Action::Run(cmd) => Some((r.name.clone(), with_self(&cmd))),
                _ => None,
            })
            .collect();

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(p.header).inner_margin(Margin { left: 22, right: 22, top: 18, bottom: 12 }))
            .show(ui, |ui| centered(ui, |ui| self.header(ui, &background)));

        if !self.log.is_empty() {
            egui::Panel::bottom("log")
                .frame(egui::Frame::new().fill(p.header).inner_margin(Margin { left: 22, right: 22, top: 6, bottom: 6 }))
                .show(ui, |ui| centered(ui, |ui| self.log_ui(ui)));
        }

        self.maybe_screenshot(&ctx);

        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                // Same 22 px gutter as the header; the scroll bar sits in it.
                let full = ui.available_rect_before_wrap().shrink2(vec2(22.0, 0.0));
                ui.scope_builder(UiBuilder::new().max_rect(full), |ui| centered(ui, |ui| self.body(ui)));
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

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

// ── Pieces ────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Secondary,
    /// Work in progress: full contrast, not clickable.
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
    let fade = |c: Color32| if dim { c.gamma_multiply(0.45) } else { c };
    let fg = fade(match kind {
        Kind::Primary => p.on_accent,
        Kind::Secondary => p.text,
        Kind::Busy => p.accent_fg,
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
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let (mut fill, stroke) = match kind {
            Kind::Primary => (if hovered { p.accent_hover } else { p.accent }, Stroke::NONE),
            Kind::Secondary => (if hovered { p.card_hover } else { p.chip }, Stroke::new(1.0, if hovered { p.faint } else { p.btn_border })),
            Kind::Busy => (p.accent.gamma_multiply(0.14), Stroke::new(1.0, p.accent.gamma_multiply(0.45))),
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
fn link_button(ui: &mut Ui, text: &str, color: Color32, external: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), font(13.5, MEDIUM), color);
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
            count_badge(ui, n, p.chip, p.dim, &plural(n, "app"));
        }
    });
    if !hint.is_empty() {
        ui.add(egui::Label::new(RichText::new(hint).size(12.5).color(hint_color)).wrap());
    }
    ui.add_space(4.0);
}

/// "Up to date" as a full-width bar that opens and closes the list.
fn collapsible_header(ui: &mut Ui, n: usize, open: bool) -> Response {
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
    let t = painter.layout_no_wrap("Up to date".into(), font(15.0, SEMIBOLD), p.text);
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

/// Coloured square with the app's first letter. The colour says where it came from.
fn kind_badge(ui: &mut Ui, row: &Row, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let fill = kind_color(&row.kind);
    ui.painter().rect_filled(rect, size * 0.28, fill);
    let letter: String = row.name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
    let g = ui.painter().layout_no_wrap(letter, font(size * 0.46, SEMIBOLD), Color32::WHITE);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, Color32::WHITE);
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

/// "flatpak user" → "Flatpak · user", "appimage, may self-update" → "AppImage · can update itself".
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
        out.push_str(if e == "may self-update" { "can update itself" } else { e });
    }
    out
}

/// Versions next to the action: a tinted "installed → latest" pill for updates, plain text otherwise.
/// Long build IDs drop the part both versions share; hover shows them in full.
fn version_ui(ui: &mut Ui, row: &Row, narrow: bool, done: bool) {
    let p = pal(ui);
    let installed = row.installed.as_deref().unwrap_or("");
    let latest = row.latest.as_deref().unwrap_or("");
    let max = if narrow { 12 } else { 18 };
    let fmt = |size: f32, fam: &str, color: Color32| egui::TextFormat { font_id: font(size, fam), color, valign: Align::Center, ..Default::default() };
    let mut job = LayoutJob::default();
    let full;
    match row.status {
        // Just updated: the new version, plain, until the re-check confirms it.
        Status::Update if done => {
            job.append(&elide(latest, max), 0.0, fmt(13.0, "", p.dim));
            full = format!("Updated to {latest}");
        }
        Status::Update => {
            if !narrow && !installed.is_empty() {
                let (a, b) = short_pair(installed, latest, max);
                job.append(&a, 0.0, fmt(13.0, "", p.dim));
                job.append("→", 7.0, fmt(13.0, "", p.dim));
                job.append(&b, 7.0, fmt(13.0, SEMIBOLD, p.accent_fg));
            } else {
                // Narrow: "… → new", cutting the end so the start of what changed stays visible.
                let (_, b) = short_pair(installed, latest, 40);
                job.append("… →", 0.0, fmt(13.0, "", p.dim));
                job.append(&elide(&b, max), 6.0, fmt(13.0, SEMIBOLD, p.accent_fg));
            }
            full = format!("Installed: {}\nLatest: {}", or_unknown(installed), or_unknown(latest));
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
            job.append(&elide(latest, max), 6.0, fmt(13.0, SEMIBOLD, p.text));
            full = format!("Latest: {latest}");
        }
        Status::UpToDate | Status::NoSource if !installed.is_empty() => {
            job.append(&elide(installed, max), 0.0, fmt(13.0, "", p.dim));
            full = format!("Installed: {installed}");
        }
        _ => return,
    }
    ui.add(egui::Label::new(job).selectable(false)).on_hover_text(full);
}

/// Shorten two long versions so the part that changed stays visible:
/// "2026.12.07.1821-8ccc24e8" / "2026.12.08.1245-89e405e2b" → "…07.1821-8ccc24e8" / "…08.1245-89e405e2b".
fn short_pair(a: &str, b: &str, max: usize) -> (String, String) {
    if a.chars().count() <= max && b.chars().count() <= max {
        return (a.to_string(), b.to_string());
    }
    let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    // Cut after the last separator inside the shared part, so we don't split a number.
    let cut = a.chars().take(common).collect::<Vec<_>>().iter().rposition(|c| matches!(c, '.' | '-' | '+' | '_' | '~')).map(|i| i + 1).unwrap_or(0);
    let trim = |s: &str| -> String {
        let rest: String = s.chars().skip(cut).collect();
        let rest = if cut >= 4 { format!("…{rest}") } else { s.to_string() };
        elide_middle(&rest, max)
    };
    (trim(a), trim(b))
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
fn status_label(ui: &mut Ui, icon: Icon, color: Color32, text: &str) -> Response {
    ui.horizontal(|ui| {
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
    .response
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
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 15.0, p.err);
                paint_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(14.0)), Icon::Alert, p.on_status, 2.2);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.add(egui::Label::new(RichText::new(msg).font(font(14.0, MEDIUM)).color(p.text)).wrap());
                    ui.label(RichText::new("Fix it in your tracked apps file, then press Check again.").size(12.5).color(p.dim));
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
    match Command::new("sh").arg("-c").arg(format!("{cmd} 2>&1")).stdin(Stdio::null()).output() {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            // Drop curl's progress-bar lines.
            let clean: Vec<&str> = text
                .split(['\n', '\r'])
                .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#') && !l.trim_end().ends_with('%'))
                .collect();
            (out.status.success(), clean.join("\n"))
        }
        Err(e) => (false, e.to_string()),
    }
}

fn open_terminal(cmd: &str) -> Result<(), String> {
    let script = format!("{cmd}; echo; printf 'Finished. Press Enter to close...'; read -r _");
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
            Row::new("Bazzite system image", "system").versions("45.20261205", "45.20261207", false).fix("ujust update"),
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
        rows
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
        jobs.insert("Broken Example".into(), Job::Failed("curl: (22) The requested URL returned error: 404".into()));
        *batch = (2, 4);
        log.push((LogKind::Done, "07:42".into(), "Firefox updated".into()));
        log.push((LogKind::Output, String::new(), "Installed the new version of Firefox.".into()));
        log.push((LogKind::Failed, "07:42".into(), "Broken Example failed to update".into()));
        log.push((LogKind::Output, String::new(), "Downloading broken-example-1.1.0.AppImage".into()));
        log.push((LogKind::Output, String::new(), "curl: (22) The requested URL returned error: 404".into()));
    }
}
