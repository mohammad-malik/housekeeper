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

/// The widest these pages get, so long lines stay readable in a big window.
const COLUMN: f32 = 880.;

impl Gui {
    // ── Activity ──────────────────────────────────────────────────────────────

    pub(super) fn copy_log(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let gui = cx.entity();
        Clipboard::new("copy-log")
            .label("Copy log")
            .tooltip("Copy the activity log to the clipboard")
            .accessibility_label("Copy activity log")
            .value_fn(move |_, cx| SharedString::from(format_log(&gui.read(cx).log)))
    }

    /// One element per entry: its heading and the output under it.
    pub(super) fn activity(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let c = Colors::of(cx);
        if self.log.is_empty() {
            return vec![div().text_color(c.quiet).child("Nothing yet. Updates you run show up here, with what they printed.")];
        }
        let mut groups: Vec<Div> = vec![];
        let mono = cx.theme().mono_font_family.clone();
        let mut idx = 0;
        while idx < self.log.len() {
            let start = idx;
            let (kind, time, line) = &self.log[idx];
            match kind {
                LogKind::Done | LogKind::Failed => {
                    idx += 1;
                    while idx < self.log.len() && self.log[idx].0 == LogKind::Output {
                        idx += 1;
                    }
                    let end = idx;
                    let (icon, color) = if *kind == LogKind::Done { (IconName::CircleCheck, c.ok) } else { (IconName::CircleX, c.bad) };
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
                    let mut group = v_flex().pb_2().child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .child(div().w(px(40.)).flex_shrink_0().text_xs().text_color(c.quiet).child(time.clone()))
                            .child(Icon::new(icon).size(px(14.)).flex_shrink_0().mt_0p5().text_color(color))
                            .child(div().flex_1().min_w_0().font_medium().text_color(color).child(line.clone()))
                            .child(div().flex_shrink_0().child(copy_one)),
                    );
                    for (_, _, out_line) in &self.log[start + 1..end] {
                        // Lined up under the heading text: time (40) + gap (8) + icon (14) + gap (8).
                        group = group.child(
                            div()
                                .pl(px(70.))
                                .font_family(mono.clone())
                                .text_xs()
                                .text_color(c.quiet)
                                .child(out_line.clone()),
                        );
                    }
                    groups.push(group);
                }
                LogKind::Output => {
                    let out = div()
                        .pl(px(70.))
                        .font_family(mono.clone())
                        .text_xs()
                        .text_color(c.quiet)
                        .child(line.clone());
                    groups.push(v_flex().child(out));
                    idx += 1;
                }
            }
        }
        groups
    }

    // ── Manage apps ───────────────────────────────────────────────────────────

    pub(super) fn manage_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = Colors::of(cx);
        let busy = self.busy();
        let mut out = v_flex().max_w(px(COLUMN)).gap_5();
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
            .child(h_flex().gap_2().flex_1().child(div().font_medium().text_color(c.quiet).child("Apps")).when(!entries.is_empty(), |d| {
                d.child(Tag::secondary().rounded_full().child(entries.len().to_string()))
            }))
            .child(
                div().w(px(220.)).child(
                    Input::new(&self.filter).small().cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.quiet)).aria_label("Filter apps"),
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
            list = list.child(div().py_4().text_color(c.quiet).child(format!("No apps match “{}”.", filter.trim())));
        } else {
            let items: Vec<AnyElement> = shown.iter().map(|e| self.entry(e, cx).into_any_element()).collect();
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
            .hover(|s| s.bg(c.hi))
            .child(
                Checkbox::new(SharedString::from(format!("check-{name}")))
                    .checked(checked)
                    .accessibility_label(format!("{name}, {state}"))
                    .on_change(cx.listener(move |this, on: &bool, _, cx| this.set_checked(&name, alt.clone(), *on, cx))),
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
