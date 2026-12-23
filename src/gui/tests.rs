//! Keyboard focus in the real window, driven headlessly: shortcuts must keep working after the
//! focused control goes away, and Escape steps out of a field, then the form, then the page.

use super::*;
// `super::*` brings in GPUI's own `test` macro, which `#[gpui_kit::test]` expands to `#[test]` over:
// name Rust's here so the expansion ends.
use core::prelude::v1::test;
use gpui_kit::base::Root;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{InputEvent as _, TestAppContext, WindowHandle};

/// A demo window (nothing is run or saved) with its first check already answered.
fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Gui>) {
    open_demo("1", None, cx)
}

/// A window in demo mode `mode` (`states` adds running and failed jobs), `size` or the default.
fn open_demo(mode: &str, size: Option<Size<Pixels>>, cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Gui>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
    let mut gui = None;
    let build = |window: &mut Window, cx: &mut Context<Root>| {
        let view = cx.new(|cx| Gui::build(Some(mode.to_string()), None, window, cx));
        gui = Some(view.clone());
        Root::new(view, window, cx)
    };
    let window = match size {
        Some(size) => cx.open_window(size, build),
        None => cx.add_window(build),
    };
    let gui = gui.expect("the window ran its builder");
    gui.update(cx, |g, cx| {
        let found = demo_checked(mode, &g.ignore);
        g.receive(Msg::Checked(found), cx);
    });
    frames(&window, cx);
    (window, gui)
}

/// Draw twice, so a control that went away also drops its focus.
fn frames(window: &WindowHandle<Root>, cx: &mut TestAppContext) {
    cx.update_window((*window).into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

fn press(window: &WindowHandle<Root>, key: &str, cx: &mut TestAppContext) {
    cx.update_window((*window).into(), |_, window, cx| window.press(key, cx)).unwrap();
    frames(window, cx);
}

fn click(window: &WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window((*window).into(), |_, window, cx| window.click(id, cx)).unwrap();
    frames(window, cx);
}

/// Run `f` on the window's state, with the window.
fn with(window: &WindowHandle<Root>, gui: &Entity<Gui>, cx: &mut TestAppContext, f: impl FnOnce(&mut Gui, &mut Window, &mut Context<Gui>)) {
    cx.update_window((*window).into(), |_, window, cx| gui.update(cx, |g, cx| f(g, window, cx))).unwrap();
    frames(window, cx);
}

/// Is the window itself focused (so its shortcuts answer), and is the user typing?
fn state(window: &WindowHandle<Root>, gui: &Entity<Gui>, cx: &mut TestAppContext) -> (bool, bool) {
    cx.update_window((*window).into(), |_, window, cx| {
        let g = gui.read(cx);
        (g.focus.is_focused(window), g.typing(window, cx))
    })
    .unwrap()
}

/// Press Tab until the control with `id` has focus; false if it never does.
fn tab_to(window: &WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) -> bool {
    for _ in 0..70 {
        press(window, "tab", cx);
        let focused = cx.update_window((*window).into(), |_, window, _| window.try_find(id).and_then(|e| e.focused())).unwrap();
        if focused == Some(true) {
            return true;
        }
    }
    false
}

/// Enough activity to overflow a short window.
fn long_log(window: &WindowHandle<Root>, gui: &Entity<Gui>, cx: &mut TestAppContext) {
    with(window, gui, cx, |g, _, cx| {
        g.log.extend((0..40).map(|i| (LogKind::Output, String::new(), format!("line {i}"))));
        cx.notify();
    });
}

fn has(window: &WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) -> bool {
    cx.update_window((*window).into(), |_, window, _| window.try_find(id).is_some()).unwrap()
}

fn page(gui: &Entity<Gui>, cx: &mut TestAppContext) -> Page {
    gui.read_with(cx, |g, _| g.view)
}

fn form_open(gui: &Entity<Gui>, cx: &mut TestAppContext) -> bool {
    gui.read_with(cx, |g, _| g.form.is_some())
}

#[gpui_kit::test]
fn escape_leaves_a_field_then_the_form_then_the_page(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.open_form(window, cx);
    });
    assert_eq!(state(&window, &gui, cx), (false, true), "the form opens with its Name field focused");

    press(&window, "escape", cx);
    assert_eq!(state(&window, &gui, cx), (true, false), "first Escape leaves the field");
    assert!(form_open(&gui, cx), "first Escape keeps the form");

    press(&window, "escape", cx);
    assert!(!form_open(&gui, cx), "second Escape closes the form");
    assert_eq!(page(&gui, cx), Page::Manage);

    press(&window, "escape", cx);
    assert_eq!(page(&gui, cx), Page::Updates, "third Escape leaves Manage apps");
}

#[gpui_kit::test]
fn escape_in_the_filter_blurs_it_before_leaving(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.filter.update(cx, |s, cx| s.focus(window, cx));
    });
    assert_eq!(state(&window, &gui, cx), (false, true));
    press(&window, "escape", cx);
    assert_eq!(page(&gui, cx), Page::Manage);
    assert_eq!(state(&window, &gui, cx), (true, false));
    press(&window, "escape", cx);
    assert_eq!(page(&gui, cx), Page::Updates);
}

#[gpui_kit::test]
fn adding_an_app_with_enter_keeps_the_keys(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.open_form(window, cx);
        let f = g.form.as_ref().unwrap();
        let (path, repo) = (f.path.clone(), f.repo.clone());
        path.update(cx, |s, cx| s.set_value("~/Applications/Obsidian.AppImage", window, cx));
        repo.update(cx, |s, cx| s.set_value("obsidianmd/obsidian-releases", window, cx));
    });
    cx.update_window(window.into(), |_, window, cx| window.input("Obsidian", cx)).unwrap();
    press(&window, "enter", cx);
    assert!(!form_open(&gui, cx), "Enter adds the app and closes the form");
    assert_eq!(state(&window, &gui, cx), (true, false), "the window has the keys again");
    press(&window, "escape", cx);
    assert_eq!(page(&gui, cx), Page::Updates, "Escape still leaves Manage apps");
}

#[gpui_kit::test]
fn cancel_keeps_the_keys(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.open_form(window, cx);
    });
    click(&window, "cancel-add", cx);
    assert!(!form_open(&gui, cx));
    assert!(state(&window, &gui, cx).0);
    press(&window, "escape", cx);
    assert_eq!(page(&gui, cx), Page::Updates);
}

#[gpui_kit::test]
fn back_from_the_filter_keeps_the_keys(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.filter.update(cx, |s, cx| s.focus(window, cx));
    });
    click(&window, "nav-Updates", cx);
    assert_eq!(page(&gui, cx), Page::Updates);
    assert!(state(&window, &gui, cx).0);
    press(&window, "f5", cx);
    assert!(gui.read_with(cx, |g, _| g.checking), "F5 checks again");
}

#[gpui_kit::test]
fn update_all_by_keyboard_keeps_the_keys(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    // Tab to "Update all", as a keyboard user would, and press it.
    assert!(tab_to(&window, "update-all", cx), "Tab reaches Update all");
    press(&window, "enter", cx);
    assert!(gui.read_with(cx, |g, _| g.busy()), "Enter on Update all starts the updates");
    assert!(cx.update_window(window.into(), |_, window, _| window.try_find("update-all").is_none()).unwrap(), "the button goes away");
    assert!(state(&window, &gui, cx).0, "the window has the keys again");
}

#[gpui_kit::test]
fn add_app_fields_are_named_by_their_labels(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.open_form(window, cx);
    });
    cx.update_window(window.into(), |_, window, _| {
        for label in ["Name", "File", "Repository", "File ending"] {
            let found = window.find_all_by_label(label);
            assert!(found.iter().any(|e| e.placeholder().is_some()), "a text field named {label:?}: {found:?}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn show_log_opens_activity_at_the_failure(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", Some(size(px(880.), px(440.))), cx);
    click(&window, "log-Broken Example", cx);
    frames(&window, cx);
    assert_eq!(page(&gui, cx), Page::Activity);
    gui.read_with(cx, |g, _| {
        // The second entry: Firefox updated, then the failure.
        let (list, entry) = (g.log_scroll.bounds(), g.log_scroll.bounds_for_item(1).expect("the entry was drawn"));
        assert!(entry.bottom() + g.log_scroll.offset().y > list.top() && entry.top() + g.log_scroll.offset().y < list.bottom(), "the failure is in view");
    });
}

#[gpui_kit::test]
fn a_finished_job_leaves_the_page_alone(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", None, cx);
    with(&window, &gui, cx, |g, _, cx| {
        g.receive(Msg::JobDone { name: "DemoMusic".into(), ok: true, output: "done".into() }, cx);
    });
    assert_eq!(page(&gui, cx), Page::Updates);
    assert_eq!(gui.read_with(cx, |g, _| g.log_scroll.offset().y), px(0.), "nothing scrolled a log nobody is looking at");
}

#[gpui_kit::test]
fn update_in_terminal_keeps_the_keys(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    // A ujust recipe opens a terminal (the demo opens none) and its button becomes "Opened in terminal".
    with(&window, &gui, cx, |g, _, cx| {
        g.rows.push(crate::model::Row::new("Bazzite extras", "system").versions("1", "2", false).fix("ujust update"));
        cx.notify();
    });
    assert!(tab_to(&window, "act-Bazzite extras", cx), "Tab reaches the row's button");
    press(&window, "enter", cx);
    assert!(gui.read_with(cx, |g, _| g.jobs.get("Bazzite extras") == Some(&Job::Launched)), "the terminal opened");
    assert!(cx.update_window(window.into(), |_, window, _| window.try_find("act-Bazzite extras").is_none()).unwrap());
    assert!(state(&window, &gui, cx).0, "the window has the keys again");
}

#[gpui_kit::test]
fn up_and_down_scroll_the_log_on_its_page_only(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", Some(size(px(880.), px(440.))), cx);
    let log_y = |cx: &mut TestAppContext| gui.read_with(cx, |g, _| g.log_scroll.offset().y);
    long_log(&window, &gui, cx);
    with(&window, &gui, cx, |g, window, cx| g.set_page(Page::Activity, window, cx));
    frames(&window, cx);
    let end = log_y(cx);
    assert!(end < px(0.), "an ordinary open shows the end of the log");
    press(&window, "up", cx);
    assert!(log_y(cx) > end, "Up scrolls the log");
    press(&window, "down", cx);
    assert_eq!(log_y(cx), end, "Down scrolls it back");
    press(&window, "escape", cx);
    press(&window, "up", cx);
    assert_eq!(log_y(cx), end, "on another page the log stays put");
}

#[gpui_kit::test]
fn edit_under_a_config_error_says_what_happened(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("error", None, cx);
    assert!(gui.read_with(cx, |g, _| g.error.is_some()));
    click(&window, "edit-config", cx);
    // The note under the banner reads `manage_note` (text nodes aren't queryable here).
    let note = gui.read_with(cx, |g, _| g.manage_note.clone());
    assert_eq!(note, Some((false, "Demo: no editor opened.".to_string())));
    assert_eq!(page(&gui, cx), Page::Updates, "the note shows on the Updates page, under the banner");
}

#[gpui_kit::test]
fn open_download_page_keeps_focus_on_its_button(cx: &mut TestAppContext) {
    let (window, _gui) = open(cx);
    let id = "act-T3 Code (Beta)";
    assert!(tab_to(&window, id, cx), "Tab reaches Open download page");
    press(&window, "enter", cx);
    let focused = cx.update_window(window.into(), |_, window, _| window.find(id).focused()).unwrap();
    assert_eq!(focused, Some(true), "the button keeps focus, so Tab carries on from it");
}

#[gpui_kit::test]
fn the_log_follows_new_lines_when_scrolled_to_its_end(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", Some(size(px(880.), px(440.))), cx);
    long_log(&window, &gui, cx);
    // "Show log" holds the log at an entry; then the user scrolls to the end by hand.
    let at = gui.read_with(cx, |g, _| g.log.iter().position(|(k, _, _)| *k == LogKind::Failed).unwrap());
    with(&window, &gui, cx, |g, window, cx| g.show_row_log(at, window, cx));
    let end = gui.read_with(cx, |g, _| {
        let end = -g.log_scroll.max_offset().y;
        g.log_scroll.set_offset(point(px(0.), end));
        end
    });
    assert!(end < px(0.), "the log is longer than the window");
    with(&window, &gui, cx, |g, _, cx| {
        g.receive(Msg::JobDone { name: "DemoMusic".into(), ok: true, output: "one\ntwo\nthree\nfour".into() }, cx);
    });
    frames(&window, cx);
    let (y, max) = gui.read_with(cx, |g, _| (g.log_scroll.offset().y, g.log_scroll.max_offset().y));
    assert!(-max < end, "the new lines made the log longer");
    assert_eq!(y, -max, "the log followed them to the new end");
}

#[gpui_kit::test]
fn the_activity_page_takes_page_up_at_once(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", Some(size(px(880.), px(440.))), cx);
    long_log(&window, &gui, cx);
    click(&window, "nav-Activity", cx);
    assert!(state(&window, &gui, cx).0, "the window has the keys");
    let before = gui.read_with(cx, |g, _| g.log_scroll.offset().y);
    press(&window, "pageup", cx);
    assert!(gui.read_with(cx, |g, _| g.log_scroll.offset().y) > before, "Page Up scrolls the log at once");
}

#[gpui_kit::test]
fn tab_scrolls_a_focused_row_into_view(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("1", Some(size(px(880.), px(440.))), cx);
    with(&window, &gui, cx, |g, window, cx| g.set_page(Page::Manage, window, cx));
    let last = gui.read_with(cx, |g, _| g.entries().last().unwrap().name.clone());
    let id: &'static str = Box::leak(format!("check-{last}").into_boxed_str());
    let key = format!("entry:{last}");
    let visible = |cx: &mut TestAppContext| {
        gui.read_with(cx, |g, _| {
            let list = g.scroll.bounds();
            let row = g.row_bounds.borrow().get(&key).copied().expect("the row was drawn");
            row.top() >= list.top() && row.bottom() <= list.bottom()
        })
    };
    assert!(!visible(cx), "the last app starts below the fold");
    assert!(tab_to(&window, id, cx), "Tab reaches the last app's checkbox");
    assert!(visible(cx), "its row scrolled into view");
}

#[gpui_kit::test]
fn the_log_keeps_its_place_while_read(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", Some(size(px(880.), px(440.))), cx);
    long_log(&window, &gui, cx);
    click(&window, "nav-Activity", cx);
    press(&window, "up", cx);
    press(&window, "up", cx);
    let (before, max) = gui.read_with(cx, |g, _| (g.log_scroll.offset().y, g.log_scroll.max_offset().y));
    assert!(before > -max, "Up moved the log off its end");
    with(&window, &gui, cx, |g, _, cx| {
        g.receive(Msg::JobDone { name: "DemoMusic".into(), ok: true, output: "one\ntwo\nthree\nfour".into() }, cx);
    });
    frames(&window, cx);
    assert_eq!(gui.read_with(cx, |g, _| g.log_scroll.offset().y), before, "the log stayed where it was being read");
}

#[gpui_kit::test]
fn clicking_a_half_hidden_row_toggles_it(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("1", Some(size(px(880.), px(440.))), cx);
    with(&window, &gui, cx, |g, window, cx| g.set_page(Page::Manage, window, cx));
    let name = gui.read_with(cx, |g, _| {
        let list = g.scroll.bounds();
        let bounds = g.row_bounds.borrow();
        let e = g.entries().into_iter().find(|e| bounds.get(&format!("entry:{}", e.name)).is_some_and(|r| r.bottom() > list.bottom() + px(20.)));
        e.expect("an app below the fold").name.clone()
    });
    let key = format!("entry:{name}");
    let check: &'static str = Box::leak(format!("check-{name}").into_boxed_str());
    let checked = |cx: &mut TestAppContext| gui.read_with(cx, |g, _| g.entries().iter().find(|e| e.name == name).unwrap().checked);
    for what in ["checkbox", "name"] {
        // Scroll so the row sticks 20px out below the list, the top of its name and checkbox
        // in view. Placed again each time: a toggle can move rows.
        with(&window, &gui, cx, |g, _, cx| {
            let list = g.scroll.bounds();
            let row = g.row_bounds.borrow().get(&key).copied().unwrap();
            let y = g.scroll.offset().y - (row.bottom() - list.bottom() - px(20.));
            g.scroll.set_offset(point(px(0.), y));
            cx.notify();
        });
        let (offset, list) = gui.read_with(cx, |g, _| (g.scroll.offset().y, g.scroll.bounds()));
        let row = gui.read_with(cx, |g, _| g.row_bounds.borrow().get(&key).copied().unwrap());
        assert!(row.bottom() > list.bottom() && row.top() + px(20.) < list.bottom(), "the row is half hidden");
        // Neither the row nor its name is a test target: press and release by hand, drawing a
        // frame in between as a real click does.
        let position = if what == "name" {
            row.origin + point(px(200.), px(14.))
        } else {
            let b = cx.update_window(window.into(), |_, window, _| window.find(check).bounds()).unwrap();
            b.origin + point(b.size.width / 2., px(2.))
        };
        assert!(position.y < list.bottom(), "the {what} shows");
        let was = checked(cx);
        cx.update_window(window.into(), |_, window, cx| {
            let modifiers = Modifiers::default();
            window.dispatch_event(MouseMoveEvent { position, pressed_button: None, modifiers }.to_platform_input(), cx);
            window.render_frame(cx);
            let (button, click_count, first_mouse) = (MouseButton::Left, 1, false);
            window.dispatch_event(MouseDownEvent { button, position, modifiers, click_count, first_mouse }.to_platform_input(), cx);
            window.render_frame(cx);
            window.dispatch_event(MouseUpEvent { button, position, modifiers, click_count }.to_platform_input(), cx);
            window.render_frame(cx);
        })
        .unwrap();
        frames(&window, cx);
        assert_eq!(checked(cx), !was, "a click on the {what} toggled the app");
        assert_eq!(gui.read_with(cx, |g, _| g.scroll.offset().y), offset, "the list did not move under the pointer");
    }
    assert!(state(&window, &gui, cx).0, "the window keeps the keys");
    press(&window, "escape", cx);
    assert_eq!(page(&gui, cx), Page::Updates, "Escape still leaves Manage apps");
}

#[gpui_kit::test]
fn tab_keeps_the_add_form_in_view(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("1", Some(size(px(600.), px(440.))), cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.open_form(window, cx);
    });
    let visible = |cx: &mut TestAppContext| {
        gui.read_with(cx, |g, _| {
            let list = g.scroll.bounds();
            let part = g.row_bounds.borrow().get("form:actions").copied().expect("the action row was drawn");
            part.top() >= list.top() && part.bottom() <= list.bottom()
        })
    };
    assert!(!visible(cx), "the buttons start below the fold");
    assert!(tab_to(&window, "submit-add", cx), "Tab reaches Add app");
    assert!(visible(cx), "the Add app button scrolled into view");
}


#[gpui_kit::test]
fn a_form_error_scrolls_into_view(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("1", Some(size(px(600.), px(440.))), cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.open_form(window, cx);
    });
    // Enter in the empty Name field: the entry is incomplete.
    press(&window, "enter", cx);
    gui.read_with(cx, |g, _| {
        assert!(g.form.as_ref().is_some_and(|f| f.error.is_some()), "the form shows an error");
        let list = g.scroll.bounds();
        let part = g.row_bounds.borrow().get("form:actions").copied().expect("the action row was drawn");
        assert!(part.bottom() <= list.bottom(), "the error and the buttons below it are in view");
    });
}

#[gpui_kit::test]
fn clicking_a_half_hidden_field_leaves_the_form_still(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("1", Some(size(px(600.), px(440.))), cx);
    with(&window, &gui, cx, |g, window, cx| {
        g.set_page(Page::Manage, window, cx);
        g.open_form(window, cx);
    });
    press(&window, "escape", cx);
    // Scroll so the File ending box sticks 10px out above the list.
    with(&window, &gui, cx, |g, _, cx| {
        let list = g.scroll.bounds();
        let part = g.row_bounds.borrow().get("form:asset").copied().expect("File ending was drawn");
        let y = g.scroll.offset().y - (part.top() - list.top() + px(10.));
        g.scroll.set_offset(point(px(0.), y));
        cx.notify();
    });
    let (offset, part) = gui.read_with(cx, |g, _| (g.scroll.offset().y, g.row_bounds.borrow().get("form:asset").copied().unwrap()));
    let position = point(part.center().x, part.bottom() - px(6.));
    cx.update_window(window.into(), |_, window, cx| {
        let modifiers = Modifiers::default();
        window.dispatch_event(MouseMoveEvent { position, pressed_button: None, modifiers }.to_platform_input(), cx);
        window.render_frame(cx);
        let (button, click_count, first_mouse) = (MouseButton::Left, 1, false);
        window.dispatch_event(MouseDownEvent { button, position, modifiers, click_count, first_mouse }.to_platform_input(), cx);
        window.render_frame(cx);
        window.dispatch_event(MouseUpEvent { button, position, modifiers, click_count }.to_platform_input(), cx);
        window.render_frame(cx);
    })
    .unwrap();
    frames(&window, cx);
    assert!(state(&window, &gui, cx).1, "the click put the cursor in the field");
    assert_eq!(gui.read_with(cx, |g, _| g.scroll.offset().y), offset, "the form did not move under the pointer");
}

#[gpui_kit::test]
fn a_focused_row_that_goes_away_hands_back_the_keys(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    with(&window, &gui, cx, |g, window, cx| g.set_page(Page::Manage, window, cx));
    let first = gui.read_with(cx, |g, _| g.entries()[0].name.clone());
    let id: &'static str = Box::leak(format!("check-{first}").into_boxed_str());
    assert!(tab_to(&window, id, cx), "Tab reaches the first app");
    // The filter hides that app while its checkbox has focus.
    with(&window, &gui, cx, |g, window, cx| g.filter.update(cx, |s, cx| s.set_value("no app is called this", window, cx)));
    let gone = cx.update_window(window.into(), |_, window, _| window.try_find(id).is_none()).unwrap();
    assert!(gone, "the filter hid the app");
    assert_eq!(state(&window, &gui, cx), (true, false), "the window has the keys again");
    press(&window, "escape", cx);
    assert_eq!(page(&gui, cx), Page::Updates, "Escape still leaves Manage apps");
}

#[gpui_kit::test]
fn can_queue_another_update_while_one_is_running(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    click(&window, "act-DemoMusic", cx);
    assert!(gui.read_with(cx, |g, _| g.busy()), "first update started");
    assert_eq!(gui.read_with(cx, |g, _| g.batch), (0, 1));
    // Clicking a second app while the first is active queues/starts it immediately instead of blocking.
    click(&window, "act-Firefox", cx);
    assert_eq!(gui.read_with(cx, |g, _| g.batch), (0, 2));
    assert!(gui.read_with(cx, |g, _| g.jobs.get("Firefox").is_some_and(Job::active)));
    assert!(state(&window, &gui, cx).0, "the window keeps the keys");
}

#[gpui_kit::test]
fn copy_log_writes_activity_log_to_clipboard(cx: &mut TestAppContext) {
    let (window, _gui) = open_demo("states", None, cx);
    click(&window, "nav-Activity", cx);
    click(&window, "copy-log", cx);
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
    assert!(copied.contains("07:42  Firefox updated"), "missing heading in clipboard: {copied:?}");
    assert!(copied.contains("  curl: (22) The requested URL returned error: 404"), "missing error line in clipboard: {copied:?}");
}

#[gpui_kit::test]
fn the_table_works_by_keyboard(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("1", Some(size(px(1280.), px(500.))), cx);
    click(&window, "nav-All apps", cx);
    assert_eq!(page(&gui, cx), Page::All);
    let order: Vec<String> = gui.read_with(cx, |g, cx| g.groups(cx).iter().flat_map(|(_, _, l)| l.iter().map(|(r, _)| r.name.clone())).collect());
    let sel = |cx: &mut TestAppContext| gui.read_with(cx, |g, _| (g.cursor.clone(), g.sel.clone()));
    press(&window, "down", cx);
    assert_eq!(sel(cx), (Some(order[0].clone()), None), "Down starts at the first row");
    press(&window, "enter", cx);
    assert_eq!(sel(cx).1, Some(order[0].clone()), "Enter opens the details");
    press(&window, "down", cx);
    assert_eq!(sel(cx), (Some(order[1].clone()), Some(order[1].clone())), "open details follow the row");
    press(&window, "escape", cx);
    assert_eq!(sel(cx).1, None, "Escape closes the details");
    assert_eq!(page(&gui, cx), Page::All, "and stays on the page");

    // The last row scrolls into view.
    for _ in 0..order.len() {
        press(&window, "down", cx);
    }
    for _ in 0..3 {
        frames(&window, cx);
    }
    gui.read_with(cx, |g, _| {
        let last = order.last().unwrap();
        assert_eq!(g.cursor.as_ref(), Some(last), "Down stops at the last row");
        let (list, row) = (g.scroll.bounds(), g.row_bounds.borrow()[&format!("row:{last}")]);
        assert!(row.top() >= list.top() && row.bottom() <= list.bottom(), "the row is in view");
    });

    with(&window, &gui, cx, |g, _, _| g.cursor = Some("DemoMusic".into()));
    press(&window, "space", cx);
    assert!(gui.read_with(cx, |g, _| g.picks.contains("DemoMusic")), "Space ticks the row");
    assert!(has(&window, "update-picked", cx), "the bar for ticked rows shows");
    press(&window, "u", cx);
    gui.read_with(cx, |g, _| {
        assert!(g.jobs.get("DemoMusic").is_some_and(Job::active), "U updates it");
        assert_eq!(g.jobs.len(), 1, "and nothing else");
        assert!(g.picks.is_empty());
    });
}

#[gpui_kit::test]
fn u_starts_nothing_on_a_row_without_an_update(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    click(&window, "nav-All apps", cx);
    // Up to date, held back, and needing a restart.
    for name in ["Steam", "UEFI dbx", "Chat Nightly", "Warp", "Some Repo App"] {
        with(&window, &gui, cx, |g, _, _| g.cursor = Some(name.into()));
        press(&window, "u", cx);
        assert!(gui.read_with(cx, |g, _| g.jobs.is_empty()), "{name}");
    }
}

#[gpui_kit::test]
fn slash_searches_and_escape_clears(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    press(&window, "/", cx);
    assert!(state(&window, &gui, cx).1, "/ puts the cursor in the search field");
    cx.update_window(window.into(), |_, window, cx| window.input("spotifa", cx)).unwrap();
    frames(&window, cx);
    let names = |cx: &mut TestAppContext| gui.read_with(cx, |g, cx| (g.query(cx), g.shown(cx).len()));
    assert_eq!(names(cx), ("spotifa".into(), 1));
    // Keys typed into the field are text, not shortcuts.
    press(&window, "u", cx);
    assert!(gui.read_with(cx, |g, _| g.jobs.is_empty()));
    // Escape clears it and goes back to the page underneath.
    press(&window, "escape", cx);
    assert_eq!(names(cx).0, "");
    assert_eq!(page(&gui, cx), Page::Updates);
    assert!(state(&window, &gui, cx).0);
}

#[gpui_kit::test]
fn a_category_page_updates_only_its_own_apps(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    click(&window, "nav-Media", cx);
    let (shown, all) = gui.read_with(cx, |g, cx| {
        let l: Vec<String> = g.shown(cx).iter().map(|(r, _)| r.name.clone()).collect();
        (l, g.rows.len())
    });
    assert!(shown.contains(&"DemoMusic".to_string()) && shown.len() < all, "{shown:?}");
    click(&window, "update-all", cx);
    gui.read_with(cx, |g, _| assert!(!g.jobs.is_empty() && g.jobs.keys().all(|n| shown.contains(n)), "{:?}", g.jobs.keys()));
}

#[gpui_kit::test]
fn moving_an_app_changes_its_category(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    let of = |cx: &mut TestAppContext| gui.read_with(cx, |g, _| g.category(g.rows.iter().find(|r| r.name == "DemoMusic").unwrap()));
    assert_eq!(crate::category::ALL[of(cx)], "Media");
    with(&window, &gui, cx, |g, _, cx| g.set_category("DemoMusic", 0, cx));
    assert_eq!(of(cx), 0);
}

#[gpui_kit::test]
fn a_skipped_version_leaves_update_all(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    let work = |cx: &mut TestAppContext| gui.read_with(cx, |g, cx| g.background(&g.shown(cx)).iter().map(|w| w.name.clone()).collect::<Vec<_>>());
    assert!(work(cx).contains(&"Firefox".to_string()));
    with(&window, &gui, cx, |g, _, cx| g.select("Firefox", cx));
    click(&window, "skip-version", cx);
    assert!(!work(cx).contains(&"Firefox".to_string()));
    assert!(gui.read_with(cx, |g, _| g.toast.is_some() && g.sel.is_none()));
    // And back, from its details.
    with(&window, &gui, cx, |g, _, cx| g.select("Firefox", cx));
    click(&window, "skip-version", cx);
    assert!(work(cx).contains(&"Firefox".to_string()));
}

#[gpui_kit::test]
fn held_back_apps_get_no_install_button(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    for name in ["UEFI dbx", "Chat Nightly"] {
        assert!(gui.read_with(cx, |g, cx| !g.background(&g.shown(cx)).iter().any(|w| w.name == name)), "Update all leaves {name} out");
        let details: &'static str = Box::leak(format!("detail-{name}").into_boxed_str());
        click(&window, Box::leak(format!("act-{name}").into_boxed_str()), cx);
        assert_eq!(gui.read_with(cx, |g, _| g.sel.clone()).as_deref(), Some(name), "its button opens the details");
        assert!(!has(&window, details, cx), "which offer no install button");
        assert!(gui.read_with(cx, |g, _| g.jobs.is_empty()));
        press(&window, "escape", cx);
    }
}

#[gpui_kit::test]
fn restart_asks_first(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    click(&window, "restart", cx);
    assert!(gui.read_with(cx, |g, _| g.confirm_restart && g.toast.is_none()), "the question shows, nothing ran");
    let later = cx.update_window(window.into(), |_, window, _| window.find("restart-later").focused()).unwrap();
    assert_eq!(later, Some(true), "Later has focus, so Enter is safe");
    press(&window, "escape", cx);
    assert!(gui.read_with(cx, |g, _| !g.confirm_restart && g.toast.is_none()), "Escape closes it");
    click(&window, "restart", cx);
    press(&window, "enter", cx);
    assert!(gui.read_with(cx, |g, _| !g.confirm_restart && g.toast.is_none()), "Enter means Later");
    // While updates run there is no restarting.
    with(&window, &gui, cx, |g, _, _| {
        g.jobs.insert("DemoMusic".into(), Job::Running);
    });
    click(&window, "restart", cx);
    assert!(gui.read_with(cx, |g, _| !g.confirm_restart), "the button is off while updates run");
}

#[gpui_kit::test]
fn a_waiting_update_can_be_cancelled(cx: &mut TestAppContext) {
    let (window, gui) = open(cx);
    // Same package manager, so the second and third wait for the first.
    with(&window, &gui, cx, |g, window, cx| {
        let work = |n: &str| Work { name: n.into(), cmd: format!("flatpak update --user -y {n}"), admin: false };
        g.start_jobs(vec![work("Firefox"), work("DemoMusic"), work("Broken Example")], window, cx);
    });
    assert!(gui.read_with(cx, |g, _| g.jobs.get("Broken Example").is_some_and(Job::active)));
    let before = gui.read_with(cx, |g, _| g.batch.1);
    with(&window, &gui, cx, |g, _, cx| g.cancel_job("Broken Example", cx));
    gui.read_with(cx, |g, _| {
        assert!(!g.jobs.contains_key("Broken Example"), "it is no longer waiting");
        assert_eq!(g.batch.1, before - 1);
    });
}

#[gpui_kit::test]
fn every_page_draws_at_every_width(cx: &mut TestAppContext) {
    for w in [440., 527., 600., 759., 760., 999., 1000., 1240., 1499., 1500., 2560.] {
        let (window, gui) = open_demo("states", Some(size(px(w), px(700.))), cx);
        for p in [Page::Updates, Page::All, Page::Category(1), Page::Activity, Page::Manage] {
            with(&window, &gui, cx, |g, window, cx| g.set_page(p, window, cx));
            // Whatever the width, both pages at the end of the sidebar stay one press away.
            assert!(has(&window, "nav-Activity", cx) && has(&window, "nav-Manage apps", cx), "{w}: {p:?}");
        }
        with(&window, &gui, cx, |g, window, cx| {
            g.set_page(Page::All, window, cx);
            g.select("Broken Example", cx);
        });
        // The last button of a row, and the details' close button, are inside the window.
        cx.update_window(window.into(), |_, window, _| {
            for id in ["act-Broken Example", "close-details"] {
                let b = window.find(id).bounds();
                assert!(b.left() >= px(0.) && b.right() <= px(w), "{w}: {id} {b:?}");
            }
        })
        .unwrap();
    }
}
