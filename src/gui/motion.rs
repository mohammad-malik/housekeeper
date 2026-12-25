//! Movement: short, and only where something moves, appears or goes away. The desktop's
//! "reduce motion" setting turns all of it off.

use super::*;
use gpui_kit::base::animation::ease_out_cubic;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

/// How long a move takes.
pub(super) const MOVE: Duration = Duration::from_millis(200);
/// The furthest a row slides, so one from far away doesn't race across the page.
const FURTHEST: f32 = 120.;

/// How far something that began at `start` has come, from 0 to 1. Asks for another frame until it
/// is there, and then forgets when it began.
pub(super) fn step(start: &mut Option<Instant>, window: &Window, cx: &App) -> f32 {
    let Some(at) = *start else { return 1. };
    let t = cx.background_executor().now().saturating_duration_since(at).as_secs_f32() / MOVE.as_secs_f32();
    if t >= 1. || cx.reduce_motion() {
        *start = None;
        return 1.;
    }
    window.request_animation_frame();
    ease_out_cubic(t)
}

/// A list on its way to where a key sent it.
pub(super) struct Glide {
    list: ScrollHandle,
    from: Pixels,
    pub to: Pixels,
    /// Where the last frame left the list. Anywhere else, and the wheel or the scroll bar has taken over.
    last: Pixels,
    start: Option<Instant>,
}

impl Glide {
    pub fn is_of(&self, list: &ScrollHandle) -> bool {
        self.list.offset().y == self.last && self.list.bounds() == list.bounds()
    }
}

impl Gui {
    /// Scroll `list` to `y`, smoothly.
    pub(super) fn glide_to(&mut self, list: &ScrollHandle, y: Pixels, cx: &App) {
        let from = list.offset().y;
        if cx.reduce_motion() || (y - from).abs() < gpui_kit::px(1.) {
            self.glide = None;
            list.set_offset(point(gpui_kit::px(0.), y));
            return;
        }
        self.glide = Some(Glide { list: list.clone(), from, to: y, last: from, start: Some(cx.background_executor().now()) });
    }

    /// Where `list` is, or is going.
    pub(super) fn heading(&self, list: &ScrollHandle) -> Pixels {
        self.glide.as_ref().filter(|g| g.is_of(list)).map_or(list.offset().y, |g| g.to)
    }

    /// Move the list a little further. Called while drawing.
    pub(super) fn glide_on(&mut self, window: &Window, cx: &App) {
        let Some(mut g) = self.glide.take() else { return };
        if g.list.offset().y != g.last {
            return;
        }
        let t = step(&mut g.start, window, cx);
        g.last = g.from + (g.to - g.from) * t;
        g.list.set_offset(point(gpui_kit::px(0.), g.last));
        if t < 1. {
            self.glide = Some(g);
        }
    }
}

#[derive(Clone, Copy)]
struct Place {
    at: f32,
    /// How far from `at` it was when it started moving there.
    off: f32,
    start: Option<Instant>,
    frame: u64,
}

/// Where the rows and sections of a list were last drawn, so one that gets a new place slides to
/// it, and one that is new fades in.
#[derive(Default)]
pub(super) struct Places {
    all: HashMap<String, Place>,
    new: HashMap<String, Instant>,
    /// The page as it was: another page, width or search draws its list in place at once.
    page: String,
    frame: u64,
    /// The top of the section being drawn.
    section: f32,
}

impl Places {
    /// A new frame is about to be drawn, of `page`.
    pub fn begin(&mut self, page: String) {
        if self.page != page {
            *self = Places { page, frame: self.frame, ..Default::default() };
        }
        let last = self.frame;
        self.all.retain(|_, p| p.frame == last);
        self.new.retain(|k, _| self.all.contains_key(k));
        self.frame += 1;
        self.section = 0.;
    }

    /// How solid to draw `key`: a new one fades in.
    pub fn fade(&mut self, key: &str, window: &Window, cx: &App) -> f32 {
        if !self.all.is_empty() && !self.all.contains_key(key) {
            self.new.insert(key.to_string(), cx.background_executor().now());
        }
        let mut start = self.new.get(key).copied();
        let t = step(&mut start, window, cx);
        if start.is_none() {
            self.new.remove(key);
        }
        t
    }

    /// How far from its place at `y` to draw `key`.
    fn shift(&mut self, key: &str, y: f32, window: &Window, cx: &App) -> f32 {
        let mut p = self.all.get(key).copied().unwrap_or(Place { at: y, off: 0., start: None, frame: 0 });
        let mut left = p.off * (1. - step(&mut p.start, window, cx));
        if (p.at - y).abs() > 0.5 {
            left = if cx.reduce_motion() { 0. } else { (p.at + left - y).clamp(-FURTHEST, FURTHEST) };
            p = Place { at: y, off: left, start: (left != 0.).then(|| cx.background_executor().now()), frame: 0 };
            if left != 0. {
                window.request_animation_frame();
            }
        }
        p.frame = self.frame;
        self.all.insert(key.to_string(), p);
        left
    }
}

/// Draws its child on the way from its old place in the list to the new one.
pub(super) struct Moved {
    key: String,
    child: AnyElement,
    places: Rc<RefCell<Places>>,
    list: ScrollHandle,
    /// A section moves with what is in it: its rows move only within it.
    section: bool,
}

impl Gui {
    /// `child` slides to its place when that changes, and fades in when it is new.
    pub(super) fn moved(&self, key: String, section: bool, child: impl Styled + IntoElement, window: &Window, cx: &App) -> Moved {
        let t = self.places.borrow_mut().fade(&key, window, cx);
        let child = if t < 1. { child.opacity(t).into_any_element() } else { child.into_any_element() };
        Moved { key, child, places: self.places.clone(), list: self.scroll.clone(), section }
    }
}

impl Element for Moved {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let top = f32::from(bounds.top() - self.list.offset().y);
        let off = {
            let mut p = self.places.borrow_mut();
            let section = if self.section { 0. } else { p.section };
            let off = p.shift(&self.key, top - section, window, cx);
            if self.section {
                p.section = top + off;
            }
            off
        };
        window.with_element_offset(point(gpui_kit::px(0.), gpui_kit::px(off)), |window| self.child.prepaint(window, cx));
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.paint(window, cx);
    }
}
