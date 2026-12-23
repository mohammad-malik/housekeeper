//! The Updates page: what to do now, step by step from Ready to Done today, then what is held
//! back, then everything that is up to date.

use super::logic::*;
use super::view::*;
use super::*;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

/// One step on the line from Ready to Done today.
struct Step<'a> {
    stage: Stage,
    title: &'static str,
    /// Said when the step is empty.
    hint: &'static str,
    rows: Vec<(&'a Row, Stage)>,
}

impl Gui {
    pub(super) fn board(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut out = v_flex().gap(px(if lay.narrow { 18. } else { 24. }));
        if let Some(e) = self.error.clone() {
            // "Edit tracked apps" says here whether an editor opened.
            let note = self.manage_note.clone().map(|(failed, n)| note_line(failed, n, cx));
            out = out.child(v_flex().gap_3().child(error_banner(&e, cx)).children(note));
        }
        if self.rows.is_empty() {
            return if self.checking && self.error.is_none() { out.child(skeleton(cx)) } else { out };
        }
        let rows = self.shown(cx);
        let at = |s: Stage| -> Vec<(&Row, Stage)> { rows.iter().filter(|(_, x)| *x == s).copied().collect() };
        let started = rows.iter().any(|(_, s)| matches!(s, Stage::Running | Stage::Done));
        let mut running = at(Stage::Running);
        running.sort_by_key(|(r, _)| self.jobs.get(&r.name) == Some(&Job::Queued));
        let steps = [
            Step { stage: Stage::Ready, title: "Ready", hint: if started { "Nothing left to start" } else { "Nothing to start" }, rows: at(Stage::Ready) },
            Step { stage: Stage::Running, title: "Updating", hint: "Nothing running", rows: running },
            Step { stage: Stage::Restart, title: "Restart", hint: "Nothing needs a restart", rows: at(Stage::Restart) },
            Step { stage: Stage::Done, title: "Done today", hint: "Nothing yet", rows: at(Stage::Done) },
        ];
        let held: Vec<(&Row, Stage)> = rows.iter().filter(|(_, s)| s.held()).copied().collect();
        let fine = at(Stage::UpToDate);
        let to_do = steps[..3].iter().any(|s| !s.rows.is_empty());
        let done = !steps[3].rows.is_empty();

        if to_do {
            out = out.child(self.track(steps, lay, cx));
        } else {
            if self.error.is_none() && !rows.iter().any(|(_, s)| s.pending()) && !self.first_check() {
                out = out.child(self.calm(&rows, cx));
            }
            if done {
                let [_, _, _, last] = steps;
                let title = section("Done today", format!("{} updated", plural(last.rows.len(), "app")), cx);
                let items = last.rows.iter().map(|(r, s)| self.step_row(r, *s, lay.main, cx)).collect();
                out = out.child(v_flex().gap_2p5().child(title).child(panel(items, cx)));
            }
        }
        if !held.is_empty() {
            let items = held.iter().map(|(r, s)| self.held_row(r, *s, lay, cx)).collect();
            out = out.child(v_flex().gap_2p5().child(section("Held back", "Update all skips these", cx)).child(panel(items, cx)));
        }
        if !fine.is_empty() {
            out = out.child(self.fine(fine, lay, cx));
        }
        out
    }

    fn first_check(&self) -> bool {
        self.checking && self.checked_at.is_none()
    }

    /// The four steps: side by side on a line in a wide window, else one under the other.
    fn track(&self, steps: [Step; 4], lay: Layout, cx: &mut Context<Self>) -> AnyElement {
        let c = Colors::of(cx);
        // Stacked, a step shows only when something is in it.
        let steps: Vec<Step> = steps.into_iter().filter(|s| lay.wide || !s.rows.is_empty()).collect();
        let count = steps.len();
        let mut columns: Vec<AnyElement> = vec![];
        // The room each filled step gets.
        let empties = steps.iter().filter(|s| s.rows.is_empty()).count();
        let room = lay.main - 2. * lay.pad;
        let width = if lay.wide { (room - 42. - 150. * empties as f32) / (count - empties).max(1) as f32 } else if lay.narrow { room } else { room - 34. };
        for (i, step) in steps.into_iter().enumerate() {
            let (n, last) = (step.rows.len(), i + 1 == count);
            let empty = n == 0;
            let node = div().flex_none().text_xs().font_semibold().child(n.to_string());
            let node = if lay.narrow {
                node.font_weight(FontWeight::MEDIUM).text_color(c.quiet)
            } else {
                let node = node.size(px(22.)).rounded_full().border_1().flex().items_center().justify_center();
                match step.stage {
                    _ if empty => node.border_color(c.line2).text_color(c.quiet),
                    Stage::Ready => node.border_color(c.text).bg(c.text).text_color(c.bg),
                    Stage::Running => node.border_color(c.blue).text_color(c.blue),
                    Stage::Done => node.border_color(c.ok).bg(c.ok).text_color(c.bg),
                    _ => node.border_color(c.text),
                }
            };
            let title = div().whitespace_nowrap().map(|d| if empty { d.font_medium().text_color(c.quiet) } else { d.font_semibold() }).child(step.title);
            let rail = h_flex().h(px(28.)).mb(px(if lay.narrow { 4. } else { 8. })).gap_2();
            let rail = if lay.narrow { rail.child(title).child(node) } else { rail.child(node).child(title) };
            let rail = rail.when(lay.wide && !last, |d| {
                let filled = if step.stage == Stage::Running { self.progress() } else { None };
                d.child(div().flex_1().min_w(px(12.)).mr(px(-14.)).h(px(2.)).bg(c.line).when_some(filled, |d, f| d.child(div().h_full().bg(c.blue).w(relative(f)))))
            });
            let body = if empty {
                div().text_xs().text_color(c.quiet).pt_1().child(step.hint).into_any_element()
            } else {
                let mut items: Vec<AnyElement> = step.rows.iter().map(|(r, s)| self.step_row(r, *s, width, cx)).collect();
                if step.stage == Stage::Restart {
                    items.push(self.restart_foot(n, lay, cx));
                }
                panel(items, cx).into_any_element()
            };
            let column = v_flex().relative().min_w_0();
            let column = if lay.wide {
                if empty { column.flex_none().w(px(150.)) } else { column.flex_1() }
            } else if lay.narrow {
                column.when(!last, |d| d.pb_4())
            } else {
                // The line runs down the left, through the numbers.
                column.when(!last, |d| d.pb_3().child(div().absolute().left(px(10.)).top(px(25.)).bottom(px(-3.)).w(px(2.)).bg(c.line)))
            };
            let column = column.child(rail).child(if lay.wide || lay.narrow { div().child(body) } else { div().pl(px(34.)).child(body) });
            columns.push(column.into_any_element());
        }
        if lay.wide { h_flex().items_start().gap(px(14.)).children(columns).into_any_element() } else { v_flex().children(columns).into_any_element() }
    }

    fn restart_foot(&self, n: usize, lay: Layout, cx: &mut Context<Self>) -> AnyElement {
        let c = Colors::of(cx);
        let busy = self.busy();
        let text = match n {
            1 => "Restart to finish it".to_string(),
            2 => "One restart finishes both".to_string(),
            _ => format!("One restart finishes all {n}"),
        };
        h_flex()
            .justify_between()
            .gap_3()
            .px(px(14.))
            .h(px(if lay.narrow { 50. } else { 64. }))
            .child(div().flex_1().min_w_0().text_xs().text_color(c.quiet).child(text))
            .child(
                Button::new("restart")
                    .small()
                    .outline()
                    .icon(lucide(Lucide::Power))
                    .label("Restart")
                    .disabled(busy)
                    .tooltip(if busy { "Available when the updates finish." } else { "Asks first" })
                    .on_click(cx.listener(|this, _, window, cx| this.ask_restart(window, cx))),
            )
            .into_any_element()
    }

    /// The outside of a row on this page: a press opens its details, and focus inside scrolls it into view.
    fn shell(&self, row: &Row, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = Colors::of(cx);
        let (key, name) = (format!("row:{}", row.name), row.name.clone());
        let on = self.sel.as_ref() == Some(&row.name);
        div()
            .id(SharedString::from(format!("row-{name}")))
            .relative()
            .track_focus(&self.row_handle(&key, cx))
            .tab_stop(false)
            .child(track_bounds(&self.row_bounds, key))
            .px(px(14.))
            .cursor_pointer()
            .when(on, |d| d.bg(c.tint))
            .when(!on, |d| d.hover(|s| s.bg(c.hi)))
            .on_click(cx.listener(move |this, _, _, cx| this.select(&name, cx)))
    }

    /// The app's name, which Tab reaches and Enter opens.
    fn name_link(&self, row: &Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (c, name) = (Colors::of(cx), row.name.clone());
        div()
            .id(SharedString::from(format!("name-{name}")))
            .role(gpui_kit::accesskit::Role::Button)
            .aria_label(format!("Details of {name}"))
            .tab_index(0)
            .max_w_full()
            .rounded_sm()
            .border_b_1()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|s| s.border_color(c.blue))
            .font_semibold()
            .truncate()
            .child(name.clone())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.select(&name, cx);
            }))
    }

    fn step_row(&self, row: &Row, stage: Stage, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let c = Colors::of(cx);
        let tight = width < 340.;
        let (icon, gap, side) = if tight { (30., 10., 12.) } else { (36., 12., 14.) };
        // What is left for the versions, at about 7 px a character.
        let words = width - icon - 2. * (gap + side) - if stage == Stage::Restart { 0. } else { 68. };
        let max = (((words - 20.) / 7.) as usize).clamp(14, 44);
        let state = |this: &Self, cx: &App| {
            let (_, text, color) = this.state_of(row, stage, cx);
            let short = width < 300. && matches!(this.jobs.get(&row.name), Some(Job::Failed { .. })) && stage != Stage::Running;
            let text = if short { "Failed".to_string() } else { text };
            div().text_xs().text_color(color).min_w_0().line_clamp(2).child(text)
        };
        let job = self.jobs.get(&row.name);
        let under = match stage {
            Stage::Running => state(self, cx).into_any_element(),
            // The reason takes the versions' place: retrying is what matters now.
            Stage::Ready if matches!(job, Some(Job::Failed { .. } | Job::Launched)) => {
                h_flex().min_w_0().gap_1().child(state(self, cx)).children(self.log_link(&row.name, "log", cx)).into_any_element()
            }
            Stage::Done => div().text_size(px(12.5)).text_color(c.quiet).truncate().child(row.latest.clone().or_else(|| row.installed.clone()).unwrap_or_default()).into_any_element(),
            _ => version_line(row, max, cx),
        };
        let end = match stage {
            Stage::Restart => None,
            Stage::Done => Some(Icon::new(IconName::Check).size(px(16.)).text_color(c.ok).into_any_element()),
            Stage::Running if job == Some(&Job::Running) => Some(gpui_kit::component::spinner::Spinner::new().small().color(c.blue).into_any_element()),
            _ => self.row_button(row, stage, false, "act", cx),
        };
        self.shell(row, cx)
            .flex()
            .items_center()
            .gap(px(gap))
            .px(px(side))
            .py(px(6.))
            .min_h(px(64.))
            .child(app_icon(&row.name, row.icon.clone(), icon, false, cx))
            .child(v_flex().flex_1().min_w_0().child(h_flex().min_w_0().child(self.name_link(row, cx))).child(under))
            .children(end.map(|e| div().flex_none().child(e)))
            .into_any_element()
    }

    fn held_row(&self, row: &Row, stage: Stage, lay: Layout, cx: &mut Context<Self>) -> AnyElement {
        let c = Colors::of(cx);
        let (icon, word, color) = self.state_of(row, stage, cx);
        let color = if stage == Stage::Choice || stage == Stage::Broken { color } else { c.text };
        let tag = h_flex().gap_1p5().text_size(px(if lay.narrow { 12. } else { 13. })).font_medium().text_color(if lay.narrow && color == c.text { c.quiet } else { color }).children(icon).child(word);
        // An unknown version still has a kind worth showing.
        let versions = if row.installed.is_none() && row.latest.is_none() {
            div().text_xs().text_color(c.quiet).truncate().child(kind_label(&row.kind)).into_any_element()
        } else {
            version_line(row, 36, cx)
        };
        let who = v_flex().min_w_0().child(h_flex().min_w_0().child(self.name_link(row, cx))).child(versions);
        let button = div().flex_none().children(self.row_button(row, stage, false, "act", cx));
        let line = self.shell(row, cx).flex().items_center().gap(px(14.)).py(px(if lay.narrow { 9. } else { 11. })).child(app_icon(&row.name, row.icon.clone(), if lay.narrow { 32. } else { 36. }, false, cx));
        if lay.main < 760. {
            // The reason is one press away, in the details.
            return line.child(who.flex_1().child(tag)).child(button).into_any_element();
        }
        let why = row_note_for(row, &row.action()).unwrap_or_default();
        line.child(who.flex_none().w(relative(0.27)))
            .child(v_flex().flex_1().min_w_0().child(tag).when(!why.is_empty(), |d| d.child(div().w_full().text_size(px(13.)).text_color(c.quiet).line_clamp(2).child(why))))
            .child(button)
            .into_any_element()
    }

    /// Nothing to update.
    fn calm(&self, rows: &[(&Row, Stage)], cx: &App) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let unsure = rows.iter().filter(|(_, s)| s.held()).count();
        let fine = rows.iter().filter(|(_, s)| matches!(s, Stage::UpToDate | Stage::Done)).count();
        // Never "everything" while some app couldn't be checked.
        let (title, sub) = if unsure > 0 {
            ("No updates found", format!("{} on the latest version. {} couldn't be checked.", plural(fine, "app"), plural(unsure, "app")))
        } else {
            ("Everything is up to date", format!("{} on the latest version.", plural(fine, "app")))
        };
        h_flex()
            .gap_4()
            .p_5()
            .rounded_xl()
            .border_1()
            .border_color(c.line)
            .child(div().size(px(40.)).flex_none().rounded_full().bg(c.ok).flex().items_center().justify_center().child(Icon::new(IconName::Check).size(px(20.)).text_color(c.bg)))
            .child(v_flex().flex_1().min_w_0().child(div().text_size(px(18.)).font_semibold().child(title)).child(div().text_size(px(13.)).text_color(c.quiet).child(sub)))
    }

    /// Up-to-date apps as icons; their names are in the tooltips and under "All apps".
    fn fine(&self, mut rows: Vec<(&Row, Stage)>, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        // Letter tiles say little on their own: last.
        rows.sort_by_key(|(r, _)| r.icon.is_none());
        let size = if lay.narrow { 34. } else { 38. };
        let tiles: Vec<AnyElement> = rows
            .iter()
            .map(|(r, _)| {
                let name = r.name.clone();
                div()
                    .id(SharedString::from(format!("tile-{name}")))
                    .size(px(size))
                    .rounded_lg()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hi))
                    .when(self.sel.as_ref() == Some(&name), |d| d.bg(c.hi))
                    .tooltip(tip(name.clone()))
                    .child(app_icon(&name, r.icon.clone(), 26., false, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.select(&name, cx)))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(section("Up to date", plural(rows.len(), "app"), cx))
                    .child(Button::new("see-all").link().small().label("See all apps").on_click(cx.listener(|this, _, window, cx| this.set_page(Page::All, window, cx)))),
            )
            .child(h_flex().flex_wrap().gap_1().ml(px(-6.)).children(tiles))
    }
}
