//! The full-screen selection window.
//!
//! This file decides what happens and what is to be seen; it knows no windows.
//! `window` receives the input and brings the `Scene` to the screen.

use crate::canvas::*;
use crate::annot::{Kind, Shape, Trail, MIN_BLOCK};
use crate::geom::*;
use crate::lang::tr;
use crate::toolbar::{self, Action, Btn, Layout, State, Style, Tool, ACCENT, INK, PANEL, TOOLS};
use crate::snap::{self, Edges};
use crate::{log, plugin, screen};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

mod window;
pub use window::*;

const COLS: i32 = 17;
const ROWS: i32 = 11;

/// Whether the overlay is on screen, readable from any thread.
pub static OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Idle,
    /// Button is down, but the mouse has not moved far enough to be a drag.
    Pressed((i32, i32)),
    Dragging((i32, i32)),
    Selected,
    Moving((i32, i32), R),
    Resizing(u8, R),
    Drawing,
}

/// What the pointer looks like. `Falling` and `Rising` are the diagonals.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pointer {
    Arrow,
    Cross,
    Hand,
    Text,
    Move,
    Horizontal,
    Vertical,
    Falling,
    Rising,
}

/// A key that means something here; letters are in lower case.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Key {
    Escape,
    Return,
    Left,
    Right,
    Up,
    Down,
    Space,
    Char(char),
}

/// What a key press asks for.
enum Outcome {
    Stay,
    Finish(Action),
    /// Put this on the clipboard and close.
    CopyText(String),
}

/// What is on screen, used to work out what must be repainted.
#[derive(Clone, Copy, Default)]
struct Scene {
    sel: Option<R>,
    handles: bool,
    mag: Option<R>,
    bar: Option<R>,
    label: Option<R>,
    tip: Option<R>,
}

/// The part of the screenshot around the selection, with the annotations.
struct Work {
    d: Dib,
    /// Its corner in the screenshot.
    at: (i32, i32),
}

impl Work {
    fn area(&self) -> R {
        self.d.bounds().offset(self.at.0, self.at.1)
    }

    /// A copy of `r`, which counts from the corner of the screenshot.
    fn crop(&self, r: &R) -> Option<Dib> {
        self.d.crop(&r.offset(-self.at.0, -self.at.1))
    }
}

/// Room around the selection, so that adjusting it does not need a new `Work`
/// each time, and the steps in which that grows.
const ROOM: i32 = 64;

pub struct Overlay {
    view: View,
    origin: (i32, i32),
    shot: Dib,
    dim: bool,
    monitors: Vec<R>,
    /// How many pixels of `shot` make up one real pixel of each monitor. More
    /// than 1 for a coarse screen beside a Retina screen, which is enlarged to
    /// match. Missing entries count as 1.
    coarse: Vec<i32>,
    scale: f32,
    font: Font,
    mode: Mode,
    cursor: (i32, i32),
    scene: Scene,
    mag: Dib,
    bar: Dib,
    layout: Layout,
    hover: Option<Btn>,
    tip: Dib,
    tool: Option<Tool>,
    style: Style,
    /// Made when first needed; none if there is nothing to show or no memory.
    work: Option<Work>,
    shapes: Vec<Shape>,
    undone: Vec<Shape>,
    live: Option<Shape>,
    /// Shown beside the cursor until the mouse moves on.
    note: Option<String>,
    /// Wheel travel not yet turned into a step.
    wheel: i32,
    /// Characters at the end of the text that an input method may still change.
    marked: usize,
    label: Dib,
    /// Offer windows and boxes under the cursor.
    snap: bool,
    /// Windows from front to back.
    windows: Vec<R>,
    edges: Option<Edges>,
    finding: Option<Receiver<Edges>>,
    /// Chosen with the wheel; kept until the cursor leaves it.
    locked: Option<R>,
    /// Started by the super key: letting go pins at once.
    quick: bool,
    /// Pins as soon as something is selected, and copies it.
    pin: bool,
    /// The pin being annotated. Then `shot` is that pin as it is on screen, all
    /// of it selected for good, and `Action::Pin` keeps what was drawn.
    fixed: Option<isize>,
    /// Width of a round handle.
    knob: i32,
}

thread_local! {
    /// Color and size carry over to the next screenshot.
    static STYLE: Cell<Style> = const { Cell::new(Style { color: toolbar::COLORS[0], size: toolbar::PRESETS[1], ellipse: false, hide: Kind::Smear }) };
}

impl Overlay {
    pub fn new(shot: Dib, origin: (i32, i32), dim: bool, mons: &[R], cur: (i32, i32), scale: f32) -> Option<Overlay> {
        let px = |v: f32| (v * scale).round() as i32;
        let cell = px(8.0);
        let layout = toolbar::layout(None, scale, plugin::active().len());
        let style = STYLE.get();
        let state = State { tool: None, style, can_undo: false, can_redo: false };
        Some(Overlay {
            view: View::default(),
            origin,
            dim,
            monitors: mons.iter().map(|m| m.offset(-origin.0, -origin.1)).collect(),
            coarse: Vec::new(),
            scale,
            font: Font::new(px(13.0)),
            mode: Mode::Idle,
            cursor: (cur.0 - origin.0, cur.1 - origin.1),
            scene: Scene::default(),
            mag: Dib::new(COLS * cell + 2, ROWS * cell + 2 + px(44.0))?,
            bar: toolbar::draw(&layout, &state, scale)?,
            layout,
            hover: None,
            tip: Dib::new(px(116.0), px(26.0))?,
            tool: None,
            style,
            work: None,
            shapes: Vec::new(),
            undone: Vec::new(),
            live: None,
            note: None,
            wheel: 0,
            marked: 0,
            label: Dib::new(px(110.0), px(24.0))?,
            snap: false,
            windows: Vec::new(),
            edges: None,
            finding: None,
            locked: None,
            quick: false,
            pin: false,
            fixed: None,
            knob: 2 * px(5.0),
            shot,
        })
    }

    fn px(&self, v: f32) -> i32 {
        ((v * self.scale).round() as i32).max(1)
    }

    fn monitor(&self, p: (i32, i32)) -> R {
        self.monitors.iter().copied().find(|m| m.contains(p)).unwrap_or(self.shot.bounds())
    }

    /// Pixels of `shot` per real pixel at `p`.
    fn step(&self, p: (i32, i32)) -> i32 {
        let i = self.monitors.iter().position(|m| m.contains(p));
        i.and_then(|i| self.coarse.get(i)).copied().unwrap_or(1)
    }

    /// What a click at `p` could take, from the smallest box to the monitor.
    fn targets(&self, p: (i32, i32)) -> Vec<R> {
        let mon = self.monitor(p);
        let window = self.windows.iter().copied().find(|w| w.contains(p));
        let outer = window.unwrap_or(mon);
        let mut v = self.edges.as_ref().map_or(Vec::new(), |e| e.boxes(p, &outer));
        v.push(outer);
        if outer != mon {
            v.push(mon);
        }
        v
    }

    /// The area to highlight before anything is selected.
    fn target(&mut self) -> Option<R> {
        if !self.snap {
            return None;
        }
        self.locked = self.locked.filter(|r| r.contains(self.cursor));
        self.locked.or_else(|| self.targets(self.cursor).first().copied())
    }

    /// The wheel switches to the next larger or smaller area.
    fn step_target(&mut self, delta: i32) {
        self.wheel += delta;
        let steps = self.wheel / 120;
        self.wheel %= 120;
        if steps == 0 || !self.snap {
            return;
        }
        let v = self.targets(self.cursor);
        let now = self.scene.sel.and_then(|s| v.iter().position(|r| *r == s)).unwrap_or(0) as i32;
        let i = (now + steps).clamp(0, v.len() as i32 - 1) as usize;
        self.locked = (i > 0).then(|| v[i]);
        self.update(Mode::Idle, Some(v[i]));
    }

    /// `windows` in screen coordinates, front to back.
    pub fn offer(&mut self, windows: Vec<R>) {
        let all = self.shot.bounds();
        let local = windows.iter().map(|w| w.offset(-self.origin.0, -self.origin.1).intersect(&all));
        self.windows = local.filter(|w| !w.is_empty()).collect();
        self.snap = true;
    }

    /// Looks for boxes on another thread, which takes a few dozen milliseconds.
    fn find_edges(&mut self) {
        let gray = snap::brightness(self.shot.pixels());
        let (w, h, scale) = (self.shot.w as usize, self.shot.h as usize, self.scale);
        let (tx, rx) = channel();
        self.finding = Some(rx);
        let wake = self.view.edges_waker();
        std::thread::spawn(move || {
            let t = Instant::now();
            let e = Edges::find(&gray, w, h, scale);
            log::write(&format!("{} edges found in {:.1}ms", e.len(), t.elapsed().as_secs_f64() * 1e3));
            if tx.send(e).is_ok() {
                wake();
            }
        });
    }

    fn take_edges(&mut self) {
        if let Some(e) = self.finding.take().and_then(|r| r.try_recv().ok()) {
            self.edges = Some(e);
            if self.mode == Mode::Idle {
                let t = self.target();
                self.update(Mode::Idle, t);
            }
        }
    }

    unsafe fn draw_label(&self, sel: &R) {
        let n = self.step((sel.l, sel.t));
        fill(self.label.dc, &self.label.bounds(), PANEL);
        text(self.label.dc, &self.font, &self.label.bounds(), &format!("{} × {}", sel.w() / n, sel.h() / n), INK);
    }

    unsafe fn draw_magnifier(&mut self) {
        let (cx, cy) = self.cursor;
        let n = self.step(self.cursor);
        let cell = (self.mag.w - 2) / COLS;
        let (mw, stride) = (COLS * cell, self.mag.w as usize);
        fill(self.mag.dc, &self.mag.bounds(), PANEL);
        for row in 0..ROWS {
            for col in 0..COLS {
                let c = self.shot.get(cx + (col - COLS / 2) * n, cy + (row - ROWS / 2) * n).unwrap_or(0);
                let (x, y) = ((1 + col * cell) as usize, (1 + row * cell) as usize);
                let px = self.mag.pixels_mut();
                for line in y..y + cell as usize {
                    px[line * stride + x..][..cell as usize].fill(c);
                }
            }
        }
        let dc = self.mag.dc;
        let c = R::new(1 + COLS / 2 * cell, 1 + ROWS / 2 * cell, 1 + (COLS / 2 + 1) * cell, 1 + (ROWS / 2 + 1) * cell);
        for f in c.frame(1) {
            fill(dc, &f, 0xFFFFFF);
        }
        for f in c.inflate(1).frame(1) {
            fill(dc, &f, 0x000000);
        }
        for f in self.mag.bounds().inflate(-1).frame(1) {
            fill(dc, &f, ACCENT);
        }
        let top = 2 + ROWS * cell;
        let mid = (top + self.mag.h) / 2;
        let pos = format!("{}, {}", cx + self.origin.0, cy + self.origin.1);
        text(dc, &self.font, &R::new(1, top, 1 + mw, mid), &pos, INK);
        let color = self.shot.get(cx, cy).unwrap_or(0);
        text(dc, &self.font, &R::new(1, mid, 1 + mw, self.mag.h - 1), &format!("#{color:06X}  {}", tr("按 C 复制", "C: copy")), INK);
    }

    /// Applies a new selection/mode, redraws widgets and invalidates changes.
    fn update(&mut self, mode: Mode, sel: Option<R>) {
        self.mode = mode;
        let old = self.scene;
        let mon = self.monitor(self.cursor);
        let settled = matches!(mode, Mode::Selected | Mode::Drawing) && !self.pin;
        let bar = sel.filter(|_| settled).map(|s| {
            let m = self.monitor((s.r - 1, s.b - 1));
            place_toolbar(&s, self.bar.w, self.bar.h, self.px(8.0), &m)
        });
        self.hover = bar.filter(|_| mode == Mode::Selected).and_then(|r| self.item_at(&r, self.cursor));
        let magnify = matches!(mode, Mode::Idle | Mode::Pressed(_) | Mode::Dragging(_) | Mode::Resizing(..));
        let gap = self.px(8.0);
        let new = Scene {
            sel,
            // On a very small selection the handles would hide the content.
            handles: self.fixed.is_none() && !matches!(mode, Mode::Idle | Mode::Pressed(_)) && sel.is_some_and(|s| s.w().min(s.h()) >= 3 * self.knob),
            mag: magnify.then(|| place_magnifier(self.cursor, self.mag.w, self.mag.h, self.px(20.0), &mon)),
            bar,
            tip: bar.filter(|_| self.hover.is_some() || self.note.is_some()).map(|r| {
                let (w, h) = (self.tip.w, self.tip.h);
                if self.note.is_some() {
                    return place_magnifier(self.cursor, w, h, self.px(18.0), &mon);
                }
                let t = if r.b + gap / 2 + h <= mon.b { r.b + gap / 2 } else { r.t - gap / 2 - h };
                let l = self.cursor.0 - w / 2;
                R::new(l, t, l + w, t + h).shift_into(&mon)
            }),
            label: sel.filter(|_| self.fixed.is_none()).map(|s| {
                let (w, h) = (self.label.w, self.label.h);
                let t = if s.t - gap - h >= 0 { s.t - gap - h } else { s.t + gap };
                R::new(s.l, t, s.l + w, t + h).shift_into(&self.shot.bounds())
            }),
        };
        unsafe {
            if new.mag.is_some() {
                self.draw_magnifier();
            }
            if let Some(s) = self.note.as_deref().or(self.hover.map(|b| self.hint(b))) {
                fill(self.tip.dc, &self.tip.bounds(), 0x3A4049);
                text(self.tip.dc, &self.font, &self.tip.bounds(), s, INK);
            }
            if let Some(s) = sel.filter(|_| old.sel != sel) {
                self.draw_label(&s);
            }
        }
        self.scene = new;
        if self.shapes.is_empty() && self.live.is_none() {
            if !self.covered() {
                self.work = None;
            }
        } else {
            self.prepare();
        }
        self.invalidate(&old, &new);
    }

    fn hint(&self, b: Btn) -> &'static str {
        match b {
            Btn::Act(Action::Pin) if self.fixed.is_some() => tr("完成  空格", "Done  Space"),
            Btn::Act(Action::Cancel) if self.fixed.is_some() => tr("放弃  Esc", "Discard  Esc"),
            b => b.hint(),
        }
    }

    fn item_at(&self, bar: &R, p: (i32, i32)) -> Option<Btn> {
        let q = (p.0 - bar.l, p.1 - bar.t);
        self.layout.items.iter().find(|(r, _)| r.contains(q)).map(|i| i.1)
    }

    fn button_at(&self, p: (i32, i32)) -> Option<Btn> {
        self.item_at(&self.scene.bar?, p)
    }

    /// Redraws the toolbar after a tool, style or history change.
    fn refresh_bar(&mut self) {
        self.layout = toolbar::layout(self.tool, self.scale, plugin::active().len());
        let state = State {
            tool: self.tool,
            style: self.style,
            can_undo: !self.shapes.is_empty() || self.live.is_some(),
            can_redo: !self.undone.is_empty(),
        };
        if let Some(d) = toolbar::draw(&self.layout, &state, self.scale) {
            self.bar = d;
        }
        // Same place, new picture: the comparison in invalidate() misses that.
        self.bar_changed();
        self.update(self.mode, self.scene.sel);
    }

    /// Whether `work` reaches a little beyond the selection on all sides.
    fn covered(&self) -> bool {
        let need = self.scene.sel.unwrap_or_default().inflate(4).intersect(&self.shot.bounds());
        self.work.as_ref().is_some_and(|w| w.area().intersect(&need) == need)
    }

    /// Makes sure that `work` covers the selection; false if there is not
    /// enough memory. If not, it is made anew from the screenshot and all
    /// annotations, after dropping the old one.
    fn prepare(&mut self) -> bool {
        if self.covered() {
            return true;
        }
        self.work = None;
        let down = |v: i32| (v - ROOM).div_euclid(ROOM) * ROOM;
        let up = |v: i32| -down(-v);
        let s = self.scene.sel.unwrap_or_default();
        let area = R::new(down(s.l), down(s.t), up(s.r), up(s.b)).intersect(&self.shot.bounds());
        let Some(d) = self.shot.crop(&area) else {
            log::write("annotation: out of memory");
            return false;
        };
        self.work = Some(Work { d, at: (area.l, area.t) });
        self.paint(&area);
        let changed: Vec<R> = self.shapes.iter().chain(&self.live).map(Shape::bounds).collect();
        self.work_replaced(&changed);
        true
    }

    /// Rebuilds `area` of the annotated picture from the screenshot.
    fn redraw(&mut self, area: R) {
        if !self.covered() {
            self.prepare(); // that paints everything
        } else if let Some(r) = self.paint(&area) {
            self.work_changed(&[r]);
        }
    }

    /// Returns the part of `area` that there is.
    fn paint(&mut self, area: &R) -> Option<R> {
        let w = self.work.as_mut()?;
        let r = area.intersect(&w.area());
        if r.is_empty() {
            return None;
        }
        let (d, at) = (&mut w.d, w.at);
        unsafe {
            blit(d.dc, &r.offset(-at.0, -at.1), &self.shot, r.l, r.t);
        }
        for s in self.shapes.iter().chain(&self.live) {
            s.draw_at(d, at, &self.shot, &r);
        }
        if let Some(t) = self.live.as_ref().filter(|s| s.kind == Kind::Text) {
            unsafe {
                fill(d.dc, &t.caret().offset(-at.0, -at.1), t.color);
            }
        }
        Some(r)
    }

    /// Changes the shape in progress and redraws what that affects.
    fn edit_live(&mut self, f: impl FnOnce(&mut Shape)) {
        let Some(s) = &mut self.live else { return };
        let a = s.bounds();
        f(s);
        if s.kind == Kind::Text {
            s.remeasure();
        }
        s.follow(&self.shot);
        let b = s.bounds();
        self.redraw(R::new(a.l.min(b.l), a.t.min(b.t), a.r.max(b.r), a.b.max(b.b)));
    }

    pub fn is_typing(&self) -> bool {
        self.live.as_ref().is_some_and(|s| s.kind == Kind::Text)
    }

    fn size_for(&self, kind: Kind) -> f32 {
        let n = self.style.size as f32;
        self.scale
            * match kind {
                Kind::Mosaic | Kind::Smear => (3.5 + 1.6 * n).max(MIN_BLOCK),
                Kind::Smudge => 16.0 + 2.2 * n,
                Kind::Text => 8.0 + 2.0 * n,
                Kind::Number => 7.0 + n,
                _ => n / 2.0,
            }
    }

    fn begin(&mut self, tool: Tool, p: (i32, i32)) {
        if !self.prepare() {
            return;
        }
        let kind = match tool {
            Tool::Shape if self.style.ellipse => Kind::Ellipse,
            Tool::Shape => Kind::Rect,
            Tool::Arrow => Kind::Arrow,
            Tool::Pen => Kind::Pen,
            Tool::Mosaic => self.style.hide,
            Tool::Text => Kind::Text,
            Tool::Number => Kind::Number,
        };
        let n = self.shapes.iter().filter(|s| s.kind == Kind::Number).count() + 1;
        let size = self.size_for(kind);
        let mut s = Shape {
            kind,
            color: self.style.color,
            size,
            pts: vec![p],
            text: if kind == Kind::Number { n.to_string() } else { String::new() },
            extent: (0, 0),
            zoom: 1.0,
            trail: Trail::default(),
        };
        s.follow(&self.shot);
        if kind == Kind::Text {
            s.remeasure();
            s.pts[0].1 -= s.extent.1 / 2; // the click marks the middle of the line
        }
        let area = s.bounds();
        self.live = Some(s);
        self.redraw(area);
        match kind {
            Kind::Number => self.commit(),
            Kind::Text => self.refresh_bar(),
            _ => self.update(Mode::Drawing, self.scene.sel),
        }
    }

    /// Finishes the shape in progress, dropping it if there is nothing to see.
    pub fn commit(&mut self) {
        self.marked = 0;
        let Some(s) = self.live.take() else { return };
        let area = s.bounds();
        let same = s.kind == Kind::Smudge; // and slow to draw again
        if !s.is_stray() {
            self.shapes.push(s);
            self.undone.clear();
        }
        if !same {
            self.redraw(area);
        }
        self.refresh_bar();
    }

    fn undo(&mut self) {
        self.marked = 0;
        let Some(s) = self.live.take().or_else(|| self.shapes.pop()) else { return };
        let area = s.bounds();
        if !s.is_stray() {
            self.undone.push(s);
        }
        self.redraw(area);
        self.refresh_bar();
    }

    fn redo(&mut self) {
        let Some(s) = self.undone.pop() else { return };
        let area = s.bounds();
        self.shapes.push(s);
        self.redraw(area);
        self.refresh_bar();
    }

    /// Adds typed text in place of what an input method was composing. With
    /// `marked` it is itself such an intermediate state.
    pub fn type_text(&mut self, text: &str, marked: bool) {
        if !self.is_typing() {
            return;
        }
        let old = std::mem::replace(&mut self.marked, if marked { text.chars().count() } else { 0 });
        self.edit_live(|s| {
            for _ in 0..old {
                s.text.pop();
            }
            let line = |c| if c == '\r' { '\n' } else { c };
            // Function keys arrive as characters from a private range.
            let wanted = |c: &char| (*c == '\n' || !c.is_control()) && !('\u{F700}'..='\u{F8FF}').contains(c);
            s.text.extend(text.chars().map(line).filter(wanted));
        });
    }

    pub fn erase(&mut self) {
        self.edit_live(|s| {
            s.text.pop();
        });
    }

    fn set_style(&mut self, style: Style) {
        self.style = style;
        STYLE.set(style);
        if let Some(kind) = self.live.as_ref().map(|s| s.kind) {
            let size = self.size_for(kind);
            self.edit_live(|s| (s.color, s.size) = (style.color, size));
        }
        self.refresh_bar();
    }

    /// The wheel resizes the active tool, also in the middle of a stroke.
    pub fn scroll(&mut self, delta: i32) {
        if self.mode == Mode::Idle {
            return self.step_target(delta);
        }
        let Some(tool) = self.tool else { return };
        self.wheel += delta;
        let steps = self.wheel / 120;
        self.wheel %= 120;
        if steps == 0 {
            return;
        }
        let size = (self.style.size + steps).clamp(1, toolbar::MAX_SIZE);
        let name = match tool {
            Tool::Text => tr("字号", "Font size"),
            Tool::Number | Tool::Mosaic => tr("大小", "Size"),
            _ => tr("粗细", "Thickness"),
        };
        self.note = Some(format!("{name}  {size}"));
        self.set_style(Style { size, ..self.style });
    }

    pub fn press(&mut self, b: Btn) -> Option<Action> {
        let style = self.style;
        match b {
            Btn::Tool(t) => {
                self.commit();
                self.tool = if self.tool == Some(t) { None } else { Some(t) };
                self.refresh_bar();
            }
            Btn::Undo => self.undo(),
            Btn::Redo => self.redo(),
            Btn::Act(a) => return Some(a),
            Btn::Ellipse(ellipse) => self.set_style(Style { ellipse, ..style }),
            Btn::Hide(hide) => self.set_style(Style { hide, ..style }),
            Btn::Size(i) => self.set_style(Style { size: toolbar::PRESETS[i], ..style }),
            Btn::Color(color) => self.set_style(Style { color, ..style }),
        }
        None
    }

    /// Drops the active tool; false if there was none.
    fn leave_tool(&mut self) -> bool {
        self.commit();
        let had = self.tool.take().is_some();
        if had {
            self.refresh_bar();
        }
        had
    }

    fn touched(&self, p: (i32, i32)) -> u8 {
        if self.fixed.is_some() {
            return if self.shot.bounds().contains(p) { INSIDE } else { 0 };
        }
        self.scene.sel.map_or(0, |s| hit(&s, p, self.px(7.0)))
    }

    pub fn mouse_down(&mut self, p: (i32, i32)) -> Option<Action> {
        self.cursor = p;
        if self.mode == Mode::Selected {
            if let Some(b) = self.button_at(p) {
                return self.press(b);
            }
            if self.scene.bar.is_some_and(|r| r.contains(p)) {
                return None;
            }
            if self.is_typing() {
                self.commit();
                return None;
            }
            let sel = self.scene.sel.unwrap_or_default();
            let part = self.touched(p);
            if let Some(t) = self.tool.filter(|_| part == INSIDE) {
                self.begin(t, p);
                return None;
            }
            if self.fixed.is_some() {
                return (part == 0).then_some(Action::Pin);
            }
            // Starting a new selection would throw the annotations away.
            if part == 0 && (self.tool.is_some() || !self.shapes.is_empty()) {
                return None;
            }
            match part {
                0 => self.update(Mode::Pressed(p), None),
                INSIDE => self.update(Mode::Moving(p, sel), Some(sel)),
                edges => self.update(Mode::Resizing(edges, sel), Some(sel)),
            }
        } else {
            self.update(Mode::Pressed(p), self.scene.sel);
        }
        None
    }

    pub fn mouse_move(&mut self, p: (i32, i32)) {
        if p == self.cursor {
            return;
        }
        self.cursor = p;
        if self.note.take().is_some() {
            self.update(self.mode, self.scene.sel);
        }
        let all = self.shot.bounds();
        match self.mode {
            Mode::Idle => {
                let t = self.target();
                self.update(Mode::Idle, t);
            }
            Mode::Pressed(a) => {
                if (p.0 - a.0).abs().max((p.1 - a.1).abs()) >= self.px(3.0) {
                    self.update(Mode::Dragging(a), Some(R::from_points(a, p)));
                }
            }
            Mode::Dragging(a) => self.update(self.mode, Some(R::from_points(a, p).intersect(&all))),
            Mode::Moving(a, o) => {
                self.update(self.mode, Some(o.offset(p.0 - a.0, p.1 - a.1).shift_into(&all)))
            }
            Mode::Resizing(e, o) => self.update(self.mode, Some(resize(&o, e, p, &all))),
            Mode::Drawing => {
                let s = self.scene.sel.unwrap_or(all);
                let q = (p.0.clamp(s.l, s.r - 1), p.1.clamp(s.t, s.b - 1));
                if let Some(l) = self.live.as_mut().filter(|l| l.is_stroke()) {
                    // Only the end of the stroke changes, however long it is.
                    if l.pts.last() == Some(&q) {
                    } else if l.kind == Kind::Smudge {
                        self.smudge_to(q);
                    } else {
                        l.pts.push(q);
                        let area = l.tail();
                        self.redraw(area);
                    }
                } else {
                    self.edit_live(|l| {
                        l.pts.truncate(1);
                        l.pts.push(q);
                    });
                }
            }
            Mode::Selected => {
                if self.scene.bar.map(|r| self.item_at(&r, p)) != Some(self.hover) {
                    self.update(self.mode, self.scene.sel);
                }
            }
        }
    }

    fn smudge_to(&mut self, p: (i32, i32)) {
        if let (Some(l), Some(w)) = (&mut self.live, &mut self.work) {
            let area = l.smudge_to(p, &mut w.d, w.at, &self.shot);
            self.work_changed(&[area]);
        }
    }

    pub fn mouse_up(&mut self, p: (i32, i32)) {
        self.mouse_move(p);
        match self.mode {
            // A click takes what is highlighted, or else the whole monitor.
            Mode::Pressed(_) => {
                let t = self.scene.sel.or_else(|| self.target()).unwrap_or(self.monitor(p));
                self.locked = None;
                self.update(Mode::Selected, Some(t));
            }
            Mode::Drawing => {
                // The end of a smudge has to hide as much as the rest.
                let end = self.live.as_ref().filter(|l| l.kind == Kind::Smudge).map(|l| l.pts[l.pts.len() - 1]);
                if let Some(q) = end {
                    self.smudge_to(q);
                }
                self.mode = Mode::Selected;
                self.commit();
            }
            Mode::Dragging(_) | Mode::Moving(..) | Mode::Resizing(..) => {
                self.update(Mode::Selected, self.scene.sel)
            }
            _ => {}
        }
    }

    /// `mouse_up` when snipping only to pin; true once there is something to
    /// pin. A click on the bare desktop would be the whole screen, hardly ever
    /// on purpose, so it does nothing unless the wheel chose that.
    fn release_to_pin(&mut self, p: (i32, i32)) -> bool {
        self.mouse_move(p);
        if matches!(self.mode, Mode::Pressed(_)) {
            let mon = self.monitor(p);
            let bare = !self.windows.iter().any(|w| w.contains(p)) && self.scene.sel.is_none_or(|s| s == mon);
            if bare && self.locked.is_none() {
                let t = self.target();
                self.update(Mode::Idle, t);
                return false;
            }
        }
        self.mouse_up(p);
        self.mode == Mode::Selected
    }

    fn nudge(&mut self, dx: i32, dy: i32, grow: bool) {
        let (Mode::Selected, Some(s), None) = (self.mode, self.scene.sel, self.fixed) else { return };
        let all = self.shot.bounds();
        let step = self.step((s.l, s.t));
        let (dx, dy) = (dx * step, dy * step);
        let n = if grow {
            resize(&s, RIGHT | BOTTOM, ((s.r + dx).max(s.l + 1), (s.b + dy).max(s.t + 1)), &all)
        } else {
            s.offset(dx, dy).shift_into(&all)
        };
        self.update(Mode::Selected, Some(n));
    }

    /// The pointer to show.
    pub fn pointer(&self) -> Pointer {
        if self.mode != Mode::Selected {
            return match self.mode {
                Mode::Moving(..) => Pointer::Move,
                _ => Pointer::Cross,
            };
        }
        if self.button_at(self.cursor).is_some() {
            return Pointer::Hand;
        }
        let idle = self.tool.is_none() && self.shapes.is_empty() && self.fixed.is_none();
        match self.touched(self.cursor) {
            0 => if idle { Pointer::Cross } else { Pointer::Arrow },
            INSIDE if self.tool == Some(Tool::Text) => Pointer::Text,
            INSIDE if self.tool.is_some() => Pointer::Cross,
            INSIDE if self.fixed.is_some() => Pointer::Arrow,
            INSIDE => Pointer::Move,
            e if e == LEFT || e == RIGHT => Pointer::Horizontal,
            e if e == TOP || e == BOTTOM => Pointer::Vertical,
            e if e == LEFT | TOP || e == RIGHT | BOTTOM => Pointer::Falling,
            _ => Pointer::Rising,
        }
    }

    /// Whether a double click at `p` copies the selection.
    fn copies_at(&self, p: (i32, i32)) -> bool {
        self.fixed.is_none() && self.tool.is_none() && self.button_at(p).is_none() && self.touched(p) == INSIDE
    }

    /// A right click leaves the tool, then the selection; false if there was
    /// neither, so that the overlay closes.
    fn step_back(&mut self, p: (i32, i32)) -> bool {
        self.cursor = p;
        if self.quick {
            return false;
        }
        if self.leave_tool() {
            return true;
        }
        if self.fixed.is_some() {
            return false;
        }
        self.shapes.clear();
        self.undone.clear();
        self.work = None;
        let had = self.mode != Mode::Idle;
        let t = self.target();
        self.update(Mode::Idle, t);
        had
    }

    /// The button came up at `at` (on the desktop), or the quick pin was
    /// cancelled. Tells whether to pin; None if this is not a quick pin.
    fn quick_release(&mut self, at: Option<(i32, i32)>) -> Option<bool> {
        if !self.quick {
            return None;
        }
        let Some(p) = at else { return Some(false) };
        let p = (p.0 - self.origin.0, p.1 - self.origin.1);
        self.mouse_move(p);
        // A plain click takes a window, but never the bare desktop.
        let click = matches!(self.mode, Mode::Pressed(_));
        let ok = !click || self.windows.iter().any(|w| w.contains(p));
        self.mouse_up(p);
        Some(ok)
    }

    fn key(&mut self, key: Key, cmd: bool, shift: bool) -> Outcome {
        if self.is_typing() {
            // Letters belong to the text, so only a few keys act here.
            match key {
                Key::Escape => self.commit(),
                Key::Return if cmd => self.commit(),
                Key::Char('z') if cmd => self.undo(),
                _ => {}
            }
            return Outcome::Stay;
        }
        match key {
            Key::Escape if !self.leave_tool() => return Outcome::Finish(Action::Cancel),
            Key::Char(c @ '1'..='6') if self.mode == Mode::Selected => {
                self.press(Btn::Tool(TOOLS[c as usize - '1' as usize]));
            }
            Key::Char('z') if cmd && shift => self.redo(),
            Key::Char('z') if cmd => self.undo(),
            Key::Char('y') if cmd => self.redo(),
            Key::Return => return Outcome::Finish(if self.pin { Action::Pin } else { Action::Copy }),
            Key::Char('c') if cmd => return Outcome::Finish(Action::Copy),
            Key::Char('t') => return Outcome::Finish(Action::Pin),
            Key::Char('s') => return Outcome::Finish(Action::Save),
            Key::Char('c') => {
                let c = self.scene.mag.and_then(|_| self.shot.get(self.cursor.0, self.cursor.1));
                if let Some(c) = c {
                    return Outcome::CopyText(format!("#{c:06X}"));
                }
            }
            Key::Space if self.fixed.is_some() => return Outcome::Finish(Action::Pin),
            Key::Char('a') if cmd && self.fixed.is_none() => {
                self.update(Mode::Selected, Some(self.monitor(self.cursor)));
                if self.pin {
                    return Outcome::Finish(Action::Pin);
                }
            }
            Key::Left => self.nudge(-1, 0, shift),
            Key::Right => self.nudge(1, 0, shift),
            Key::Up => self.nudge(0, -1, shift),
            Key::Down => self.nudge(0, 1, shift),
            _ => {}
        }
        Outcome::Stay
    }
}

/// Draws one of everything through the real input path; used by `--selftest`.
pub fn exercise(o: &mut Overlay) -> String {
    let t = Instant::now();
    let mut max = 0f64;
    let mut drag = |o: &mut Overlay, pts: &[(i32, i32)]| {
        o.mouse_down(pts[0]);
        for w in pts.windows(2) {
            for i in 1..=20 {
                let t = Instant::now();
                o.mouse_move((w[0].0 + (w[1].0 - w[0].0) * i / 20, w[0].1 + (w[1].1 - w[0].1) * i / 20));
                max = max.max(t.elapsed().as_secs_f64() * 1e3);
            }
        }
        o.mouse_up(pts[pts.len() - 1]);
    };
    let color = |i: usize| Btn::Color(toolbar::COLORS[i]);
    let old = o.style;
    let mut bad = Vec::new();
    o.press(Btn::Size(1));
    o.press(Btn::Ellipse(false));
    o.press(color(0));
    o.press(Btn::Tool(Tool::Shape));
    drag(o, &[(700, 600), (1300, 950)]);
    o.press(Btn::Ellipse(true));
    o.press(color(4));
    drag(o, &[(1400, 600), (2000, 950)]);
    o.press(Btn::Tool(Tool::Arrow));
    o.press(color(1));
    drag(o, &[(2100, 950), (2800, 620)]);
    o.press(Btn::Tool(Tool::Pen));
    o.press(color(3));
    drag(o, &[(700, 1300), (850, 1050), (1000, 1300), (1150, 1050), (1300, 1300)]);
    o.press(Btn::Tool(Tool::Mosaic));
    o.press(Btn::Hide(Kind::Mosaic));
    drag(o, &[(1400, 1050), (2000, 1180)]);
    o.press(Btn::Hide(Kind::Smudge));
    drag(o, &[(700, 1480), (1000, 1430), (1300, 1500)]);
    o.press(Btn::Hide(Kind::Smear));
    drag(o, &[(1430, 1300), (1700, 1240), (1970, 1330)]);
    o.press(Btn::Tool(Tool::Text));
    o.press(color(5));
    o.mouse_down((2100, 1150));
    if !o.is_typing() {
        bad.push("typing");
    }
    // As an input method does it: the letters first, then the word.
    for s in ["z", "zhong", "zhong wen"] {
        o.type_text(s, true);
    }
    o.type_text("中文", false);
    o.type_text(" Text 😀x", false);
    o.erase();
    o.type_text("\r", false);
    o.type_text("第二行", false);
    if o.live.as_ref().map(|s| s.text.as_str()) != Some("中文 Text 😀\n第二行") {
        bad.push("typed text");
    }
    o.press(Btn::Tool(Tool::Number)); // also finishes the text
    o.press(color(0));
    for x in [2150, 2300, 2450] {
        o.mouse_down((x, 1400));
        o.mouse_up((x, 1400));
    }
    if o.shapes.len() != 11 || o.shapes[10].text != "3" {
        bad.push("shape count");
    }
    let all = |o: &Overlay| o.work.as_ref().map(|w| w.d.pixels().iter().map(|p| p & 0xFF_FFFF).collect::<Vec<_>>());
    let done = all(o);
    for _ in 0..11 {
        o.press(Btn::Undo);
    }
    let area = o.work.as_ref().map(Work::area).unwrap_or_default();
    let shot: Vec<u32> = o.shot.crop(&area).expect("crop").pixels().iter().map(|p| p & 0xFF_FFFF).collect();
    if !o.shapes.is_empty() || all(o) != Some(shot) {
        bad.push("undo restores the screenshot");
    }
    for _ in 0..11 {
        o.press(Btn::Redo);
    }
    if o.shapes.len() != 11 || all(o) != done {
        bad.push("redo restores the drawing");
    }
    o.mouse_down((20, 20)); // outside: must not discard the work
    o.mouse_up((20, 20));
    if o.shapes.len() != 11 || o.mode != Mode::Selected {
        bad.push("click outside keeps the drawing");
    }
    // The wheel: whole notches, split notches, limits, and during a stroke.
    o.press(Btn::Tool(Tool::Pen));
    o.scroll(240);
    o.scroll(-60);
    o.scroll(-60);
    if o.style.size != 9 {
        bad.push("wheel steps");
    }
    o.scroll(-120 * 99);
    let low = o.style.size;
    o.scroll(120 * 99);
    if (low, o.style.size) != (1, toolbar::MAX_SIZE) {
        bad.push("wheel limits");
    }
    for hide in [None, Some(Kind::Smudge)] {
        if let Some(k) = hide {
            o.press(Btn::Tool(Tool::Mosaic));
            o.press(Btn::Hide(k));
        }
        o.press(Btn::Size(1));
        o.mouse_down((900, 800));
        for i in 1..60 {
            o.mouse_move((900 + i * 10, 800 + i % 7 * 9));
            if i % 6 == 0 {
                o.scroll(if i < 30 { 360 } else { -480 });
            }
        }
        let live = all(o);
        o.redraw(o.shot.bounds());
        if live != all(o) {
            bad.push("wheel during a stroke");
        }
        o.mouse_up((1490, 800));
        let end = all(o);
        o.redraw(o.shot.bounds());
        if end != all(o) {
            bad.push("the finished stroke");
        }
        o.press(Btn::Undo);
        if all(o) != done {
            bad.push("undo after wheel");
        }
    }
    o.press(Btn::Hide(Kind::Smear));
    o.press(Btn::Size(1));
    o.press(Btn::Tool(Tool::Shape));
    o.mouse_move((1000, 700));
    o.scroll(240);
    STYLE.set(old);
    let result = if bad.is_empty() { "all checks ok".into() } else { format!("FAILED {bad:?}") };
    format!("annotations: {result}, slowest step {max:.1}ms, total {:.0}ms", t.elapsed().as_secs_f64() * 1e3)
}

/// Drags the annotated selection about; used by `--selftest`.
pub fn shift(o: &mut Overlay) -> String {
    while o.leave_tool() {}
    let (from, mut ms, mut made, mut last) = ((1900, 1000), Vec::new(), 0, (0, 0));
    o.mouse_down(from);
    for i in 0..300 {
        let t = Instant::now();
        o.mouse_move((from.0 + (i * 13 % 1400 - 700), from.1 + (i * 7 % 800 - 400)));
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        let at = o.work.as_ref().map(|w| w.at).unwrap_or_default();
        made += (at != last) as i32;
        last = at;
    }
    o.mouse_up(from);
    let max = ms.iter().fold(0f64, |a, b| a.max(*b));
    format!("moving a large selection with {} annotations: avg {:.2}ms, max {max:.1}ms, {made} new copies", o.shapes.len(), ms.iter().sum::<f64>() / ms.len() as f64)
}

/// Hovers, scrolls and clicks through windows and boxes; used by `--selftest`.
pub fn hover(shot: Dib, mon: &[R], desktop: &screen::Desktop, show: impl FnOnce(&mut Overlay)) -> Option<String> {
    let mut shot = shot;
    let (w, stride) = (R::new(600, 400, 2600, 1800), shot.w as usize);
    let (panel, button) = (R::new(1000, 500, 2500, 1700), R::new(1200, 700, 1500, 760));
    for (r, c) in [(w, 0xFFFFFF), (panel, 0xF3F3F3), (button, 0x0078D4)] {
        for y in r.t..r.b {
            shot.pixels_mut()[y as usize * stride..][r.l as usize..r.r as usize].fill(c);
        }
    }
    let t = Instant::now();
    let gray = snap::brightness(shot.pixels());
    let gray_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let edges = Edges::find(&gray, shot.w as usize, shot.h as usize, 1.5);
    let find_ms = t.elapsed().as_secs_f64() * 1e3;
    let count = edges.len();
    let t = Instant::now();
    let n = screen::windows().len();
    let list_ms = t.elapsed().as_secs_f64() * 1e3;

    let mut o = Overlay::new(shot, (0, 0), true, mon, (100, 100), 1.5)?;
    o.attach(desktop);
    o.offer(vec![w]);
    let mut bad = Vec::new();
    o.mouse_move((1300, 730));
    if o.scene.sel != Some(w) {
        bad.push("window before the edges are known");
    }
    o.edges = Some(edges);
    o.mouse_move((1301, 730));
    if o.scene.sel != Some(button) || o.scene.handles {
        bad.push("button");
    }
    for (step, want) in [(120, panel), (120, w), (120, mon[0]), (120, mon[0]), (-240, panel)] {
        o.scroll(step);
        if o.scene.sel != Some(want) {
            bad.push("wheel");
        }
    }
    o.mouse_move((2000, 1500));
    let kept = o.scene.sel == Some(panel);
    o.mouse_move((700, 1000));
    if !kept || o.scene.sel != Some(w) {
        bad.push("the chosen area is kept until the cursor leaves it");
    }
    o.mouse_move((1300, 730));
    show(&mut o);
    o.mouse_down((1300, 730));
    o.mouse_up((1300, 730));
    if o.mode != Mode::Selected || o.scene.sel != Some(button) || o.scene.bar.is_none() {
        bad.push("click");
    }
    // The same when snipping only to pin.
    o.pin = true;
    let click = |o: &mut Overlay, a: (i32, i32), b: (i32, i32)| {
        o.update(Mode::Idle, None);
        o.mouse_move(a);
        o.mouse_down(a);
        o.mouse_move(b);
        (o.release_to_pin(b), o.scene.sel, o.scene.bar.is_some())
    };
    if click(&mut o, (100, 100), (100, 100)).0 || o.mode != Mode::Idle {
        bad.push("a click on the desktop pins nothing");
    }
    if click(&mut o, (1300, 730), (1300, 730)) != (true, Some(button), false) {
        bad.push("a click pins the box");
    }
    if click(&mut o, (100, 100), (400, 300)) != (true, Some(R::new(100, 100, 401, 301)), false) {
        bad.push("a drag pins the area");
    }
    o.pin = false;
    o.update(Mode::Selected, Some(button));
    o.mouse_down((100, 100));
    o.mouse_move((400, 300));
    o.mouse_up((400, 300));
    if o.scene.sel != Some(R::new(100, 100, 401, 301)) {
        bad.push("free drag");
    }
    o.update(Mode::Idle, None);
    let mut ms = Vec::new();
    for i in 0..1000 {
        let t = Instant::now();
        o.mouse_move((300 + i * 3, 200 + i * 17 % 1800));
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let result = if bad.is_empty() { "all checks ok".into() } else { format!("FAILED {bad:?}") };
    Some(format!(
        "hover: {result}, step avg {:.2}ms, max {:.2}ms; brightness {gray_ms:.1}ms, {count} edges in {find_ms:.1}ms; {n} windows listed in {list_ms:.2}ms",
        ms.iter().sum::<f64>() / ms.len() as f64,
        ms.iter().fold(0f64, |a, b| a.max(*b)),
    ))
}

/// Edges in the real screen: time, and a picture of what would be offered.
pub fn edges_of(shot: &Dib) -> String {
    let t = Instant::now();
    let gray = snap::brightness(shot.pixels());
    let e = Edges::find(&gray, shot.w as usize, shot.h as usize, 1.5);
    let find = t.elapsed().as_secs_f64() * 1e3;
    let (all, mut found, mut max) = (shot.bounds(), 0, 0f64);
    for i in 0..1000 {
        let t = Instant::now();
        found += (!e.boxes((i * 7919 % all.r, i * 104729 % all.b), &all).is_empty()) as i32;
        max = max.max(t.elapsed().as_secs_f64() * 1e3);
    }
    format!("real screen: {} edges in {find:.1}ms, boxes at {found} of 1000 points, slowest {max:.2}ms", e.len())
}

/// A long scribble, as with a fast mouse: time per step early and late.
pub fn scribble(o: &mut Overlay, tool: Tool, hide: Kind) -> String {
    let old = o.style;
    if o.tool != Some(tool) {
        o.press(Btn::Tool(tool));
    }
    o.press(Btn::Hide(hide));
    let at = |i: i32| {
        let a = i as f32 * 0.05;
        (1800 + (a.cos() * (200.0 + i as f32 * 0.3)) as i32, 1100 + (a.sin() * 500.0) as i32)
    };
    o.mouse_down(at(0));
    let mut ms = Vec::new();
    for i in 1..=2000 {
        let t = Instant::now();
        o.mouse_move(at(i));
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let kind = o.live.as_ref().map(|s| s.kind);
    let line = format!("{kind:?} stroke of 2000 points: first 100 avg {:.2}ms, last 100 avg {:.2}ms", avg(&ms[..100]), avg(&ms[1900..]));
    let px = |o: &Overlay| o.work.as_ref().map(|w| w.d.pixels().iter().map(|p| p & 0xFF_FFFF).collect::<Vec<_>>());
    let stepwise = px(o);
    o.redraw(o.shot.bounds());
    let same = stepwise == px(o);
    o.mouse_up(at(2000));
    o.press(Btn::Undo);
    o.set_style(old);
    format!("{line}, matches full redraw={same}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever is done, the picture must be what drawing on a copy of the
    /// whole screenshot would give.
    #[test]
    fn small_copy_matches_whole_screen() {
        let (w, h) = (1100, 800);
        let mut shot = Dib::new(w, h).unwrap();
        shot.pixels_mut().iter_mut().enumerate().for_each(|(i, p)| *p = (i as u32).wrapping_mul(0x9E3779B1) >> 8);
        let copy = shot.copy().unwrap();
        let all = shot.bounds();
        let mut o = Overlay::new(shot, (0, 0), true, &[all], (0, 0), 1.0).unwrap();
        o.update(Mode::Selected, Some(R::new(300, 250, 600, 450)));
        let mut seed = 7u32;
        let mut dice = |n: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as i32 % n
        };
        let (mut made, mut last, mut small, mut moved_empty) = (0, R::default(), 0, 0);
        for step in 0..500 {
            let s = o.scene.sel.unwrap();
            let mut spot = |r: &R| (r.l + dice(r.w().max(1)), r.t + dice(r.h().max(1)));
            let (p, q, far) = (spot(&s), spot(&s), spot(&all));
            let drag = |o: &mut Overlay, a: (i32, i32), b: (i32, i32)| {
                o.scene.bar = None; // it may lie inside the selection
                o.mouse_down(a);
                o.mouse_move(((a.0 + b.0) / 2, (a.1 + b.1) / 2 + 5));
                o.mouse_move(b);
                o.mouse_up(b);
            };
            match dice(12) {
                0..=3 => {
                    o.tool = Some(TOOLS[dice(6) as usize]);
                    o.style = Style { ellipse: dice(2) == 0, hide: [Kind::Mosaic, Kind::Smear, Kind::Smudge][dice(3) as usize], size: 1 + dice(20), ..o.style };
                    drag(&mut o, p, q);
                    o.type_text("字 Ab", false);
                }
                4 | 5 => o.undo(),
                6 => o.redo(),
                7 => (0..dice(9)).for_each(|_| o.undo()),
                8 => (0..dice(9)).for_each(|_| o.redo()),
                9 | 10 => {
                    while o.leave_tool() {}
                    moved_empty += (o.shapes.is_empty() && !o.undone.is_empty()) as i32;
                    let o = &mut o;
                    o.update(Mode::Moving(p, s), Some(s));
                    o.mouse_move(far);
                    o.mouse_up(far);
                }
                _ => {
                    while o.leave_tool() {}
                    let to = if dice(3) == 0 { far } else { (s.r + dice(60) - 30, s.b + dice(60) - 30) };
                    o.update(Mode::Resizing(RIGHT | BOTTOM, s), Some(s));
                    o.mouse_move(to);
                    o.mouse_up(to);
                }
            }
            if dice(3) == 0 {
                o.commit();
            }
            let typing = o.live.take(); // the caret is no part of the picture
            if typing.is_some() {
                o.redraw(all);
            }
            let sel = o.scene.sel.unwrap();
            let mut whole = copy.copy().unwrap();
            for s in &o.shapes {
                s.draw(&mut whole, &copy, &all);
            }
            let (got, r) = o.cut(&sel).unwrap();
            let want = whole.crop(&r).unwrap();
            assert!(got.pixels().iter().zip(want.pixels()).all(|(a, b)| (a ^ b) & 0xFF_FFFF == 0), "step {step}, {sel:?}");
            if let Some(w) = &o.work {
                made += (w.area() != last) as i32;
                last = w.area();
                small += (last != all) as i32;
            }
            if let Some(t) = typing {
                o.live = Some(t);
                o.redraw(all);
            }
        }
        // It did test what it is meant to.
        assert!(made > 40 && small > 150 && moved_empty > 3, "{made} {small} {moved_empty}");
    }

    /// Never a picture that silently lacks the annotations.
    #[test]
    fn no_export_without_the_annotations() {
        let shot = Dib::new(400, 300).unwrap();
        let mut o = Overlay::new(shot, (0, 0), true, &[R::new(0, 0, 400, 300)], (0, 0), 1.0).unwrap();
        let sel = R::new(100, 100, 200, 200);
        o.update(Mode::Selected, Some(sel));
        assert!(o.cut(&sel).is_some());
        o.tool = Some(Tool::Number);
        o.mouse_down((150, 150));
        assert!(o.shapes.len() == 1 && o.cut(&sel).is_some());
        o.work = None;
        assert!(o.cut(&sel).is_none());
    }
}
