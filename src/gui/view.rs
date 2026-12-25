//! The window's frame: sidebar, header, details panel and messages, plus the small parts every
//! page is drawn with.

use super::logic::*;
use super::*;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::Input;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

/// Wraps a gpui-kit Lucide icon that the component enum doesn't list.
pub(super) fn lucide(name: Lucide) -> Icon {
    Icon::new(name)
}

/// How the window is laid out at its present width.
#[derive(Clone, Copy)]
pub(super) struct Layout {
    /// Room for the sidebar with names; below it the sidebar is icons.
    pub wide: bool,
    /// Tabs on top instead of a sidebar.
    pub narrow: bool,
    /// Details sit beside the page. Without room for both, they take the page's place.
    pub beside: bool,
    /// The home page has room for two columns.
    pub two: bool,
    /// The page's own width, with the details beside it, and its side padding.
    pub main: f32,
    /// The same with the details all the way in, from when they start to come in until they are gone:
    /// what sits above the list is laid out for this, so it doesn't change height on the way.
    pub least: f32,
    pub full: f32,
    pub pad: f32,
}

/// Width of the details panel.
const DETAILS: f32 = 340.;
/// The widest a page's content gets, so a row's button stays near its name.
const WIDEST: f32 = 1300.;

impl Layout {
    /// `details` is how much of the details panel is in view, from 0 to 1.
    fn new(window: f32, details: f32) -> Layout {
        let (wide, narrow) = (window >= 1000., window < 760.);
        let nav = if wide { 232. } else if narrow { 0. } else { 60. };
        let beside = !narrow && window - nav - DETAILS >= 460.;
        let main = window - nav - if beside { DETAILS * details } else { 0. };
        // The page's edge stays put when the details open, and two columns stay two while they fit.
        let full = window - nav;
        let least = if full >= 760. && main >= 560. { 32. } else if narrow { 16. } else { 18. };
        let pad = f32::max(least, (main - WIDEST) / 2.);
        let two = full - 2. * least >= 780. && main - 2. * pad >= 620.;
        let least = if beside && details > 0. { full - DETAILS } else { full };
        Layout { wide, narrow, beside, two, main, least, full, pad }
    }
}

/// A page's name in the sidebar.
fn nav_label(page: Page) -> &'static str {
    match page {
        Page::Updates => "Updates",
        Page::All => "All apps",
        Page::Category(i) => crate::category::ALL[i],
        Page::Activity => "Activity",
        Page::Manage => "Manage apps",
    }
}

/// The colours the window draws with.
#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub bg: Hsla,
    pub side: Hsla,
    pub card: Hsla,
    pub hi: Hsla,
    pub line: Hsla,
    pub line2: Hsla,
    pub text: Hsla,
    pub quiet: Hsla,
    pub blue: Hsla,
    pub tint: Hsla,
    pub ok: Hsla,
    pub bad: Hsla,
    pub amber: Hsla,
}

impl Colors {
    pub fn of(cx: &App) -> Colors {
        let c = |v: u32| -> Hsla { gpui_kit::rgb(v).into() };
        // Every text colour keeps 4.5:1 on every background here.
        if cx.theme().is_dark() {
            Colors {
                bg: c(0x0a0a0a),
                side: c(0x0e0e0f),
                card: c(0x131314),
                hi: c(0x1b1b1d),
                line: c(0x232325),
                line2: c(0x3a3a3e),
                text: c(0xfafafa),
                quiet: c(0xa1a1a1),
                blue: c(0x60a5fa),
                tint: c(0x111a27),
                ok: c(0x4ade80),
                bad: c(0xf87171),
                amber: c(0xfbbf24),
            }
        } else {
            Colors {
                bg: c(0xffffff),
                side: c(0xf7f7f8),
                card: c(0xfafafa),
                hi: c(0xececee),
                line: c(0xe4e4e7),
                line2: c(0xc9c9cf),
                text: c(0x18181b),
                quiet: c(0x5f5f68),
                blue: c(0x1d5fd1),
                tint: c(0xeaf1fd),
                ok: c(0x116932),
                bad: c(0xb91c1c),
                amber: c(0x85500a),
            }
        }
    }
}

/// The sidebar icon of a category.
fn category_icon(i: usize) -> Lucide {
    [Lucide::Gamepad2, Lucide::Globe, Lucide::Code, Lucide::Play, Lucide::FileText, Lucide::Wrench, Lucide::Cpu][i]
}

impl Render for Gui {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A focused control that went away (a closed form, a finished button) leaves nothing
        // focused, and the shortcuts with it: follow_focus hands focus back to the window.
        self.apply_zoom(window, cx);
        self.follow_focus(window, cx);
        self.reveal_row(window, cx);
        self.glide_on(window, cx);
        self.keep_log_place(window);
        self.today = today();
        // An app that left the list takes its details with it.
        if !self.rows.is_empty() && self.sel.as_ref().is_some_and(|n| !self.rows.iter().any(|r| r.name == *n)) {
            self.sel = None;
        }
        let c = Colors::of(cx);
        let table = self.is_table(cx);
        let slide = || Transition::new(motion::MOVE);
        let shown = |on: bool| if on { 1. } else { 0. };
        let panel_in = self.details_in.sample(shown(self.sel.is_some()), slide(), window, cx).value;
        let toast_in = self.toast_in.sample(shown(self.toast.is_some()), slide(), window, cx).value;
        let question_in = self.question_in.sample(shown(self.question.is_some()), slide(), window, cx).value;
        let width = window.viewport_size().width / px(1.);
        let lay = Layout::new(width, panel_in);
        self.hold_row(lay.beside && panel_in != shown(self.sel.is_some()), window);
        if self.sel.is_some() {
            self.last_sel.clone_from(&self.sel);
        }
        // Details that take the page's place come and go like a page.
        let over = self.sel.is_some() && !lay.beside;
        if over != self.details_over {
            self.details_over = over;
            self.turn.get_or_insert(cx.background_executor().now());
            self.turn_from = self.view;
        }
        self.turned = motion::step(&mut self.turn, window, cx);
        let turned = self.turned;
        // Rows slide only when the list itself changed.
        let first = self.checking && self.checked_at.is_none();
        self.places.borrow_mut().begin(format!("{:?} {} {turned} {first} {} {}", self.view, self.query(cx), lay.main, ZOOM.get()));
        let log = self.log_shown(cx);
        let header = self.header(lay, cx).into_any_element();
        let scroll = if log { self.log_scroll.clone() } else { self.scroll.clone() };
        let area = div().id(if log { "log" } else { "body" }).size_full().overflow_y_scroll().track_scroll(&scroll).pb_6();
        let area = if table {
            area.child(self.table(lay, window, cx))
        } else {
            let area = area.px(px(lay.pad));
            match self.view {
                // The log's entries are the scroll area's own children, so it can jump to one.
                Page::Activity => area.children(self.activity(cx)),
                Page::Manage => area.child(self.manage_body(lay, cx)),
                _ => area.child(self.board(lay, window, cx)),
            }
        };
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(div().px(px(lay.pad)).pt(px(if lay.narrow { 14. } else { 22. })).pb_4().child(header))
            .child(
                // A new page comes up into view under its title.
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(turned < 1., |d| d.opacity(turned).top(px(8. * (1. - turned))))
                    .when(table, |d| d.child(self.table_head(lay, cx)))
                    .child(div().relative().flex_1().min_h_0().child(area).vertical_scrollbar(&scroll)),
            );
        let details = if lay.beside { self.last_sel.clone().filter(|_| panel_in > 0.) } else { self.sel.clone() };
        let details = details.and_then(|name| self.details(&name, lay, cx)).map(|d| {
            if lay.beside && panel_in < 1. {
                // The page makes room while the panel slides in from the edge.
                div().flex_none().h_full().w(px(DETAILS * panel_in)).overflow_hidden().child(d).into_any_element()
            } else if turned < 1. && !lay.beside {
                v_flex().relative().flex_1().min_w_0().min_h_0().opacity(turned).top(px(8. * (1. - turned))).child(d).into_any_element()
            } else {
                d
            }
        });
        // With no room beside the page, the details take its place; the page keeps its scroll position.
        let list = details.is_none() || lay.beside;
        let page = h_flex().flex_1().min_h_0().w_full().items_stretch().when(list, |d| d.child(main)).children(details);
        let page = v_flex().flex_1().min_w_0().min_h_0().h_full().child(page).child(self.key_bar(lay, table, list, cx));
        let frame = div()
            .id("housekeeper")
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
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .flex()
            .size_full()
            .bg(c.bg)
            .text_color(c.text)
            .text_sm();
        let frame = if lay.narrow { frame.flex_col().child(self.tabs(cx)) } else { frame.child(self.sidebar(lay, cx)) };
        frame.child(page).children(self.toast_view(toast_in, cx)).when(question_in > 0., |d| d.child(self.question_view(lay, question_in, self.later_focus.is_focused(window), cx)))
    }
}

impl Gui {
    // ── Sidebar ───────────────────────────────────────────────────────────────

    /// Updates still to come, in one category or in all.
    pub(super) fn pending(&self, category: Option<usize>) -> usize {
        self.rows.iter().filter(|r| category.is_none_or(|c| self.category(r) == c) && self.stage(r).pending()).count()
    }

    pub(super) fn failures(&self) -> usize {
        self.jobs.values().filter(|j| matches!(j, Job::Failed { .. })).count()
    }

    /// The light behind the chosen line, on its way there from the last one.
    fn nav_light(&self, cx: &App) -> Option<Div> {
        let all = self.nav_bounds.borrow();
        let (from, to, top) = (all.get(nav_label(self.turn_from))?, all.get(nav_label(self.view))?, all.get("")?);
        let mid = |a: Pixels, b: Pixels| a + (b - a) * self.turned;
        (self.turned < 1. && from != to).then(|| {
            div()
                .absolute()
                .left(mid(from.left(), to.left()) - top.left())
                .top(mid(from.top(), to.top()) - top.top())
                .w(mid(from.size.width, to.size.width))
                .h(to.size.height)
                .rounded_lg()
                .bg(Colors::of(cx).hi)
        })
    }

    /// Marks the corner `nav_light` counts from.
    fn nav_corner(&self) -> Div {
        div().absolute().top_0().left_0().size(px(1.)).child(track_bounds(&self.nav_bounds, String::new()))
    }

    /// One line of the sidebar, or one tab. `label` shows only when there is room for it.
    fn nav_item(&self, page: Page, icon: Option<Lucide>, label: &'static str, show_label: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = Colors::of(cx);
        let (n, color, what) = match page {
            Page::Updates => (self.pending(None), c.blue, "update"),
            Page::Category(i) => (self.pending(Some(i)), c.blue, "update"),
            Page::Activity => (self.failures(), c.bad, "failure"),
            _ => (0, c.blue, ""),
        };
        let on = self.view == page && (page == Page::Manage || self.query(cx).is_empty());
        let working = page == Page::Updates && self.busy();
        let sliding = self.nav_light(cx).is_some();
        let name = if n > 0 { format!("{label}, {}", plural(n, what)) } else { label.to_string() };
        h_flex()
            .id(SharedString::from(format!("nav-{label}")))
            .role(gpui_kit::accesskit::Role::Button)
            .aria_label(name)
            .aria_selected(on)
            .tab_index(0)
            .relative()
            .flex_none()
            .h(px(34.))
            .gap(px(if show_label && icon.is_none() { 7. } else { 10. }))
            .px(px(if show_label { 10. } else { 9. }))
            // Icons keep one line, with or without a number.
            .when(!show_label, |d| d.gap(px(5.)).min_w(px(36.)))
            .rounded_lg()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .cursor_pointer()
            .text_color(if on { c.text } else { c.quiet })
            .child(track_bounds(&self.nav_bounds, label.to_string()).top_0().left_0())
            .when(on && !sliding, |d| d.bg(c.hi))
            .when(!on, |d| d.hover(|s| s.bg(c.card).text_color(c.text)))
            .focus_visible(|s| s.border_color(c.blue))
            .when(!show_label, |d| d.tooltip(tip(label)))
            .on_click(cx.listener(move |this, _, window, cx| this.set_page(page, window, cx)))
            .when_some(icon, |d, i| {
                let still = || lucide(i).size(px(16.)).flex_shrink_0().into_any_element();
                d.child(if working { div().size(px(16.)).flex_none().child(Spinner::new().small().color(c.blue)).into_any_element() } else { still() })
            })
            .when(show_label, |d| d.child(div().whitespace_nowrap().when(icon.is_some(), |d| d.flex_1()).child(label)))
            .when(n > 0, |d| d.child(div().text_xs().font_semibold().text_color(color).child(n.to_string())))
            .test_support()
            .into_any_element()
    }

    fn sidebar(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let wide = lay.wide;
        let mut nav = v_flex()
            .id("nav")
            .h_full()
            .flex_none()
            .w(px(if wide { 232. } else { 60. }))
            .px(px(if wide { 10. } else { 7. }))
            .py_3()
            .gap_0p5()
            .relative()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(c.line)
            .bg(c.side)
            .child(self.nav_corner())
            .children(self.nav_light(cx));
        if wide {
            nav = nav.child(div().pb_2().child(self.search_box(cx)));
        }
        nav = nav.child(self.nav_item(Page::Updates, Some(Lucide::Download), "Updates", wide, cx)).child(self.nav_item(Page::All, Some(Lucide::LayoutGrid), "All apps", wide, cx));
        nav = if wide { nav.child(div().px(px(10.)).pt_3().pb_1().text_xs().text_color(c.quiet).child("Categories")) } else { nav.child(div().h_2().flex_none()) };
        for (i, name) in crate::category::ALL.into_iter().enumerate() {
            nav = nav.child(self.nav_item(Page::Category(i), Some(category_icon(i)), name, wide, cx));
        }
        nav.child(div().flex_1().min_h_2())
            .child(self.nav_item(Page::Activity, Some(Lucide::Activity), "Activity", wide, cx))
            .child(self.nav_item(Page::Manage, Some(Lucide::SlidersHorizontal), "Manage apps", wide, cx))
    }

    /// The sidebar of a narrow window: tabs along the top, categories in a menu.
    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let current = if let Page::Category(i) = self.view { Some(i) } else { None };
        let counts: Vec<usize> = (0..crate::category::ALL.len()).map(|i| self.pending(Some(i))).collect();
        let gui = cx.entity();
        let categories = Button::new("categories")
            .ghost()
            .label(current.map_or("Categories", |i| crate::category::ALL[i]))
            .when(current.is_none(), |b| b.text_color(c.quiet))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (i, name) in crate::category::ALL.into_iter().enumerate() {
                    let gui = gui.clone();
                    let label = if counts[i] > 0 { format!("{name} ({})", counts[i]) } else { name.to_string() };
                    menu = menu.item(
                        PopupMenuItem::new(label).checked(current == Some(i)).on_click(move |_, window, cx| gui.update(cx, |g, cx| g.set_page(Page::Category(i), window, cx))),
                    );
                }
                menu
            });
        h_flex()
            .flex_none()
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .relative()
            .border_b_1()
            .border_color(c.line)
            .bg(c.side)
            .child(self.nav_corner())
            .children(self.nav_light(cx))
            .child(self.nav_item(Page::Updates, None, "Updates", true, cx))
            .child(self.nav_item(Page::All, None, "All apps", true, cx))
            .child(categories)
            .child(div().flex_1())
            .child(self.nav_item(Page::Activity, Some(Lucide::Activity), "Activity", false, cx))
            .child(self.nav_item(Page::Manage, Some(Lucide::SlidersHorizontal), "Manage apps", false, cx))
    }

    fn search_box(&self, cx: &App) -> impl IntoElement + use<> {
        let quiet = Colors::of(cx).quiet;
        Input::new(&self.search).cleanable(true).prefix(Icon::new(IconName::Search).size(px(15.)).text_color(quiet)).aria_label("Search apps")
    }

    // ── Header ────────────────────────────────────────────────────────────────

    fn header(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let table = self.is_table(cx);
        let query = if self.view == Page::Manage { String::new() } else { self.query(cx) };
        let shown = self.shown(cx);
        // Counts are for the page, whatever status button is pressed.
        let pool = if table { self.pool(cx) } else { shown.clone() };
        let pending = pool.iter().filter(|(_, s)| s.pending()).count();
        let (busy, checking) = (self.busy(), self.checking);
        // Rows streaming in during the very first check are still part of it.
        let first_check = checking && self.error.is_none() && (self.rows.is_empty() || self.checked_at.is_none());
        // Re-checking right after updates ran: confirming they took.
        let verifying = checking && !first_check && !busy && self.jobs.values().any(|j| *j == Job::Done);
        let title = if !query.is_empty() {
            "Search"
        } else {
            nav_label(self.view)
        };
        let app_page = table || self.view == Page::Updates;
        let when = if first_check {
            "checking for updates…".to_string()
        } else if verifying {
            "making sure the new versions are in place…".to_string()
        } else if checking {
            "checking again…".to_string()
        } else {
            self.checked_at.as_ref().map(|t| format!("checked at {t}")).unwrap_or_else(|| "nothing was checked".into())
        };
        let updates = if pending == 0 { "no updates".to_string() } else { plural(pending, "update") };
        // An app that isn't installed is listed, but isn't one of yours yet.
        let apps = plural(pool.iter().filter(|(_, s)| *s != Stage::Missing).count(), "app");
        let restart = pool.iter().filter(|(_, s)| *s == Stage::Restart).count();
        let running = self.jobs.iter().filter(|(n, j)| **j == Job::Running && !self.removing.contains(*n)).count();
        let leaving = self.jobs.iter().filter(|(n, j)| **j == Job::Running && self.removing.contains(*n)).count();
        let running = match (running, leaving) {
            (n, 0) => format!("{n} updating"),
            (0, n) => format!("{n} uninstalling"),
            (a, b) => format!("{a} updating, {b} uninstalling"),
        };
        let queued = self.jobs.values().filter(|j| **j == Job::Queued).count();
        let queued = if queued > 0 { format!(", {queued} queued") } else { String::new() };
        // With the failed ones these add up to what is left. A restart has a heading of its own.
        let idle = pool.iter().filter(|(r, s)| *s == Stage::Ready && !self.jobs.contains_key(&r.name)).count();
        let idle = if idle > 0 { format!(", {idle} not started") } else { String::new() };
        let restart = match restart {
            0 => String::new(),
            1 => ", 1 needs a restart".into(),
            n => format!(", {n} need a restart"),
        };
        let sub = if !app_page {
            if self.view == Page::Manage { "Untick an app to stop checking it" } else { "What Housekeeper did in the last 30 days" }.to_string()
        } else if first_check && pool.is_empty() {
            capital(&when)
        } else if !query.is_empty() {
            format!("{} matching “{}”", plural(pool.len(), "app"), self.search.read(cx).value().trim())
        } else if table && busy {
            format!("{running}{queued}{idle}")
        } else if table {
            format!("{apps}, {updates} · {when}")
        } else if busy {
            // Each number is a row on the page with that word on it.
            format!("{running}{queued}{idle}")
        } else if restart.is_empty() {
            // The page itself says how many updates there are, or that there are none.
            capital(&when)
        } else if pending == 0 {
            format!("Nothing to install{restart} · {when}")
        } else {
            format!("{} · {when}", restart.trim_start_matches(", "))
        };
        // Failures come first, in red, so a long line can't push them out of view.
        let failed = self.failures();
        let failed = (app_page && failed > 0).then(|| format!("{failed} failed"));

        let titles = v_flex()
            .flex_1()
            .min_w_0()
            .child(LiveRegion::new("title", title).text_size(px(if lay.narrow { 18. } else { 24. })).line_height(relative(1.3)).font_semibold().truncate())
            .child(
                h_flex()
                    .min_w_0()
                    .text_size(px(13.))
                    .text_color(c.quiet)
                    .when_some(failed, |d, f| d.child(LiveRegion::new("failed-count", f).flex_shrink_0().text_color(c.bad)).child(div().flex_shrink_0().px_1p5().child("·")))
                    .child(LiveRegion::new("subtitle", sub).min_w_0().truncate()),
            );

        let mut actions = h_flex().flex_shrink_0().gap_2();
        if app_page && !first_check {
            let tip = if busy {
                "Available when the updates finish."
            } else if checking {
                "Checking for updates…"
            } else {
                "Check every app again (F5)"
            };
            actions = actions.child(
                Button::new("check-again")
                    .outline()
                    .icon(IconName::RefreshCw)
                    .when(lay.least >= 560., |b| b.label(if checking { "Checking…" } else { "Check again" }))
                    .loading(checking)
                    .disabled(busy)
                    .tooltip(tip)
                    .accessibility_label(if checking { "Checking for updates" } else { "Check again" })
                    .on_click(cx.listener(|this, _, _, cx| this.check_again(cx))),
            );
        }
        // A broken config makes every `housekeeper get` fail, so offer no update button over its stale rows.
        let work = self.background(&shown);
        let details_main = self.rows.iter().any(|r| Some(&r.name) == self.sel.as_ref() && matches!(self.stage(r), Stage::Ready | Stage::Yourself | Stage::Missing));
        if app_page && !work.is_empty() && self.error.is_none() {
            let n = work.len();
            let password = if work.iter().any(|t| t.admin) { " Asks for your password once." } else { "" };
            let hover = if checking {
                "Available when the check finishes.".to_string()
            } else {
                format!("Runs {} here, side by side where possible (A).{password}", plural(n, "update"))
            };
            let label = if busy { format!("Update {n} more") } else if n == 1 { "Update 1 app".into() } else { format!("Update all {n}") };
            actions = actions.child(
                // With rows ticked, or details that have a button of their own, that is the main one.
                Button::new("update-all")
                    .map(|b| if details_main || (table && !self.picks.is_empty()) { b.outline() } else { b.primary() })
                    .label(label)
                    .disabled(checking)
                    .tooltip(hover)
                    .on_click(cx.listener(|this, _, window, cx| this.update_all(window, cx))),
            );
        }
        if !app_page && self.view == Page::Manage {
            if self.form.is_none() {
                actions = actions.child(
                    Button::new("add-app")
                        .outline()
                        .icon(IconName::Plus)
                        .label("Add app")
                        .tooltip("Track an app Housekeeper can't find by itself: an AppImage, Flatpak or RPM with a GitHub or JSON update source")
                        .on_click(cx.listener(|this, _, window, cx| this.open_form(window, cx))),
                );
            }
            actions = actions.child(
                Button::new("edit-raw")
                    .outline()
                    .icon(IconName::ExternalLink)
                    .label("Edit raw…")
                    .tooltip(config_tip())
                    .accessibility_label("Edit sources.toml in a text editor")
                    .on_click(cx.listener(|this, _, _, cx| this.edit_raw(cx))),
            );
        }
        if !app_page && self.view == Page::Activity && !self.log.is_empty() {
            actions = actions.child(self.copy_log(cx));
        }
        v_flex().gap_3().child(h_flex().gap_4().child(titles).child(actions)).when(!lay.wide, |d| d.child(self.search_box(cx)))
    }

    // ── A row's button ────────────────────────────────────────────────────────

    /// The button (or state) at the end of a row. `id` keeps the
    /// details panel's copy apart from the row's.
    pub(super) fn row_button(&self, row: &Row, stage: Stage, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = row.name.clone();
        let b = |label: &str| Button::new(SharedString::from(format!("{id}-{name}"))).when(id != "detail", |b| b.small()).label(label.to_string());
        let leaving = self.removing.contains(&row.name);
        match stage {
            _ if leaving && self.jobs.get(&row.name) != Some(&Job::Queued) => return None,
            Stage::Ready | Stage::Yourself | Stage::Missing if !leaving => {}
            _ if self.jobs.get(&row.name) == Some(&Job::Queued) => {
                let n = name.clone();
                return Some(b("Cancel").outline().accessibility_label(format!("Cancel {name}")).on_click(cx.listener(move |this, _, _, cx| this.cancel_job(&n, cx))).into_any_element());
            }
            Stage::Restart => {
                return Some(
                    b("Restart computer")
                        .outline()
                        .disabled(self.busy())
                        .tooltip(if self.busy() { "Available when the updates finish." } else { "Asks first" })
                        .accessibility_label(format!("Restart to finish {name}"))
                        .on_click(cx.listener(|this, _, window, cx| this.ask_restart(window, cx)))
                        .into_any_element(),
                );
            }
            Stage::Broken => {
                let n = name.clone();
                return Some(
                    b("Check again")
                        .outline()
                        .disabled(self.checking || self.busy())
                        .accessibility_label(format!("Check {name} again"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            // The button may go away with the failure; keep the keys working.
                            window.focus(&this.focus, cx);
                            this.check_one(&n, cx);
                        }))
                        .into_any_element(),
                );
            }
            Stage::Manual | Stage::Waiting | Stage::Choice => {
                if let Some(url) = link_in(row).filter(|_| stage == Stage::Manual) {
                    return Some(
                        b("Open website")
                            .outline()
                            .tooltip(url.clone())
                            .accessibility_label(format!("Open the website for {name}"))
                            .on_click(cx.listener(move |this, _, _, _| this.open_link(&url)))
                            .into_any_element(),
                    );
                }
                let n = name.clone();
                return Some(
                    b(if stage == Stage::Choice { "Review" } else { "Details" })
                        .outline()
                        .accessibility_label(format!("Details of {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.select(&n, cx)))
                        .into_any_element(),
                );
            }
            _ => return None,
        }
        // A broken config makes these rows stale and every `housekeeper get` fail.
        if self.error.is_some() {
            return None;
        }
        let act = row.action();
        let failed = matches!(self.jobs.get(&row.name), Some(Job::Failed { .. }));
        let (kind, long) = button_for(row, &act, failed)?;
        // The tooltip and the screen-reader name say the rest.
        let label = match kind {
            ButtonKind::Terminal => "In terminal",
            ButtonKind::Open => "Get it",
            _ => long.as_str(),
        };
        let versions = match (row.installed.as_deref(), row.latest.as_deref()) {
            (Some(a), Some(b)) => format!(" from {a} to {b}"),
            // A count ("3 updates") isn't a version.
            (None, Some(b)) if !is_count(row) => format!(", version {b}"),
            _ => String::new(),
        };
        let fix = row.fix.clone().unwrap_or_default();
        // The main thing to do while details are open; elsewhere that is "Update all".
        let b = if id == "detail" { b(label).primary() } else { b(label).outline() };
        let b = match act {
            Action::Run(_) | Action::Admin(_) => {
                let how = if matches!(act, Action::Admin(_)) {
                    "Asks for your password, then runs here"
                } else if self.busy() {
                    "Runs now, or waits its turn if the same package manager is busy"
                } else {
                    "Runs in the background"
                };
                // A check under way may change this row, so wait for it.
                let tip = if self.checking { "Available when the check finishes.".to_string() } else { format!("{how}:\n{fix}") };
                b.disabled(self.checking).tooltip(tip).accessibility_label(format!("{long} {name}{versions}"))
            }
            Action::Terminal(_) => b.tooltip(format!("Opens a terminal, because it may ask you something:\n{fix}")).accessibility_label(format!("{long}: {name}{versions}")),
            Action::Open(_) => b.tooltip(fix).accessibility_label(format!("Open the download page for {name}")),
            Action::None => return None,
        };
        // The row is looked up on click, not copied into every button each frame.
        Some(
            b.on_click(cx.listener(move |this, _, window, cx| {
                if let Some(row) = this.rows.iter().find(|r| r.name == name).cloned() {
                    this.act(&row, window, cx);
                }
            }))
            .into_any_element(),
        )
    }

    /// A row's stage in words, with a job's own state where there is one: icon, text, colour.
    pub(super) fn state_of(&self, row: &Row, stage: Stage, cx: &App) -> (Option<AnyElement>, String, Hsla) {
        let c = Colors::of(cx);
        let icon = |i: Icon, color: Hsla| Some(i.size(px(15.)).flex_shrink_0().text_color(color).into_any_element());
        match (self.jobs.get(&row.name), stage) {
            (Some(Job::Queued), _) => (icon(lucide(Lucide::Clock), c.quiet), "Queued".into(), c.quiet),
            (Some(Job::Running), _) => {
                let word = if self.removing.contains(&row.name) { "Uninstalling…" } else if row.status == Status::NotInstalled { "Installing…" } else { "Updating…" };
                (Some(Spinner::new().small().color(c.blue).into_any_element()), word.into(), c.quiet)
            }
            (Some(Job::Failed { reason, .. }), Stage::Ready | Stage::Yourself | Stage::Missing) => {
                let what = if row.status == Status::NotInstalled { "Install failed" } else { "Update failed" };
                (icon(Icon::new(IconName::CircleX), c.bad), format!("{what}: {reason}"), c.bad)
            }
            (Some(Job::Launched), Stage::Yourself | Stage::Missing) => (icon(Icon::new(IconName::SquareTerminal), c.quiet), "Finish in the terminal".into(), c.quiet),
            _ => {
                let itself = stage == Stage::Manual && row.kind.contains("may self-update");
                let word = if itself { "Updates itself".into() } else { held_word(row, stage).unwrap_or_else(|| next_step(stage).to_string()) };
                match stage {
                    Stage::Manual if itself => (icon(Icon::new(IconName::RefreshCw), c.quiet), word, c.quiet),
                    Stage::Ready => (icon(lucide(Lucide::Download), c.blue), word, c.text),
                    Stage::Restart => (icon(lucide(Lucide::Power), c.text), word, c.text),
                    Stage::Choice => (icon(Icon::new(IconName::TriangleAlert), c.amber), word, c.amber),
                    Stage::Yourself => (icon(lucide(Lucide::Hand), c.quiet), word, c.quiet),
                    Stage::Waiting => (icon(lucide(Lucide::Clock), c.quiet), word, c.quiet),
                    Stage::Manual => (icon(lucide(Lucide::Eye), c.quiet), word, c.quiet),
                    Stage::Broken => (icon(Icon::new(IconName::CircleAlert), c.bad), word, c.bad),
                    Stage::Done => (icon(Icon::new(IconName::Check), c.ok), word, c.ok),
                    _ => (None, word, c.quiet),
                }
            }
        }
    }

    pub(super) fn open_link(&self, url: &str) {
        if self.demo.is_none() {
            let _ = Command::new("xdg-open").arg(url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        }
    }

    /// The newest line a running update printed: it shows a long one is still moving.
    pub(super) fn live_text(&self, name: &str, cx: &App) -> Option<Div> {
        let line = self.live.get(name)?;
        Some(div().w_full().truncate().font_family(cx.theme().mono_font_family.clone()).text_xs().text_color(Colors::of(cx).quiet).child(line.clone()))
    }

    /// The same in the details' narrow box: a long line loses its start, as progress is at its end.
    fn live_box(&self, row: &Row, cx: &mut Context<Self>) -> Option<Div> {
        let line = self.live.get(&row.name)?;
        let stop = can_stop(&row.action(), Some(line));
        let most = if stop { 33 } else { 40 };
        let n = line.chars().count();
        let line = if n > most {
            let end: String = line.chars().skip(n + 2 - most).collect();
            // From the start of a word, where there is one.
            format!("… {}", end.split_once(' ').map_or(end.as_str(), |(_, rest)| rest))
        } else {
            line.clone()
        };
        let c = Colors::of(cx);
        let text = div().flex_1().min_w_0().truncate().font_family(cx.theme().mono_font_family.clone()).text_size(px(11.)).text_color(c.quiet).child(line);
        let name = row.name.clone();
        let button = stop.then(|| {
            Button::new("stop-update").link().xsmall().label("Stop").tooltip("Nothing has been changed yet").accessibility_label(format!("Stop updating {name}")).on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.stop_job(&name, cx);
            }))
        });
        Some(h_flex().h(px(32.)).px_3().gap_2().rounded_lg().border_1().border_color(c.line).child(text).children(button))
    }

    /// "Show log" for an app whose update failed.
    pub(super) fn log_link(&self, name: &str, id: &str, cx: &mut Context<Self>) -> Option<Button> {
        let Some(Job::Failed { log_at, .. }) = self.jobs.get(name) else { return None };
        let at = *log_at;
        Some(
            Button::new(SharedString::from(format!("{id}-{name}")))
                .link()
                .xsmall()
                .label("Show log")
                .accessibility_label(format!("Show the log for {name}"))
                .on_click(cx.listener(move |this, _, window, cx| this.show_row_log(at, window, cx))),
        )
    }

    // ── Details ───────────────────────────────────────────────────────────────

    fn details(&self, name: &str, lay: Layout, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = Colors::of(cx);
        let row = self.rows.iter().find(|r| r.name == name)?;
        let (stage, name) = (self.stage(row), row.name.clone());
        let (icon, state, color) = self.state_of(row, stage, cx);
        let spinner = icon.filter(|_| self.jobs.get(&row.name) == Some(&Job::Running));
        let update = row.status == Status::Update && stage != Stage::Done && !row.leaving();
        let line = |label: &'static str, value: AnyElement| {
            h_flex().justify_between().gap_3().px_3().py_2().min_h(px(38.)).text_size(px(13.)).child(div().flex_none().text_color(c.quiet).child(label)).child(value)
        };
        let text = |s: String| div().min_w_0().text_right().child(s).into_any_element();
        let mut facts: Vec<AnyElement> = vec![];
        if !update && let Some(v) = &row.installed {
            facts.push(line("Installed", text(v.clone())).into_any_element());
        }
        if !update && let Some(v) = row.latest.as_ref().filter(|l| Some(*l) != row.installed.as_ref()) {
            facts.push(line("Latest", text(v.clone())).into_any_element());
        }
        facts.push(line("Source", text(kind_label(&row.kind))).into_any_element());
        let (current, gui, app) = (self.category(row), cx.entity(), name.clone());
        let category = Button::new("category").outline().small().label(crate::category::ALL[current]).dropdown_caret(true).accessibility_label("Category").dropdown_menu(move |mut menu, _, _| {
            for (i, label) in crate::category::ALL.into_iter().enumerate() {
                let (gui, app) = (gui.clone(), app.clone());
                menu = menu.item(PopupMenuItem::new(label).checked(i == current).on_click(move |_, _, cx| gui.update(cx, |g, cx| g.set_category(&app, i, cx))));
            }
            menu
        });
        facts.push(line("Category", category.into_any_element()).into_any_element());

        let moved = update.then(|| {
            let (from, to) = (row.installed.clone().unwrap_or_default(), row.latest.clone().unwrap_or_default());
            let (_, same, new) = version_parts(&from, &to, usize::MAX);
            let side = |label: &'static str, v: AnyElement| v_flex().flex_1().min_w_0().child(div().text_xs().text_color(c.quiet).child(label)).child(v);
            let to = div().w_full().font_medium().child(StyledText::new(format!("{same}{new}")).with_highlights([(
                same.len()..same.len() + new.len(),
                HighlightStyle { color: Some(c.blue), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
            )]));
            h_flex()
                .gap_3()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(c.line)
                .when(!from.is_empty(), |d| d.child(side("Installed", div().w_full().font_medium().child(from).into_any_element())).child(Icon::new(IconName::ArrowRight).size(px(15.)).text_color(c.quiet)))
                .child(side("New", to.into_any_element()))
        });
        // A command to run by hand has a row of its own, with a button that copies it.
        let by_hand = row.fix.as_deref().filter(|_| stage == Stage::Choice).and_then(quoted_command).map(String::from);
        // Fix text with no button is an instruction.
        let words: Vec<String> = [row.note.clone(), row.fix.clone().filter(|_| (update || row.leaving()) && by_hand.is_none() && row.action() == Action::None)].into_iter().flatten().collect();
        let (risk, words) = if stage == Stage::Choice { (words, vec![]) } else { (vec![], words) };
        let skip = match stage {
            Stage::Skipped => Some(("Stop skipping this version", false)),
            Stage::Ready | Stage::Yourself | Stage::Waiting | Stage::Choice if row.latest.is_some() => Some(("Skip this version", true)),
            _ => None,
        };
        let command = match row.action() {
            Action::Run(cmd) | Action::Admin(cmd) | Action::Terminal(cmd) => Some(cmd),
            _ => by_hand.clone(),
        };
        if let Some(cmd) = command.filter(|_| stage.newer()) {
            // Without a trailing comment.
            let cmd = cmd.split("  #").next().unwrap_or_default().trim().to_string();
            let copy = Clipboard::new("copy-command").xsmall().tooltip("Copy the command").accessibility_label("Copy the command").value(cmd.clone());
            // In full, on lines of its own when it is long: you should see what you are about to run.
            let mono = cx.theme().mono_font_family.clone();
            let long = cmd.chars().count() > 24;
            let words = div().min_w_0().text_xs().font_family(mono).child(cmd);
            let copy = div().flex_none().child(copy);
            facts.push(if long {
                v_flex().child(line("Command", copy.into_any_element())).child(words.px_3().pb_3().w_full().text_size(px(11.))).into_any_element()
            } else {
                line("Command", h_flex().min_w_0().gap_1().child(words).child(copy).into_any_element()).into_any_element()
            });
        }
        let news = news_page(row).filter(|_| stage.newer()).map(|url| {
            let tip = url.clone();
            Button::new("whats-new").outline().icon(IconName::ExternalLink).label("What's new").tooltip(tip).on_click(cx.listener(move |this, _, _, _| this.open_link(&url)))
        });
        let back = cx.listener(|this, _: &ClickEvent, window, cx| {
            this.close_details();
            window.focus(&this.focus, cx);
            cx.notify();
        });
        let close = Button::new("close-details").ghost().tooltip("Close (Esc)").accessibility_label("Close details").on_click(back);
        // On a page of its own it is a way back, not a panel to close.
        let (top, close) = if lay.beside { (None, Some(close.icon(IconName::Close))) } else { (Some(h_flex().ml(px(-12.)).child(close.icon(IconName::ArrowLeft).label("Back"))), None) };
        let main = if (matches!(stage, Stage::Waiting | Stage::Choice) && !self.removing.contains(&row.name)) || (stage == Stage::Manual && link_in(row).is_none()) {
            None
        } else {
            self.row_button(row, stage, "detail", cx)
        };
        let active = self.jobs.get(&row.name).is_some_and(Job::active);
        let app = name.clone();
        let uninstall = row.remove.is_some().then(|| {
            Button::new("uninstall")
                .outline()
                .label("Uninstall…")
                .disabled(self.checking || active)
                .tooltip(if self.checking { "Available when the check finishes." } else { "Shows what goes, and asks first" })
                .accessibility_label(format!("Uninstall {name}"))
                .on_click(cx.listener(move |this, _, window, cx| this.ask_remove(&app, window, cx)))
        });
        // Said once, where the button would be.
        let own_installer = (row.kind == "app" && stage != Stage::Missing).then_some("Housekeeper can't uninstall this one: it came with its own installer.");
        let panel = v_flex()
            .id("details")
            .map(|d| if lay.beside { d.flex_none().h_full().w(px(DETAILS)).border_l_1() } else { d.flex_1().min_w_0().min_h_0() })
            .py_5()
            .px(px(if lay.beside { 20. } else { lay.pad }))
            .gap(px(14.))
            .overflow_y_scroll()
            .border_color(c.line)
            .bg(c.side)
            .children(top)
            .child(
                h_flex()
                    .gap_3()
                    .child(app_icon(&row.name, row.icon.clone(), 48., false, cx))
                    .child(v_flex().flex_1().min_w_0().child(div().text_size(px(17.)).font_semibold().line_clamp(2).child(name.clone())).child(h_flex().gap_1().text_xs().text_color(color).children(spinner).child(div().min_w_0().child(state))))
                    .children(close),
            )
            .children(moved)
            // A risk is read before the command that takes it.
            .children(risk.into_iter().map(|w| div().w_full().p_3().rounded_lg().border_1().border_color(c.amber.opacity(0.4)).bg(c.amber.opacity(0.08)).text_size(px(13.)).child(w)))
            .child(panel(facts, cx))
            .children(words.into_iter().map(|w| div().w_full().text_size(px(13.)).text_color(c.quiet).child(w)))
            .children(self.log_link(&name, "detail-log", cx).map(|b| h_flex().child(b)))
            .children(main.map(|b| v_flex().child(b)))
            // In the place of the button that started it, so nothing moves.
            .children(self.live_box(row, cx).filter(|_| stage == Stage::Running))
            .children(news.map(|b| v_flex().child(b)))
            .when_some(skip, |d, (label, on)| {
                d.child(v_flex().child(Button::new("skip-version").outline().label(label).on_click(cx.listener(move |this, _, window, cx| {
                    this.set_skipped(&name, on, cx);
                    window.focus(&this.focus, cx);
                }))))
            })
            .children(uninstall.map(|b| v_flex().child(b)))
            .children(own_installer.map(|w| div().w_full().text_xs().text_color(c.quiet).child(w)));
        Some(panel.into_any_element())
    }

    // ── Messages ──────────────────────────────────────────────────────────────

    /// `shown` is how far it is in view, from 0 to 1.
    fn toast_view(&self, shown: f32, cx: &App) -> Option<impl IntoElement + use<>> {
        let c = Colors::of(cx);
        if shown <= 0. {
            return None;
        }
        let text = &self.last_toast;
        Some(
            h_flex().absolute().left_0().right_0().bottom(px(40. + 12. * shown)).opacity(shown).justify_center().child(
                div().px_4().py_2().rounded_lg().bg(c.text).text_color(c.bg).text_size(px(13.)).child(LiveRegion::new("toast", text.clone())),
            ),
        )
    }

    /// The question over the window. `later` says its harmless button has the keys.
    fn question_view(&self, lay: Layout, shown: f32, later: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let quiet = |s: String| div().w_full().text_color(c.quiet).child(s);
        let (title, body, no, yes) = match &self.last_question {
            Some(Question::Remove(name, plan)) => {
                let mut body: Vec<AnyElement> = plan.goes.iter().map(|g| quiet(g.clone()).into_any_element()).collect();
                if plan.data.is_some() {
                    let tick = Checkbox::new("remove-data").checked(self.remove_data).label("Move its settings and saved data to the trash too");
                    body.push(
                        tick.on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.remove_data = *on;
                            cx.notify();
                        }))
                        .into_any_element(),
                    );
                } else {
                    body.push(quiet("Its settings stay on this computer.".into()).into_any_element());
                }
                body.push(quiet("If it is open, close it first.".into()).into_any_element());
                let yes = Button::new("remove-now").danger().label("Uninstall").on_click(cx.listener(|this, _, window, cx| this.remove_now(window, cx)));
                (format!("Uninstall {name}?"), body, "Cancel", yes)
            }
            _ => {
                let names = |leaving: bool| -> Vec<&str> { self.rows.iter().filter(|r| self.stage(r) == Stage::Restart && r.leaving() == leaving).map(|r| r.name.as_str()).collect() };
                let parts: Vec<String> = [("installing", names(false)), ("uninstalling", names(true))].into_iter().filter(|(_, n)| !n.is_empty()).map(|(w, n)| format!("{w} {}", n.join(" and "))).collect();
                let body = quiet(format!("Save your work first. This finishes {}.", parts.join(", and ")));
                let yes = Button::new("restart-now").outline().label("Restart computer").on_click(cx.listener(|this, _, window, cx| this.restart_now(window, cx)));
                ("Restart your computer?".into(), vec![body.into_any_element()], "Later", yes)
            }
        };
        div().absolute().inset_0().when(self.question.is_some(), |d| d.occlude()).opacity(shown).bg(gpui_kit::black().opacity(0.6)).flex().items_center().justify_center().child(
            v_flex()
                .relative()
                .top(px(10. * (1. - shown)))
                .w(px(380.))
                .p_5()
                .gap_3()
                .rounded_xl()
                .border_1()
                .border_color(c.line2)
                .bg(c.card)
                .child(LiveRegion::new("question-title", title).text_base().font_semibold())
                .children(body)
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        // Enter presses the button with the ring.
                        .child(div().rounded_lg().border_2().border_color(if later { c.blue } else { gpui_kit::transparent_black() }).child(
                            Button::new("restart-later").track_focus(&self.later_focus).outline().label(no).on_click(cx.listener(|this, _, window, cx| this.close_question(window, cx))),
                        ))
                        .child(yes),
                ),
        )
        // The one key that works stays lit.
        .child(div().absolute().bottom_0().right_0().w(px(lay.full)).child(self.key_bar(lay, false, true, cx)))
    }

    /// The page's shortcuts, always in view under it: the same ones everywhere, and one that can
    /// do nothing now is dimmed. `list` is false under details that took the list's place.
    fn key_bar(&self, lay: Layout, table: bool, list: bool, cx: &App) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let open = self.sel.is_some();
        let can = !self.checking && self.error.is_none();
        let more = self.background(&self.shown(cx)).len();
        let all = can && more > 0;
        // The same words as the button.
        let all_word = if all && self.busy() { "Update more" } else { "Update all" };
        let at = self.rows.iter().find(|r| Some(&r.name) == self.cursor.as_ref());
        let picked = if table && list { self.picks.len() } else { 0 };
        let one = can && (!self.picks.is_empty() || at.is_some_and(|r| self.stage(r) == Stage::Ready));
        let key = |k: &'static str| div().px_1p5().min_w(px(20.)).text_center().rounded_sm().border_1().border_color(c.line2).bg(c.hi).text_color(c.text).text_size(px(11.)).child(k);
        let any = if table { !self.shown(cx).is_empty() } else { !self.board_groups(cx).is_empty() };
        type Hint = (&'static [&'static str], &'static str, bool);
        let mut keys: Vec<Hint> = vec![(&["↑", "↓"], if list { "Move" } else { "Next app" }, any)];
        if table && list {
            keys.push((&["Space"], "Select", at.is_some_and(|r| self.can_pick(r))));
        }
        keys.push((&["U"], if picked > 0 { "Update selected" } else { "Update" }, one));
        if list {
            keys.push((&["A"], all_word, all));
        }
        keys.push(if open {
            (&["Esc"], "Close", true)
        } else if picked > 0 {
            (&["Esc"], "Clear", true)
        } else {
            (&["Enter"], "Details", at.is_some())
        });
        if list {
            keys.push((&["F5"], "Check again", !self.busy() && !self.checking));
            keys.push((&["/"], "Search", true));
        }
        if self.view == Page::Activity || (self.view == Page::Manage && !table) {
            keys = vec![(&["↑", "↓"], "Scroll", true), (&["Esc"], "Back", true), (&["/"], "Search", true)];
        }
        if let Some(q) = &self.question {
            keys = vec![(&["Enter", "Esc"], if matches!(q, Question::Restart) { "Later" } else { "Cancel" }, true)];
        }
        // Nothing is listed: only the keys that do something.
        if !any && !table {
            keys.retain(|k| k.2);
        }
        // Where they don't all fit, the dimmed ones go first, then those with a button or field in view.
        let gap = if lay.full < 740. { 12. } else { 20. };
        let wide = |k: &Hint| k.0.iter().map(|k| 14. + 7. * k.chars().count() as f32).sum::<f32>() + 8. + 6.6 * k.1.len() as f32 + gap;
        let over = |keys: &[Hint]| keys.iter().map(wide).sum::<f32>() > lay.full - 2. * lay.pad + gap;
        while over(&keys)
            && let Some(i) = keys.iter().rposition(|k| !k.2)
        {
            keys.remove(i);
        }
        for spare in ["Check again", "Search", "Move"] {
            if over(&keys) {
                keys.retain(|k| k.1 != spare);
            }
        }
        h_flex()
            .flex_none()
            .h(px(38.))
            .px(px(lay.pad))
            .gap(px(if lay.full < 740. { 12. } else { 20. }))
            .border_t_1()
            .border_color(c.line)
            .bg(c.side)
            .text_xs()
            .text_color(c.quiet)
            .children(keys.into_iter().map(|(k, word, on)| h_flex().flex_none().gap_1().when(!on, |d| d.opacity(0.4)).children(k.iter().map(|k| key(k))).child(div().pl_0p5().child(word))))
    }
}

/// "installed → new" in about `room` characters, with only what changed in blue. The new version
/// is shortened last. Full versions in the tooltip.
pub(super) fn version_line(row: &Row, room: usize, cx: &App) -> AnyElement {
    let c = Colors::of(cx);
    let line = h_flex().gap(px(5.)).min_w_0().text_size(px(12.5)).text_color(c.quiet);
    let (from, to) = (row.installed.as_deref().unwrap_or(""), row.latest.as_deref().unwrap_or(""));
    if row.status != Status::Update {
        return line.child(div().truncate().child(elide(if from.is_empty() { to } else { from }, room))).into_any_element();
    }
    if is_count(row) || from.is_empty() {
        return line.child(div().truncate().text_color(c.blue).child(elide(to, room))).into_any_element();
    }
    let (old, all) = (from.chars().count(), to.chars().count());
    // The room is counted at 6.1 px a character.
    let wide = |a: &str, b: &str| version_width(a) + version_width(b) > room as f32 * 6.1;
    let long = wide(from, to);
    let arrow = || Icon::new(IconName::ArrowRight).size(px(12.)).flex_none().text_color(c.quiet);
    let named = || SharedString::from(format!("ver-{}", row.name));
    // Without the start they share, both often fit after all.
    if long
        && let Some((a, b)) = version_tails(from, to)
        && !wide(&a, &b)
    {
        let new = h_flex().flex_none().child(div().pr(px(5.)).child(arrow())).child("…").child(div().font_semibold().text_color(c.blue).child(b.trim_start_matches('…').to_string()));
        return line.id(named()).tooltip(tip(format!("Installed: {from}\nNew: {to}"))).child(div().min_w_0().truncate().child(a)).child(new).into_any_element();
    }
    // Too long side by side: one under the other, by the part that changed.
    if long && room < all + 10 {
        let (_, same, new) = version_parts(from, to, all);
        let same = if all <= room { same } else { "…".into() };
        let new = elide(&new, room.saturating_sub(same.chars().count()));
        let old = version_tails(from, to).map_or_else(|| from.to_string(), |(a, _)| a);
        return v_flex()
            .min_w_0()
            .text_size(px(12.5))
            .line_height(px(16.))
            .text_color(c.quiet)
            .id(named())
            .tooltip(tip(format!("Installed: {from}\nNew: {to}")))
            .child(h_flex().min_w_0().gap(px(5.)).child(div().min_w_0().truncate().child(old)).child(arrow()))
            .child(h_flex().min_w_0().child(same).child(div().truncate().font_semibold().text_color(c.blue).child(new)))
            .into_any_element();
    }
    let max = if !long { old.max(all) } else { all.min(room.saturating_sub(6).max(8)) };
    let (a, same, new) = version_parts(from, to, max);
    let a = if long { elide(&a, room.saturating_sub(all.min(max)).max(6)) } else { a };
    line.id(named())
        .tooltip(tip(format!("Installed: {from}\nNew: {to}")))
        .child(div().min_w_0().truncate().child(a))
        .child(h_flex().flex_none().child(div().pr(px(5.)).child(arrow())).child(same).child(div().font_semibold().text_color(c.blue).child(new)))
        .into_any_element()
}

/// The new version alone and in one colour, for a row that also says what is happening to it.
pub(super) fn new_version(row: &Row, room: usize, cx: &App) -> AnyElement {
    div().min_w_0().truncate().text_size(px(12.5)).text_color(Colors::of(cx).quiet).child(elide(row.latest.as_deref().unwrap_or(""), room)).into_any_element()
}

/// A tooltip with plain text.
pub(super) fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

pub(super) fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The "Edit raw…" tooltip: where sources.toml is, worked out once.
fn config_tip() -> &'static str {
    static TIP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TIP.get_or_init(|| format!("Opens {} in your text editor", config::config_path().display()))
}

/// A one-line result of the last change (an app ticked, an editor opened), read out when it changes.
pub(super) fn note_line(failed: bool, note: String, cx: &App) -> Div {
    let c = Colors::of(cx);
    let (icon, color) = if failed { (IconName::CircleAlert, c.bad) } else { (IconName::CircleCheck, c.ok) };
    h_flex()
        .gap_2()
        .items_start()
        .child(Icon::new(icon).size(px(16.)).flex_shrink_0().mt_0p5().text_color(color))
        .child(LiveRegion::new("manage-note", note).flex_1().min_w_0().text_color(if failed { color } else { c.quiet }))
}

/// Small grey text.
pub(super) fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_xs().text_color(Colors::of(cx).quiet).child(text.into())
}

/// What a page shows when the check found nothing and nothing is tracked.
pub(super) fn no_apps(cx: &App) -> Div {
    div().text_color(Colors::of(cx).quiet).child("No apps found yet. To track one, use Add app on the Manage apps page.")
}

/// An invisible layer that records where its row is drawn, under `key`.
pub(super) fn track_bounds(bounds: &std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<Pixels>>>>, key: String) -> Canvas<Option<Bounds<Pixels>>> {
    let bounds = bounds.clone();
    canvas(move |b, _, _| bounds.borrow_mut().insert(key, b), |_, _, _, _| {}).absolute().size_full()
}

/// The light behind a row in a panel: always when `on`, else under the pointer. Inset, because
/// the panel's corners are round. `group` is the row's own group.
pub(super) fn row_glow(group: &str, on: bool, cx: &App) -> Div {
    let hi = Colors::of(cx).hi;
    div().absolute().inset(px(4.)).rounded_lg().when(on, |d| d.bg(hi)).group_hover(SharedString::from(group.to_string()), |s| s.bg(hi))
}

/// A bordered group of rows with hairlines between them.
pub(super) fn panel(items: Vec<AnyElement>, cx: &App) -> Div {
    let c = Colors::of(cx);
    v_flex()
        .w_full()
        .rounded_xl()
        .border_1()
        .border_color(c.line)
        .bg(c.card)
        .overflow_hidden()
        .children(items.into_iter().enumerate().map(|(i, item)| div().when(i > 0, |d| d.border_t_1().border_color(c.line)).child(item)))
}

/// The app's own icon when it loads; otherwise a plain tile with its first letter.
/// `faded` for apps that aren't checked.
pub(super) fn app_icon(name: &str, icon: Option<PathBuf>, size: f32, faded: bool, cx: &App) -> AnyElement {
    let c = Colors::of(cx);
    let text = letter(name);
    let tile = move || {
        div()
            .size(px(size))
            .rounded(px(size * 0.25))
            .border_1()
            .border_color(c.line2)
            .bg(c.hi)
            .flex()
            .items_center()
            .justify_center()
            .text_color(c.quiet)
            .font_semibold()
            .text_size(px(size * 0.42))
            .child(text.clone())
            .into_any_element()
    };
    let el = match icon {
        Some(path) => div()
            .size(px(size))
            .flex_shrink_0()
            .child(
                img(path)
                    .size(px(size))
                    .object_fit(ObjectFit::Contain)
                    .with_loading(move || div().size(px(size)).rounded(px(size * 0.25)).bg(c.hi).into_any_element())
                    .with_fallback(tile),
            )
            .into_any_element(),
        None => div().flex_shrink_0().child(tile()).into_any_element(),
    };
    if faded { div().flex_shrink_0().opacity(0.45).child(el).into_any_element() } else { el }
}

/// Grey placeholder rows while the first check runs, shaped like the real ones.
pub(super) fn skeleton(cx: &App) -> Div {
    let grey = Colors::of(cx).hi;
    let rows: Vec<AnyElement> = [150., 110., 180., 130.]
        .into_iter()
        .map(|w| {
            h_flex()
                .gap_3()
                .px_4()
                .py_3()
                .child(Skeleton::new().bg(grey).size(px(36.)).rounded_lg())
                .child(v_flex().flex_1().gap_2().child(Skeleton::new().bg(grey).w(px(w)).h(px(12.))).child(Skeleton::new().bg(grey).w(px(110.)).h(px(9.))))
                .child(Skeleton::new().bg(grey).w(px(76.)).h(px(28.)).rounded_lg())
                .into_any_element()
        })
        .collect();
    v_flex().gap_3().child(Skeleton::new().bg(grey).w(px(90.)).h(px(12.))).child(panel(rows, cx))
}

/// The check itself failed (say, a broken sources.toml): what's wrong, and a way to fix it.
pub(super) fn error_banner(msg: &str, cx: &mut Context<Gui>) -> impl IntoElement + use<> {
    let c = Colors::of(cx);
    v_flex()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(c.bad.opacity(0.45))
        .bg(c.bad.opacity(0.06))
        .child(
            h_flex()
                .gap_2()
                .items_start()
                .child(Icon::new(IconName::TriangleAlert).size(px(16.)).flex_shrink_0().text_color(c.bad).mt_0p5())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().font_semibold().child(error_title(msg)))
                        .child(div().text_color(c.quiet).child("Fix it, then press Check again.")),
                ),
        )
        .child(
            div()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(c.hi)
                .font_family(cx.theme().mono_font_family.clone())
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
