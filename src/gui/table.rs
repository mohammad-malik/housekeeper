//! The table behind All apps, the categories and search: every app in a sortable list, with
//! status buttons, tick boxes and a keyboard row.

use super::logic::*;
use super::view::*;
use super::*;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

/// Column widths; a column with no room for it is 0 and isn't drawn.
#[derive(Clone, Copy)]
struct Columns {
    name: f32,
    category: f32,
    source: f32,
    installed: f32,
    new: f32,
    next: f32,
    button: f32,
    /// Under a held back app's name: room for its version beside the reason, in every such row.
    both: bool,
}

const TICK: f32 = 20.;
const GAP: f32 = 14.;

impl Columns {
    /// What the longest name, version and status need, in pixels.
    fn new(lay: Layout, one_category: bool, longest: f32, version: f32, status: f32) -> Columns {
        // The last 2 px are the cursor mark.
        let room = lay.main - 2. * lay.pad - TICK - 2.;
        if lay.main < 740. {
            // The next step sits under the name.
            let (new, button) = if lay.main < 600. { (114., 96.) } else { (if lay.main >= 680. { 200. } else { 150. }, 104.) };
            return Columns { name: room - new - button - 3. * GAP, category: 0., source: 0., installed: 0., new, next: 0., button, both: false };
        }
        let category = if lay.main > 1110. && !one_category { 92. } else { 0. };
        let source = if lay.main > 960. { 108. } else { 0. };
        // No wider than its words; names and versions get the rest.
        let (next, button) = (status.clamp(64., if lay.main > 1300. { 300. } else { 200. }), 96.);
        let left = |category: f32, source: f32| room - category - source - next - button - (5. + (category > 0.) as u8 as f32 + (source > 0.) as u8 as f32) * GAP;
        // Versions are what the table is for: the source, then the category, make way for them.
        // Both are in the details, and the source has a filter.
        let need = longest.min(300.) + 2. * version;
        let source = if left(category, source) < need { 0. } else { source };
        let category = if left(category, source) < need { 0. } else { category };
        let rest = left(category, source);
        // Where names and versions don't both fit, the versions, and at least a usual name's length.
        let name = longest.clamp(rest * 0.36, rest * 0.46).min((rest - 2. * version).max(216.)).max(rest - 2. * version - 200.);
        Columns { name, category, source, installed: (rest - name) / 2., new: (rest - name) / 2., next, button, both: false }
    }
}

/// A cell of a given width, or nothing.
fn cell(w: f32, child: impl IntoElement) -> Option<Div> {
    (w > 0.).then(|| div().flex_none().w(px(w)).min_w_0().child(child))
}

impl Gui {
    fn columns(&self, lay: Layout, cx: &App) -> Columns {
        // Of every app here, so a status filter never moves the columns.
        let shown = self.pool(cx);
        // About 7.4 px a character, beside the icon.
        let longest = shown.iter().map(|(r, _)| r.name.chars().count()).max().unwrap_or(0) as f32 * 7.4 + 40.;
        let version = shown.iter().flat_map(|(r, s)| [r.installed.as_ref(), r.latest.as_ref().filter(|_| s.newer())]).flatten().map(|v| v.chars().count()).max().unwrap_or(0);
        let version = version.min(32) as f32 * 6.6;
        let status = shown
            .iter()
            .filter_map(|(r, s)| {
                let (plain, _, word, _) = self.status_cell(r, *s, true, cx);
                let log = if matches!(self.jobs.get(&r.name), Some(Job::Failed { .. })) { 64. } else { 0. };
                (!plain).then(|| word.chars().count() as f32 * 6.5 + 25. + log)
            })
            .fold(0., f32::max);
        let mut col = Columns::new(lay, matches!(self.view, Page::Category(_)) && self.query(cx).is_empty(), longest, version, status);
        let held = |r: &Row, s: Stage| r.installed.as_ref().map_or(0, |v| v.chars().count()) + 3 + self.status_cell(r, s, false, cx).2.chars().count();
        // About 5.6 px a character, beside the icon.
        col.both = shown.iter().filter(|(r, s)| s.held() && !self.jobs.contains_key(&r.name)).all(|(r, s)| held(r, *s) as f32 * 5.6 < col.name - 34.);
        col
    }

    /// A row's status: whether its group's title and button already say it, its icon, words and colour.
    fn status_cell(&self, row: &Row, stage: Stage, column: bool, cx: &App) -> (bool, Option<AnyElement>, String, Hsla) {
        let (icon, word, color) = self.state_of(row, stage, cx);
        let job = self.jobs.get(&row.name);
        let failed = matches!(job, Some(Job::Failed { .. }));
        let plain = !failed && !self.removing.contains(&row.name) && (matches!(stage, Stage::Ready | Stage::Restart | Stage::UpToDate | Stage::Missing) || (stage == Stage::Done && !self.in_updates(row, stage)));
        let word = match job {
            // The icon says it failed; the room is for the reason.
            Some(Job::Failed { reason, .. }) if column && stage != Stage::Running => capital(reason),
            _ if stage == Stage::Broken => short_reason(row, stage),
            _ => word,
        };
        (plain, icon, word, color)
    }

    /// Above the list and always in view: the status buttons (or what is ticked), then the column names.
    pub(super) fn table_head(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let col = self.columns(lay, cx);
        let tools = if self.picks.is_empty() { self.filters(lay, cx).into_any_element() } else { self.picked_bar(cx).into_any_element() };
        let shown: Vec<String> = self.shown(cx).iter().filter(|(r, _)| self.can_pick(r)).map(|(r, _)| r.name.clone()).collect();
        let none = shown.is_empty();
        let all = !shown.is_empty() && shown.iter().all(|n| self.picks.contains(n));
        let some = !all && shown.iter().any(|n| self.picks.contains(n));
        let head = |by: Sort, label: &'static str, cx: &mut Context<Self>| {
            let (now, back) = self.sort;
            let on = now == by;
            h_flex()
                .id(label)
                .role(gpui_kit::accesskit::Role::Button)
                .aria_label(format!("Sort by {label}"))
                .tab_index(0)
                .gap_1()
                .cursor_pointer()
                .border_b_1()
                .border_color(gpui_kit::transparent_black())
                .focus_visible(|s| s.border_color(c.blue))
                .when(on, |d| d.text_color(c.text))
                .hover(|s| s.text_color(c.text))
                .child(label)
                .when(on, |d| d.child(Icon::new(if back { IconName::ArrowDown } else { IconName::ArrowUp }).size(px(12.))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sort = (by, on && !back);
                    cx.notify();
                }))
        };
        let names = [
            cell(col.name, head(Sort::Name, "Name", cx)),
            cell(col.category, head(Sort::Category, "Category", cx)),
            cell(col.source, head(Sort::Source, "Source", cx)),
            cell(col.installed, head(Sort::Installed, "Installed", cx)),
            cell(col.new, "New version"),
            cell(col.next, head(Sort::Next, "Status", cx)),
        ];
        v_flex()
            .flex_none()
            .child(h_flex().px(px(lay.pad)).pb_3().min_h(px(44.)).child(tools))
            .child(
                h_flex()
                    .h(px(36.))
                    .px(px(lay.pad))
                    // As wide as the rows' cursor mark, to stay in line with them.
                    .border_l_2()
                    .border_color(gpui_kit::transparent_black())
                    .gap(px(GAP))
                    .text_xs()
                    .text_color(c.quiet)
                    .child(div().flex_none().w(px(TICK)).when(!none, |d| d.child(
                        Checkbox::new("pick-all").checked(all).indeterminate(some).accessibility_label("Select all shown").on_change(cx.listener(move |this, _: &bool, _, cx| {
                            if all {
                                this.picks.clear();
                            } else {
                                this.picks = shown.iter().cloned().collect();
                            }
                            cx.notify();
                        })),
                    )))
                    .children(names.into_iter().flatten()),
            )
            .child(div().h(px(1.)).bg(c.line))
    }

    fn filters(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let pool = self.pool(cx);
        // On one line or as menus, so opening the details never changes the height above the list.
        // About 7 px a character, and 36 around each button.
        let long: f32 = Filter::EACH
            .iter()
            .map(|(f, label)| (label, pool.iter().filter(|(_, s)| f.fits(*s) && *s != Stage::Missing).count(), *f == Filter::All || *f == self.status_filter))
            .filter(|(_, n, stays)| *n > 0 || *stays)
            .map(|(label, n, _)| (label.chars().count() + n.to_string().len()) as f32 * 7. + 36.)
            .sum();
        if lay.least < 740. || long > lay.least - 2. * lay.pad - 150. {
            return self.filter_menus(cx).into_any_element();
        }
        let mut chips = h_flex().flex_1().min_w_0().gap(px(4.));
        for (f, label) in Filter::EACH {
            let n = pool.iter().filter(|(_, s)| f.fits(*s) && *s != Stage::Missing).count();
            let on = self.status_filter == f;
            // Buttons that lead nowhere stay away.
            if n == 0 && f != Filter::All && !on {
                continue;
            }
            chips = chips.child(
                h_flex()
                    .id(SharedString::from(format!("filter-{label}")))
                    .role(gpui_kit::accesskit::Role::Button)
                    .aria_label(format!("{label}, {}", plural(n, "app")))
                    .aria_selected(on)
                    .tab_index(0)
                    .flex_none()
                    .h(px(32.))
                    .px(px(12.))
                    .gap(px(6.))
                    .rounded_lg()
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .focus_visible(|s| s.border_color(c.blue))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(if on { c.text } else { c.quiet })
                    .when(on, |d| d.bg(c.hi).font_medium())
                    .when(!on, |d| d.hover(|s| s.bg(c.card).text_color(c.text)))
                    .child(label)
                    .child(div().text_xs().child(n.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.status_filter = f;
                        this.picks.clear();
                        this.scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    })),
            );
        }
        let source = self.source_menu(cx);
        h_flex().w_full().gap_2().child(chips).child(source).into_any_element()
    }

    /// Where apps came from.
    fn source_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut all: Vec<&'static str> = self.rows.iter().map(|r| source_label(&r.kind)).collect();
        all.sort_unstable();
        all.dedup();
        let (now, gui) = (self.source_filter, cx.entity());
        let button = Button::new("source").outline().label(now.unwrap_or("Any source")).dropdown_caret(true);
        button.accessibility_label("Filter by source").dropdown_menu(move |mut menu, _, _| {
            for (label, pick) in std::iter::once(("Any source", None)).chain(all.iter().map(|s| (*s, Some(*s)))) {
                let gui = gui.clone();
                menu = menu.item(PopupMenuItem::new(label).checked(now == pick).on_click(move |_, _, cx| {
                    gui.update(cx, |g, cx| {
                        g.source_filter = pick;
                        g.picks.clear();
                        cx.notify();
                    })
                }));
            }
            menu
        })
    }

    /// The status buttons as one menu, for a window too small to show them all.
    fn filter_menus(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pool = self.pool(cx);
        let now = self.status_filter;
        let items: Vec<(Filter, String)> = Filter::EACH
            .into_iter()
            .map(|(f, label)| (f, label, pool.iter().filter(|(_, s)| f.fits(*s) && *s != Stage::Missing).count()))
            .filter(|(f, _, n)| *n > 0 || *f == Filter::All || *f == now)
            .map(|(f, label, n)| (f, format!("{} ({n})", if f == Filter::All { "Any status" } else { label })))
            .collect();
        let label = items.iter().find(|(f, _)| *f == now).map(|(_, l)| l.clone()).unwrap_or_default();
        let gui = cx.entity();
        let status = Button::new("status").outline().label(label).dropdown_caret(true).accessibility_label("Filter by status").dropdown_menu(move |mut menu, _, _| {
            for (f, label) in items.clone() {
                let gui = gui.clone();
                menu = menu.item(PopupMenuItem::new(label).checked(f == now).on_click(move |_, _, cx| {
                    gui.update(cx, |g, cx| {
                        g.status_filter = f;
                        g.picks.clear();
                        g.scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    })
                }));
            }
            menu
        });
        h_flex().w_full().gap_2().child(status).child(self.source_menu(cx))
    }

    /// What is ticked, and the button to update it.
    fn picked_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let (n, work) = (self.picks.len(), self.picked_work());
        let ready = work.len();
        h_flex()
            .w_full()
            .gap_2()
            .child(div().font_semibold().text_size(px(13.)).pr_1().child(format!("{n} selected")))
            .when(ready > 0 && self.error.is_none(), |d| {
                d.child(Button::new("update-picked").primary().label(format!("Update {ready}")).disabled(self.checking).on_click(cx.listener(move |this, _, window, cx| {
                    this.picks.clear();
                    this.start_jobs(work.clone(), window, cx);
                })))
            })
            .child(Button::new("clear-picked").outline().label("Clear").on_click(cx.listener(|this, _, window, cx| {
                this.picks.clear();
                window.focus(&this.focus, cx);
                cx.notify();
            })))
            .when(ready < n, |d| d.child(div().min_w_0().truncate().text_xs().text_color(c.quiet).child(format!("{} nothing to install here", if n - ready == 1 { "1 has".into() } else { format!("{} have", n - ready) }))))
    }

    pub(super) fn table(&self, lay: Layout, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        if self.rows.is_empty() && self.checking {
            return div().px(px(lay.pad)).pt_4().child(skeleton(cx));
        }
        if self.rows.is_empty() && self.error.is_none() {
            return div().px(px(lay.pad)).py_5().child(no_apps(cx));
        }
        let groups = self.groups(cx);
        if groups.is_empty() {
            return div().px(px(lay.pad)).py_5().text_color(c.quiet).child("No app matches. Clear the search or the filters to see more.");
        }
        let col = self.columns(lay, cx);
        let mut out = v_flex();
        for (title, hint, rows) in groups {
            // A finished update keeps its row under Updates for now: the number is what is left.
            let (all, last) = (rows.len(), rows.len() - 1);
            let n = rows.iter().filter(|(_, s)| title != "Updates" || s.pending()).count();
            let head = h_flex()
                    .px(px(lay.pad))
                    .pt_4()
                    .pb_1p5()
                    .gap_2()
                    .text_size(px(13.))
                    .child(div().font_semibold().child(title))
                    .child(div().text_xs().text_color(c.quiet).child(if n < all { format!("{n} left") } else { n.to_string() }))
                    .when(!hint.is_empty(), |d| d.child(div().text_xs().text_color(c.quiet).child(hint)))
                    // One restart finishes them all, so one button does too.
                    .when(title == "Restart to finish", |d| d.child(div().flex_1()).child(self.restart_button(cx)));
            out = out.child(self.moved(title.to_string(), false, head, window, cx));
            for (i, (row, stage)) in rows.into_iter().enumerate() {
                let line = self.table_row(row, stage, i == last, col, lay, cx);
                out = out.child(self.moved(format!("{title} {}", row.name), false, line, window, cx));
            }
        }
        out
    }

    fn table_row(&self, row: &Row, stage: Stage, last: bool, col: Columns, lay: Layout, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = Colors::of(cx);
        let (key, name) = (format!("row:{}", row.name), row.name.clone());
        let picked = self.picks.contains(&name);
        let open = self.sel.as_ref() == Some(&name);
        let at = self.cursor.as_ref() == Some(&name);
        let quiet = |s: String| div().truncate().text_color(c.quiet).child(s);
        let (plain, icon, word, color) = self.status_cell(row, stage, col.next > 0., cx);
        let button = (stage != Stage::Restart).then(|| self.row_button(row, stage, "act", cx)).flatten();
        // A version may run on into cells this row leaves empty.
        let mut new_width = col.new;
        if plain && col.next > 0. {
            new_width += GAP + col.next;
        }
        if plain && button.is_none() {
            new_width += GAP + col.button;
        }
        // "Update" is short, and leaves some of the button's cell.
        let spare = if (plain && stage == Stage::Ready) || (col.next == 0. && stage == Stage::Running) { 24. } else { 0. };
        new_width += spare;
        let (from, to) = (row.installed.clone().unwrap_or_default(), row.latest.clone().unwrap_or_default());
        // Just updated: the check that reads the new version from the computer is still to come.
        let from = if stage == Stage::Done && !to.is_empty() { to.clone() } else { from };
        let under = col.next == 0.;
        // About 5.6 px a character, beside the icon.
        let fits = |chars: usize, more: f32| chars as f32 * 5.6 + more < col.name - 34.;
        // About 6.7 px a character.
        let most = ((new_width / 6.7) as usize).max(10);
        // One above the other's level, both drop the start they share when either is too long.
        let tails = if under && (stage.newer() || stage == Stage::Skipped) && (!fits(from.chars().count(), 0.) || to.chars().count() > most) { version_tails(&from, &to) } else { None };
        let new = if !stage.newer() && stage != Stage::Skipped {
            div()
        } else if stage == Stage::Running {
            // Under way: blue is for what still waits for you.
            let (_, same, new) = version_parts(&from, &to, most);
            div().truncate().text_color(c.quiet).child(tails.as_ref().map_or(format!("{same}{new}"), |(_, b)| b.clone()))
        } else if is_count(row) || from.is_empty() {
            div().truncate().text_color(c.blue).child(to.clone())
        } else {
            let (_, same, new) = match &tails {
                Some((_, b)) => (String::new(), "…".to_string(), elide(b.trim_start_matches('…'), most)),
                None => version_parts(&from, &to, most),
            };
            h_flex().overflow_hidden().text_color(c.quiet).child(same).child(div().font_semibold().text_color(c.blue).child(new))
        };
        let new = div().id(SharedString::from(format!("new-{name}"))).text_size(px(12.5)).when(stage.newer(), |d| d.tooltip(tip(to))).when(col.next == 0., |d| d.pt(px(20.))).child(new);
        let from = if under { tails.map_or(from, |(a, _)| a) } else { from };
        let job = self.jobs.get(&row.name);
        let failed = matches!(job, Some(Job::Failed { .. })) && stage != Stage::Running;
        let small_log = (under && failed).then(|| self.log_link(&name, "table-log", cx)).flatten();
        // With "Show log" beside it, red and "Retry" say it failed: the room is for the reason.
        let no_room = small_log.is_some() && !matches!(job, Some(Job::Failed { reason, .. }) if fits(reason.chars().count(), 62.));
        let (word, small_log) = match job {
            Some(Job::Failed { reason, .. }) if small_log.is_some() && fits(reason.chars().count(), 62.) => (capital(reason), small_log),
            Some(Job::Failed { reason, .. }) if small_log.is_some() && !fits(word.chars().count(), 0.) => (capital(reason), None),
            _ => (word, None),
        };
        let (spinner, icon) = if under { (icon.filter(|_| job == Some(&Job::Running)), None) } else { (None, icon) };
        let who = v_flex().min_w_0().flex_1().child(div().font_medium().truncate().child(name.clone())).when(col.next == 0., |d| {
            // There is no Installed column here, so that takes the place of a word that adds nothing.
            let active = !plain && matches!(stage, Stage::Running | Stage::Done) && fits(from.chars().count() + 3 + word.chars().count(), 20.);
            let held = !from.is_empty() && (active || (stage.held() && job.is_none() && col.both));
            let version = (plain || held).then(|| div().map(|d| if held { d.flex_none() } else { d.min_w_0().truncate() }).text_color(c.quiet).child(if held { format!("{from} · ") } else { from.clone() }));
            d.child(h_flex().min_w_0().text_xs().text_color(color).children(version).children(spinner.map(|s| div().flex_none().pr_1().child(s))).when(!plain, |d| d.child(div().min_w_0().truncate().child(word.clone()))).children(small_log.map(|l| div().flex_none().pl_1().child(l))))
        });
        let log_icon = no_room.then(|| self.log_link(&name, "table-log", cx)).flatten().map(|b| b.label("").icon(lucide(Lucide::ScrollText)).tooltip("Show log"));
        let log = (col.next >= 200.).then(|| self.log_link(&name, "table-log", cx)).flatten();
        let next = h_flex().gap_2().min_w_0().text_color(color).when(!plain, |d| d.children(icon).child(div().min_w_0().truncate().child(word))).children(log);
        let (tick, press) = (name.clone(), name.clone());
        h_flex()
            .id(SharedString::from(format!("row-{name}")))
            .relative()
            .track_focus(&self.row_handle(&key, cx))
            .tab_stop(false)
            .child(track_bounds(&self.row_bounds, key))
            // A faint line leads the eye from the name to the button.
            .when(!last, |d| d.child(div().absolute().left(px(lay.pad)).right(px(lay.pad)).bottom_0().h(px(1.)).bg(c.line.opacity(0.6))))
            .px(px(lay.pad))
            .gap(px(GAP))
            .h(px(if matches!(stage, Stage::UpToDate | Stage::Missing | Stage::Skipped) { 42. } else { 50. }))
            .text_size(px(13.))
            .cursor_pointer()
            .border_l_2()
            .border_color(if at { c.blue } else { gpui_kit::transparent_black() })
            .map(|d| {
                if picked || open {
                    d.bg(if picked { c.tint } else { c.hi })
                } else {
                    d.when(at, |d| d.bg(c.card)).hover(|s| s.bg(c.card))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| this.select(&press, cx)))
            .child(
                // A near miss of the box must not open the details.
                div().id(SharedString::from(format!("tick-{name}"))).flex_none().w(px(TICK)).when(self.can_pick(row), |d| d.on_click(|_, _, cx| cx.stop_propagation()).child(
                    Checkbox::new(SharedString::from(format!("pick-{name}"))).checked(picked).accessibility_label(format!("Select {name}")).on_change(cx.listener(move |this, _: &bool, _, cx| this.toggle_pick(&tick, cx))),
                )),
            )
            .children(cell(col.name, h_flex().gap_2p5().min_w_0().child(app_icon(&name, row.icon.clone(), 24., false, cx)).child(who)))
            .children(cell(col.category, quiet(crate::category::ALL[self.category(row)].to_string())))
            .children(cell(col.source, quiet(source_label(&row.kind).to_string())))
            .children(cell(col.installed, quiet(if from.is_empty() { "–".into() } else { from }).text_size(px(12.5))))
            .children(cell(new_width, new))
            .children((!plain).then(|| cell(col.next, next)).flatten())
            .when(!plain || button.is_some(), |d| d.child(div().flex_none().w(px(col.button - spare)).flex().items_center().justify_end().gap_1().children(log_icon).children(button)))
    }
}
