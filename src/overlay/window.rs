//! The windows of the overlay, one on each screen, as macOS does not let a
//! window span several. Each shows its part of the picture in layers: only what
//! changes is handed over again, and the graphics chip does the rest.

use super::*;
use crate::layers::{add, around, at_once, color, place, set_image, set_picture};
use crate::panel::Panel;
use crate::screen::{flip, Desktop};
use crate::{app, export, hotkey, pin};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{AllocAnyThread, define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::*;
use objc2_quartz_core::{CALayer, CATransaction};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

/// Side of the squares in which the annotated picture reaches the screen.
const TILE: i32 = 256;

/// The part of the overlay on one screen.
struct Pane {
    panel: Retained<Panel>,
    /// What it shows of the picture.
    area: R,
    /// Pixels per point.
    scale: f64,
    dark: [Retained<CALayer>; 4],
    border: Retained<CALayer>,
    knobs: [Retained<CALayer>; 8],
    label: Retained<CALayer>,
    bar: Retained<CALayer>,
    mag: Retained<CALayer>,
    tip: Retained<CALayer>,
    /// Cuts the annotated picture off at the selection.
    work: Retained<CALayer>,
    tiles: RefCell<HashMap<(i32, i32), Retained<CALayer>>>,
}

/// The windows an overlay belongs to; none in tests.
#[derive(Default)]
pub struct View {
    panes: Vec<Pane>,
    /// Tells this overlay from earlier ones.
    number: u64,
}

impl View {
    /// Something to call from another thread once the boxes are found.
    pub fn edges_waker(&self) -> impl Fn() + Send + 'static {
        let number = self.number;
        move || {
            app::on_main(move || {
                with(|o| {
                    if o.view.number == number {
                        o.take_edges();
                    }
                });
            })
        }
    }
}

impl Pane {
    fn new(o: &Overlay, area: R, coarse: i32, frame: CGRect, scale: f64) -> Pane {
        let mtm = MainThreadMarker::new().expect("main thread");
        let panel = Panel::new(frame, NSScreenSaverWindowLevel);
        // Around a pin the screen stays as it is, but clicks there count.
        panel.setOpaque(o.fixed.is_none());
        panel.setIgnoresMouseEvents(false);
        panel.setAcceptsMouseMovedEvents(true);
        let size = CGRect::new(CGPoint::ZERO, frame.size);
        let input = Input::alloc(mtm).set_ivars((area.l, area.t, scale));
        let input: Retained<Input> = unsafe { msg_send![super(input), initWithFrame: size] };
        let root = CALayer::new();
        root.setGeometryFlipped(true); // y points down, as in the picture
        root.setMasksToBounds(true);
        input.setLayer(Some(&root));
        input.setWantsLayer(true);
        let track = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::CursorUpdate
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        let tracking = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), size, track, Some(&input), None)
        };
        input.addTrackingArea(&tracking);
        panel.setContentView(Some(&input));
        panel.makeFirstResponder(Some(&input));

        let shot = add(&root);
        if o.fixed.is_some() {
            set_picture(&shot, &o.shot);
        } else if coarse > 1 {
            if let Some(d) = o.shot.shrink(&area, coarse) {
                set_picture(&shot, &d);
            }
        } else {
            set_image(&shot, o.shot.image(&area));
        }
        place(&shot, Some(size));
        let work = add(&root);
        work.setMasksToBounds(true);
        let dark = std::array::from_fn(|_| {
            let l = add(&root);
            l.setBackgroundColor(Some(&color(0, 0.5)));
            l
        });
        let line = o.px(2.0) as f64 / scale;
        let border = add(&root);
        border.setBorderColor(Some(&color(ACCENT, 1.0)));
        border.setBorderWidth(line);
        let knobs = std::array::from_fn(|_| {
            let l = add(&root);
            l.setBackgroundColor(Some(&color(ACCENT, 1.0)));
            l.setBorderColor(Some(&color(0xFFFFFF, 1.0)));
            l.setBorderWidth(1.5 * o.scale as f64 / scale);
            l.setCornerRadius((o.knob / 2) as f64 / scale);
            l
        });
        let [label, bar, mag, tip] = std::array::from_fn(|_| add(&root));
        set_picture(&bar, &o.bar);
        let pane = Pane { panel, area, scale, dark, border, knobs, label, bar, mag, tip, work, tiles: RefCell::default() };
        if o.fixed.is_some() {
            place(&shot, Some(pane.at(&o.shot.bounds())));
        }
        pane
    }

    /// From pixels of the picture to points in this window.
    fn at(&self, r: &R) -> CGRect {
        let pt = |v: i32| v as f64 / self.scale;
        CGRect::new(CGPoint::new(pt(r.l - self.area.l), pt(r.t - self.area.t)), CGSize::new(pt(r.w()), pt(r.h())))
    }

    fn update(&self, o: &Overlay, s: &Scene) {
        let show = |l: &CALayer, r: Option<R>| place(l, r.filter(|r| !r.is_empty()).map(|r| self.at(&r)));
        let sel = s.sel.unwrap_or_default();
        for (l, r) in self.dark.iter().zip(around(&self.area, &sel)) {
            show(l, Some(r).filter(|_| o.dim));
        }
        let line = o.px(2.0);
        // At a screen edge the border moves inside so it stays visible.
        show(&self.border, s.sel.map(|s| s.inflate(line).intersect(&if o.fixed.is_some() { self.area } else { o.shot.bounds() })));
        let knobs = s.sel.filter(|_| s.handles).map(|s| s.handles(o.knob / 2));
        for (i, l) in self.knobs.iter().enumerate() {
            show(l, knobs.map(|k| k[i]));
        }
        for (l, r) in [(&self.label, s.label), (&self.bar, s.bar), (&self.mag, s.mag), (&self.tip, s.tip)] {
            show(l, r);
        }
        show(&self.work, s.sel.filter(|_| o.work.is_some()));
        if s.sel.is_some() {
            // The tiles keep their places while the opening moves over them.
            self.work.setBounds(self.at(&sel));
        }
        if o.work.is_none() {
            self.clear();
        }
    }

    fn clear(&self) {
        for (_, t) in self.tiles.take() {
            t.removeFromSuperlayer();
        }
    }

    fn set_tile(&self, at: (i32, i32), r: &R, d: &Dib) {
        if r.intersect(&self.area).is_empty() {
            return;
        }
        let mut tiles = self.tiles.borrow_mut();
        let l = tiles.entry(at).or_insert_with(|| {
            let l = add(&self.work);
            place(&l, Some(self.at(r)));
            l
        });
        set_picture(l, d);
    }
}

impl Overlay {
    /// Brings what differs between the two scenes to the screen.
    pub(super) fn invalidate(&self, old: &Scene, new: &Scene) {
        if self.view.panes.is_empty() {
            return;
        }
        at_once(|| {
            for p in &self.view.panes {
                if new.mag.is_some() {
                    set_picture(&p.mag, &self.mag);
                }
                if new.tip.is_some() {
                    set_picture(&p.tip, &self.tip);
                }
                if new.sel.is_some() && old.sel != new.sel {
                    set_picture(&p.label, &self.label);
                }
                p.update(self, new);
            }
        });
    }

    pub(super) fn bar_changed(&self) {
        at_once(|| self.view.panes.iter().for_each(|p| set_picture(&p.bar, &self.bar)));
    }

    /// Hands over the annotated picture within `areas`.
    pub(super) fn work_changed(&self, areas: &[R]) {
        let Some(work) = self.work.as_ref().filter(|_| !self.view.panes.is_empty()) else { return };
        let all = work.area();
        let mut tiles = HashSet::new();
        for r in areas.iter().map(|r| r.intersect(&all)).filter(|r| !r.is_empty()) {
            for y in r.t.div_euclid(TILE)..=(r.b - 1).div_euclid(TILE) {
                tiles.extend((r.l.div_euclid(TILE)..=(r.r - 1).div_euclid(TILE)).map(|x| (x, y)));
            }
        }
        at_once(|| {
            for (x, y) in tiles {
                let tile = R::new(x * TILE, y * TILE, (x + 1) * TILE, (y + 1) * TILE).intersect(&all);
                if let Some(d) = work.crop(&tile) {
                    self.view.panes.iter().for_each(|p| p.set_tile((x, y), &tile, &d));
                }
            }
        });
    }

    /// `work` is a new one, showing something in `areas`.
    pub(super) fn work_replaced(&self, areas: &[R]) {
        at_once(|| {
            self.view.panes.iter().for_each(Pane::clear);
            self.work_changed(areas);
        });
    }

    /// Makes the windows, without showing them.
    pub fn attach(&mut self, desktop: &Desktop) {
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.coarse = desktop.coarse();
        let mut panes = Vec::new();
        at_once(|| {
            for (i, s) in desktop.screens.iter().enumerate() {
                panes.push(Pane::new(self, self.monitors[i], self.coarse[i], s.frame, desktop.scale as f64));
            }
        });
        self.view = View { panes, number: COUNT.fetch_add(1, Ordering::Relaxed) };
    }

    /// What the first screen shows, drawn by Core Animation; for `--selftest`.
    pub fn picture(&self) -> Option<Dib> {
        let p = self.view.panes.first()?;
        let d = Dib::new(p.area.w(), p.area.h())?;
        let root = p.panel.contentView()?.layer()?;
        d.render(&root, p.scale);
        Some(d)
    }

    fn close(&self) {
        for p in &self.view.panes {
            p.panel.orderOut(None);
        }
    }

    /// Cuts out `r`, at the resolution of the screen it is on. None also if
    /// there are annotations that could not be drawn.
    pub(super) fn cut(&self, r: &R) -> Option<(Dib, R)> {
        let i = self.monitors.iter().position(|m| m.intersect(r) == *r);
        let n = i.map_or(1, |i| self.coarse.get(i).copied().unwrap_or(1));
        let mut r = *r;
        if n > 1 {
            // Whole pixels of that screen.
            let m = self.monitors[i?];
            let down = |v: i32, o: i32| o + (v - o).div_euclid(n) * n;
            let up = |v: i32, o: i32| o - (o - v).div_euclid(n) * n;
            r = R::new(down(r.l, m.l), down(r.t, m.t), up(r.r, m.l), up(r.b, m.t));
        }
        let (all, at) = match &self.work {
            _ if self.shapes.is_empty() => (&self.shot, (0, 0)),
            Some(w) if w.area().intersect(&r) == r => (&w.d, w.at),
            _ => return None,
        };
        let part = r.offset(-at.0, -at.1);
        Some((if n > 1 { all.shrink(&part, n)? } else { all.crop(&part)? }, r))
    }
}

/// Sends a drag to a window, without the mouse.
fn drag_on(panel: &Panel, a: (f64, f64), b: (f64, f64), wait: &impl Fn(f64)) {
    let (h, number) = (panel.frame().size.height, panel.windowNumber());
    let mouse = |kind, x: f64, y: f64| {
        let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, NSPoint::new(x, h - y), NSEventModifierFlags::empty(), 0.0, number, None, 0, 1, 1.0,
        );
        panel.sendEvent(&e.expect("event"));
    };
    mouse(NSEventType::LeftMouseDown, a.0, a.1);
    for i in 1..=10 {
        let at = |a: f64, b: f64| a + (b - a) * i as f64 / 10.0;
        mouse(NSEventType::LeftMouseDragged, at(a.0, b.0), at(a.1, b.1));
        wait(0.01);
    }
    mouse(NSEventType::LeftMouseUp, b.0, b.1);
}

/// Sends a key press to a window, without the keyboard.
fn key_on(panel: &Panel, typed: &str, code: u16, mods: NSEventModifierFlags) {
    let s = NSString::from_str(typed);
    let e = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::ZERO, mods, 0.0, panel.windowNumber(), None, &s, &s, false, code,
    );
    panel.sendEvent(&e.expect("event"));
}

/// The whole way of the snip-and-pin hotkey; used by `--selftest`.
pub fn snip_and_pin(wait: &impl Fn(f64)) {
    start(true, true, None, true);
    if let Some(panel) = with(|o| o.view.panes[0].panel.clone()) {
        drag_on(&panel, (300.0, 200.0), (500.0, 320.0), wait);
    }
}

/// Memory before a snip, while selecting and while drawing in an area of
/// 800 x 600; used by `--selftest`.
pub fn usage(wait: impl Fn(f64), memory: impl Fn() -> f64) -> String {
    let before = memory();
    start(true, true, None, false);
    let Some(panel) = with(|o| o.view.panes[0].panel.clone()) else { return "memory: no overlay".into() };
    let none = NSEventModifierFlags::empty();
    drag_on(&panel, (300.0, 200.0), (1099.0, 799.0), &wait);
    wait(0.3);
    let selected = memory();
    key_on(&panel, "2", 19, none);
    drag_on(&panel, (400.0, 300.0), (700.0, 500.0), &wait);
    wait(0.3);
    let drawing = memory();
    cancel();
    wait(0.3);
    format!("memory: before a snip {before:.1}, selected {selected:.1}, drawing {drawing:.1}, after {:.1} MB", memory())
}

/// Takes a real screenshot and sends mouse and key events to the real windows,
/// without touching mouse, keyboard or clipboard; used by `--selftest`.
pub fn live(wait: impl Fn(f64)) -> (String, Vec<(&'static str, Dib)>) {
    let mut bad = Vec::new();
    let desktop = Desktop::now();
    let k = desktop.scale;
    start(true, true, None, false);
    let Some(panel) = with(|o| o.view.panes[0].panel.clone()) else { return ("live: no overlay".into(), Vec::new()) };
    let key = |typed, code, mods| key_on(&panel, typed, code, mods);
    let drag = |a, b| drag_on(&panel, a, b, &wait);
    let mut check = |name: &'static str, ok: bool| {
        if !ok {
            bad.push(name);
        }
    };
    let none = NSEventModifierFlags::empty();
    wait(0.2);
    check("keyboard focus", panel.isKeyWindow());
    check("boxes arrive", with(|o| o.edges.is_some()) == Some(true));
    drag((200.0, 150.0), (799.0, 549.0));
    let want = R::new(200 * k, 150 * k, 799 * k + 1, 549 * k + 1);
    check("selection", with(|o| o.scene.sel) == Some(Some(want)));
    key("2", 19, none);
    drag((250.0, 200.0), (500.0, 350.0));
    key("5", 23, none);
    drag((300.0, 400.0), (300.0, 400.0));
    if let Some(view) = panel.contentView().and_then(|v| v.downcast::<Input>().ok()) {
        // As macOS sees it.
        let input: &ProtocolObject<dyn NSTextInputClient> = ProtocolObject::from_ref(&*view);
        let insert = |s: &str| unsafe { input.insertText_replacementRange(&NSString::from_str(s), NSRange::new(NSNotFound as usize, 0)) };
        let range = NSRange::new(NSNotFound as usize, 0);
        unsafe { input.setMarkedText_selectedRange_replacementRange(&NSString::from_str("ni hao"), range, range) };
        check("composing", input.hasMarkedText());
        let r = unsafe { input.firstRectForCharacterRange_actualRange(range, std::ptr::null_mut()) };
        let off = flip(r).origin.y - 400.0;
        check("place of the candidates", off.abs() < 40.0 && r.origin.x > 290.0);
        insert("你好");
        unsafe { input.doCommandBySelector(sel!(insertNewline:)) };
        insert("t s 1");
        unsafe { input.doCommandBySelector(sel!(deleteBackward:)) };
    }
    let typed = |o: &mut Overlay| o.live.as_ref().map(|s| s.text.clone());
    check("typed text", with(typed) == Some(Some("你好\nt s ".into())));
    wait(0.2);
    let seen = screen::capture(&desktop);
    key("\u{1b}", 53, none);
    check("Esc ends the text", with(|o| o.is_typing()) == Some(false) && with(|o| o.shapes.len()) == Some(2));
    key("z", 6, NSEventModifierFlags::Command);
    check("undo", with(|o| o.shapes.len()) == Some(1));
    key("\u{1b}", 53, none); // leaves the tool
    key("\u{F703}", 124, none);
    check("arrow key", with(|o| o.scene.sel) == Some(Some(want.offset(k, 0))));
    key("t", 17, none);
    check("T pins", !is_open() && !panel.isVisible() && pin::states().len() == 1);
    let at = pin::states().pop().map(|s| (s.x, s.y));
    check("place of the pin", at == Some((200.0 + 1.0, 150.0)));
    pin::close_all();

    start(true, false, None, false);
    let p = with(|o| o.view.panes[0].panel.clone());
    cancel();
    check("cancel", !is_open() && p.is_some_and(|p| !p.isVisible()));

    // The super key: a drag that starts while the picture is being taken.
    start(true, true, Some(CGPoint::new(300.0, 300.0)), true);
    let before = export::clipboard_number();
    quick_move(CGPoint::new(350.0, 330.0));
    quick_end(Some(CGPoint::new(400.0, 360.0)));
    let s = pin::states().pop();
    check("quick pin copies", export::clipboard_number() != before);
    check("quick pin", !is_open() && s.is_some_and(|s| (s.x, s.y) == (300.0, 300.0)));
    pin::close_all();
    start(true, true, Some(CGPoint::new(300.0, 300.0)), true);
    quick_end(None);
    check("quick pin cancelled", !is_open() && pin::states().is_empty());

    // Snip and pin: letting go pins and copies.
    let before = export::clipboard_number();
    snip_and_pin(&wait);
    let s = pin::states().pop();
    check("snip and pin", !is_open() && s.is_some_and(|s| (s.x, s.y) == (300.0, 200.0)));
    let number = export::clipboard_number();
    check("snip and pin copies", number != before);
    check("its pin is known", pin::point_out_number(number) && pin::states().len() == 1);
    pin::close_all();
    check("closed, so not known", !pin::point_out_number(number));
    if let Some(img) = export::paste_image(k) {
        pin::forget();
        check("pinned again from the clipboard", pin::paste(number, CGPoint::new(10.0, 10.0), || Some(img)) && pin::states().len() == 1);
    }
    pin::close_all();
    start(true, true, None, true);
    cancel();
    check("snip and pin cancelled", pin::states().is_empty() && export::clipboard_number() == number);

    // Drawing on a pin that is shown at half its size.
    let mut d = Dib::new(800 * k, 400 * k).expect("picture");
    d.density = k;
    d.pixels_mut().fill(0x808080);
    pin::forget();
    pin::revive(d, crate::session::State {
        image: 1, x: 300.0, y: 200.0, scale: 0.5, density: k, alpha: 120, topmost: true, gray: false, invert: false,
    });
    let id = pin::newest();
    let changed = || {
        let mut n = 0;
        pin::with_image(pin::states()[0].image, |d| n = d.pixels().iter().filter(|p| *p & 0xFF_FFFF != 0x808080).count());
        n
    };
    let open = || {
        annotate(id);
        with(|o| o.view.panes[0].panel.clone())
    };
    let mut toolbar = None;
    if let Some(p) = open() {
        wait(0.1);
        let mtm = MainThreadMarker::new().expect("main thread");
        let below = |x: f64, y: f64| NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(NSPoint::new(x, p.frame().size.height - y), 0, mtm);
        check("clicks beside the pin arrive", below(900.0, 700.0) == p.windowNumber() && below(400.0, 250.0) == p.windowNumber());
        key_on(&p, "1", 18, none);
        drag_on(&p, (350.0, 230.0), (450.0, 300.0), &wait);
        wait(0.1);
        toolbar = screen::capture(&desktop);
        key_on(&p, "\u{F703}", 124, none); // must not move it
        key_on(&p, " ", 49, none);
        check("space keeps the drawing", !is_open() && changed() > 1000);
    } else {
        check("toolbar on a pin", false);
    }
    let kept = changed();
    if let Some(p) = open() {
        key_on(&p, "1", 18, none);
        drag_on(&p, (500.0, 230.0), (600.0, 300.0), &wait);
        key_on(&p, "\u{1b}", 53, none);
        check("Esc leaves the tool first", is_open());
        key_on(&p, "\u{1b}", 53, none);
        check("Esc discards", !is_open() && changed() == kept);
    }
    if let Some(p) = open() {
        key_on(&p, "1", 18, none);
        drag_on(&p, (500.0, 230.0), (600.0, 300.0), &wait);
        let before = export::clipboard_number();
        key_on(&p, "\r", 36, none);
        check("Enter keeps and copies", !is_open() && changed() > kept && export::clipboard_number() != before);
    }
    if let Some(p) = open() {
        drag_on(&p, (900.0, 700.0), (900.0, 700.0), &wait);
        check("a click beside the pin ends it", !is_open() && pin::states().len() == 1);
    }
    pin::close_all();
    pin::forget();

    export::copy_text("\n  第一行 First line\n\tsecond\n");
    check("text becomes a picture", export::paste_image(k).is_some_and(|d| d.density == k && d.h > 40 * k));
    export::copy_text(" \n");
    check("only space is nothing", export::paste_image(k).is_none());
    let result = if bad.is_empty() { "all checks ok".into() } else { format!("FAILED {bad:?}") };
    let seen = [("live", seen), ("pin-toolbar", toolbar)];
    (format!("live: {result}"), seen.into_iter().filter_map(|(n, d)| Some((n, d?))).collect())
}

thread_local! {
    static CURRENT: RefCell<Option<Overlay>> = const { RefCell::new(None) };
    static COMPOSING: Cell<bool> = const { Cell::new(false) };
}

/// Borrow only for the duration of `f`; None if there is no overlay.
fn with<T>(f: impl FnOnce(&mut Overlay) -> T) -> Option<T> {
    CURRENT.with(|c| c.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Takes a screenshot and opens the selection on top of it. With `quick` the
/// button went down there, in points, while the super key was held. With `pin`
/// whatever gets selected is pinned and copied at once.
pub fn start(dim: bool, snap: bool, quick: Option<CGPoint>, pin: bool) {
    if is_open() {
        return;
    }
    if !screen::allowed() {
        return app::explain_capture();
    }
    let t = Instant::now();
    let desktop = Desktop::now();
    // Before the picture, so that both show the same moment.
    let windows = if snap || quick.is_some() { Some(screen::windows()) } else { None };
    let Some(shot) = screen::capture(&desktop) else {
        log::write("capture failed");
        app::notify(tr("截图失败", "Could not take screenshot"), tr("无法读取屏幕，请重试。", "The screen could not be read. Please try again."));
        return;
    };
    let captured = t.elapsed();
    let v = desktop.bounds();
    let cur = desktop.pixel(quick.unwrap_or_else(screen::cursor));
    let Some(mut o) = Overlay::new(shot, (v.l, v.t), dim, &desktop.areas(), cur, desktop.scale as f32) else {
        log::write("overlay: out of memory");
        app::notify(tr("截图失败", "Could not take screenshot"), tr("内存不足。", "Out of memory."));
        return;
    };
    if let Some(w) = windows {
        o.offer(w.iter().map(|w| desktop.area(w)).collect());
    }
    o.quick = quick.is_some();
    o.pin = pin;
    o.attach(&desktop);
    if o.quick {
        o.mouse_down(o.cursor);
    } else {
        let t = o.target();
        o.update(Mode::Idle, t);
    }
    let prepared = t.elapsed();
    // A quick pin leaves the keyboard where it is.
    show(o, quick.is_none());
    log::write(&format!(
        "snip {}x{} dim={dim} capture={:.1}ms prepare={:.1}ms visible={:.1}ms",
        v.w(),
        v.h(),
        captured.as_secs_f64() * 1e3,
        (prepared - captured).as_secs_f64() * 1e3,
        t.elapsed().as_secs_f64() * 1e3
    ));
    if quick.is_none() && snap {
        with(|o| o.find_edges());
    }
}

/// Puts the overlay on screen, if wanted with the keyboard.
fn show(o: Overlay, keyboard: bool) {
    let under = o.cursor;
    let key = o.view.panes.iter().position(|p| p.area.contains(under)).unwrap_or(0);
    let panels: Vec<_> = o.view.panes.iter().map(|p| p.panel.clone()).collect();
    CURRENT.set(Some(o));
    OPEN.store(true, Ordering::Relaxed);
    for p in &panels {
        p.orderFrontRegardless();
    }
    if let Some(p) = panels.get(key).filter(|_| keyboard) {
        p.makeKeyWindow();
        show_pointer();
    }
}

/// Opens the toolbar for drawing on a pin.
pub fn annotate(id: isize) {
    if is_open() {
        return;
    }
    let desktop = Desktop::now();
    let Some((shot, r)) = pin::on_screen(id, &desktop) else { return };
    let cur = desktop.pixel(screen::cursor());
    let Some(mut o) = Overlay::new(shot, (r.l, r.t), false, &desktop.areas(), cur, desktop.scale as f32) else { return };
    o.fixed = Some(id);
    o.attach(&desktop);
    let all = o.shot.bounds();
    o.update(Mode::Selected, Some(all));
    show(o, true);
}

/// Ends drawing on a pin, then does with the pin what was asked for.
fn finish_pin(id: isize, action: Action) {
    if action != Action::Cancel {
        let ok = with(|o| o.shapes.is_empty() || pin::draw_on(id, &o.shapes, o.shot.w));
        if ok != Some(true) {
            app::notify(tr("操作失败", "Something went wrong"), tr("内存不足。", "Out of memory."));
            return;
        }
    }
    close();
    pin::act(id, action);
}

/// The mouse moved to `p`, in points, during a quick pin.
pub fn quick_move(p: CGPoint) {
    let p = Desktop::now().pixel(p);
    with(|o| {
        if o.quick {
            o.mouse_move((p.0 - o.origin.0, p.1 - o.origin.1));
        }
    });
}

/// The button came up at `at`, or the quick pin was cancelled.
pub fn quick_end(at: Option<CGPoint>) {
    let at = at.map(|p| Desktop::now().pixel(p));
    match with(|o| o.quick_release(at)).flatten() {
        Some(true) => finish(Action::Pin),
        Some(false) => finish(Action::Cancel),
        None => {}
    }
}

/// Gives up, for example because the screens have changed.
pub fn cancel() {
    if is_open() {
        // Drawings on a pin are not lost.
        let fixed = with(|o| o.fixed.is_some()) == Some(true);
        finish(if fixed { Action::Pin } else { Action::Cancel });
    }
}

fn finish(action: Action) {
    let t = Instant::now();
    let mut copy = None;
    with(|o| o.commit()); // text still being typed counts too
    if let Some(Some(id)) = with(|o| o.fixed) {
        return finish_pin(id, action);
    }
    if action != Action::Cancel {
        let Some(Some(sel)) = with(|o| o.scene.sel) else { return };
        let Some(Some((img, r))) = with(|o| o.cut(&sel)) else {
            app::notify(tr("操作失败", "Something went wrong"), tr("内存不足。", "Out of memory."));
            return;
        };
        match action {
            // The pin is there before the overlay goes away: no gap, no flash.
            Action::Pin => {
                let (o, scale) = with(|o| (o.origin, o.shot.density as f64)).unwrap_or(((0, 0), 1.0));
                let id = pin::create(img, CGPoint::new((r.l + o.0) as f64 / scale, (r.t + o.1) as f64 / scale));
                copy = with(|o| o.pin).filter(|p| *p).map(|_| id);
                log::write(&format!("pin {}x{} visible={:.1}ms", r.w(), r.h(), t.elapsed().as_secs_f64() * 1e3));
            }
            Action::Copy => {
                if !export::copy_image(&img) {
                    app::notify(tr("复制失败", "Could not copy"), tr("无法写入剪贴板。", "The clipboard could not be written."));
                    return;
                }
            }
            Action::Save => export::save(&img, app::config().save_dir(), app::save_done),
            Action::Run(i) => plugin::run(i, &img),
            Action::Cancel => {}
        }
    }
    close();
    if let Some(id) = copy {
        // Copying takes a moment, so what is on screen changes first.
        CATransaction::flush();
        pin::copy(id);
    }
}

fn close() {
    let o = CURRENT.take();
    OPEN.store(false, Ordering::Relaxed);
    COMPOSING.set(false);
    if let Some(o) = o {
        o.close();
    }
    NSCursor::arrowCursor().set();
}

fn show_pointer() {
    let Some(p) = with(|o| o.pointer()) else { return };
    let diagonal = |falling: bool| {
        if !NSCursor::class_responds() {
            return NSCursor::crosshairCursor(); // before macOS 15
        }
        let from = if falling { NSCursorFrameResizePosition::TopLeft } else { NSCursorFrameResizePosition::TopRight };
        NSCursor::frameResizeCursorFromPosition_inDirections(from, NSCursorFrameResizeDirections::All)
    };
    #[allow(deprecated)] // the new ones need macOS 15
    let c = match p {
        Pointer::Arrow => NSCursor::arrowCursor(),
        Pointer::Cross => NSCursor::crosshairCursor(),
        Pointer::Hand => NSCursor::pointingHandCursor(),
        Pointer::Text => NSCursor::IBeamCursor(),
        Pointer::Move => NSCursor::openHandCursor(),
        Pointer::Horizontal => NSCursor::resizeLeftRightCursor(),
        Pointer::Vertical => NSCursor::resizeUpDownCursor(),
        Pointer::Falling => diagonal(true),
        Pointer::Rising => diagonal(false),
    };
    c.set();
}

trait Responds {
    fn class_responds() -> bool;
}

impl Responds for NSCursor {
    fn class_responds() -> bool {
        use objc2::ClassType;
        NSCursor::class().metaclass().responds_to(sel!(frameResizeCursorFromPosition:inDirections:))
    }
}

fn read_key(e: &NSEvent) -> Option<Key> {
    let code = e.keyCode();
    Some(match code {
        53 => Key::Escape,
        36 | 76 => Key::Return,
        49 => Key::Space,
        123 => Key::Left,
        124 => Key::Right,
        125 => Key::Down,
        126 => Key::Up,
        _ => {
            let typed = e.charactersIgnoringModifiers().map(|s| s.to_string()).unwrap_or_default();
            let c = typed.chars().next().filter(char::is_ascii_graphic);
            // Other scripts: go by the place on the keyboard.
            let c = c.or_else(|| hotkey::key_name(code as u32).filter(|n| n.len() == 1)?.chars().next())?;
            Key::Char(c.to_ascii_lowercase())
        }
    })
}

fn act(e: &NSEvent) {
    let Some(k) = read_key(e) else { return };
    let mods = e.modifierFlags();
    let cmd = mods.contains(NSEventModifierFlags::Command);
    let other = NSEventModifierFlags::Control | NSEventModifierFlags::Option;
    if mods.intersects(other) {
        return;
    }
    match with(|o| if o.quick { Outcome::Stay } else { o.key(k, cmd, mods.contains(NSEventModifierFlags::Shift)) }) {
        Some(Outcome::Finish(a)) => finish(a),
        Some(Outcome::CopyText(s)) => {
            export::copy_text(&s);
            finish(Action::Cancel);
        }
        _ => {}
    }
}

fn string_of(o: &AnyObject) -> String {
    if let Some(s) = o.downcast_ref::<NSString>() {
        return s.to_string();
    }
    o.downcast_ref::<NSAttributedString>().map_or(String::new(), |s| s.string().to_string())
}

define_class!(
    /// Receives mouse, keyboard and input methods for one pane. Holds the
    /// pane's corner in the picture and the pixels per point.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniparusteOverlayView"]
    #[ivars = (i32, i32, f64)]
    struct Input;

    unsafe impl NSObjectProtocol for Input {}

    impl Input {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _event: &NSEvent) {
            show_pointer();
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) {
            self.moved(e);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            self.moved(e);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            let p = self.point(e);
            if e.clickCount() == 2 && with(|o| !o.pin && o.copies_at(p)) == Some(true) {
                return finish(Action::Copy);
            }
            if let Some(Some(a)) = with(|o| if o.quick { None } else { o.mouse_down(p) }) {
                return finish(a);
            }
            self.after_input();
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) {
            let p = self.point(e);
            // Normally the event tap keeps this one; it is a way out if not.
            if let Some(Some(o)) = with(|o| o.quick.then_some(o.origin)) {
                match with(|o2| o2.quick_release(Some((p.0 + o.0, p.1 + o.1)))).flatten() {
                    Some(true) => finish(Action::Pin),
                    _ => finish(Action::Cancel),
                }
                return;
            }
            let pin = with(|o| {
                if o.pin {
                    return o.release_to_pin(p);
                }
                o.mouse_up(p);
                false
            });
            if pin == Some(true) {
                return finish(Action::Pin);
            }
            self.after_input();
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, e: &NSEvent) {
            let p = self.point(e);
            if with(|o| o.step_back(p)) != Some(true) {
                let fixed = with(|o| o.fixed.is_some()) == Some(true);
                return finish(if fixed { Action::Pin } else { Action::Cancel });
            }
            self.after_input();
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, e: &NSEvent) {
            // Gliding on after the fingers have left would overshoot.
            if !e.momentumPhase().is_empty() {
                return;
            }
            with(|o| o.scroll(crate::app::wheel(e)));
            self.after_input();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) {
            let typing = with(|o| o.is_typing()) == Some(true);
            // Held down, the key that opened the toolbar would close it again.
            if !typing && e.isARepeat() && read_key(e) == Some(Key::Space) {
                return;
            }
            let composing = with(|o| o.marked > 0) == Some(true);
            // An input method needs Esc and Enter while composing.
            if typing && (composing || read_key(e) != Some(Key::Escape)) {
                self.interpretKeyEvents(&NSArray::from_slice(&[e]));
            } else {
                act(e);
            }
            self.after_input();
        }

        /// Commands with the Command key; they would go to the menu otherwise.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, e: &NSEvent) -> bool {
            let cmd = e.modifierFlags().contains(NSEventModifierFlags::Command);
            if cmd {
                act(e);
                self.after_input();
            }
            cmd
        }
    }

    unsafe impl NSTextInputClient for Input {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, text: &AnyObject, _range: NSRange) {
            with(|o| o.type_text(&string_of(text), false));
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, text: &AnyObject, _selected: NSRange, _range: NSRange) {
            with(|o| o.type_text(&string_of(text), true));
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            with(|o| o.marked = 0);
        }

        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, command: Sel) {
            if command == sel!(insertNewline:) || command == sel!(insertLineBreak:) {
                with(|o| o.type_text("\n", false));
            } else if command == sel!(deleteBackward:) {
                with(|o| o.erase());
            } else if command == sel!(cancelOperation:) {
                with(|o| o.commit());
            }
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            with(|o| o.marked > 0) == Some(true)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            match with(|o| o.marked) {
                Some(n) if n > 0 => NSRange::new(0, n),
                _ => NSRange::new(NSNotFound as usize, 0),
            }
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            NSRange::new(with(|o| o.marked).unwrap_or(0), 0)
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn substring(&self, _range: NSRange, _actual: NSRangePointer) -> Option<Retained<NSAttributedString>> {
            None
        }

        /// Where the candidates of the input method go.
        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect(&self, _range: NSRange, _actual: NSRangePointer) -> NSRect {
            let (l, t, scale) = *self.ivars();
            let caret = with(|o| o.live.as_ref().filter(|s| s.kind == Kind::Text).map(|s| s.caret())).flatten();
            let c = caret.unwrap_or_default();
            let size = CGSize::new(c.w() as f64 / scale, c.h() as f64 / scale);
            let r = CGRect::new(CGPoint::new((c.l - l) as f64 / scale, (c.t - t) as f64 / scale), size);
            let window = self.window().map_or(CGRect::ZERO, |w| flip(w.frame()));
            flip(CGRect::new(CGPoint::new(window.origin.x + r.origin.x, window.origin.y + r.origin.y), size))
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _point: NSPoint) -> usize {
            NSNotFound as usize
        }

        /// So that the candidates appear above the overlay.
        #[unsafe(method(windowLevel))]
        fn window_level(&self) -> isize {
            NSScreenSaverWindowLevel
        }
    }
);

impl Input {
    /// The pixel of the picture under the mouse.
    fn point(&self, e: &NSEvent) -> (i32, i32) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let (l, t, scale) = *self.ivars();
        (l + (p.x * scale).floor() as i32, t + (p.y * scale).floor() as i32)
    }

    fn moved(&self, e: &NSEvent) {
        let p = self.point(e);
        with(|o| o.mouse_move(p));
        show_pointer();
    }

    /// Leaves an input method that is still composing for a text that is done.
    fn after_input(&self) {
        let typing = with(|o| o.is_typing()) == Some(true);
        if COMPOSING.replace(typing) && !typing {
            if let Some(c) = self.inputContext() {
                c.discardMarkedText();
            }
        }
        show_pointer();
    }
}
