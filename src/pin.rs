//! Pinned images. Each is a borderless window that macOS itself moves, and the
//! graphics chip scales the picture, so an idle pin costs nothing.

use crate::canvas::Dib;
use crate::closed::Closed;
use crate::fx::{self, Turn};
use crate::geom::R;
use crate::lang::tr;
use crate::layers::{add, at_once, color, place, set_image, set_picture};
use crate::panel::Panel;
use crate::screen::{cursor, flip, Desktop};
use crate::session::{self, State};
use crate::toolbar::{Action, ACCENT};
use crate::annot::{Kind, Shape};
use crate::{app, export, overlay, plugin};
use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSObjectProtocol, NSString};
use objc2_quartz_core::*;
use std::cell::RefCell;

/// Closed pins kept for restoring: at most this many, and this many pixels.
const KEEP_COUNT: usize = 10;
const KEEP_PIXELS: i64 = 48_000_000;
/// Width of the glow in points.
const GLOW: i32 = 9;
/// Color and width of the border that points out a pin.
const FLASH: (u32, f64) = (0xFF6A13, 4.0);

struct Pin {
    img: Dib,
    /// `img` with the color effects applied, when any is on.
    fx: Option<Dib>,
    /// Everything but the position, which the window knows.
    state: State,
    /// The zoom before it snaps to the original size.
    zoom: f64,
    panel: Retained<Panel>,
    picture: Retained<CALayer>,
    border: Retained<CALayer>,
    glow: Retained<Panel>,
    ring: Retained<CALayer>,
    /// `export::clipboard_number` when this picture was on the clipboard.
    clip: Option<isize>,
    /// Color changes left while the pin is pointed out.
    flash: u8,
}

impl Pin {
    fn source(&self) -> &Dib {
        self.fx.as_ref().unwrap_or(&self.img)
    }

    /// Size on the screen, in points.
    fn size(&self) -> CGSize {
        let pt = |v: i32| (v as f64 * self.state.scale / self.state.density as f64).max(1.0);
        CGSize::new(pt(self.img.w), pt(self.img.h))
    }

    fn frame(&self) -> CGRect {
        flip(self.panel.frame())
    }

    fn rebuild_fx(&mut self) {
        self.fx = None;
        if self.state.gray || self.state.invert {
            self.fx = self.img.crop(&self.img.bounds());
            if let Some(d) = &mut self.fx {
                fx::recolor(d.pixels_mut(), self.state.gray, self.state.invert);
            }
        }
        at_once(|| set_picture(&self.picture, self.source()));
    }

    fn turn(&mut self, op: Turn) -> bool {
        let (w, h) = (self.img.w, self.img.h);
        let (nw, nh) = if op.swaps_sides() { (h, w) } else { (w, h) };
        let Some(mut d) = Dib::new(nw, nh) else { return false };
        d.density = self.img.density;
        fx::turn(self.img.pixels(), w as usize, op, d.pixels_mut());
        self.img = d;
        self.state.image = session::new_id();
        self.rebuild_fx();
        true
    }

    /// Gives the window the size that belongs to the state, with its corner at
    /// `at`, and updates everything that depends on it.
    fn place(&self, at: CGPoint) {
        let size = self.size();
        let all = CGRect::new(CGPoint::ZERO, size);
        self.panel.setFrame_display(flip(CGRect::new(at, size)), false);
        at_once(|| {
            // Beyond 2x, hard pixel edges are more useful than blur.
            let screen = self.panel.backingScaleFactor();
            let enlarged = self.state.scale * screen / self.state.density as f64;
            let filter = unsafe { if enlarged >= 2.0 { kCAFilterNearest } else { kCAFilterLinear } };
            self.picture.setMagnificationFilter(filter);
            place(&self.picture, Some(all));
            self.draw_border();
        });
        self.sync_glow();
    }

    fn draw_border(&self) {
        let flash = self.flash % 2 == 1;
        let (rgb, width) = if flash { FLASH } else { (ACCENT, 1.0) };
        let all = CGRect::new(CGPoint::ZERO, self.size());
        at_once(|| {
            self.border.setBorderColor(Some(&color(rgb, 1.0)));
            self.border.setBorderWidth(width);
            place(&self.border, Some(all).filter(|_| flash || app::config().pin_border));
        });
    }

    /// Moves the pin back if it is on no screen.
    fn rescue(&self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        let area = |r: CGRect| {
            let n = |v: f64| v.round() as i32;
            R::new(n(r.origin.x), n(r.origin.y), n(r.origin.x + r.size.width), n(r.origin.y + r.size.height))
        };
        let screens = NSScreen::screens(mtm);
        let Some(main) = screens.firstObject() else { return };
        let r = area(self.frame());
        if screens.iter().all(|s| area(flip(s.frame())).intersect(&r).is_empty()) {
            let n = r.shift_into(&area(flip(main.visibleFrame())));
            self.place(CGPoint::new(n.l as f64, n.t as f64));
        }
    }

    fn sync_glow(&self) {
        let r = self.frame();
        let mtm = MainThreadMarker::new().expect("main thread");
        let covers = |s: CGRect| {
            r.origin.x <= s.origin.x
                && r.origin.y <= s.origin.y
                && r.origin.x + r.size.width >= s.origin.x + s.size.width
                && r.origin.y + r.size.height >= s.origin.y + s.size.height
        };
        // Around a full-screen pin the glow would be off-screen anyway.
        let full = NSScreen::screens(mtm).iter().any(|s| covers(flip(s.frame())));
        if !app::config().pin_shadow || full || !self.panel.isVisible() {
            if self.glow.parentWindow().is_some() {
                self.panel.removeChildWindow(&self.glow);
            }
            self.glow.orderOut(None);
            return;
        }
        let d = GLOW as f64;
        let size = CGSize::new(r.size.width + 2.0 * d, r.size.height + 2.0 * d);
        self.glow.setFrame_display(flip(CGRect::new(CGPoint::new(r.origin.x - d, r.origin.y - d), size)), false);
        at_once(|| place(&self.ring, Some(CGRect::new(CGPoint::ZERO, size))));
        self.glow.setLevel(self.panel.level());
        if self.glow.parentWindow().is_none() {
            // A child moves along with its window.
            unsafe {
                self.panel.addChildWindow_ordered(&self.glow, NSWindowOrderingMode::Below);
            }
        }
    }

    fn apply_alpha(&self) {
        let a = self.state.alpha as f64 / 255.0;
        self.panel.setAlphaValue(a);
        self.glow.setAlphaValue(a);
    }

    fn apply_level(&self) {
        // Above the menu bar, so that a pin can cover what it was taken from,
        // and below every menu.
        let level = if self.state.topmost { NSStatusWindowLevel } else { NSNormalWindowLevel };
        self.panel.setLevel(level);
        self.glow.setLevel(level);
    }

    /// What to save, with the position.
    fn saved(&self) -> State {
        let at = self.frame().origin;
        State { x: at.x, y: at.y, ..self.state.clone() }
    }
}

thread_local! {
    static PINS: RefCell<Vec<Pin>> = const { RefCell::new(Vec::new()) };
    static CLOSED: RefCell<Vec<(Closed, State, Option<isize>)>> = const { RefCell::new(Vec::new()) };
}

/// The number that names a pin's window.
type Id = isize;

/// Borrow only for the duration of `f`, which must not start a menu or dialog.
fn with<T>(id: Id, f: impl FnOnce(&mut Pin) -> T) -> Option<T> {
    PINS.with(|p| p.try_borrow_mut().ok()?.iter_mut().find(|p| p.panel.windowNumber() == id).map(f))
}

fn all() -> Vec<Id> {
    PINS.with_borrow(|p| p.iter().map(|p| p.panel.windowNumber()).collect())
}

/// The windows around pins that are not worth a screenshot of their own.
pub fn glows() -> Vec<Id> {
    PINS.with(|p| p.try_borrow().map_or(Vec::new(), |p| p.iter().map(|p| p.glow.windowNumber()).collect()))
}

/// A soft ring, transparent in the middle, whose middle can be stretched.
fn draw_glow() -> Option<Dib> {
    let d = GLOW * 2; // drawn for Retina screens
    let n = 2 * d + 1;
    let mut img = Dib::new(n, n)?;
    for (i, p) in img.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i as i32 % n, i as i32 / n);
        let off = |v: i32| (d - v).max(v - d).max(0) as f32;
        let k = (1.0 - off(x).hypot(off(y)) / d as f32).max(0.0);
        let a = if (x, y) == (d, d) { 0 } else { (k * k * 170.0) as u32 };
        let ch = |s: u32| ((ACCENT >> s & 0xFF) * a / 255) << s;
        *p = a << 24 | ch(16) | ch(8) | ch(0);
    }
    Some(img)
}

fn show(img: Dib, state: State) -> Id {
    let mtm = MainThreadMarker::new().expect("main thread");
    let at = CGPoint::new(state.x, state.y);
    let start = CGRect::new(at, CGSize::new(1.0, 1.0));
    let (panel, glow) = (Panel::new(start, NSNormalWindowLevel), Panel::new(start, NSNormalWindowLevel));
    let title = NSString::from_str(tr("Sniparuste 贴图", "Sniparuste pin"));
    panel.setTitle(&title);
    let view = View::alloc(mtm).set_ivars(panel.windowNumber());
    let view: Retained<View> = unsafe { msg_send![super(view), initWithFrame: CGRect::new(CGPoint::ZERO, start.size)] };
    let host = |v: &NSView| {
        let root = CALayer::new();
        root.setGeometryFlipped(true);
        v.setLayer(Some(&root));
        v.setWantsLayer(true);
        root
    };
    let root = host(&view);
    panel.setContentView(Some(&view));
    panel.makeFirstResponder(Some(&view));
    let picture = add(&root);
    // Smooth when made smaller, however much.
    picture.setMinificationFilter(unsafe { kCAFilterTrilinear });
    let border = add(&root);

    let back = NSView::initWithFrame(NSView::alloc(mtm), CGRect::new(CGPoint::ZERO, start.size));
    let root = host(&back);
    glow.setContentView(Some(&back));
    glow.setIgnoresMouseEvents(true);
    let ring = add(&root);
    if let Some(d) = draw_glow() {
        set_image(&ring, d.image_with_alpha());
        ring.setContentsScale(2.0);
        let (n, d) = ((4 * GLOW + 1) as f64, (2 * GLOW) as f64);
        ring.setContentsCenter(CGRect::new(CGPoint::new(d / n, d / n), CGSize::new(1.0 / n, 1.0 / n)));
    }
    let mut pin = Pin { img, fx: None, zoom: state.scale, state, panel, picture, border, glow, ring, clip: None, flash: 0 };
    let id = pin.panel.windowNumber();
    pin.rebuild_fx();
    pin.apply_level();
    pin.apply_alpha();
    pin.place(at);
    pin.panel.orderFrontRegardless();
    pin.sync_glow();
    PINS.with_borrow_mut(|p| p.push(pin));
    session::changed();
    id
}

/// Shows `img` with its top left corner at `at`, in points.
pub fn create(img: Dib, at: CGPoint) -> Id {
    let density = img.density;
    show(img, State {
        image: session::new_id(),
        x: at.x,
        y: at.y,
        scale: 1.0,
        density,
        alpha: 255,
        topmost: true,
        gray: false,
        invert: false,
    })
}

/// The pin hotkey: pins what is on the clipboard, which `read` gets. If that
/// has been pinned before, brings back closed pins, the last one first, and
/// once there are none points out the pin. False if there is nothing to show.
pub fn paste(number: isize, at: CGPoint, read: impl FnOnce() -> Option<Dib>) -> bool {
    let known = find(|p| p.clip == Some(number)).is_some() || CLOSED.with_borrow(|c| c.iter().any(|c| c.2 == Some(number)));
    if let Some(img) = if known { None } else { read() } {
        let twin = find_picture(&img);
        let id = twin.unwrap_or_else(|| {
            let pt = |v: i32| v as f64 / img.density as f64;
            let at = fit(at, CGSize::new(pt(img.w), pt(img.h)));
            create(img, at)
        });
        with(id, |p| p.clip = Some(number));
        if twin.is_none() {
            return true;
        }
    }
    restore_other() || point_out_number(number)
}

/// Moves what would reach beyond the screen `at` is on back onto it. Of what is
/// too large the top left corner stays visible.
fn fit(at: CGPoint, size: CGSize) -> CGPoint {
    let mtm = MainThreadMarker::new().expect("main thread");
    let has = |r: &CGRect| {
        (r.origin.x..r.origin.x + r.size.width).contains(&at.x) && (r.origin.y..r.origin.y + r.size.height).contains(&at.y)
    };
    let screens = NSScreen::screens(mtm);
    let Some(s) = screens.iter().find(|s| has(&flip(s.frame()))).or_else(|| screens.firstObject()) else { return at };
    let v = flip(s.visibleFrame());
    let axis = |at: f64, size: f64, from: f64, room: f64| at.min(from + room - size).max(from);
    CGPoint::new(axis(at.x, size.width, v.origin.x, v.size.width), axis(at.y, size.height, v.origin.y, v.size.height))
}

/// A pin with this very picture.
fn find_picture(img: &Dib) -> Option<Id> {
    let same = |d: &Dib| {
        // The highest byte has no meaning.
        (d.w, d.h) == (img.w, img.h) && d.pixels().iter().zip(img.pixels()).all(|(a, b)| (a ^ b) & 0xFF_FFFF == 0)
    };
    find(|p| same(&p.img) || p.fx.as_ref().is_some_and(same))
}

/// A pin as it is on screen, opaque and in pixels, and where.
pub fn on_screen(id: Id, desktop: &Desktop) -> Option<(Dib, R)> {
    with(id, |p| {
        let r = desktop.area(&p.frame());
        let (w, h) = (r.w().max(1), r.h().max(1));
        Some((p.source().scaled(w, h, w >= 2 * p.img.w)?, r))
    })?
}

/// Draws into the picture of a pin what was drawn while it was `shown` pixels
/// wide. False if there is not enough memory.
pub fn draw_on(id: Id, shapes: &[Shape], shown: i32) -> bool {
    let done = with(id, |p| {
        // Else the effects would change the colors of the drawing too.
        let Some(mut d) = p.source().copy() else { return false };
        let (all, k) = (d.bounds(), d.w as f32 / shown as f32);
        for s in shapes {
            s.scaled(k).draw(&mut d, p.source(), &all);
        }
        p.img = d;
        (p.state.gray, p.state.invert) = (false, false);
        p.state.image = session::new_id();
        p.rebuild_fx();
        true
    });
    session::changed();
    done != Some(false)
}

/// What a button of the toolbar means for a pin.
pub fn act(id: Id, action: Action) {
    with(id, |p| p.panel.makeKeyWindow());
    match action {
        Action::Copy => command(id, COPY),
        Action::Save => command(id, SAVE),
        Action::Run(i) => command(id, PLUGIN + i as isize),
        Action::Pin | Action::Cancel => {}
    }
}

/// The pin made last; for `--selftest`.
pub fn newest() -> Id {
    all().last().copied().unwrap_or(0)
}

/// Shows which pin has the content of the clipboard, if that is known without
/// looking at it. This also finds pins that were turned since.
pub fn point_out_number(number: isize) -> bool {
    find(|p| p.clip == Some(number)).map(point_out).is_some()
}

fn find(f: impl Fn(&Pin) -> bool) -> Option<Id> {
    PINS.with_borrow(|p| p.iter().find(|p| f(p)).map(|p| p.panel.windowNumber()))
}

/// Brings a pin to the front, also a hidden one, and lets its border blink.
fn point_out(id: Id) {
    let blinking = with(id, |p| {
        p.rescue();
        p.panel.orderFrontRegardless();
        p.sync_glow();
        std::mem::replace(&mut p.flash, 6) > 0
    });
    if blinking == Some(false) {
        blink(id);
    }
}

fn blink(id: Id) {
    let left = with(id, |p| {
        p.flash = p.flash.saturating_sub(1);
        p.draw_border();
        p.flash
    });
    if left.is_some_and(|n| n > 0) {
        app::after(0.13, move || blink(id));
    }
}

/// Shows a pin saved in an earlier run.
pub fn revive(img: Dib, mut s: State) -> Id {
    s.scale = if s.scale.is_finite() { s.scale.clamp(0.001, 8.0) } else { 1.0 };
    s.density = s.density.clamp(1, 2);
    s.alpha = s.alpha.max(40);
    if !s.x.is_finite() || !s.y.is_finite() {
        (s.x, s.y) = (0.0, 0.0);
    }
    let id = show(img, s);
    rescue_all();
    id
}

fn remove(id: Id) -> Option<Pin> {
    let pin = PINS.with_borrow_mut(|p| {
        let i = p.iter().position(|p| p.panel.windowNumber() == id)?;
        Some(p.remove(i))
    })?;
    if pin.glow.parentWindow().is_some() {
        pin.panel.removeChildWindow(&pin.glow);
    }
    pin.glow.orderOut(None);
    pin.panel.orderOut(None);
    session::changed();
    Some(pin)
}

/// Closes a pin but remembers it for `restore`.
fn close(id: Id) {
    let Some(pin) = remove(id) else { return };
    let state = pin.saved();
    CLOSED.with_borrow_mut(|c| {
        c.push((Closed::new(pin.img), state, pin.clip));
        while c.len() > 1 && (c.len() > KEEP_COUNT || c.iter().map(|p| p.0.pixels).sum::<i64>() > KEEP_PIXELS) {
            c.remove(0);
        }
    });
}

/// Bytes used by the closed pins once all are packed; for `--selftest`.
pub fn packed() -> Option<usize> {
    CLOSED.with_borrow(|c| c.iter().map(|c| c.0.packed()).sum())
}

/// Drops the closed pins; for `--selftest`.
pub fn forget() {
    CLOSED.take();
}

pub fn close_all() {
    all().into_iter().for_each(close);
}

/// Brings back the most recently closed pin.
pub fn restore() -> bool {
    let Some((c, state, clip)) = CLOSED.with_borrow_mut(|c| c.pop()) else { return false };
    let Some(img) = c.take() else { return false };
    let id = revive(img, state);
    with(id, |p| p.clip = clip);
    true
}

/// The same, but passes over pictures that are on screen already.
fn restore_other() -> bool {
    while let Some((c, state, clip)) = CLOSED.with_borrow_mut(|c| c.pop()) {
        let Some(img) = c.take() else { continue };
        let twin = find_picture(&img);
        let id = twin.unwrap_or_else(|| revive(img, state));
        with(id, |p| p.clip = clip.or(p.clip));
        if twin.is_none() {
            return true;
        }
    }
    false
}

pub fn toggle_all() {
    PINS.with_borrow(|pins| {
        let show = pins.iter().all(|p| !p.panel.isVisible());
        for p in pins {
            if show {
                p.panel.orderFrontRegardless();
            } else {
                p.panel.orderOut(None);
            }
            p.sync_glow();
        }
    });
}

/// What to save, bottom pin first.
pub fn states() -> Vec<State> {
    let mtm = MainThreadMarker::new().expect("main thread");
    let front = NSWindow::windowNumbersWithOptions(NSWindowNumberListOptions::empty(), mtm);
    let order: Vec<Id> = front.map_or(Vec::new(), |f| f.iter().map(|n| n.integerValue()).collect());
    PINS.with_borrow(|pins| {
        let mut v: Vec<&Pin> = pins.iter().collect();
        // Hidden pins are not in the list and count as the lowest.
        v.sort_by_key(|p| std::cmp::Reverse(order.iter().position(|n| *n == p.panel.windowNumber()).unwrap_or(usize::MAX)));
        v.into_iter().map(Pin::saved).collect()
    })
}

/// Calls `f` with the unmodified image of the given number.
pub fn with_image(id: u64, f: impl FnOnce(&Dib)) {
    PINS.with_borrow(|p| {
        if let Some(p) = p.iter().find(|p| p.state.image == id) {
            f(&p.img);
        }
    });
}

/// Applies changed border and glow settings to the pins on screen.
pub fn apply_config() {
    PINS.with_borrow(|p| p.iter().for_each(|p| p.place(p.frame().origin)));
}

/// Screens come and go; keep pins reachable.
pub fn rescue_all() {
    PINS.with_borrow(|p| p.iter().for_each(Pin::rescue));
}

/// Zooms by `factor`, or to the original size, keeping the point under the
/// mouse where it is.
fn zoom(id: Id, factor: Option<f64>) {
    let mouse = cursor();
    with(id, |p| {
        let (w, h) = (p.img.w as f64, p.img.h as f64);
        // Keep at least a grabbable size, and avoid absurdly large windows.
        let lo = (24.0 / w.min(h)).min(1.0);
        let hi = (16000.0 / w.max(h)).clamp(1.0, 8.0);
        p.zoom = factor.map_or(1.0, |f| p.zoom * f).clamp(lo, hi);
        p.state.scale = if (p.zoom - 1.0).abs() < 0.03 { 1.0 } else { p.zoom };
        let (old, new) = (p.frame(), p.size());
        let part = |at: f64, from: f64, size: f64| ((at - from) / size.max(1.0)).clamp(0.0, 1.0);
        let x = mouse.x - part(mouse.x, old.origin.x, old.size.width) * new.width;
        let y = mouse.y - part(mouse.y, old.origin.y, old.size.height) * new.height;
        // Whole pixels, or the picture would blur.
        let s = p.panel.backingScaleFactor();
        p.place(CGPoint::new((x * s).round() / s, (y * s).round() / s));
    });
    session::changed();
}

fn fade(id: Id, delta: i32) {
    with(id, |p| {
        p.state.alpha = (p.state.alpha as i32 + delta).clamp(40, 255) as u8;
        p.apply_alpha();
    });
    session::changed();
}

const COPY: isize = 1;
const SAVE: isize = 2;
const SAVE_AS: isize = 3;
const TOPMOST: isize = 4;
const CLOSE: isize = 5;
const ANNOTATE: isize = 6;
const LEFT: isize = 10;
const RIGHT: isize = 11;
const FLIP_H: isize = 12;
const FLIP_V: isize = 13;
const GRAY: isize = 14;
const INVERT: isize = 15;
/// Plugins follow from here.
const PLUGIN: isize = 100;

/// Puts the picture on the clipboard.
pub fn copy(id: Id) {
    command(id, COPY);
}

fn command(id: Id, what: isize) {
    match what {
        COPY => {
            let copied = with(id, |p| {
                let ok = export::copy_image(p.source());
                if ok {
                    p.clip = Some(export::clipboard_number());
                }
                ok
            });
            if copied == Some(false) {
                app::notify(tr("复制失败", "Could not copy"), tr("无法写入剪贴板。", "The clipboard could not be written."));
            }
        }
        SAVE => {
            with(id, |p| export::save(p.source(), app::config().save_dir(), app::save_done));
        }
        SAVE_AS => {
            // The dialog runs its own loop, so hold no borrow meanwhile.
            if let Some(path) = app::ask_where_to_save() {
                with(id, |p| export::save_as(p.source(), path, app::save_done));
            }
        }
        TOPMOST => {
            with(id, |p| {
                p.state.topmost = !p.state.topmost;
                p.apply_level();
                p.panel.orderFrontRegardless();
            });
        }
        CLOSE => close(id),
        ANNOTATE => overlay::annotate(id),
        PLUGIN.. => {
            with(id, |p| plugin::run((what - PLUGIN) as usize, p.source()));
        }
        LEFT | RIGHT | FLIP_H | FLIP_V => {
            let op = match what {
                LEFT => Turn::Left,
                RIGHT => Turn::Right,
                FLIP_H => Turn::FlipH,
                _ => Turn::FlipV,
            };
            with(id, |p| {
                let old = p.frame();
                if p.turn(op) {
                    let new = p.size();
                    let mid = |at: f64, old: f64, new: f64| (at + (old - new) / 2.0).round();
                    p.place(CGPoint::new(
                        mid(old.origin.x, old.size.width, new.width),
                        mid(old.origin.y, old.size.height, new.height),
                    ));
                }
            });
        }
        GRAY | INVERT => {
            with(id, |p| {
                if what == GRAY {
                    p.state.gray = !p.state.gray;
                } else {
                    p.state.invert = !p.state.invert;
                }
                p.rebuild_fx();
            });
        }
        _ => {}
    }
    session::changed();
}

/// Kept short on purpose; zoom, opacity and the rest live on mouse and keys.
fn build_menu(id: Id, target: &View) -> Option<Retained<NSMenu>> {
    let (gray, invert, topmost) = with(id, |p| (p.state.gray, p.state.invert, p.state.topmost))?;
    let item = |m: &NSMenu, what: isize, title: &str, key: &str, on: bool| {
        let i = app::menu_item(m, title, sel!(pick:), key, NSEventModifierFlags::Command);
        i.setTag(what);
        i.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        unsafe {
            i.setTarget(Some(target));
        }
        i
    };
    let e = app::menu();
    item(&e, ANNOTATE, tr("标注", "Annotate"), " ", false).setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
    item(&e, LEFT, tr("向左旋转", "Rotate left"), "", false);
    item(&e, RIGHT, tr("向右旋转", "Rotate right"), "", false);
    item(&e, FLIP_H, tr("水平翻转", "Flip horizontally"), "", false);
    item(&e, FLIP_V, tr("垂直翻转", "Flip vertically"), "", false);
    item(&e, GRAY, tr("灰度", "Grayscale"), "", gray);
    item(&e, INVERT, tr("反色", "Invert colors"), "", invert);
    let m = app::menu();
    item(&m, COPY, tr("复制", "Copy"), "c", false);
    item(&m, SAVE, tr("保存", "Save"), "s", false);
    item(&m, SAVE_AS, tr("另存为...", "Save as..."), "S", false);
    for (i, p) in plugin::active().iter().enumerate() {
        item(&m, PLUGIN + i as isize, p.label(), "", false);
    }
    app::menu_line(&m);
    item(&m, TOPMOST, tr("保持最上", "Always on top"), "", topmost);
    item(&m, 0, tr("图像处理", "Edit image"), "", false).setSubmenu(Some(&e));
    app::menu_line(&m);
    item(&m, CLOSE, tr("关闭", "Close"), "\u{1b}", false).setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
    Some(m)
}

fn read_command(e: &NSEvent) -> Option<isize> {
    let mods = e.modifierFlags();
    if !mods.contains(NSEventModifierFlags::Command) || mods.contains(NSEventModifierFlags::Control) {
        return None;
    }
    let typed = e.charactersIgnoringModifiers()?.to_string().to_lowercase();
    match typed.as_str() {
        "c" => Some(COPY),
        "s" if mods.contains(NSEventModifierFlags::Shift) => Some(SAVE_AS),
        "s" => Some(SAVE),
        "w" => Some(CLOSE),
        _ => None,
    }
}

define_class!(
    /// Receives the input of one pin; holds the number of its window.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniparustePinView"]
    #[ivars = Id]
    struct View;

    unsafe impl NSObjectProtocol for View {}

    impl View {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            if e.clickCount() == 2 {
                return command(*self.ivars(), CLOSE);
            }
            if let Some(w) = self.window() {
                w.makeKeyWindow();
                w.performWindowDragWithEvent(e);
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, e: &NSEvent) {
            if let Some(m) = build_menu(*self.ivars(), self) {
                NSMenu::popUpContextMenu_withEvent_forView(&m, e, self);
            }
        }

        #[unsafe(method(pick:))]
        fn pick(&self, item: &NSMenuItem) {
            command(*self.ivars(), item.tag());
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, e: &NSEvent) {
            if !e.momentumPhase().is_empty() {
                return;
            }
            let d = app::wheel(e);
            let fades = NSEventModifierFlags::Control | NSEventModifierFlags::Command;
            if d == 0 {
            } else if e.modifierFlags().intersects(fades) {
                // One notch is 20 of 255.
                fade(*self.ivars(), if d.abs() < 6 { d.signum() } else { d / 6 });
            } else {
                zoom(*self.ivars(), Some(1.1f64.powf(d as f64 / 120.0)));
            }
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, e: &NSEvent) {
            zoom(*self.ivars(), Some(1.0 + e.magnification()));
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) {
            let shift = e.modifierFlags().contains(NSEventModifierFlags::Shift);
            match e.keyCode() {
                // Shift+Esc closes for good, without keeping it for restoring.
                53 if shift => {
                    remove(*self.ivars());
                }
                53 => command(*self.ivars(), CLOSE),
                49 if !e.isARepeat() => command(*self.ivars(), ANNOTATE),
                18 | 83 => zoom(*self.ivars(), None), // 1
                _ => {}
            }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, e: &NSEvent) -> bool {
            let what = read_command(e);
            if let Some(w) = what {
                command(*self.ivars(), w);
            }
            what.is_some()
        }
    }
);

/// Drives the menu commands on real windows; used by `--selftest`.
pub fn exercise(img: Dib, at: CGPoint) -> String {
    let (w, h) = (img.w as f64 / img.density as f64, img.h as f64 / img.density as f64);
    let mut bad: Vec<String> = Vec::new();
    let mut check = |name: &str, ok: bool| {
        if !ok {
            bad.push(name.into());
        }
    };
    let density = img.density;
    let id = create(img, at);
    let size = |id| with(id, |p| (p.frame().size.width, p.frame().size.height)).unwrap_or_default();
    let pixels = |id| with(id, |p| p.source().pixels().to_vec()).unwrap_or_default();
    let first = pixels(id);
    check("size and place", size(id) == (w, h) && with(id, |p| p.frame().origin) == Some(at));
    command(id, RIGHT);
    check("rotate swaps size", size(id) == (h, w));
    command(id, LEFT);
    check("rotate back", size(id) == (w, h) && pixels(id) == first);
    command(id, INVERT);
    check("invert changes", pixels(id) != first);
    command(id, INVERT);
    check("invert is a toggle", pixels(id) == first);
    command(id, GRAY);
    zoom(id, Some(0.5));
    check("zoom 50%", size(id) == (w / 2.0, h / 2.0));
    for _ in 0..40 {
        zoom(id, Some(1.02)); // small steps must get past the original size
    }
    check("small steps", size(id).0 > w);
    zoom(id, None);
    check("original size", size(id) == (w, h));
    zoom(id, Some(0.5));
    let level = |id| with(id, |p| p.panel.level()).unwrap_or(-1);
    command(id, TOPMOST);
    check("topmost off", level(id) == NSNormalWindowLevel);
    command(id, TOPMOST);
    check("topmost on", level(id) == NSStatusWindowLevel);
    let glow = |id| with(id, |p| p.glow.isVisible());
    check("glow shown", glow(id) == Some(app::config().pin_shadow));
    toggle_all();
    check("hidden", with(id, |p| p.panel.isVisible() || p.glow.isVisible()) == Some(false));
    toggle_all();
    check("shown again", with(id, |p| p.panel.isVisible() && p.glow.isVisible()) == Some(true));
    // The same picture again, copied anew each time.
    zoom(id, None);
    let again = |change: u32, number: isize| {
        let mut d = Dib::new(w as i32 * density, h as i32 * density).expect("picture");
        d.density = density;
        d.pixels_mut().copy_from_slice(&first);
        d.pixels_mut()[0] ^= change;
        paste(number, at, || Some(d));
        all().len()
    };
    let count = all().len();
    toggle_all();
    with(id, |p| p.place(CGPoint::new(-9000.0, -9000.0)));
    check("same picture is not pinned twice", again(0xFF00_0000, -5) == count);
    check("pointed out", with(id, |p| p.panel.isVisible() && p.frame().origin.x >= 0.0 && p.flash == 5) == Some(true));
    check("known by its number", point_out_number(-5) && !point_out_number(-6));
    command(id, RIGHT);
    check("also when turned", point_out_number(-5));
    check("other picture is pinned", again(1, -7) == count + 1);
    remove(*all().last().expect("a pin"));
    command(id, LEFT);
    command(id, COPY);
    check("known after copying it", point_out_number(export::clipboard_number()));
    zoom(id, Some(0.5));
    let saved = states().pop();
    command(id, CLOSE);
    check("closed ones do not count", !point_out_number(-5));
    check("closed", with(id, |_| ()).is_none());
    check("restore", restore());
    let id = *all().last().expect("a pin");
    check("restored state", states().pop() == saved && size(id) == (w / 2.0, h / 2.0));
    // Pasting again and again brings back what was closed, one after the other.
    remove(id);
    check("remove is final", !restore());
    let make = |c: u32| {
        let mut d = Dib::new(60, 40).expect("picture");
        d.pixels_mut().fill(c);
        d
    };
    for i in 1..=3 {
        paste(-10 - i, CGPoint::new(100.0 * i as f64, 300.0), || Some(make(i as u32)));
    }
    let place = |id| with(id, |p| (p.frame().origin.x, p.img.pixels()[0] & 0xFF_FFFF));
    let ids = all();
    ids.iter().for_each(|id| close(*id));
    let press = || paste(-13, at, || None);
    check("pasting restores the last one", press() && all().len() == 1 && place(newest()) == Some((300.0, 3)));
    create(make(2), at); // so this one is passed over
    check("then the one before that is new", press() && all().len() == 3 && place(newest()) == Some((100.0, 1)));
    check("then points out", press() && all().len() == 3 && with(all()[0], |p| p.flash) == Some(5));
    check("new content is pinned", paste(-14, CGPoint::new(1e6, 1e6), || Some(make(9))) && all().len() == 4);
    let f = with(newest(), |p| p.frame()).unwrap_or_default();
    let s = flip(NSScreen::mainScreen(MainThreadMarker::new().expect("main thread")).expect("screen").frame());
    check("and fits the screen", f.origin.x + f.size.width <= s.size.width && f.origin.y + f.size.height <= s.size.height);
    // Drawing on a pin with an effect, shown at a third of its size.
    let id = create(make(0x204060), at);
    command(id, INVERT);
    let line = Shape { kind: Kind::Rect, color: 0xFF0000, size: 2.0, pts: vec![(3, 3), (15, 9)], text: String::new(), extent: (0, 0), zoom: 1.0, trail: Default::default() };
    check("drawing works", draw_on(id, &[line], 20));
    let now = with(id, |p| (p.img.get(0, 0).map(|c| c & 0xFF_FFFF), p.img.get(28, 10).map(|c| c & 0xFF_FFFF), p.state.invert, p.fx.is_none()));
    check("drawing keeps its color", now == Some((Some(0xDFBF9F), Some(0xFF0000), false, true)));
    all().into_iter().for_each(|id| {
        remove(id);
    });
    if bad.is_empty() {
        "pins: all checks ok".into()
    } else {
        format!("pins: FAILED {bad:?}")
    }
}
