//! Layout, icons and drawing of the selection toolbar.

use crate::annot::{ellipse, Kind, Mask};
use crate::canvas::*;
use crate::geom::R;
use crate::lang::tr;
use crate::plugin;

pub const ACCENT: u32 = 0x1F8BFF;
pub const PANEL: u32 = 0x22262B;
pub const INK: u32 = 0xF2F4F7;
const FAINT: u32 = 0x5E656E;
pub const COLORS: [u32; 7] = [0xF5333F, 0xFF9500, 0xFFD60A, 0x30C552, 0x1F8BFF, 0xFFFFFF, 0x1C1C1E];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Pin,
    Copy,
    Save,
    Cancel,
    /// Hands the picture to a plugin.
    Run(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Shape,
    Arrow,
    Pen,
    Mosaic,
    Text,
    Number,
}

pub const TOOLS: [Tool; 6] = [Tool::Shape, Tool::Arrow, Tool::Pen, Tool::Mosaic, Tool::Text, Tool::Number];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Btn {
    Tool(Tool),
    Undo,
    Redo,
    Act(Action),
    Ellipse(bool),
    /// How to hide things: Smear, Mosaic or Smudge.
    Hide(Kind),
    Size(usize),
    Color(u32),
}

impl Btn {
    pub fn hint(self) -> &'static str {
        match self {
            Btn::Tool(Tool::Shape) => tr("形状  1", "Shape  1"),
            Btn::Tool(Tool::Arrow) => tr("箭头  2", "Arrow  2"),
            Btn::Tool(Tool::Pen) => tr("画笔  3", "Pen  3"),
            Btn::Tool(Tool::Mosaic) => tr("马赛克  4", "Mosaic  4"),
            Btn::Tool(Tool::Text) => tr("文字  5", "Text  5"),
            Btn::Tool(Tool::Number) => tr("序号  6", "Number  6"),
            Btn::Undo => tr("撤销  ⌘Z", "Undo  ⌘Z"),
            Btn::Redo => tr("重做  ⇧⌘Z", "Redo  ⇧⌘Z"),
            Btn::Act(Action::Copy) => tr("复制  ↩", "Copy  ↩"),
            Btn::Act(Action::Cancel) => tr("取消  Esc", "Cancel  Esc"),
            Btn::Act(Action::Save) => tr("保存  S", "Save  S"),
            Btn::Act(Action::Pin) => tr("贴图  T", "Pin  T"),
            Btn::Act(Action::Run(i)) => plugin::active().get(i).map_or("", |p| p.label()),
            Btn::Ellipse(false) => tr("矩形", "Rectangle"),
            Btn::Ellipse(true) => tr("椭圆", "Ellipse"),
            Btn::Hide(Kind::Smear) => tr("方块画笔", "Block brush"),
            Btn::Hide(Kind::Smudge) => tr("涂抹", "Smudge"),
            Btn::Hide(_) => tr("框选", "Area"),
            Btn::Size(0) => tr("小", "Small"),
            Btn::Size(1) => tr("中", "Medium"),
            Btn::Size(_) => tr("大", "Large"),
            Btn::Color(_) => tr("颜色", "Color"),
        }
    }
}

/// Size levels behind the three size buttons; the wheel reaches all of them.
pub const PRESETS: [i32; 3] = [4, 8, 14];
pub const MAX_SIZE: i32 = 40;

#[derive(Clone, Copy, PartialEq)]
pub struct Style {
    pub color: u32,
    /// 1 to MAX_SIZE; each tool turns it into its own measure.
    pub size: i32,
    pub ellipse: bool,
    pub hide: Kind,
}

#[derive(Clone, Copy)]
pub struct State {
    pub tool: Option<Tool>,
    pub style: Style,
    pub can_undo: bool,
    pub can_redo: bool,
}

pub struct Layout {
    pub items: Vec<(R, Btn)>,
    lines: Vec<R>,
    pub w: i32,
    pub h: i32,
}

/// One row of actions, plus a row of options while a tool is active.
pub fn layout(tool: Option<Tool>, scale: f32, plugins: usize) -> Layout {
    let px = |v: f32| (v * scale).round() as i32;
    let (cell, gap, pad) = (px(34.0), px(9.0), px(4.0));
    let mut l = Layout { items: Vec::new(), lines: Vec::new(), w: 0, h: 0 };
    let mut row = |x: &mut i32, y: i32, width: i32, items: &[Btn], last: bool| {
        for b in items {
            l.items.push((R::new(*x, y, *x + width, y + cell), *b));
            *x += width;
        }
        if !last {
            let m = *x + gap / 2;
            l.lines.push(R::new(m, y + cell / 4, m + 1, y + cell * 3 / 4));
            *x += gap;
        }
    };
    let mut x = pad;
    row(&mut x, pad, cell, &TOOLS.map(Btn::Tool), false);
    row(&mut x, pad, cell, &[Btn::Undo, Btn::Redo], false);
    if plugins > 0 {
        let all: Vec<_> = (0..plugins).map(|i| Btn::Act(Action::Run(i))).collect();
        row(&mut x, pad, cell, &all, false);
    }
    row(&mut x, pad, cell, &[Action::Cancel, Action::Save, Action::Pin, Action::Copy].map(Btn::Act), true);
    let w = x + pad;
    let mut h = cell + 2 * pad;
    if let Some(t) = tool {
        let (mut x, y) = (pad, h);
        if t == Tool::Shape {
            row(&mut x, y, cell, &[Btn::Ellipse(false), Btn::Ellipse(true)], false);
        }
        if t == Tool::Mosaic {
            row(&mut x, y, cell, &[Kind::Smear, Kind::Mosaic, Kind::Smudge].map(Btn::Hide), false);
        }
        let colored = t != Tool::Mosaic;
        row(&mut x, y, cell, &[0, 1, 2].map(Btn::Size), !colored);
        if colored {
            row(&mut x, y, px(26.0), &COLORS.map(Btn::Color), true);
        }
        h += cell + pad;
    }
    (l.w, l.h) = (w, h);
    l
}

pub fn draw(l: &Layout, s: &State, scale: f32) -> Option<Dib> {
    let mut d = Dib::new(l.w, l.h)?;
    unsafe {
        fill(d.dc, &d.bounds(), PANEL);
        for r in &l.lines {
            fill(d.dc, r, 0x4A5058);
        }
    }
    for (r, b) in &l.items {
        let on = match *b {
            Btn::Tool(t) => s.tool == Some(t),
            Btn::Ellipse(e) => s.style.ellipse == e,
            Btn::Hide(k) => s.style.hide == k,
            Btn::Size(i) => s.style.size == PRESETS[i],
            Btn::Color(c) => s.style.color == c,
            _ => false,
        };
        if on {
            unsafe {
                fill(d.dc, &r.inflate(-(2.0 * scale) as i32), ACCENT);
            }
        }
        let faint = (*b == Btn::Undo && !s.can_undo) || (*b == Btn::Redo && !s.can_redo);
        icon(&mut d, r, *b, if faint { FAINT } else { INK }, scale);
    }
    Some(d)
}

/// Icons are described on a 24 x 24 grid centered in the button.
fn icon(d: &mut Dib, r: &R, b: Btn, ink: u32, scale: f32) {
    let u = 0.85 * scale;
    let c = ((r.l + r.r) as f32 / 2.0, (r.t + r.b) as f32 / 2.0);
    let at = |x: f32, y: f32| (c.0 + (x - 12.0) * u, c.1 + (y - 12.0) * u);
    let mut m = Mask::new(*r);
    let w = 0.8 * scale;
    let mut path = |p: &[(f32, f32)]| m.path(&p.iter().map(|q| at(q.0, q.1)).collect::<Vec<_>>(), w);
    let square = |l: f32, t: f32, r: f32, b: f32| [(l, t), (r, t), (r, b), (l, b), (l, t)];
    match b {
        Btn::Tool(Tool::Shape) => {
            path(&square(3.0, 4.0, 15.0, 14.0));
            path(&ellipse((15.5, 15.0), 5.5, 5.5));
        }
        Btn::Tool(Tool::Arrow) => {
            path(&[(4.0, 20.0), (19.5, 4.5)]);
            path(&[(11.0, 4.5), (19.5, 4.5), (19.5, 13.0)]);
        }
        Btn::Tool(Tool::Pen) => {
            path(&[(4.0, 20.0), (5.5, 14.5), (16.5, 3.5), (20.5, 7.5), (9.5, 18.5), (4.0, 20.0)]);
            path(&[(13.5, 6.5), (17.5, 10.5)]);
        }
        Btn::Tool(Tool::Mosaic) => {
            path(&square(4.0, 4.0, 20.0, 20.0));
            for (l, t) in [(4.0, 4.0), (12.0, 12.0)] {
                m.polygon(&[at(l, t), at(l + 8.0, t), at(l + 8.0, t + 8.0), at(l, t + 8.0)]);
            }
        }
        Btn::Tool(Tool::Text) => {
            path(&[(5.0, 7.5), (5.0, 4.5), (19.0, 4.5), (19.0, 7.5)]);
            path(&[(12.0, 4.5), (12.0, 20.0)]);
            path(&[(9.0, 20.0), (15.0, 20.0)]);
        }
        Btn::Tool(Tool::Number) => {
            path(&ellipse((12.0, 12.0), 8.5, 8.5));
            path(&[(10.0, 9.5), (12.5, 7.5), (12.5, 16.5)]);
        }
        Btn::Undo | Btn::Redo => {
            let f = |p: &[(f32, f32)]| -> Vec<(f32, f32)> {
                p.iter().map(|q| if b == Btn::Redo { (24.0 - q.0, q.1) } else { *q }).collect()
            };
            path(&f(&[(8.5, 4.5), (4.0, 9.0), (8.5, 13.5)]));
            path(&f(&[(4.0, 9.0), (15.0, 9.0), (18.5, 10.5), (20.0, 14.0), (18.5, 17.5), (15.0, 19.0), (9.0, 19.0)]));
        }
        Btn::Act(Action::Cancel) => {
            path(&[(5.5, 5.5), (18.5, 18.5)]);
            path(&[(18.5, 5.5), (5.5, 18.5)]);
        }
        Btn::Act(Action::Save) => {
            path(&[(12.0, 3.5), (12.0, 15.0)]);
            path(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]);
            path(&[(4.0, 16.0), (4.0, 20.0), (20.0, 20.0), (20.0, 16.0)]);
        }
        Btn::Act(Action::Pin) => {
            path(&ellipse((12.0, 8.5), 5.0, 5.0));
            path(&[(12.0, 13.5), (12.0, 21.0)]);
        }
        Btn::Act(Action::Copy) => {
            path(&square(8.5, 8.5, 20.0, 20.0));
            path(&[(4.0, 15.5), (4.0, 4.0), (15.5, 4.0)]);
        }
        Btn::Act(Action::Run(_)) => {
            // Lines of text in a viewfinder.
            for (x, y, dx, dy) in [(3.5, 3.5, 1.0, 1.0), (20.5, 3.5, -1.0, 1.0), (3.5, 20.5, 1.0, -1.0), (20.5, 20.5, -1.0, -1.0)] {
                path(&[(x + 4.5 * dx, y), (x, y), (x, y + 4.5 * dy)]);
            }
            for (y, end) in [(8.5, 16.5), (12.0, 16.5), (15.5, 13.0)] {
                path(&[(7.5, y), (end, y)]);
            }
        }
        Btn::Ellipse(false) => path(&square(4.0, 6.0, 20.0, 18.0)),
        Btn::Hide(Kind::Mosaic) => {
            // A dashed rectangle.
            for (a, b) in [(4.0, 8.0), (10.5, 13.5), (16.0, 20.0)] {
                path(&[(a, 5.0), (b, 5.0)]);
                path(&[(a, 19.0), (b, 19.0)]);
            }
            for (a, b) in [(5.0, 8.5), (10.5, 13.5), (15.5, 19.0)] {
                path(&[(4.0, a), (4.0, b)]);
                path(&[(20.0, a), (20.0, b)]);
            }
        }
        Btn::Hide(Kind::Smudge) => {
            // A dab that leaves streaks.
            for (y, x) in [(7.5, 8.0), (12.0, 3.5), (16.5, 6.0)] {
                path(&[(x, y), (15.0, y)]);
            }
            let p = at(16.0, 12.0);
            m.line(p, p, 5.0 * u);
        }
        Btn::Hide(Kind::Smear) => {
            let p: Vec<_> = [(5.5, 16.0), (9.0, 8.0), (14.5, 16.0), (18.5, 8.0)].map(|q| at(q.0, q.1)).into();
            m.path(&p, 2.4 * scale);
        }
        Btn::Hide(_) => {}
        Btn::Ellipse(true) => path(&ellipse((12.0, 12.0), 8.5, 6.5)),
        Btn::Size(i) => m.line(c, c, [2.5, 4.5, 7.0][i.min(2)] * scale),
        Btn::Color(color) => {
            m.line(c, c, 8.0 * scale);
            m.blend(d, 0xFFFFFF);
            let mut inner = Mask::new(*r);
            inner.line(c, c, 7.0 * scale);
            return inner.blend(d, color);
        }
    }
    m.blend(d, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_fit_and_never_overlap() {
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            for tool in std::iter::once(None).chain(TOOLS.map(Some)) {
                let l = layout(tool, scale, 2);
                let all = R::new(0, 0, l.w, l.h);
                for (i, (a, b)) in l.items.iter().enumerate() {
                    assert_eq!(a.intersect(&all), *a, "{b:?} at {scale}");
                    for (c, _) in &l.items[i + 1..] {
                        assert!(a.intersect(c).is_empty(), "{b:?} at {scale}");
                    }
                }
            }
        }
    }
}
