//! The Updates page: what to install beside what needs a restart, what is held back and what was
//! done today, then how many apps are up to date.

use super::logic::*;
use super::view::*;
use super::*;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

/// A section of the Updates page.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Part {
    Updates,
    Restart,
    Held,
    /// The last check of these failed.
    Broken,
    Done,
}

impl Gui {
    pub(super) fn board(&self, lay: Layout, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut out = v_flex().gap(px(if lay.narrow { 18. } else { 24. }));
        if let Some(e) = self.error.clone() {
            // "Edit tracked apps" says here whether an editor opened.
            let note = self.manage_note.clone().map(|(failed, n)| note_line(failed, n, cx));
            out = out.child(v_flex().gap_3().child(error_banner(&e, cx)).children(note));
        }
        if self.rows.is_empty() {
            return match (&self.error, self.checking) {
                (Some(_), _) => out,
                (None, true) => out.child(skeleton(cx)),
                (None, false) => out.child(no_apps(cx)),
            };
        }
        let rows = self.shown(cx);
        let count = |fits: fn(Stage) -> bool| rows.iter().filter(|(_, s)| fits(*s)).count();
        let (fine, manual) = (count(|s| matches!(s, Stage::UpToDate | Stage::Done)), count(|s| s == Stage::Manual));
        let groups = self.board_groups(cx);
        let has = |p: Part| groups.iter().any(|(q, _)| *q == p);
        let calm = !has(Part::Updates) && !has(Part::Restart) && self.error.is_none() && !self.first_check();
        if calm {
            out = out.child(self.calm(&rows, cx));
        }

        // Updates on the left, the rest on the right. With none, today's finished updates go right.
        let first = if has(Part::Updates) { 1 } else { groups.iter().filter(|(p, _)| *p != Part::Done).count() };
        const SPACE: f32 = 24.;
        let room = lay.main - 2. * lay.pad;
        let two = lay.two && first > 0 && first < groups.len();
        let width = if two { (room - SPACE) / 2. } else { room };
        let mut parts: Vec<AnyElement> = groups.iter().map(|(p, l)| self.part(*p, l, width, window, cx)).collect();
        let gap = px(if lay.narrow { 18. } else { 24. });
        let foot = self.rest_line(fine, manual, calm, cx);
        if two {
            let has_foot = foot.is_some();
            parts.splice(first..first, foot);
            let right = parts.split_off(first + has_foot as usize);
            // Both columns keep their width whatever is in them, so nothing shifts when an update starts.
            let column = |items: Vec<AnyElement>| v_flex().flex_none().w(px(width)).gap(gap).children(items);
            out = out.child(h_flex().items_start().gap(px(SPACE)).child(column(parts)).child(column(right)));
            out
        } else {
            out.children(parts).children(foot)
        }
    }

    /// One line for the apps that need nothing.
    fn rest_line(&self, fine: usize, manual: usize, calm: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut rest: Vec<String> = vec![];
        if fine > 0 && !calm {
            rest.push(format!("{} up to date", plural(fine, "app")));
        }
        if manual > 0 {
            rest.push(format!("{manual} can't be checked"));
        }
        let filter = if rest.len() == 1 && manual > 0 { Filter::Unchecked } else { Filter::All };
        let label = if filter == Filter::Unchecked { "Show" } else { "See all apps" };
        if rest.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .gap_2()
                .text_size(px(13.))
                .child(div().text_color(Colors::of(cx).quiet).child(rest.join(", ")))
                .child(Button::new("see-all").link().small().label(label).on_click(cx.listener(move |this, _, window, cx| {
                    this.set_page(Page::All, window, cx);
                    this.status_filter = filter;
                })))
                .into_any_element(),
        )
    }

    /// The page's sections in reading order, which is also the order Up and Down go through.
    pub(super) fn board_groups(&self, cx: &App) -> Vec<(Part, Vec<(&Row, Stage)>)> {
        let rows = self.shown(cx);
        let part = |fits: &dyn Fn(&Row, Stage) -> bool| -> Vec<(&Row, Stage)> { rows.iter().filter(|(r, s)| fits(r, *s)).copied().collect() };
        let mut out = vec![
            (Part::Updates, part(&|r, s| self.in_updates(r, s))),
            (Part::Restart, part(&|_, s| s == Stage::Restart)),
            (Part::Held, part(&|_, s| s.held())),
            (Part::Broken, part(&|_, s| s == Stage::Broken)),
            (Part::Done, part(&|r, s| s == Stage::Done && !self.in_updates(r, s))),
        ];
        out.retain(|(_, l)| !l.is_empty());
        out
    }

    fn first_check(&self) -> bool {
        self.checking && self.checked_at.is_none()
    }

    /// One section: its title, and its apps in a frame.
    fn part(&self, part: Part, rows: &[(&Row, Stage)], width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let c = Colors::of(cx);
        // While updates run, finished ones keep their row: the number is what is left.
        let n = rows.iter().filter(|(_, s)| part != Part::Updates || s.pending()).count();
        let count = if n < rows.len() { format!("{n} left") } else { n.to_string() };
        let (title, hint) = match part {
            Part::Updates => (if self.busy() { "Updates" } else { "Ready to install" }, ""),
            Part::Restart => ("Restart to finish", ""),
            Part::Held => ("Held back", "Update all skips these"),
            Part::Broken => ("Check failed", ""),
            Part::Done => ("Done today", ""),
        };
        let items = rows
            .iter()
            .map(|(r, s)| {
                let row = match part {
                    Part::Updates | Part::Restart => self.step_row(r, *s, width, cx),
                    Part::Held | Part::Broken => self.held_row(r, *s, cx),
                    Part::Done => self.done_row(r, cx),
                };
                self.moved(format!("{part:?} {}", r.name), false, div().child(row), window, cx).into_any_element()
            })
            .collect();
        let head = h_flex()
            .h(px(28.))
            .gap_2()
            .child(div().flex_none().font_semibold().child(title))
            .child(div().flex_none().text_xs().text_color(c.quiet).child(count))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(c.quiet).child(hint))
            .when(part == Part::Restart, |d| d.child(self.restart_button(cx)));
        self.moved(format!("{part:?}"), true, v_flex().w_full().gap(px(8.)).child(head).child(panel(items, cx)), window, cx).into_any_element()
    }

    /// One button for every app that waits for a restart: one restart finishes them all.
    pub(super) fn restart_button(&self, cx: &mut Context<Self>) -> Button {
        let busy = self.busy();
        Button::new("restart")
            .small()
            .outline()
            .icon(lucide(Lucide::Power))
            .label("Restart computer")
            .disabled(busy)
            .tooltip(if busy { "Available when the updates finish." } else { "Asks first" })
            .on_click(cx.listener(|this, _, window, cx| this.ask_restart(window, cx)))
    }

    /// An app updated today: its name, its version and a tick.
    fn done_row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let c = Colors::of(cx);
        let version = row.latest.clone().or_else(|| row.installed.clone()).unwrap_or_default();
        self.shell(row, cx)
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(52.))
            .child(app_icon(&row.name, row.icon.clone(), 36., false, cx))
            .child(h_flex().flex_1().min_w_0().child(self.name_link(row, cx)))
            .child(div().flex_none().max_w(relative(0.5)).truncate().text_size(px(12.5)).text_color(c.quiet).child(version))
            .child(Icon::new(IconName::Check).size(px(16.)).flex_shrink_0().text_color(c.ok))
            .into_any_element()
    }

    /// The outside of a row on this page: a press opens its details, and focus inside scrolls it into view.
    fn shell(&self, row: &Row, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = Colors::of(cx);
        let (key, name) = (format!("row:{}", row.name), row.name.clone());
        let on = self.sel.as_ref() == Some(&row.name);
        let at = self.cursor.as_ref() == Some(&row.name);
        div()
            .id(SharedString::from(format!("row-{name}")))
            .relative()
            .track_focus(&self.row_handle(&key, cx))
            .tab_stop(false)
            .group(key.clone())
            .child(row_glow(&key, on || at, cx))
            .child(track_bounds(&self.row_bounds, key))
            .px(px(14.))
            .cursor_pointer()
            // The keyboard's row. Short of the corners, which are round.
            .when(at, |d| d.child(div().absolute().left(px(4.)).top(px(14.)).bottom(px(14.)).w(px(3.)).rounded_full().bg(c.blue)))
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
        // The same in every row on the page, so both columns line up.
        let (icon, gap, side) = (36., 12., 14.);
        // What is left for the versions, at about 6.1 px a character.
        let words = width - icon - 2. * (gap + side) - if stage == Stage::Restart { 0. } else { 68. };
        let max = (((words - 20.) / 6.1) as usize).clamp(14, 80);
        let state = |this: &Self, cx: &App| {
            let (_, text, color) = this.state_of(row, stage, cx);
            let short = width < 300. && matches!(this.jobs.get(&row.name), Some(Job::Failed { .. })) && stage != Stage::Running;
            let text = if short { "Failed".to_string() } else { text };
            div().text_size(px(12.5)).line_height(px(16.)).text_color(color).min_w_0().line_clamp(2).child(text)
        };
        let job = self.jobs.get(&row.name);
        let under = match stage {
            _ if self.removing.contains(&row.name) => h_flex().min_h(px(20.)).min_w_0().gap_1p5().children(self.state_of(row, stage, cx).0).child(state(self, cx)).into_any_element(),
            Stage::Running => h_flex().min_h(px(20.)).min_w_0().gap_1p5().children(self.state_of(row, stage, cx).0).child(state(self, cx).flex_none()).child(new_version(row, max.saturating_sub(12).max(14), cx)).into_any_element(),
            // The reason takes the versions' place: retrying is what matters now.
            Stage::Ready if matches!(job, Some(Job::Failed { .. })) => {
                h_flex().min_h(px(20.)).min_w_0().gap_1().child(state(self, cx)).children(self.log_link(&row.name, "log", cx)).into_any_element()
            }
            Stage::Done => div().text_size(px(12.5)).text_color(c.quiet).truncate().child(row.latest.clone().or_else(|| row.installed.clone()).unwrap_or_default()).into_any_element(),
            _ => version_line(row, max, cx),
        };
        let end = match stage {
            Stage::Restart => None,
            Stage::Done => Some(Icon::new(IconName::Check).size(px(16.)).text_color(c.ok).into_any_element()),
            Stage::Running if job == Some(&Job::Running) => None,
            _ => self.row_button(row, stage, "act", cx),
        };
        self.shell(row, cx)
            .flex()
            .items_center()
            .gap(px(gap))
            .px(px(side))
            // Leaves room for a version on two lines, so every row is as high.
            .py(px(4.))
            .min_h(px(64.))
            .child(app_icon(&row.name, row.icon.clone(), icon, false, cx))
            .child(v_flex().flex_1().min_w_0().child(h_flex().min_w_0().child(self.name_link(row, cx))).child(under))
            .children(end.map(|e| div().flex_none().child(e)))
            .into_any_element()
    }

    /// The app and why it is held back. The details have the full text.
    fn held_row(&self, row: &Row, stage: Stage, cx: &mut Context<Self>) -> AnyElement {
        let (icon, word, color) = self.state_of(row, stage, cx);
        let why = match self.jobs.get(&row.name) {
            Some(Job::Launched | Job::Failed { .. }) => word,
            _ if self.removing.contains(&row.name) => word,
            // The icon stands for the word; the reason says more.
            _ => Some(short_reason(row, stage)).filter(|w| !w.is_empty()).unwrap_or(word),
        };
        let under = h_flex()
            // As high as one line of the other rows; two lines still fit the row.
            .min_h(px(20.))
            .line_height(px(16.))
            .min_w_0()
            .gap_1p5()
            .text_size(px(12.5))
            .text_color(color)
            .children(icon.map(|i| div().flex_none().child(i)))
            .child(div().min_w_0().line_clamp(2).child(why));
        self.shell(row, cx)
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(4.))
            .min_h(px(64.))
            .child(app_icon(&row.name, row.icon.clone(), 36., false, cx))
            .child(v_flex().flex_1().min_w_0().child(h_flex().min_w_0().child(self.name_link(row, cx))).child(under))
            .child(div().flex_none().children(self.row_button(row, stage, "act", cx)))
            .into_any_element()
    }

    /// Nothing to update.
    fn calm(&self, rows: &[(&Row, Stage)], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let held = rows.iter().filter(|(_, s)| s.held()).count();
        let unsure = rows.iter().any(|(_, s)| s.unchecked());
        let fine = rows.iter().filter(|(_, s)| matches!(s, Stage::UpToDate | Stage::Done)).count();
        // Never "everything" while some app is held back or couldn't be checked.
        let (title, sub) = if held > 0 {
            ("Nothing to install", format!("{} on the latest version, {held} held back", plural(fine, "app")))
        } else if unsure {
            ("Nothing to install", format!("{} on the latest version", plural(fine, "app")))
        } else {
            ("Everything is up to date", format!("{} on the latest version", plural(fine, "app")))
        };
        h_flex()
            .gap_4()
            .p_5()
            .rounded_xl()
            .border_1()
            .border_color(c.line)
            .child(div().size(px(40.)).flex_none().rounded_full().bg(c.ok).flex().items_center().justify_center().child(Icon::new(IconName::Check).size(px(20.)).text_color(c.bg)))
            .child(v_flex().flex_1().min_w_0().child(div().text_size(px(18.)).font_semibold().child(title)).child(div().text_size(px(13.)).text_color(c.quiet).child(sub)))
            .child(Button::new("calm-all").link().label("See all apps").on_click(cx.listener(|this, _, window, cx| this.set_page(Page::All, window, cx))))
    }
}
