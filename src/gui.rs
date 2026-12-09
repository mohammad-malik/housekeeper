//! The window version of upcheck: the same checks, with a button per app.

use crate::config;
use crate::model::{Action, Row, Status};
use eframe::egui::{self, Align, Color32, Layout, RichText};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

pub fn run() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Check for Updates")
            .with_app_id("upcheck")
            .with_inner_size([860.0, 680.0])
            .with_min_inner_size([520.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native("upcheck", options, Box::new(|_cc| Ok(Box::new(Gui::new()))))
        .map_err(|e| e.to_string())
}

enum Msg {
    Checked(Result<Vec<Row>, String>),
    JobDone { name: String, ok: bool, output: String },
}

#[derive(Clone, PartialEq)]
enum Job {
    Running,
    Done,
    Failed,
    Launched,
}

struct Gui {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    rows: Vec<Row>,
    error: Option<String>,
    checking: bool,
    started: bool,
    containers: bool,
    show_ok: bool,
    jobs: HashMap<String, Job>,
    log: Vec<String>,
    checked_at: Option<String>,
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
            started: false,
            containers: false,
            show_ok: false,
            jobs: HashMap::new(),
            log: vec![],
            checked_at: None,
        }
    }

    fn start_check(&mut self, ctx: &egui::Context) {
        if self.checking {
            return;
        }
        self.checking = true;
        let (tx, ctx, boxes) = (self.tx.clone(), ctx.clone(), self.containers);
        std::thread::spawn(move || {
            let result = config::load().map(|cfg| crate::collect(&cfg, boxes));
            let _ = tx.send(Msg::Checked(result));
            ctx.request_repaint();
        });
    }

    /// Run background actions one after another, then check again.
    fn start_jobs(&mut self, ctx: &egui::Context, items: Vec<(String, String)>) {
        for (name, _) in &items {
            self.jobs.insert(name.clone(), Job::Running);
        }
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            for (name, cmd) in items {
                let (ok, output) = run_shell(&cmd);
                let _ = tx.send(Msg::JobDone { name, ok, output });
                ctx.request_repaint();
            }
        });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let mut recheck = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Checked(Ok(rows)) => {
                    self.rows = rows;
                    self.error = None;
                    self.checking = false;
                    self.checked_at = Some(now());
                    self.jobs.retain(|_, j| *j == Job::Running);
                }
                Msg::Checked(Err(e)) => {
                    self.error = Some(e);
                    self.checking = false;
                }
                Msg::JobDone { name, ok, output } => {
                    self.log.push(format!("── {name}: {}", if ok { "done" } else { "failed" }));
                    self.log.extend(output.lines().map(str::to_string));
                    self.jobs.insert(name, if ok { Job::Done } else { Job::Failed });
                    if !self.jobs.values().any(|j| *j == Job::Running) {
                        recheck = true;
                    }
                }
            }
        }
        if recheck {
            self.start_check(ctx);
        }
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, row: &Row) {
        let v = ui.visuals().clone();
        egui::Frame::group(ui.style()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&row.name).strong().size(15.0));
                    ui.label(RichText::new(&row.kind).weak().small());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.action_button(ui, row);
                    ui.add_space(8.0);
                    let installed = row.installed.as_deref().unwrap_or("?");
                    let latest = row.latest.as_deref().unwrap_or("?");
                    match row.status {
                        Status::Update => {
                            ui.label(RichText::new(latest).strong().color(v.warn_fg_color));
                            ui.label("→");
                            ui.label(RichText::new(installed).weak());
                        }
                        Status::NotInstalled | Status::Unknown => {
                            ui.label(format!("latest {latest}"));
                        }
                        Status::UpToDate | Status::NoSource => {
                            ui.label(RichText::new(row.installed.as_deref().unwrap_or("")).weak());
                        }
                        Status::Error => {}
                    }
                });
            });
            if let Some(note) = &row.note {
                let color = if row.status == Status::Error { v.error_fg_color } else { v.weak_text_color() };
                ui.label(RichText::new(note).small().color(color));
            }
        });
    }

    fn action_button(&mut self, ui: &mut egui::Ui, row: &Row) {
        if matches!(row.status, Status::UpToDate | Status::Error) {
            return;
        }
        match self.jobs.get(&row.name) {
            Some(Job::Running) => {
                ui.spinner();
                return;
            }
            Some(Job::Done) => {
                ui.label(RichText::new("✔ Done").color(Color32::from_rgb(60, 170, 90)));
                return;
            }
            Some(Job::Failed) => {
                ui.label(RichText::new("✖ Failed, see log").color(ui.visuals().error_fg_color));
                return;
            }
            Some(Job::Launched) => {
                ui.label(RichText::new("Opened in terminal").weak());
                return;
            }
            None => {}
        }
        let verb = if row.status == Status::NotInstalled { "Install" } else { "Update" };
        let hover = row.fix.clone().unwrap_or_default();
        match row.action() {
            Action::Run(cmd) => {
                if ui.button(verb).on_hover_text(&hover).clicked() {
                    self.start_jobs(ui.ctx(), vec![(row.name.clone(), with_self(&cmd))]);
                }
            }
            Action::Terminal(cmd) => {
                if ui.button(format!("{verb}…")).on_hover_text(format!("Opens a terminal (asks for your password):\n{hover}")).clicked() {
                    match open_terminal(&cmd) {
                        Ok(()) => {
                            self.jobs.insert(row.name.clone(), Job::Launched);
                        }
                        Err(e) => self.log.push(format!("── {}: {e}", row.name)),
                    }
                }
            }
            Action::Open(url) => {
                if ui.button("Open page").on_hover_text(&hover).clicked() {
                    let _ = Command::new("xdg-open").arg(&url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
                }
            }
            Action::None => {}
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

        let count = |s: Status| self.rows.iter().filter(|r| r.status == s).count();
        let updates = count(Status::Update);
        let background: Vec<(String, String)> = self
            .rows
            .iter()
            .filter(|r| r.status == Status::Update && !self.jobs.contains_key(&r.name))
            .filter_map(|r| match r.action() {
                Action::Run(cmd) => Some((r.name.clone(), with_self(&cmd))),
                _ => None,
            })
            .collect();

        egui::Panel::top("header").show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let title = if self.checking && self.rows.is_empty() {
                        "Checking…".to_string()
                    } else if updates == 0 {
                        "Everything is up to date".to_string()
                    } else {
                        format!("{updates} update{} available", if updates == 1 { "" } else { "s" })
                    };
                    ui.heading(RichText::new(title).strong());
                    let sub = match (&self.checked_at, self.checking) {
                        (_, true) => "Checking Flatpak, system, Homebrew, AppImages and tracked apps…".to_string(),
                        (Some(t), false) => format!("Last checked {t}"),
                        (None, false) => String::new(),
                    };
                    ui.label(RichText::new(sub).weak());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let check = ui.add_enabled(!self.checking, egui::Button::new("⟳ Check again"));
                    if check.clicked() {
                        self.start_check(&ctx);
                    }
                    if self.checking {
                        ui.spinner();
                    }
                    if !background.is_empty() {
                        let n = background.len();
                        if ui
                            .button(RichText::new(format!("Update all ({n})")).strong())
                            .on_hover_text("Runs every update that needs no password. System and container updates have their own buttons.")
                            .clicked()
                        {
                            self.start_jobs(&ctx, background.clone());
                        }
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.containers, "Include Distrobox containers")
                    .on_hover_text("Starts stopped containers to check them. Takes longer.");
                ui.checkbox(&mut self.show_ok, "Show up-to-date apps");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.link("Edit tracked apps").on_hover_text(config::config_path().display().to_string()).clicked() {
                        let _ = Command::new("xdg-open").arg(config::config_path()).spawn();
                    }
                });
            });
            ui.add_space(6.0);
        });

        if !self.log.is_empty() {
            egui::Panel::bottom("log").resizable(true).show(ui, |ui| {
                egui::CollapsingHeader::new("Activity log").default_open(false).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(160.0).stick_to_bottom(true).show(ui, |ui| {
                        for l in &self.log {
                            ui.label(RichText::new(l).monospace().small());
                        }
                    });
                });
            });
        }

        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(e) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            let rows = self.rows.clone();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let sections = [
                    (Status::Update, "Updates"),
                    (Status::NotInstalled, "Tracked but not installed"),
                    (Status::Unknown, "Installed version unknown"),
                    (Status::NoSource, "No update source: add it under “Edit tracked apps”"),
                    (Status::Error, "Couldn't check"),
                    (Status::UpToDate, "Up to date"),
                ];
                for (status, title) in sections {
                    let list: Vec<&Row> = rows.iter().filter(|r| r.status == status).collect();
                    if list.is_empty() {
                        continue;
                    }
                    if status == Status::UpToDate && !self.show_ok {
                        ui.add_space(10.0);
                        ui.label(RichText::new(format!("{} apps are up to date.", list.len())).weak());
                        continue;
                    }
                    ui.add_space(12.0);
                    ui.label(RichText::new(format!("{title} ({})", list.len())).strong().size(13.0));
                    ui.add_space(4.0);
                    for row in list {
                        self.row_ui(ui, row);
                        ui.add_space(4.0);
                    }
                }
            });
        });
    }
}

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
