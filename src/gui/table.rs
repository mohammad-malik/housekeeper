//! The table behind All apps, the categories and search: every app in a sortable list, with
//! status buttons, tick boxes and a keyboard row.

use super::logic::*;
use super::view::*;
use super::*;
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
}

const TICK: f32 = 20.;
const GAP: f32 = 14.;

impl Columns {
    fn new(lay: Layout, one_category: bool) -> Columns {
        // The last 2 px are the cursor mark.
        let room = lay.main - 2. * lay.pad - TICK - 2.;
        if !lay.wide {
            // The next step sits under the name.
            let (new, button) = if lay.narrow { (120., 96.) } else { (150., 104.) };
            return Columns { name: room - new - button - 3. * GAP, category: 0., source: 0., installed: 0., new, next: 0., button };
        }
        let category = if lay.main > 1110. && !one_category { 112. } else { 0. };
        let source = if lay.main > 960. { 124. } else { 0. };
        let (next, button) = (176., 112.);
        let gaps = 5. + (category > 0.) as u8 as f32 + (source > 0.) as u8 as f32;
        // What is left is shared: names get the larger part.
        let rest = room - category - source - next - button - gaps * GAP;
        Columns { name: rest * 0.4, category, source, installed: rest * 0.3, new: rest * 0.3, next, button }
    }
}

/// A cell of a given width, or nothing.
fn cell(w: f32, child: impl IntoElement) -> Option<Div> {
    (w > 0.).then(|| div().flex_none().w(px(w)).min_w_0().child(child))
}

impl Gui {
    fn columns(&self, lay: Layout, cx: &App) -> Columns {
        Columns::new(lay, matches!(self.view, Page::Category(_)) && self.query(cx).is_empty())
    }

    /// Above the list and always in view: the status buttons (or what is ticked), then the column names.
    pub(super) fn table_head(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let col = self.columns(lay, cx);
        let tools = if self.picks.is_empty() { self.filters(lay, cx).into_any_element() } else { self.picked_bar(cx).into_any_element() };
        let shown: Vec<String> = self.shown(cx).iter().map(|(r, _)| r.name.clone()).collect();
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
            cell(col.next, head(Sort::Next, "Next step", cx)),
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
                    .child(div().flex_none().w(px(TICK)).child(
                        Checkbox::new("pick-all").checked(all).indeterminate(some).accessibility_label("Select all shown").on_change(cx.listener(move |this, _: &bool, _, cx| {
                            if all {
                                this.picks.clear();
                            } else {
                                this.picks = shown.iter().cloned().collect();
                            }
                            cx.notify();
                        })),
                    ))
                    .children(names.into_iter().flatten()),
            )
            .child(div().h(px(1.)).bg(c.line))
    }

    fn filters(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let pool = self.pool(cx);
        let mut chips = h_flex().flex_1().min_w_0().gap(px(if lay.narrow { 2. } else { 4. }));
        for (f, label) in Filter::EACH {
            let n = pool.iter().filter(|(_, s)| f.fits(*s)).count();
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
                    .px(px(if lay.narrow { 8. } else { 12. }))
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
        // Where apps came from; the smallest windows leave it to the details.
        let source = (lay.main >= 600.).then(|| {
            let mut all: Vec<&'static str> = self.rows.iter().map(|r| source_label(&r.kind)).collect();
            all.sort_unstable();
            all.dedup();
            let (now, gui) = (self.source_filter, cx.entity());
            Button::new("source").outline().label(now.unwrap_or("Any source")).dropdown_caret(true).accessibility_label("Filter by source").dropdown_menu(move |mut menu, _, _| {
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
        });
        h_flex().w_full().gap_2().child(chips).children(source)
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

    pub(super) fn table(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        if self.rows.is_empty() && self.checking {
            return div().px(px(lay.pad)).pt_4().child(skeleton(cx));
        }
        let groups = self.groups(cx);
        if groups.is_empty() {
            return div().px(px(lay.pad)).py_5().text_color(c.quiet).child("No app matches. Clear the search or the filters to see more.");
        }
        let col = self.columns(lay, cx);
        let mut out = v_flex();
        for (title, hint, rows) in groups {
            out = out.child(
                h_flex()
                    .px(px(lay.pad))
                    .pt_4()
                    .pb_1p5()
                    .gap_2()
                    .text_size(px(13.))
                    .child(div().font_semibold().child(title))
                    .child(div().text_xs().text_color(c.quiet).child(rows.len().to_string()))
                    .when(!hint.is_empty(), |d| d.child(div().text_xs().text_color(c.quiet).child(hint))),
            );
            for (row, stage) in rows {
                out = out.child(self.table_row(row, stage, col, lay, cx));
            }
        }
        out
    }

    fn table_row(&self, row: &Row, stage: Stage, col: Columns, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let (key, name) = (format!("row:{}", row.name), row.name.clone());
        let picked = self.picks.contains(&name);
        let open = self.sel.as_ref() == Some(&name);
        let at = self.cursor.as_ref() == Some(&name);
        let quiet = |s: String| div().truncate().text_color(c.quiet).child(s);
        let (icon, word, color) = self.state_of(row, stage, cx);
        let (from, to) = (row.installed.clone().unwrap_or_default(), row.latest.clone().unwrap_or_default());
        let new = if !stage.pending() && stage != Stage::Skipped {
            div()
        } else if is_count(row) || from.is_empty() {
            div().truncate().text_color(c.blue).child(to.clone())
        } else {
            // About 7 px a character.
            let (_, same, new) = version_parts(&from, &to, ((col.new / 7.2) as usize).max(10));
            h_flex().overflow_hidden().text_color(c.quiet).child(same).child(div().font_semibold().text_color(c.blue).child(new))
        };
        let new = div().id(SharedString::from(format!("new-{name}"))).text_size(px(12.5)).when(stage.pending(), |d| d.tooltip(tip(to))).child(new);
        let who = v_flex().min_w_0().flex_1().child(div().font_medium().truncate().child(name.clone())).when(!lay.wide, |d| d.child(div().text_xs().text_color(color).truncate().child(word.clone())));
        let next = h_flex().gap_2().min_w_0().text_color(color).children(icon).child(div().min_w_0().truncate().child(word));
        let (tick, press) = (name.clone(), name.clone());
        h_flex()
            .id(SharedString::from(format!("row-{name}")))
            .relative()
            .track_focus(&self.row_handle(&key, cx))
            .tab_stop(false)
            .child(track_bounds(&self.row_bounds, key))
            .px(px(lay.pad))
            .gap(px(GAP))
            .h(px(if !lay.wide { 54. } else if stage.pending() || stage.held() { 46. } else { 42. }))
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
                div().id(SharedString::from(format!("tick-{name}"))).flex_none().w(px(TICK)).on_click(|_, _, cx| cx.stop_propagation()).child(
                    Checkbox::new(SharedString::from(format!("pick-{name}"))).checked(picked).accessibility_label(format!("Select {name}")).on_change(cx.listener(move |this, _: &bool, _, cx| this.toggle_pick(&tick, cx))),
                ),
            )
            .children(cell(col.name, h_flex().gap_2p5().min_w_0().child(app_icon(&name, row.icon.clone(), 24., false, cx)).child(who)))
            .children(cell(col.category, quiet(crate::category::ALL[self.category(row)].to_string())))
            .children(cell(col.source, quiet(source_label(&row.kind).to_string())))
            .children(cell(col.installed, quiet(if from.is_empty() { "–".into() } else { from }).text_size(px(12.5))))
            .children(cell(col.new, new))
            .children(cell(col.next, next))
            .child(div().flex_none().w(px(col.button)).flex().justify_end().children(self.row_button(row, stage, true, "act", cx)))
    }
}
