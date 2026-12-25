//! The Activity and Manage apps pages, and the "Add app" form.

use super::logic::*;
use super::view::*;
use super::*;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::form::{Field, Form as FormLayout};
use gpui_kit::component::input::Input;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

/// The widest the "Add app" form gets, so its fields stay readable in a big window.
const COLUMN: f32 = 880.;

impl Gui {
    // ── Activity ──────────────────────────────────────────────────────────────

    pub(super) fn copy_log(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let gui = cx.entity();
        Button::new("copy-log").outline().icon(IconName::Copy).label("Copy log").tooltip("Copy the activity log to the clipboard").accessibility_label("Copy activity log").on_click(move |_, _, cx| {
            gui.update(cx, |g, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(format_log(&g.log)));
                g.say("Copied the log".into(), cx);
            })
        })
    }

    /// One element per entry: its heading and the output under it.
    pub(super) fn activity(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let c = Colors::of(cx);
        let running = self.running();
        if self.log.is_empty() && running.is_empty() {
            return vec![div().text_color(c.quiet).child("Nothing yet. What you update or uninstall shows up here and stays for 30 days.")];
        }
        let mono = cx.theme().mono_font_family.clone();
        // Where each entry starts: a heading, then its output. Newest first.
        let starts: Vec<usize> = (0..self.log.len()).filter(|i| self.log[*i].0 != LogKind::Output).collect();
        let ends = starts.iter().skip(1).copied().chain([self.log.len()]);
        let entries: Vec<(usize, usize)> = starts.iter().copied().zip(ends).collect();
        let mut day = "";
        let mut groups: Vec<Div> = vec![];
        if !running.is_empty() {
            // One child, so "Show log" can still count to an entry.
            let rows = running.into_iter().map(|r| {
                let leaving = self.removing.contains(&r.name);
                let word = if leaving { "uninstalling" } else if r.status == Status::NotInstalled { "installing" } else { "updating" };
                let to = r.latest.as_deref().filter(|_| !is_count(r) && !leaving).map(|v| format!(" to {v}")).unwrap_or_default();
                let top = h_flex()
                    .min_h(px(28.))
                    .gap_2()
                    .child(div().w(px(40.)).flex_shrink_0())
                    .child(div().size(px(14.)).flex_none().child(gpui_kit::component::spinner::Spinner::new().small().color(c.blue)))
                    .child(div().flex_1().min_w_0().child(format!("{} {word}{to}", r.name)));
                v_flex().pb_2().child(top).children(self.live_text(&r.name, cx).map(|t| t.pl(px(70.))))
            });
            groups.push(v_flex().child(div().pt_2().pb_1p5().text_size(px(13.)).font_semibold().child("Now")).children(rows));
        }
        for (start, end) in entries.into_iter().rev() {
            let (kind, time, line) = &self.log[start];
            // Only a failure's words are red: it is what you came to find.
            let (icon, color, text) = if *kind == LogKind::Done { (IconName::CircleCheck, c.ok, c.text) } else { (IconName::CircleX, c.bad, c.bad) };
            let ent = cx.entity().clone();
            let copy_one = Clipboard::new(SharedString::from(format!("copy-log-{start}")))
                .xsmall()
                .tooltip("Copy this entry")
                .accessibility_label(format!("Copy log entry: {line}"))
                .value_fn(move |_, cx| {
                    let log = &ent.read(cx).log;
                    let slice = log.get(start..end.min(log.len())).unwrap_or(&[]);
                    SharedString::from(format_log(slice))
                });
            // The latest failure of an app can be tried again from here.
            let failed = self.rows.iter().find(|r| matches!(self.jobs.get(&r.name), Some(Job::Failed { log_at, .. }) if *log_at == start));
            let retry = failed.and_then(|r| self.row_button(r, self.stage(r), "retry", cx));
            let (date, clock) = time.split_once(' ').unwrap_or(("", time));
            // The day's name is part of its first entry: "Show log" counts entries.
            let heading = (date != day).then(|| div().pt_2().pb_1p5().text_size(px(13.)).font_semibold().child(day_name(date)));
            day = date;
            let top = h_flex()
                .min_h(px(28.))
                .gap_2()
                .child(div().w(px(40.)).flex_shrink_0().text_xs().text_color(c.quiet).child(clock.to_string()))
                .child(Icon::new(icon).size(px(14.)).flex_shrink_0().text_color(color))
                .child(div().flex_1().min_w_0().when(*kind == LogKind::Failed, |d| d.font_medium()).text_color(text).child(line.clone()))
                .children(retry.map(|b| div().flex_shrink_0().child(b)))
                // "Copy log" has the rest.
                .when(*kind == LogKind::Failed, |d| d.child(div().flex_shrink_0().child(copy_one)));
            // Lined up under the heading text: time (40) + gap (8) + icon (14) + gap (8).
            let output = self.log[start + 1..end].iter().map(|(_, _, l)| div().pl(px(70.)).font_family(mono.clone()).text_xs().text_color(c.quiet).child(l.clone()));
            groups.push(v_flex().pb_2().children(heading).child(top).children(output));
        }
        groups
    }

    // ── Manage apps ───────────────────────────────────────────────────────────

    pub(super) fn manage_body(&self, lay: Layout, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let busy = self.busy();
        let mut out = v_flex().gap_5();
        if let Some((failed, note)) = self.manage_note.clone() {
            out = out.child(note_line(failed, note, cx));
        }
        if let Some(f) = &self.form {
            out = out.child(div().max_w(px(COLUMN)).child(self.form_view(f, cx)));
        }

        out = out.child(
            div().text_color(c.quiet).child(
                Switch::new("distrobox")
                    .checked(self.containers)
                    .label("Include stopped Distrobox containers")
                    .disabled(busy)
                    .tooltip(if busy {
                        "Available when the updates finish."
                    } else {
                        "Running containers are always checked. This also starts the stopped ones, so the check takes longer."
                    })
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.containers = *on;
                        this.start_check(cx);
                    })),
            ),
        );

        let entries = self.entries_cached();
        let on = entries.iter().filter(|e| e.checked).count();
        let heading = h_flex()
            .gap_3()
            .child(h_flex().gap_2().flex_1().min_w_0().child(div().font_semibold().child("Apps")).when(!entries.is_empty(), |d| {
                // Why this isn't the number on "All apps".
                let missing = self.rows.iter().filter(|r| r.status == Status::NotInstalled).count();
                let missing = if missing > 0 { format!(", {missing} not installed") } else { String::new() };
                d.child(muted(format!("{on} of {} checked{missing}", entries.len()), cx).min_w_0().truncate())
            }));
        let mut list = v_flex().gap_2().child(heading);
        if entries.is_empty() {
            if self.checking {
                list = list.child(skeleton(cx));
            } else if self.error.is_none() {
                list = list.child(no_apps(cx));
            }
            return out.child(list);
        }
        let filter = self.search.read(cx).value().to_string();
        let want = filter.trim().to_lowercase();
        let shown: Vec<&Entry> = entries.iter().filter(|e| want.is_empty() || e.name.to_lowercase().contains(&want) || e.kind.to_lowercase().contains(&want)).collect();
        if shown.is_empty() {
            list = list.child(div().py_4().text_color(c.quiet).child(format!("No apps match “{}”.", filter.trim())));
        } else {
            // With room for two beside each other, the names still run in order as you scroll.
            let across = if lay.two && shown.len() > 1 { 2 } else { 1 };
            let items: Vec<AnyElement> = shown
                .chunks(across)
                .map(|pair| {
                    let cells: Vec<Div> = pair.iter().enumerate().map(|(i, e)| div().flex_1().min_w_0().when(i > 0, |d| d.border_l_1().border_color(c.line)).child(self.entry(e, cx))).collect();
                    let gap = across - cells.len();
                    h_flex().items_stretch().children(cells).when(gap > 0, |d| d.child(div().flex_1().border_l_1().border_color(c.line))).into_any_element()
                })
                .collect();
            list = list.child(panel(items, cx));
        }
        out.child(list)
    }

    /// One app in "Manage apps": checkbox, icon, name and where it comes from.
    fn entry(&self, e: &Entry, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let (name, alt, checked) = (e.name.clone(), e.alt.clone(), e.checked);
        let state = if checked { "checked for updates" } else { "not checked" };
        let toggle = {
            let (name, alt) = (name.clone(), alt.clone());
            cx.listener(move |this, _: &ClickEvent, _, cx| this.set_checked(&name, alt.clone(), !checked, cx))
        };
        let tag = (!e.checked).then_some("Ignored");
        // An ignored name Housekeeper hasn't seen this session has no kind to show.
        let kind = if e.kind.is_empty() { String::new() } else { kind_label(&e.kind) };
        let key = format!("entry:{name}");
        let focus = self.row_handle(&key, cx);
        h_flex()
            .id(SharedString::from(format!("entry-{name}")))
            .relative()
            .track_focus(&focus)
            .tab_stop(false)
            .group(key.clone())
            .child(row_glow(&key, false, cx))
            .child(track_bounds(&self.row_bounds, key))
            .gap_3()
            .px_4()
            .py_2()
            .child(
                div().relative().flex_none().child(
                    Checkbox::new(SharedString::from(format!("check-{name}")))
                        .checked(checked)
                        .accessibility_label(format!("{name}, {state}"))
                        .on_change(cx.listener(move |this, on: &bool, _, cx| this.set_checked(&name, alt.clone(), *on, cx))),
                )
                // Nearly all are ticked: an outline with a clear tick, drawn over the solid box.
                .when(checked, |d| {
                    d.child(
                        div().absolute().left_0().top_0().size(px(16.)).rounded(px(4.)).border_1().border_color(c.quiet).bg(c.hi).flex().items_center().justify_center().child(Icon::new(IconName::Check).size(px(12.)).text_color(c.text)),
                    )
                }),
            )
            .child(app_icon(&e.name, e.icon.clone(), 28., !e.checked, cx))
            .child(
                // The name toggles too: a bigger target than the box.
                h_flex()
                    .id(SharedString::from(format!("entry-name-{}", e.name)))
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(toggle)
                    .child(div().font_medium().truncate().text_color(if e.checked { c.text } else { c.quiet }).child(e.name.clone()))
                    .child(div().flex_shrink_0().text_xs().text_color(c.quiet).child(kind)),
            )
            .when_some(tag, |d, t| d.child(Tag::secondary().small().rounded_full().child(t)))
    }

    fn form_view(&self, f: &Form, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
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
            .border_color(c.line)
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_base().font_semibold().child("Add an app"))
                    .child(muted("Saved as a new [[app]] entry at the end of sources.toml.", cx)),
            )
            .child(layout)
            .when_some(f.error.clone(), |d, e| {
                let bad = c.bad;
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
