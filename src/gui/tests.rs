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
    for _ in 0..30 {
        press(window, "tab", cx);
        let focused = cx.update_window((*window).into(), |_, window, _| window.try_find(id).and_then(|e| e.focused())).unwrap();
        if focused == Some(true) {
            return true;
        }
    }
    false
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
    click(&window, "back", cx);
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
fn show_log_keeps_the_failed_row_in_view(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", Some(size(px(880.), px(520.))), cx);
    // Where the list and the row were last drawn.
    let visible = |cx: &mut TestAppContext| {
        gui.read_with(cx, |g, _| {
            let list = g.scroll.bounds();
            let row = g.row_bounds.borrow().get("row:Broken Example").copied().expect("the failed row was drawn");
            row.top() >= list.top() && row.bottom() <= list.bottom()
        })
    };
    // Scroll the failed row out of sight, then ask for its log.
    press(&window, "end", cx);
    assert!(!visible(cx), "the row starts out of view");
    let at = gui.read_with(cx, |g, _| match g.jobs.get("Broken Example") {
        Some(Job::Failed { log_at, .. }) => *log_at,
        _ => panic!("the demo has a failed row"),
    });
    with(&window, &gui, cx, |g, _, cx| {
        g.show_row_log("Broken Example", at);
        cx.notify();
    });
    for _ in 0..3 {
        frames(&window, cx);
    }
    assert!(gui.read_with(cx, |g, _| g.log_open), "the log is open");
    assert!(visible(cx), "the failed row is back in view above the open log");
}

#[gpui_kit::test]
fn finished_jobs_leave_a_closed_log_alone(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", None, cx);
    with(&window, &gui, cx, |g, _, cx| {
        g.receive(Msg::JobDone { name: "DemoMusic".into(), ok: true, output: "done".into() }, cx);
    });
    let (open, offset) = gui.read_with(cx, |g, _| (g.log_open, g.log_scroll.offset().y));
    assert!(!open);
    assert_eq!(offset, px(0.), "nothing scrolled a log nobody is looking at");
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
fn up_and_down_scroll_the_open_log_only(cx: &mut TestAppContext) {
    // Short enough that the log's output overflows its panel.
    let (window, gui) = open_demo("states", Some(size(px(880.), px(440.))), cx);
    let log_y = |cx: &mut TestAppContext| gui.read_with(cx, |g, _| g.log_scroll.offset().y);
    with(&window, &gui, cx, |g, _, cx| {
        g.show_log(None);
        cx.notify();
    });
    frames(&window, cx);
    let end = log_y(cx);
    assert!(end < px(0.), "an ordinary open shows the end of the log");
    press(&window, "up", cx);
    assert!(log_y(cx) > end, "Up scrolls the open log");
    press(&window, "down", cx);
    assert_eq!(log_y(cx), end, "Down scrolls it back");

    with(&window, &gui, cx, |g, _, cx| {
        g.log_open = false;
        cx.notify();
    });
    press(&window, "up", cx);
    assert_eq!(log_y(cx), end, "a closed log stays put");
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
    // "Show log" holds the log at an entry; then the user scrolls to the end by hand.
    let at = gui.read_with(cx, |g, _| g.log.iter().position(|(k, _, _)| *k == LogKind::Failed).unwrap());
    with(&window, &gui, cx, |g, _, cx| {
        g.show_log(Some(at));
        cx.notify();
    });
    let end = gui.read_with(cx, |g, _| {
        let end = -g.log_scroll.max_offset().y;
        g.log_scroll.set_offset(point(px(0.), end));
        end
    });
    with(&window, &gui, cx, |g, _, cx| {
        g.receive(Msg::JobDone { name: "DemoMusic".into(), ok: true, output: "one\ntwo\nthree\nfour".into() }, cx);
    });
    frames(&window, cx);
    let (y, max) = gui.read_with(cx, |g, _| (g.log_scroll.offset().y, g.log_scroll.max_offset().y));
    assert!(-max < end, "the new lines made the log longer");
    assert_eq!(y, -max, "the log followed them to the new end");
}

#[gpui_kit::test]
fn opening_the_log_puts_the_keys_on_activity(cx: &mut TestAppContext) {
    let (window, gui) = open_demo("states", Some(size(px(880.), px(440.))), cx);
    click(&window, "activity", cx);
    let focused = cx.update_window(window.into(), |_, window, _| window.find("activity").focused()).unwrap();
    assert_eq!(focused, Some(true), "the Activity toggle has focus");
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
    click(&window, "activity", cx);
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
