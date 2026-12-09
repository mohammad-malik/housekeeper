//! Keyboard focus in the real window, driven headlessly: shortcuts must keep working after the
//! focused control goes away, and Escape steps out of a field, then the form, then the page.

use super::*;
// `super::*` brings in GPUI's own `test` macro, which `#[gpui_kit::test]` expands to `#[test]` over:
// name Rust's here so the expansion ends.
use core::prelude::v1::test;
use gpui_kit::base::Root;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{TestAppContext, WindowHandle};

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
    let mut reached = false;
    for _ in 0..20 {
        press(&window, "tab", cx);
        let focused = cx.update_window(window.into(), |_, window, _| window.find("update-all").focused()).unwrap();
        if focused == Some(true) {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches Update all");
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
            let row = g.row_bounds.borrow().get("Broken Example").copied().expect("the failed row was drawn");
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
