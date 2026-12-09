//! Drawing the window, with gpui-component's shadcn-style parts.

use super::logic::*;
use super::*;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{Field, Form as FormLayout};
use gpui_kit::component::input::Input;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

/// The content column's widest width, so long lines stay readable in a big window.
const COLUMN: f32 = 880.;

/// Wraps a gpui-kit Lucide icon that the component enum doesn't list.
fn lucide(name: Lucide) -> Icon {
    Icon::new(name)
}

impl Render for Gui {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A focused control that went away (a closed form, a finished button) leaves nothing
        // focused, and the shortcuts with it: follow_focus hands focus back to the window.
        self.follow_focus(window, cx);
        self.reveal_row(window);
        let theme = cx.theme();
        let (bg, fg, border) = (theme.background, theme.foreground, theme.border);
        let width = window.viewport_size().width;
        let background = self.background();
        let header = match self.view {
            Page::Updates => self.header(&background, width, cx).into_any_element(),
            Page::Manage => self.manage_header(cx).into_any_element(),
        };
        let body = match self.view {
            Page::Updates => self.body(&background, width, cx).into_any_element(),
            Page::Manage => self.manage_body(window, cx).into_any_element(),
        };
        v_flex()
            .id("upcheck")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_check_again))
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_line_up))
            .on_action(cx.listener(Self::on_line_down))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_top))
            .on_action(cx.listener(Self::on_bottom))
            .size_full()
            .bg(bg)
            .text_color(fg)
            .text_sm()
            .child(div().w_full().border_b_1().border_color(border).child(column().px_6().pt_5().pb_4().child(header)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(div().id("body").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(column().px_6().py_5().child(body)))
                    .vertical_scrollbar(&self.scroll),
            )
            // On both pages, so a running update stays in sight while managing apps.
            .when(!self.log.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(border)
                        .track_focus(&self.log_handle)
                        .child(column().px_6().py_2().child(self.log_panel(window, cx))),
                )
            })
    }
}

/// A centred column no wider than `COLUMN`.
fn column() -> Div {
    div().w_full().max_w(px(COLUMN)).mx_auto()
}

/// Green for "done" text: the theme's in dark mode, a darker one on white so it reads (4.5:1).
fn ok_color(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() { theme.success } else { gpui_kit::rgb(0x15803d).into() }
}

/// Red for failure text: the theme's in dark mode, a darker one on white so it reads (4.5:1).
fn bad_color(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() { theme.danger } else { gpui_kit::rgb(0xb91c1c).into() }
}

/// A one-line result of the last change (an app ticked, an editor opened), read out when it changes.
fn note_line(failed: bool, note: String, cx: &App) -> Div {
    let theme = cx.theme();
    let (icon, color) = if failed { (IconName::CircleAlert, bad_color(cx)) } else { (IconName::CircleCheck, ok_color(cx)) };
    h_flex()
        .gap_2()
        .items_start()
        .child(Icon::new(icon).size(px(16.)).flex_shrink_0().mt_0p5().text_color(color))
        .child(LiveRegion::new("manage-note", note).flex_1().min_w_0().text_color(if failed { color } else { theme.muted_foreground }))
}

/// Grey text on a tinted background (a pill, the log panel, the error banner): the theme's muted
/// grey in dark mode, a darker one in light mode so it keeps 4.5:1 on the tint.
fn quiet_color(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() { theme.muted_foreground } else { gpui_kit::rgb(0x525252).into() }
}

/// The accent for the version an update brings: the theme's blue, darker in light mode (4.5:1 on a pill).
fn accent_color(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() { theme.blue } else { gpui_kit::rgb(0x1d4ed8).into() }
}

/// Small grey text.
fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_xs().text_color(cx.theme().muted_foreground).child(text.into())
}

impl Gui {
    // ── Header ────────────────────────────────────────────────────────────────

    fn header(&self, background: &[Work], width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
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

        enum Tile {
            Spin,
            Ring(f32),
            Icon(Icon),
        }
        let accent = theme.primary;
        let (tile, tile_bg, tile_fg) = if let Some(f) = progress {
            (Tile::Ring(f), theme.secondary, accent)
        } else if first_check || verifying || rechecking || busy {
            (Tile::Spin, theme.secondary, theme.muted_foreground)
        } else if self.error.is_some() {
            (Tile::Icon(Icon::new(IconName::TriangleAlert)), theme.danger.opacity(0.12), bad_color(cx))
        } else if pending > 0 {
            (Tile::Icon(lucide(Lucide::Download)), theme.primary, theme.primary_foreground)
        } else if missing > 0 {
            (Tile::Icon(Icon::new(IconName::Plus)), theme.secondary, theme.muted_foreground)
        } else if unverified > 0 {
            (Tile::Icon(Icon::new(IconName::Check)), theme.secondary, theme.muted_foreground)
        } else {
            (Tile::Icon(Icon::new(IconName::Check)), theme.success.opacity(0.14), ok_color(cx))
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
            format!("{doing} {}…", elide(&current, 28))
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
        let failed_text = (failed > 0).then(|| match self.jobs.iter().find(|(_, j)| matches!(j, Job::Failed { .. })) {
            Some((n, _)) if failed == 1 && is_install(n) => "1 install failed".to_string(),
            _ => format!("{} failed", plural(failed, "update")),
        });
        let n = background.len();
        // One app to run: its row's own button is the primary one, so the header needs none.
        // A broken config makes every `upcheck get` fail, so offer no update buttons over its stale rows.
        let header_primary = n > 1 && !busy && self.error.is_none();
        let narrow = width < px(if header_primary || busy { 740. } else { 680. });

        let tile_el = div().size(px(44.)).flex_shrink_0().rounded_lg().bg(tile_bg).flex().items_center().justify_center().map(|d| match tile {
            Tile::Spin => d.child(Spinner::new().color(tile_fg)),
            Tile::Ring(f) => d.child(ProgressCircle::new("batch").value(f.max(0.04) * 100.).color(tile_fg).size(px(22.)).accessibility_label(format!("{done} of {all} done"))),
            Tile::Icon(i) => d.child(i.size(px(20.)).text_color(tile_fg)),
        });

        let bad = bad_color(cx);
        let titles = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(LiveRegion::new("title", title).text_lg().font_semibold().truncate())
                    .when(pending > 0 && !first_check && !busy && self.error.is_none(), |d| {
                        d.child(Tag::primary().rounded_full().child(pending.to_string()))
                    }),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .text_color(theme.muted_foreground)
                    .when_some(failed_text, |d, f| {
                        d.child(LiveRegion::new("failed-count", f).flex_shrink_0().font_medium().text_color(bad)).child(div().flex_shrink_0().px_1p5().child("·"))
                    })
                    .child(LiveRegion::new("subtitle", subtitle).min_w_0().truncate()),
            );

        // Buttons on the right, in reading order for Tab.
        let checking = self.checking;
        let check_tip = if busy {
            "Available when the updates finish."
        } else if checking {
            "Checking for updates…"
        } else {
            "Check every app again (F5)"
        };
        let check = (!first_check).then(|| {
            Button::new("check-again")
                .outline()
                .icon(IconName::RefreshCw)
                .when(!narrow, |b| b.label(if checking { "Checking…" } else { "Check again" }))
                .loading(checking)
                .disabled(busy)
                .tooltip(check_tip)
                .accessibility_label(if checking { "Checking for updates" } else { "Check again" })
                .on_click(cx.listener(|this, _, _, cx| this.check_again(cx)))
        });
        let primary = header_primary.then(|| {
            let label = if n == pending { "Update all".to_string() } else { format!("Update {}", plural(n, "app")) };
            let password = if background.iter().any(|t| t.admin) { " Asks for your password once." } else { "" };
            let hover = if checking {
                "Available when the check finishes.".to_string()
            } else if n == pending {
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
            let tasks = background.to_vec();
            Button::new("update-all")
                .primary()
                .icon(lucide(Lucide::Download))
                .label(label)
                .disabled(checking)
                .tooltip(hover)
                .on_click(cx.listener(move |this, _, window, cx| this.start_jobs(tasks.clone(), window, cx)))
        });
        let count = progress.map(|_| format!("{} of {all}", (done + 1).min(all)));
        let actions = h_flex()
            .flex_shrink_0()
            .gap_2()
            .when_some(count, |d, c| d.child(div().font_medium().text_color(theme.muted_foreground).child(c)))
            .children(check)
            .children(primary);

        let containers = self.containers;
        let distrobox = Switch::new("distrobox")
            .checked(containers)
            .label("Include Distrobox containers")
            .disabled(busy)
            .tooltip(if busy {
                "Available when the updates finish."
            } else {
                "Also checks the apps inside your Distrobox containers. Starts stopped containers, so the check takes longer."
            })
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                this.containers = *on;
                this.start_check(cx);
            }));

        v_flex()
            .gap_4()
            .child(h_flex().gap_4().child(tile_el).child(titles).child(actions))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_color(theme.muted_foreground).child(distrobox))
                    .child(
                        Button::new("manage")
                            .ghost()
                            .small()
                            .icon(IconName::Settings2)
                            .label("Manage apps")
                            .tooltip("Choose which apps are checked, or add one")
                            .on_click(cx.listener(|this, _, window, cx| this.set_page(Page::Manage, window, cx))),
                    ),
            )
    }

    // ── Updates list ──────────────────────────────────────────────────────────

    fn body(&self, background: &[Work], width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let mut out = v_flex().gap_6();
        if let Some(e) = self.error.clone() {
            // "Edit tracked apps" says here whether an editor opened.
            let note = self.manage_note.clone().map(|(failed, n)| note_line(failed, n, cx));
            out = out.child(v_flex().gap_3().child(error_banner(&e, cx)).children(note));
        }
        if self.checking && self.rows.is_empty() {
            if self.error.is_none() {
                out = out.child(skeleton(cx));
            }
            return out;
        }
        if self.rows.is_empty() {
            return out;
        }
        let solo = self.solo(background);
        let rows = self.rows.clone();
        let attention = rows.iter().any(|r| r.status != Status::UpToDate);
        if !attention && self.error.is_none() {
            let sub = if rows.len() == 1 { "Your app has the latest version.".to_string() } else { format!("All {} apps have the latest version.", rows.len()) };
            out = out.child(
                v_flex()
                    .items_center()
                    .gap_3()
                    .py_8()
                    .child(
                        div()
                            .size(px(56.))
                            .rounded_full()
                            .bg(theme.success.opacity(0.14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::Check).size(px(26.)).text_color(ok_color(cx))),
                    )
                    .child(div().text_color(theme.muted_foreground).child(sub)),
            );
        }

        let sections = [
            (Status::Update, "Updates", ""),
            (Status::NotInstalled, "Not installed", ""),
            (Status::Unknown, "Installed version unknown", "upcheck can't read which version is installed."),
            (Status::NoSource, "No update source", "Add a source under “Manage apps” to check these."),
            (Status::Error, "Couldn't check", ""),
        ];
        let narrow = width < px(720.);
        for (status, title, hint) in sections {
            let list: Vec<&Row> = rows.iter().filter(|r| r.status == status).collect();
            if list.is_empty() {
                continue;
            }
            // When every row says the same thing (say, a rate limit), say it once.
            let shared = list.len() > 1 && list[0].note.is_some() && list.iter().all(|r| r.note == list[0].note);
            let any_note = list.iter().any(|r| r.note.is_some());
            let hint = match &list[0].note {
                // "No update source" always says how to add one.
                Some(n) if shared && status == Status::NoSource => format!("{n} {hint}"),
                Some(n) if shared => n.clone(),
                _ if any_note && status != Status::NoSource => String::new(),
                _ => hint.to_string(),
            };
            let count = if status == Status::Update { 0 } else { list.len() };
            // One action column per section, as wide as its widest button, so versions line up.
            // In a narrow window each row fits only what it shows now.
            let slot = list.iter().map(|r| self.slot_width(r, !narrow)).fold(0.0, f32::max);
            let items: Vec<AnyElement> = list
                .iter()
                .map(|r| {
                    let slot = if narrow { self.slot_width(r, false) } else { slot };
                    self.row(r, false, !shared, slot, narrow, solo.as_deref() == Some(r.name.as_str()), cx).into_any_element()
                })
                .collect();
            out = out.child(v_flex().gap_2().child(section_header(title, count, &hint, cx)).child(card(items, cx)));
        }

        let ok: Vec<&Row> = rows.iter().filter(|r| r.status == Status::UpToDate).collect();
        if !ok.is_empty() {
            // Open by default when there's nothing else to look at.
            let open = self.show_ok.unwrap_or(!attention);
            // With nothing else to show, the header already says "up to date": don't say it again.
            let title = if attention { "Up to date" } else { "Your apps" };
            let n = ok.len();
            let toggle = move |this: &mut Gui, _: &ClickEvent, _: &mut Window, cx: &mut Context<Gui>| {
                this.show_ok = Some(!open);
                cx.notify();
            };
            let label = format!("{} the {} that {} up to date", if open { "Hide" } else { "Show" }, plural(n, "app"), if n == 1 { "is" } else { "are" });
            let head = h_flex()
                .id("uptodate-head")
                .gap_3()
                .px_4()
                .py_3()
                .cursor_pointer()
                .hover(|s| s.bg(theme.secondary.opacity(0.6)))
                .on_click(cx.listener(toggle))
                .child(Icon::new(IconName::CircleCheck).size(px(18.)).text_color(ok_color(cx)))
                .child(div().font_medium().child(title))
                .child(Tag::secondary().rounded_full().child(n.to_string()))
                .child(div().flex_1())
                .child(
                    Button::new("uptodate-toggle")
                        .ghost()
                        .small()
                        .label(if open { "Hide" } else { "Show" })
                        .icon(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                        .accessibility_label(label)
                        .on_click(cx.listener(toggle)),
                );
            let mut items = vec![head.into_any_element()];
            if open {
                items.extend(ok.iter().map(|r| self.row(r, true, false, 0.0, narrow, false, cx).into_any_element()));
            }
            out = out.child(card(items, cx));
        }
        out
    }

    /// What the action column shows: a button (`None` colour) or a job's state.
    fn action_view(&self, row: &Row) -> Option<(ActionLook, String)> {
        if matches!(row.status, Status::UpToDate | Status::Error) {
            return None;
        }
        // A broken config makes these rows stale and every `upcheck get` fail: show only jobs already under way.
        if self.error.is_some() && !self.jobs.get(&row.name).is_some_and(Job::active) {
            return None;
        }
        let install = row.status == Status::NotInstalled;
        match self.jobs.get(&row.name) {
            Some(Job::Queued) => Some((ActionLook::Waiting, "Waiting…".into())),
            Some(Job::Running) => Some((ActionLook::Running, if install { "Installing…" } else { "Updating…" }.into())),
            Some(Job::Done) => Some((ActionLook::Done, if install { "Installed" } else { "Updated" }.into())),
            Some(Job::Launched) => Some((ActionLook::Launched, "Opened in terminal".into())),
            Some(Job::Failed { .. }) => button_view(row, true).map(|(k, t)| (ActionLook::Button(k), t)),
            None => button_view(row, false).map(|(k, t)| (ActionLook::Button(k), t)),
        }
    }

    /// Width of a row's action column: room for what it shows now and for its button,
    /// so the column doesn't jump as a job moves through its states.
    fn slot_width(&self, row: &Row, steady: bool) -> f32 {
        // About 7.5 px a character at 14 px, plus the icon and padding.
        let width = |t: &str| t.chars().count() as f32 * 7.4 + 46.0;
        let now = match self.action_view(row) {
            Some((_, t)) => width(&t),
            None => return 0.0,
        };
        let idle = if steady { button_view(row, false).map_or(0.0, |(_, t)| width(&t)) } else { 0.0 };
        now.max(idle).min(200.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn row(&self, row: &Row, compact: bool, show_note: bool, slot: f32, narrow: bool, solo: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let quiet = quiet_color(cx);
        let job = self.jobs.get(&row.name).cloned();
        let note = row_note(row).filter(|_| show_note);
        let done = job == Some(Job::Done);
        let icon_size = if compact { 28. } else { 36. };
        let max = if narrow { 12 } else { 18 };
        let (versions, full) = versions(row, max, done, narrow);
        let name_line = |d: Div| {
            // A narrow row has little room: let a long name take a second line before cutting it.
            let name = div().font_medium().map(|n| if narrow && !compact { n.line_height(px(18.)).line_clamp(2) } else { n.truncate() }).child(row.name.clone());
            let kind = div().text_xs().text_color(quiet).truncate().child(kind_label(&row.kind));
            if compact {
                d.child(h_flex().gap_2().min_w_0().child(name.flex_shrink(1.)).child(kind.flex_shrink_0().max_w(px(220.))))
            } else {
                d.child(v_flex().min_w_0().child(name).child(kind))
            }
        };
        let action = self.action(row, solo, cx);
        let main = h_flex()
            .gap_3()
            .child(app_icon(&row.name, &row.kind, row.icon.clone(), icon_size, false, cx))
            .child(name_line(div().flex_1().min_w_0()))
            .child(version_view(&row.name, versions, full, cx))
            .when(slot > 0.0, |d| d.child(h_flex().flex_shrink_0().justify_end().w(px(slot)).children(action)));
        let indent = px(icon_size + 12.);
        let failed = match &job {
            Some(Job::Failed { reason, log_at }) => {
                let what = if row.status == Status::NotInstalled { "Install failed" } else { "Update failed" };
                let at = *log_at;
                let bad = bad_color(cx);
                let name = row.name.clone();
                Some(
                    h_flex()
                        .pl(indent)
                        .gap_2()
                        .min_w_0()
                        .child(Icon::new(IconName::CircleX).size(px(14.)).flex_shrink_0().text_color(bad))
                        .child(div().min_w_0().truncate().text_xs().text_color(bad).child(format!("{what}: {reason}")))
                        .child(
                            Button::new(SharedString::from(format!("log-{}", row.name)))
                                .link()
                                .xsmall()
                                .label("Show log")
                                .accessibility_label(format!("Show the log for {}", row.name))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.show_row_log(&name, at);
                                    // Page Up and Down scroll the log straight away.
                                    window.focus(&this.activity_focus, cx);
                                    cx.notify();
                                })),
                        ),
                )
            }
            _ => None,
        };
        let launched = matches!(job, Some(Job::Launched)).then(|| {
            let hint = if self.busy() {
                "Finish in the terminal. The list refreshes when the other updates finish."
            } else {
                "Finish in the terminal, then press Check again."
            };
            div().pl(indent).text_xs().text_color(quiet).child(hint)
        });
        // Each row records where it is drawn, and notices focus inside it (not a stop of its own),
        // so "Show log" and Tab can scroll it into view.
        let key = format!("row:{}", row.name);
        let (track, focus) = (track_bounds(&self.row_bounds, key.clone()), self.row_handle(&key, cx));
        v_flex()
            .id(SharedString::from(format!("row-{}", row.name)))
            .relative()
            .track_focus(&focus)
            .tab_stop(false)
            .child(track)
            .px_4()
            .py(px(if compact { 8. } else { 12. }))
            .gap_1()
            .hover(|s| s.bg(theme.secondary.opacity(0.35)))
            .child(main)
            .when_some(note, |d, n| d.child(div().pl(indent).text_xs().text_color(quiet).child(n)))
            .children(failed)
            .children(launched)
    }

    /// The button (or job state) at the right end of a row.
    fn action(&self, row: &Row, solo: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let (look, label) = self.action_view(row)?;
        let name = row.name.clone();
        let state = |icon: AnyElement, color: Hsla, text: String| {
            h_flex().gap_1p5().text_color(color).font_medium().child(icon).child(text).into_any_element()
        };
        let small = |i: IconName| Icon::new(i).size(px(15.)).into_any_element();
        let kind = match look {
            ActionLook::Waiting => return Some(state(lucide(Lucide::Clock).size(px(15.)).into_any_element(), quiet_color(cx), label)),
            ActionLook::Running => return Some(state(Spinner::new().small().color(theme.primary).into_any_element(), theme.foreground, label)),
            ActionLook::Done => return Some(state(small(IconName::CircleCheck), ok_color(cx), label)),
            ActionLook::Launched => return Some(state(small(IconName::SquareTerminal), quiet_color(cx), label)),
            ActionLook::Button(k) => k,
        };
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
        let icon: Icon = match kind {
            ButtonKind::Update => lucide(Lucide::Download),
            ButtonKind::Install => Icon::new(IconName::Plus),
            ButtonKind::Retry => Icon::new(IconName::RotateCw),
            ButtonKind::Terminal => Icon::new(IconName::SquareTerminal),
            ButtonKind::Open => Icon::new(IconName::ExternalLink),
        };
        let mut b = Button::new(SharedString::from(format!("act-{name}"))).small().icon(icon).label(label.clone());
        // The one thing left to do gets the filled primary button, since the header shows none.
        b = if solo { b.primary() } else { b.outline() };
        let row_c = row.clone();
        let b = match row.action() {
            Action::Run(_) | Action::Admin(_) => {
                let admin = matches!(row.action(), Action::Admin(_));
                // A check under way may change this row, so wait for it.
                let tip = if busy {
                    "Wait for the current update to finish.".to_string()
                } else if self.checking {
                    "Available when the check finishes.".to_string()
                } else {
                    let how = if admin { "Asks for your password, then runs here" } else { "Runs in the background" };
                    format!("{how}:\n{hover}")
                };
                b.disabled(busy || self.checking).tooltip(tip).accessibility_label(format!("{label} {name}{versions}"))
            }
            Action::Terminal(_) => b
                .tooltip(format!("Opens a terminal, because this needs your password:\n{hover}"))
                .accessibility_label(format!("{verb} {name}{versions} in a terminal")),
            Action::Open(_) => b.tooltip(hover).accessibility_label(format!("Open the download page for {name}")),
            Action::None => return None,
        };
        Some(b.on_click(cx.listener(move |this, _, window, cx| this.act(&row_c, window, cx))).into_any_element())
    }

    // ── Activity log ──────────────────────────────────────────────────────────

    fn log_panel(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let last = self.log.iter().rev().find(|(k, _, _)| *k != LogKind::Output).cloned();
        let open = self.log_open;
        let summary = last.as_ref().map(|(_, _, t)| format!(". Latest: {t}")).unwrap_or_default();
        let head = h_flex()
            .gap_3()
            .child(
                Button::new("activity")
                    .track_focus(&self.activity_focus)
                    .ghost()
                    .small()
                    .icon(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .label("Activity")
                    .accessibility_label(format!("{} activity{summary}", if open { "Hide" } else { "Show" }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // An ordinary open shows the latest lines, with the keys on the log.
                        this.log_open = !open;
                        this.log_focus = None;
                        if !open {
                            this.log_scroll.scroll_to_bottom();
                            window.focus(&this.activity_focus, cx);
                        }
                        cx.notify();
                    })),
            )
            .when(!open, |d| {
                d.when_some(last, |d, (kind, time, text)| {
                    let c = if kind == LogKind::Failed { bad_color(cx) } else { theme.muted_foreground };
                    d.child(div().flex_1().min_w_0().truncate().text_xs().text_color(c).child(format!("{time}  {text}")))
                })
            });
        // Never take more than about a third of the window (less in a short one), so the list stays usable.
        let h = window.viewport_size().height / px(1.);
        let max_h = (h * if h < 520. { 0.22 } else { 0.3 } - 40.).clamp(74., 220.);
        // Times and output sit on the panel's tint.
        let quiet = quiet_color(cx);
        let mut groups: Vec<Div> = vec![];
        for (kind, time, line) in &self.log {
            match kind {
                LogKind::Done | LogKind::Failed => {
                    let (icon, c) = if *kind == LogKind::Done { (IconName::CircleCheck, ok_color(cx)) } else { (IconName::CircleX, bad_color(cx)) };
                    groups.push(
                        v_flex().pb_2().child(
                            h_flex()
                                .gap_2()
                                .items_start()
                                .child(div().w(px(40.)).flex_shrink_0().text_xs().text_color(quiet).child(time.clone()))
                                .child(Icon::new(icon).size(px(14.)).flex_shrink_0().mt_0p5().text_color(c))
                                .child(div().flex_1().min_w_0().font_medium().text_color(c).child(line.clone())),
                        ),
                    );
                }
                LogKind::Output => {
                    // Lined up under the heading text: time (40) + gap (8) + icon (14) + gap (8).
                    let out = div().pl(px(70.)).font_family(theme.mono_font_family.clone()).text_xs().text_color(quiet).child(line.clone());
                    match groups.last_mut() {
                        Some(g) => *g = std::mem::replace(g, v_flex()).child(out),
                        None => groups.push(v_flex().child(out)),
                    }
                }
            }
        }
        v_flex().gap_1().child(head).when(open, |d| {
            d.child(
                div()
                    .relative()
                    .mb_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary.opacity(0.4))
                    .child(div().id("log").max_h(px(max_h)).overflow_y_scroll().track_scroll(&self.log_scroll).px_3().py_2().children(groups))
                    .vertical_scrollbar(&self.log_scroll),
            )
        })
    }

    // ── Manage apps ───────────────────────────────────────────────────────────

    fn manage_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let path = config::config_path();
        let sub = if self.checking { "Checking again…" } else { "Untick an app to stop checking it. Changes are saved to sources.toml." };
        h_flex()
            .gap_4()
            .child(
                Button::new("back")
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .tooltip("Back to updates (Esc)")
                    .accessibility_label("Back to updates")
                    .on_click(cx.listener(|this, _, window, cx| this.set_page(Page::Updates, window, cx))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(div().text_lg().font_semibold().truncate().child("Manage apps"))
                    .child(LiveRegion::new("manage-sub", sub).text_color(theme.muted_foreground)),
            )
            .child(
                Button::new("edit-raw")
                    .outline()
                    .icon(IconName::ExternalLink)
                    .label("Edit raw…")
                    .tooltip(format!("Opens {} in your text editor", path.display()))
                    .accessibility_label("Edit sources.toml in a text editor")
                    .on_click(cx.listener(|this, _, _, cx| this.edit_raw(cx))),
            )
    }

    fn manage_body(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let mut out = v_flex().gap_5();
        if let Some((failed, note)) = self.manage_note.clone() {
            out = out.child(note_line(failed, note, cx));
        }
        out = out.child(match &self.form {
            Some(f) => self.form_view(f, cx).into_any_element(),
            None => h_flex()
                .child(
                    Button::new("add-app")
                        .outline()
                        .icon(IconName::Plus)
                        .label("Add app")
                        .tooltip("Track an app upcheck can't find by itself: an AppImage, Flatpak or RPM with a GitHub or JSON update source")
                        .on_click(cx.listener(|this, _, window, cx| this.open_form(window, cx))),
                )
                .into_any_element(),
        });

        let entries = self.entries();
        let on = entries.iter().filter(|e| e.checked).count();
        let heading = h_flex()
            .gap_3()
            .child(h_flex().gap_2().flex_1().child(div().font_medium().text_color(theme.muted_foreground).child("Apps")).when(!entries.is_empty(), |d| {
                d.child(Tag::secondary().rounded_full().child(entries.len().to_string()))
            }))
            .child(
                div().w(px(220.)).child(
                    Input::new(&self.filter).small().cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(theme.muted_foreground)).aria_label("Filter apps"),
                ),
            );
        let mut list = v_flex().gap_2().child(heading);
        if !entries.is_empty() {
            list = list.child(muted(format!("{on} of {} checked. Ticked apps are checked; unticking one adds it to the ignore list.", entries.len()), cx));
        }
        if entries.is_empty() {
            if self.checking {
                list = list.child(skeleton(cx));
            }
            return out.child(list);
        }
        let filter = self.filter.read(cx).value().to_string();
        let want = filter.trim().to_lowercase();
        let shown: Vec<&Entry> = entries.iter().filter(|e| want.is_empty() || e.name.to_lowercase().contains(&want) || e.kind.to_lowercase().contains(&want)).collect();
        if shown.is_empty() {
            list = list.child(div().py_4().text_color(theme.muted_foreground).child(format!("No apps match “{}”.", filter.trim())));
        } else {
            let items: Vec<AnyElement> = shown.iter().map(|e| self.entry(e, window, cx).into_any_element()).collect();
            list = list.child(card(items, cx));
        }
        out.child(list)
    }

    /// One app in "Manage apps": checkbox, icon, name and where it comes from.
    fn entry(&self, e: &Entry, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let quiet = quiet_color(cx);
        let (name, alt, checked) = (e.name.clone(), e.alt.clone(), e.checked);
        let state = if checked { "checked for updates" } else { "not checked" };
        let toggle = {
            let (name, alt) = (name.clone(), alt.clone());
            cx.listener(move |this, _: &ClickEvent, _, cx| this.set_checked(&name, alt.clone(), !checked, cx))
        };
        let tag = match (e.tracked, e.checked) {
            (_, false) => Some("Ignored"),
            (true, true) => Some("In sources.toml"),
            _ => None,
        };
        // An ignored name upcheck hasn't seen this session has no kind to show.
        let kind = if e.kind.is_empty() { String::new() } else { kind_label(&e.kind) };
        let key = format!("entry:{name}");
        let focus = self.row_handle(&key, cx);
        h_flex()
            .id(SharedString::from(format!("entry-{name}")))
            .relative()
            .track_focus(&focus)
            .tab_stop(false)
            .child(track_bounds(&self.row_bounds, key))
            .gap_3()
            .px_4()
            .py_2()
            .hover(|s| s.bg(theme.secondary.opacity(0.35)))
            .child(
                Checkbox::new(SharedString::from(format!("check-{name}")))
                    .checked(checked)
                    .accessibility_label(format!("{name}, {state}"))
                    .on_change(cx.listener(move |this, on: &bool, _, cx| this.set_checked(&name, alt.clone(), *on, cx))),
            )
            .child(app_icon(&e.name, &e.kind, e.icon.clone(), 28., !e.checked, cx))
            .child(
                // The name toggles too: a bigger target than the box.
                h_flex()
                    .id(SharedString::from(format!("entry-name-{}", e.name)))
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(toggle)
                    .child(div().font_medium().truncate().text_color(if e.checked { theme.foreground } else { quiet }).child(e.name.clone()))
                    .child(div().flex_shrink_0().text_xs().text_color(quiet).child(kind)),
            )
            .when_some(tag, |d, t| d.child(Tag::secondary().small().rounded_full().child(t)))
    }

    fn form_view(&self, f: &Form, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let picker = self.picker;
        let place = match f.place {
            Place::AppImage => 0,
            Place::Flatpak => 1,
            Place::Rpm => 2,
        };
        let source = if f.source == Source::Github { 0 } else { 1 };
        let where_field = match f.place {
            Place::AppImage => Field::new().label("File").child(self.form_part(
                "file",
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&f.path).aria_label("File")))
                    .when(picker, |d| {
                        d.child(
                            Button::new("browse")
                                .outline()
                                .icon(IconName::FolderOpen)
                                .label("Browse…")
                                .accessibility_label("Choose the AppImage file")
                                .on_click(cx.listener(|this, _, _, _| this.pick_appimage())),
                        )
                    }),
                cx,
            )),
            Place::Flatpak => Field::new().label("Flatpak ID").child(self.form_part("flatpak", Input::new(&f.flatpak).aria_label("Flatpak ID"), cx)),
            Place::Rpm => Field::new().label("Package").child(self.form_part("rpm", Input::new(&f.rpm).aria_label("Package"), cx)),
        };
        let mut layout = FormLayout::new()
            .label_layout(Axis::Horizontal)
            .child(Field::new().label("Name").child(self.form_part("name", Input::new(&f.name).aria_label("Name"), cx)))
            .child(
                Field::new().label("Installed as").child(self.form_part(
                    "place",
                    RadioGroup::horizontal("place")
                        .children(["AppImage file", "Flatpak", "RPM package"])
                        .selected_index(Some(place))
                        .on_change(cx.listener(|this, i: &usize, _, cx| {
                            if let Some(f) = this.form.as_mut() {
                                f.place = [Place::AppImage, Place::Flatpak, Place::Rpm][*i];
                            }
                            cx.notify();
                        })),
                    cx,
                )),
            )
            .child(where_field)
            .child(
                Field::new().label("Updates from").child(self.form_part(
                    "source",
                    RadioGroup::horizontal("source")
                        .children(["GitHub releases", "A JSON file"])
                        .selected_index(Some(source))
                        .on_change(cx.listener(|this, i: &usize, _, cx| {
                            if let Some(f) = this.form.as_mut() {
                                f.source = if *i == 0 { Source::Github } else { Source::Json };
                            }
                            cx.notify();
                        })),
                    cx,
                )),
            );
        layout = match f.source {
            Source::Github => layout
                .child(Field::new().label("Repository").child(self.form_part("repo", Input::new(&f.repo).aria_label("Repository"), cx)))
                .child(Field::new().label("File ending").child(self.form_part("asset", Input::new(&f.asset).aria_label("File ending"), cx))),
            Source::Json => layout
                .child(Field::new().label("Address").child(self.form_part("url", Input::new(&f.url).aria_label("Address"), cx)))
                .child(Field::new().label("Version at").child(self.form_part("pointer", Input::new(&f.pointer).aria_label("Version at"), cx))),
        };
        v_flex()
            .gap_4()
            .p_5()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_base().font_semibold().child("Add an app"))
                    .child(muted("Saved as a new [[app]] entry at the end of sources.toml.", cx)),
            )
            .child(layout)
            .when_some(f.error.clone(), |d, e| {
                let bad = bad_color(cx);
                d.child(
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(Icon::new(IconName::CircleAlert).size(px(16.)).flex_shrink_0().mt_0p5().text_color(bad))
                        .child(LiveRegion::new("form-error", e).assertive().flex_1().min_w_0().text_color(bad)),
                )
            })
            .child(self.form_part(
                "actions",
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("cancel-add").outline().label("Cancel").on_click(cx.listener(|this, _, window, cx| this.close_form(window, cx))),
                    )
                    .child(
                        Button::new("submit-add")
                            .primary()
                            .icon(IconName::Plus)
                            .label("Add app")
                            .on_click(cx.listener(|this, _, window, cx| this.submit_form(window, cx))),
                    ),
                cx,
            ))
    }

    /// A part of the Add app form that Tab can scroll into view, like a row of the list.
    fn form_part(&self, key: &str, child: impl IntoElement, cx: &mut App) -> Div {
        let key = format!("form:{key}");
        let focus = self.row_handle(&key, cx);
        div().w_full().relative().track_focus(&focus).tab_stop(false).child(track_bounds(&self.row_bounds, key)).child(child)
    }
}

/// What a row's action column looks like.
#[derive(Clone, Copy)]
enum ActionLook {
    Waiting,
    Running,
    Done,
    Launched,
    Button(ButtonKind),
}

/// An invisible layer that records where its row is drawn, under `key`.
fn track_bounds(bounds: &std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<Pixels>>>>, key: String) -> impl IntoElement {
    let bounds = bounds.clone();
    canvas(move |b, _, _| bounds.borrow_mut().insert(key, b), |_, _, _, _| {}).absolute().size_full()
}

/// A bordered group of rows with hairlines between them.
fn card(items: Vec<AnyElement>, cx: &App) -> Div {
    let border = cx.theme().border;
    v_flex().rounded_lg().border_1().border_color(border).overflow_hidden().children(
        items.into_iter().enumerate().map(|(i, item)| div().when(i > 0, |d| d.border_t_1().border_color(border)).child(item)),
    )
}

/// A section title, with a count when there is more than one row, and a hint under it.
fn section_header(title: &str, n: usize, hint: &str, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .gap_0p5()
        .child(
            h_flex()
                .gap_2()
                .child(div().font_medium().text_color(theme.muted_foreground).child(title.to_string()))
                .when(n > 1, |d| d.child(Tag::secondary().small().rounded_full().child(n.to_string()))),
        )
        .when(!hint.is_empty(), |d| d.child(muted(hint.to_string(), cx)))
}

/// Versions next to the action: a tinted pill for updates, plain text otherwise.
fn version_view(name: &str, v: Versions, full: String, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let mono = theme.mono_font_family.clone();
    // The one accent colour: the version an update brings.
    let accent = accent_color(cx);
    let quiet = quiet_color(cx);
    let tip = full.clone();
    let wrap = |el: Div| {
        div()
            .id(SharedString::from(format!("ver-{name}")))
            .flex_shrink_0()
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .child(el)
            .into_any_element()
    };
    match v {
        Versions::None => div().into_any_element(),
        Versions::Pair(a, b) => wrap(
            div().child(
                Tag::custom(theme.secondary, theme.foreground, theme.border).rounded_full().child(
                    h_flex()
                        .gap_1p5()
                        .font_family(mono)
                        .child(div().text_color(quiet).child(a))
                        .child(Icon::new(IconName::ArrowRight).size(px(11.)).text_color(quiet))
                        .child(div().font_semibold().text_color(accent).child(b)),
                ),
            ),
        ),
        Versions::Single { label, text, accent: strong, pill } => {
            let inner = h_flex()
                .gap_1p5()
                .when_some(label, |d, l| d.child(div().text_color(quiet).child(l)))
                .child(div().font_family(mono).when(strong, |d| d.font_semibold().text_color(accent)).when(!strong, |d| d.text_color(quiet)).child(text));
            if pill {
                wrap(div().child(Tag::custom(theme.secondary, theme.foreground, theme.border).rounded_full().child(inner)))
            } else {
                wrap(div().text_xs().child(inner))
            }
        }
    }
}

/// The app's own icon when it loads; otherwise a coloured square with its first letter,
/// the colour saying where it came from. `faded` for apps that aren't checked.
fn app_icon(name: &str, kind: &str, icon: Option<PathBuf>, size: f32, faded: bool, cx: &App) -> AnyElement {
    let rgb = kind_color(kind);
    let letter_text = letter(name);
    let letter_tile = move || {
        div()
            .size(px(size))
            .rounded(px(size * 0.26))
            .bg(gpui_kit::rgb(rgb))
            .flex()
            .items_center()
            .justify_center()
            .text_color(gpui_kit::white())
            .font_semibold()
            .text_size(px(size * 0.45))
            .child(letter_text.clone())
            .into_any_element()
    };
    let placeholder = cx.theme().secondary;
    let el = match icon {
        Some(path) => div()
            .size(px(size))
            .flex_shrink_0()
            .child(
                img(path)
                    .size(px(size))
                    .object_fit(ObjectFit::Contain)
                    .with_loading(move || div().size(px(size)).rounded(px(size * 0.26)).bg(placeholder).into_any_element())
                    .with_fallback(letter_tile),
            )
            .into_any_element(),
        None => div().flex_shrink_0().child(letter_tile()).into_any_element(),
    };
    if faded { div().flex_shrink_0().opacity(0.45).child(el).into_any_element() } else { el }
}

/// Grey placeholder rows while the first check runs, shaped like the real ones.
fn skeleton(cx: &App) -> Div {
    // The theme's secondary grey, so the placeholders show on a dark background too.
    let grey = cx.theme().secondary;
    let rows: Vec<AnyElement> = [150., 110., 180., 130.]
        .into_iter()
        .map(|w| {
            h_flex()
                .gap_3()
                .px_4()
                .py_3()
                .child(Skeleton::new().bg(grey).size(px(36.)).rounded_lg())
                .child(v_flex().flex_1().gap_2().child(Skeleton::new().bg(grey).w(px(w)).h(px(12.))).child(Skeleton::new().bg(grey).w(px(70.)).h(px(9.))))
                .child(Skeleton::new().bg(grey).w(px(120.)).h(px(24.)).rounded_full())
                .into_any_element()
        })
        .collect();
    v_flex().gap_2().child(Skeleton::new().bg(grey).w(px(90.)).h(px(12.))).child(card(rows, cx))
}

/// The check itself failed (say, a broken sources.toml): what's wrong, and a way to fix it.
fn error_banner(msg: &str, cx: &mut Context<Gui>) -> impl IntoElement + use<> {
    let theme = cx.theme().clone();
    v_flex()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(theme.danger.opacity(0.45))
        .bg(theme.danger.opacity(0.06))
        .child(
            h_flex()
                .gap_2()
                .items_start()
                .child(Icon::new(IconName::TriangleAlert).size(px(16.)).flex_shrink_0().text_color(bad_color(cx)).mt_0p5())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().font_semibold().child(error_title(msg)))
                        .child(div().text_color(quiet_color(cx)).child("Fix it, then press Check again.")),
                ),
        )
        .child(
            div()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(theme.secondary)
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(msg.to_string()),
        )
        .child(
            h_flex().child(
                Button::new("edit-config")
                    .outline()
                    .small()
                    .icon(IconName::ExternalLink)
                    .label("Edit tracked apps")
                    .on_click(cx.listener(|this, _, _, cx| this.edit_raw(cx))),
            ),
        )
}
