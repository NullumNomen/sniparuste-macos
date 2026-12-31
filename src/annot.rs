//! Annotation shapes and the small anti-aliased rasterizer that draws them.

use crate::canvas::{clipped, measure, text, text_block, Dib, Font};
use crate::geom::R;

type P = (f32, f32);

/// Smaller mosaic blocks would leave text readable.
pub const MIN_BLOCK: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Mosaic,
    /// Mosaic painted along a freehand stroke.
    Smear,
    /// Colors dragged along a freehand stroke, with soft edges.
    Smudge,
    Text,
    Number,
}

/// One dab of the smudge brush.
#[derive(Clone, Copy, Debug)]
struct Dab {
    at: (i32, i32),
    color: u32,
}

/// The dabs of a smudge. They depend only on the untouched screenshot and the
/// points so far, so that new points never change what is there already.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    dabs: Vec<Dab>,
    /// The brush radius and the number of points this was made for.
    size: f32,
    used: usize,
    /// The color on the brush, and the way to go until the next dab.
    color: Option<[f32; 3]>,
    left: f32,
}

impl Trail {
    fn dab(&mut self, shot: &Dib, p: P) {
        let at = (p.0.round() as i32, p.1.round() as i32);
        if let Some(c) = average(shot, &R::from_points(at, at).inflate((self.size * 0.7) as i32)) {
            let old = self.color.unwrap_or(c);
            self.color = Some([0, 1, 2].map(|i| old[i] + (c[i] - old[i]) * 0.15));
        }
        let c = self.color.unwrap_or_default().map(|v| v.round() as u32);
        self.dabs.push(Dab { at, color: c[0] << 16 | c[1] << 8 | c[2] });
    }

    fn extend(&mut self, shot: &Dib, pts: &[(i32, i32)], size: f32) {
        if self.size != size || self.used > pts.len() {
            *self = Trail { size, ..Trail::default() };
        }
        let step = (size / 8.0).max(0.5);
        for i in self.used..pts.len() {
            let b = (pts[i].0 as f32, pts[i].1 as f32);
            if i == 0 {
                // Enough for a single click to hide what is there.
                (0..8).for_each(|_| self.dab(shot, b));
                self.left = step;
                continue;
            }
            if pts[i] == pts[i - 1] {
                // The end of a stroke, which has to hide as much as the rest.
                // In the same color, or the shape of the brush would show.
                let last = self.dabs[self.dabs.len() - 1];
                self.dabs.extend([Dab { at: pts[i], ..last }; 4]);
                continue;
            }
            let a = (pts[i - 1].0 as f32, pts[i - 1].1 as f32);
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            let mut t = self.left;
            while t <= len {
                self.dab(shot, (a.0 + (b.0 - a.0) * t / len, a.1 + (b.1 - a.1) * t / len));
                t += step;
            }
            self.left = t - len;
        }
        self.used = pts.len();
    }
}

/// The average color of the part of `area` that there is.
fn average(shot: &Dib, area: &R) -> Option<[f32; 3]> {
    let r = area.intersect(&shot.bounds());
    if r.is_empty() {
        return None;
    }
    let (w, px, mut sum) = (shot.w as usize, shot.pixels(), [0u64; 3]);
    for y in r.t..r.b {
        let mut line = [0u32; 3];
        for p in &px[y as usize * w + r.l as usize..][..r.w() as usize] {
            line[0] += p >> 16 & 0xFF;
            line[1] += p >> 8 & 0xFF;
            line[2] += p & 0xFF;
        }
        (0..3).for_each(|i| sum[i] += line[i] as u64);
    }
    Some(sum.map(|s| s as f32 / (r.w() * r.h()) as f32))
}

/// Draws dabs with a flat middle and a soft edge. The middle has to be strong
/// enough that nothing remains after one pass of the brush.
fn draw_dabs(d: &mut Dib, at: (i32, i32), dabs: &[Dab], size: f32, clip: &R) {
    let (w, reach, k) = (d.w as usize, size.ceil() as i32, 1.0 / (size * size));
    let px = d.pixels_mut();
    for b in dabs {
        let r = R::from_points(b.at, b.at).inflate(reach).intersect(clip);
        if r.is_empty() {
            continue;
        }
        let (rb, g) = (b.color & 0xFF00FF, b.color & 0xFF00);
        for y in r.t..r.b {
            let dy = (y - b.at.1) as f32;
            let row = &mut px[(y - at.1) as usize * w + (r.l - at.0) as usize..][..r.w() as usize];
            for (i, p) in row.iter_mut().enumerate() {
                let dx = (r.l + i as i32 - b.at.0) as f32;
                let e = ((1.0 - (dx * dx + dy * dy) * k) * 1.2).clamp(0.0, 1.0);
                let a = (e * e * (3.0 - 2.0 * e) * 128.0 + 0.5) as u32;
                let n = 256 - a;
                *p = ((*p & 0xFF00FF) * n + rb * a + 0x800080) >> 8 & 0xFF00FF | ((*p & 0xFF00) * n + g * a + 0x8000) >> 8 & 0xFF00;
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Shape {
    pub kind: Kind,
    pub color: u32,
    /// Line width, font height, number or smudge radius or mosaic block, by kind.
    pub size: f32,
    pub pts: Vec<(i32, i32)>,
    pub text: String,
    /// Measured text size, kept up to date by `remeasure`.
    pub extent: (i32, i32),
    /// Grows with the picture; 1 as drawn.
    pub zoom: f32,
    /// Only for a smudge; kept up to date by `follow`.
    pub trail: Trail,
}

/// Coverage of one shape; overlapping parts never blend twice.
pub struct Mask {
    r: R,
    a: Vec<u8>,
}

impl Mask {
    pub fn new(r: R) -> Mask {
        let n = r.w().max(0) as usize * r.h().max(0) as usize;
        Mask { r, a: vec![0; n] }
    }

    fn cover(&mut self, area: R, f: impl Fn(P) -> f32) {
        let q = area.intersect(&self.r);
        if q.is_empty() {
            return;
        }
        for y in q.t..q.b {
            let row = (y - self.r.t) as usize * self.r.w() as usize;
            let cells = &mut self.a[row + (q.l - self.r.l) as usize..][..q.w() as usize];
            for (x, a) in (q.l..).zip(cells) {
                // Scrubbing over the same place covers it again and again.
                if *a < 255 {
                    let c = f((x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                    *a = (*a).max((c * 255.0) as u8);
                }
            }
        }
    }

    fn area(p: &[P], pad: f32) -> R {
        let lo = |f: fn(&P) -> f32| p.iter().map(f).fold(f32::MAX, f32::min);
        let hi = |f: fn(&P) -> f32| p.iter().map(f).fold(f32::MIN, f32::max);
        R::new(
            (lo(|p| p.0) - pad).floor() as i32,
            (lo(|p| p.1) - pad).floor() as i32,
            (hi(|p| p.0) + pad).ceil() as i32,
            (hi(|p| p.1) + pad).ceil() as i32,
        )
    }

    /// A round-ended line. Long lines go in pieces, so that a diagonal does not
    /// have to visit every pixel of its bounding box.
    pub fn line(&mut self, a: P, b: P, radius: f32) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let n = (dx.hypot(dy) / 48.0).ceil().max(1.0);
        for i in 0..n as i32 {
            let at = |t: f32| (a.0 + dx * t / n, a.1 + dy * t / n);
            let (s, e) = (at(i as f32), at(i as f32 + 1.0));
            let (vx, vy) = (e.0 - s.0, e.1 - s.1);
            let len2 = (vx * vx + vy * vy).max(1e-6);
            self.cover(Mask::area(&[s, e], radius + 1.0), |p| {
                let t = (((p.0 - s.0) * vx + (p.1 - s.1) * vy) / len2).clamp(0.0, 1.0);
                radius + 0.5 - (p.0 - s.0 - vx * t).hypot(p.1 - s.1 - vy * t)
            });
        }
    }

    pub fn path(&mut self, p: &[P], radius: f32) {
        if let [only] = p {
            self.line(*only, *only, radius);
        }
        // Newest first: while drawing, that part covers most of the clip.
        for w in p.windows(2).rev() {
            self.line(w[0], w[1], radius);
        }
    }

    /// A filled convex polygon.
    pub fn polygon(&mut self, p: &[P]) {
        let n = p.len();
        let twice: f32 = (0..n).map(|i| p[i].0 * p[(i + 1) % n].1 - p[(i + 1) % n].0 * p[i].1).sum();
        let sign = twice.signum();
        self.cover(Mask::area(p, 1.0), |q| {
            (0..n)
                .map(|i| {
                    let (a, b) = (p[i], p[(i + 1) % n]);
                    let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                    sign * (ex * (q.1 - a.1) - ey * (q.0 - a.0)) / ex.hypot(ey).max(1e-3)
                })
                .fold(f32::MAX, f32::min)
                + 0.5
        });
    }

    fn hit(&self, x: i32, y: i32) -> bool {
        self.a[(y - self.r.t) as usize * self.r.w() as usize + (x - self.r.l) as usize] > 0
    }

    pub fn blend(&self, d: &mut Dib, color: u32) {
        self.blend_at(d, (0, 0), color);
    }

    /// The same if the corner of `d` is at `at`.
    fn blend_at(&self, d: &mut Dib, at: (i32, i32), color: u32) {
        let (w, r) = (d.w as usize, self.r);
        if self.a.is_empty() {
            return;
        }
        let px = d.pixels_mut();
        for (i, row) in self.a.chunks_exact(r.w() as usize).enumerate() {
            let out = &mut px[((r.t - at.1) as usize + i) * w + (r.l - at.0) as usize..][..r.w() as usize];
            for (o, a) in out.iter_mut().zip(row) {
                if *a > 0 {
                    *o = mix(*o, color, *a as u32);
                }
            }
        }
    }
}

/// Blends `c` over `base`; `a` runs from 0 to 255.
pub fn mix(base: u32, c: u32, a: u32) -> u32 {
    let ch = |s: u32| (((base >> s & 0xFF) * (255 - a) + (c >> s & 0xFF) * a + 127) / 255) << s;
    ch(16) | ch(8) | ch(0)
}

pub fn ellipse(c: P, rx: f32, ry: f32) -> Vec<P> {
    let n = ((rx.max(ry) * 0.8) as usize).clamp(24, 360);
    (0..=n)
        .map(|i| {
            let (s, k) = (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
            (c.0 + rx * k, c.1 + ry * s)
        })
        .collect()
}

/// Rounds the corners of a hand-drawn line with quadratic curves.
fn smooth(p: &[P]) -> Vec<P> {
    if p.len() < 3 {
        return p.to_vec();
    }
    let mid = |a: P, b: P| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let mut out = vec![p[0]];
    for w in p.windows(3) {
        let (a, c, b) = (mid(w[0], w[1]), w[1], mid(w[1], w[2]));
        for i in 0..=4 {
            let t = i as f32 / 4.0;
            let k = |a: f32, c: f32, b: f32| (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * c + t * t * b;
            out.push((k(a.0, c.0, b.0), k(a.1, c.1, b.1)));
        }
    }
    out.push(p[p.len() - 1]);
    out
}

/// Replaces `area` with blocks averaged from the untouched screenshot, so no
/// original pixel shows through. With a mask, only pixels it touches change;
/// they change fully, because soft edges would let the original through.
fn mosaic(d: &mut Dib, at: (i32, i32), shot: &Dib, area: &R, block: i32, mask: Option<&Mask>) {
    let all = shot.bounds();
    let (w, src, wide) = (shot.w as usize, shot.pixels(), d.w as usize);
    let px = d.pixels_mut();
    for by in area.t.div_euclid(block)..=(area.b - 1).div_euclid(block) {
        for bx in area.l.div_euclid(block)..=(area.r - 1).div_euclid(block) {
            let cell = R::new(bx * block, by * block, (bx + 1) * block, (by + 1) * block).intersect(&all);
            let out = cell.intersect(area);
            let any = |m: &Mask| (out.t..out.b).any(|y| (out.l..out.r).any(|x| m.hit(x, y)));
            if !mask.map_or(true, any) {
                continue;
            }
            let mut sum = [0u32; 3];
            for y in cell.t..cell.b {
                for p in &src[y as usize * w + cell.l as usize..][..cell.w() as usize] {
                    sum[0] += p >> 16 & 0xFF;
                    sum[1] += p >> 8 & 0xFF;
                    sum[2] += p & 0xFF;
                }
            }
            let n = (cell.w() * cell.h()).max(1) as u32;
            let c = (sum[0] / n) << 16 | (sum[1] / n) << 8 | sum[2] / n;
            for y in out.t..out.b {
                let row = &mut px[(y - at.1) as usize * wide + (out.l - at.0) as usize..][..out.w() as usize];
                match mask {
                    None => row.fill(c),
                    Some(m) => {
                        for (x, p) in (out.l..).zip(row) {
                            if m.hit(x, y) {
                                *p = c;
                            }
                        }
                    }
                }
            }
        }
    }
}

impl Shape {
    /// Follows the mouse freely instead of spanning two points.
    pub fn is_stroke(&self) -> bool {
        matches!(self.kind, Kind::Pen | Kind::Smear | Kind::Smudge)
    }

    /// How far the drawing reaches from the points of a stroke.
    fn reach(&self) -> f32 {
        match self.kind {
            Kind::Smear => self.size * 1.5,
            Kind::Smudge => self.size,
            _ => self.size / 2.0,
        }
    }

    /// Lets the smudge catch up with its points and its size.
    pub fn follow(&mut self, shot: &Dib) {
        if self.kind == Kind::Smudge {
            self.trail.extend(shot, &self.pts, self.size);
        }
    }

    /// Adds a point to a smudge and draws only what is new, which costs the
    /// same however long the stroke is. Returns the area that changed.
    pub fn smudge_to(&mut self, p: (i32, i32), d: &mut Dib, at: (i32, i32), shot: &Dib) -> R {
        let from = self.pts[self.pts.len() - 1];
        self.pts.push(p);
        let old = self.trail.dabs.len();
        self.follow(shot);
        let area = R::new(from.0.min(p.0), from.1.min(p.1), from.0.max(p.0) + 1, from.1.max(p.1) + 1);
        let area = area.inflate(self.size as i32 + 2).intersect(&d.bounds().offset(at.0, at.1));
        draw_dabs(d, at, &self.trail.dabs[old..], self.size, &area);
        area
    }

    /// The only area that changes when a point is added to a stroke: the curve
    /// is fixed up to the middle of the last but one segment.
    pub fn tail(&self) -> R {
        let last = &self.pts[self.pts.len().saturating_sub(4)..];
        last.iter()
            .map(|p| R::from_points(*p, *p))
            .reduce(|a, b| R::new(a.l.min(b.l), a.t.min(b.t), a.r.max(b.r), a.b.max(b.b)))
            .unwrap_or_default()
            .inflate(self.reach() as i32 + 2)
    }

    fn head(&self) -> f32 {
        self.size * 3.2 + 6.0 * self.zoom
    }

    pub fn bounds(&self) -> R {
        let b = self.pts.iter().fold(R::from_points(self.pts[0], self.pts[0]), |r, p| {
            R::new(r.l.min(p.0), r.t.min(p.1), r.r.max(p.0 + 1), r.b.max(p.1 + 1))
        });
        match self.kind {
            Kind::Mosaic => b,
            Kind::Arrow => b.inflate(self.head() as i32 + 2),
            Kind::Number => b.inflate(self.size as i32 + 2),
            // Room for the caret and for glyphs that overhang their cell.
            Kind::Text => R::new(b.l, b.t, b.l + self.extent.0, b.t + self.extent.1).inflate(self.size as i32 / 2 + 2),
            _ => b.inflate(self.reach() as i32 + 2),
        }
    }

    pub fn remeasure(&mut self) {
        // The space gives an empty last line its height.
        self.extent = measure(&Font::new(self.size as i32), &format!("{} ", self.text));
    }

    pub fn caret(&self) -> R {
        let font = Font::new(self.size as i32);
        let last = self.text.rsplit('\n').next().unwrap_or("");
        let x = self.pts[0].0 + if last.is_empty() { 0 } else { measure(&font, last).0 };
        let line = measure(&font, " ").1;
        let b = self.pts[0].1 + self.extent.1;
        R::new(x, b - line, x + (self.size as i32 / 12).max(1), b)
    }

    /// The same on a picture `k` times as large. What a mosaic hides stays
    /// hidden: its blocks do not get too fine and its area rounds outwards.
    pub fn scaled(&self, k: f32) -> Shape {
        let mut s = Shape { size: self.size * k, zoom: self.zoom * k, trail: Trail::default(), ..self.clone() };
        for p in &mut s.pts {
            let at = |v: i32| ((v as f32 + 0.5) * k).floor() as i32;
            *p = (at(p.0), at(p.1));
        }
        match s.kind {
            Kind::Mosaic => {
                let b = self.bounds();
                let (lo, hi) = (|v: i32| (v as f32 * k).floor() as i32, |v: i32| (v as f32 * k).ceil() as i32);
                s.pts = vec![(lo(b.l), lo(b.t)), (hi(b.r) - 1, hi(b.b) - 1)];
                s.size = s.size.max(MIN_BLOCK);
            }
            Kind::Smear => s.size = s.size.max(MIN_BLOCK),
            Kind::Text => {
                s.pts = self.pts.iter().map(|p| ((p.0 as f32 * k).round() as i32, (p.1 as f32 * k).round() as i32)).collect();
                s.remeasure();
            }
            _ => {}
        }
        s
    }

    /// Too small to have been drawn on purpose.
    pub fn is_stray(&self) -> bool {
        let (a, b) = (self.pts[0], self.pts[self.pts.len() - 1]);
        match self.kind {
            Kind::Pen | Kind::Smear | Kind::Smudge | Kind::Number => false,
            Kind::Text => self.text.trim().is_empty(),
            _ => (a.0 - b.0).abs().max((a.1 - b.1).abs()) < 4,
        }
    }

    /// Draws the part inside `clip`, which must lie within the bitmap.
    pub fn draw(&self, d: &mut Dib, shot: &Dib, clip: &R) {
        self.draw_at(d, (0, 0), shot, clip);
    }

    /// The same if `d` is only a part of the picture, with its corner at `at`.
    /// All else, `clip` too, still counts from the corner of the picture.
    pub fn draw_at(&self, d: &mut Dib, at: (i32, i32), shot: &Dib, clip: &R) {
        let area = self.bounds().intersect(clip);
        if area.is_empty() {
            return;
        }
        let f = |p: &(i32, i32)| (p.0 as f32 + 0.5, p.1 as f32 + 0.5);
        let (a, b) = (f(&self.pts[0]), f(&self.pts[self.pts.len() - 1]));
        let half = self.size / 2.0;
        match self.kind {
            Kind::Mosaic => return mosaic(d, at, shot, &area, self.size as i32, None),
            Kind::Text => return self.draw_text(d, at, clip, &self.text, self.color, None),
            Kind::Smudge => {
                let t = &self.trail;
                if t.used == self.pts.len() && t.size == self.size {
                    return draw_dabs(d, at, &t.dabs, self.size, &area);
                }
                let mut t = Trail::default();
                t.extend(shot, &self.pts, self.size);
                return draw_dabs(d, at, &t.dabs, self.size, &area);
            }
            _ => {}
        }
        let mut m = Mask::new(area);
        match self.kind {
            Kind::Rect => m.path(&[a, (b.0, a.1), b, (a.0, b.1), a], half),
            Kind::Ellipse => {
                let c = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                m.path(&ellipse(c, (b.0 - a.0).abs() / 2.0, (b.1 - a.1).abs() / 2.0), half);
            }
            Kind::Pen | Kind::Smear => m.path(&smooth(&self.pts.iter().map(f).collect::<Vec<_>>()), self.reach()),
            Kind::Arrow => {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = dx.hypot(dy).max(1.0);
                let (ux, uy) = (dx / len, dy / len);
                let h = self.head().min(len);
                let base = (b.0 - ux * h, b.1 - uy * h);
                let s = h * 0.5;
                // The shaft ends inside the head so its round end stays hidden.
                m.line(a, (b.0 - ux * h * 0.7, b.1 - uy * h * 0.7), half.min(s * 0.6));
                m.polygon(&[b, (base.0 - uy * s, base.1 + ux * s), (base.0 + uy * s, base.1 - ux * s)]);
            }
            Kind::Number => m.line(a, a, self.size),
            Kind::Mosaic | Kind::Smudge | Kind::Text => {}
        }
        if self.kind == Kind::Smear {
            return mosaic(d, at, shot, &area, self.size as i32, Some(&m));
        }
        m.blend_at(d, at, self.color);
        if self.kind == Kind::Number {
            let r = R::from_points(self.pts[0], self.pts[0]).inflate(self.size as i32);
            // White or black digits, whichever reads better on the color.
            let luma = (self.color >> 16 & 0xFF) * 3 + (self.color >> 8 & 0xFF) * 6 + (self.color & 0xFF);
            let ink = if luma > 1700 { 0x202020 } else { 0xFFFFFF };
            self.draw_text(d, at, clip, &self.text, ink, Some(r));
        }
    }

    /// At the first point, or centered in `center`.
    fn draw_text(&self, d: &mut Dib, at: (i32, i32), clip: &R, s: &str, color: u32, center: Option<R>) {
        let font = Font::new((self.size * if center.is_some() { 1.15 } else { 1.0 }) as i32);
        unsafe {
            clipped(d.dc, &clip.offset(-at.0, -at.1), |dc| match center {
                Some(r) => text(dc, &font, &r.offset(-at.0, -at.1), s, color),
                None => text_block(dc, &font, (self.pts[0].0 - at.0, self.pts[0].1 - at.1), s, color),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(kind: Kind, pts: &[(i32, i32)], size: f32) -> Shape {
        let mut s = Shape { kind, color: 0xFF0000, size, pts: pts.to_vec(), text: "7".into(), extent: (0, 0), zoom: 1.0, trail: Trail::default() };
        s.remeasure();
        s
    }

    fn noise() -> Dib {
        let mut d = Dib::new(200, 160).unwrap();
        for (i, p) in d.pixels_mut().iter_mut().enumerate() {
            *p = (i as u32).wrapping_mul(2654435761) >> 8;
        }
        d
    }

    fn everything() -> Vec<Shape> {
        vec![
            shape(Kind::Rect, &[(20, 20), (150, 100)], 5.0),
            shape(Kind::Ellipse, &[(150, 100), (30, 30)], 4.0),
            shape(Kind::Arrow, &[(10, 140), (120, 30)], 6.0),
            shape(Kind::Pen, &[(5, 5), (60, 80), (90, 20), (190, 150)], 7.0),
            shape(Kind::Mosaic, &[(33, 41), (97, 88)], 10.0),
            shape(Kind::Smear, &[(40, 130), (90, 70), (170, 60)], 8.0),
            shape(Kind::Smudge, &[(30, 30), (80, 50), (60, 110)], 21.0),
            shape(Kind::Text, &[(70, 60)], 24.0),
            shape(Kind::Number, &[(120, 120)], 14.0),
        ]
    }

    /// Undo and live preview rely on this: nothing is drawn outside bounds().
    #[test]
    fn shapes_stay_inside_their_bounds() {
        let shot = noise();
        for s in everything() {
            let mut d = shot.crop(&shot.bounds()).unwrap();
            s.draw(&mut d, &shot, &shot.bounds());
            let (b, mut changed) = (s.bounds(), 0);
            for y in 0..d.h {
                for x in 0..d.w {
                    if d.get(x, y) != shot.get(x, y) {
                        assert!(b.contains((x, y)), "{:?} drew at {x},{y} outside {b:?}", s.kind);
                        changed += 1;
                    }
                }
            }
            assert!(changed > 20, "{:?} drew nothing", s.kind);
        }
    }

    /// Redrawing any part must give the same pixels as drawing it all at once.
    #[test]
    fn partial_redraw_matches_full_draw() {
        let shot = noise();
        let mut full = shot.crop(&shot.bounds()).unwrap();
        let mut parts = shot.crop(&shot.bounds()).unwrap();
        for s in everything() {
            s.draw(&mut full, &shot, &shot.bounds());
            // Many small tiles, so that clips miss parts of a shape in every way.
            for y in (0..160).step_by(13) {
                for x in (0..200).step_by(17) {
                    let tile = R::new(x, y, x + 17, y + 13).intersect(&shot.bounds());
                    s.draw(&mut parts, &shot, &tile);
                }
            }
            let same = full.pixels().iter().zip(parts.pixels()).all(|(a, b)| (a ^ b) & 0xFF_FFFF == 0);
            assert!(same, "{:?}", s.kind);
        }
    }

    #[test]
    fn scaled_shapes_cover_the_same_part() {
        let m = shape(Kind::Mosaic, &[(3, 5), (10, 9)], 10.0);
        for k in [0.3f32, 1.0, 2.5] {
            let (b, s) = (m.bounds(), m.scaled(k));
            let n = s.bounds();
            assert!(n.l as f32 <= b.l as f32 * k && n.t as f32 <= b.t as f32 * k, "{k}");
            assert!(n.r as f32 >= b.r as f32 * k && n.b as f32 >= b.b as f32 * k, "{k}");
            assert!(s.size >= MIN_BLOCK);
        }
        for s in everything() {
            let (one, two) = (s.scaled(1.0), s.scaled(2.0));
            assert_eq!((one.pts, one.size), (s.pts.clone(), s.size.max(if matches!(s.kind, Kind::Mosaic | Kind::Smear) { MIN_BLOCK } else { 0.0 })));
            assert!(two.bounds().w() as f32 > s.bounds().w() as f32 * 1.6, "{:?}", s.kind);
        }
    }

    #[test]
    fn mosaic_hides_detail() {
        let shot = noise();
        let mut d = shot.crop(&shot.bounds()).unwrap();
        shape(Kind::Mosaic, &[(0, 0), (199, 159)], 20.0).draw(&mut d, &shot, &shot.bounds());
        let mut colors: Vec<u32> = d.pixels().to_vec();
        colors.sort();
        colors.dedup();
        assert!(colors.len() <= 80);
    }

    /// Text and stripes at full contrast must vanish under one quick pass, and
    /// under a click; small differences are where blending could get stuck.
    #[test]
    fn smudge_hides_text_and_stripes() {
        for (size, stripes) in [(18.2f32, 0), (33.6, 0), (33.6, 2), (33.6, 5), (67.2, 12), (18.2, 3)] {
            let mut shot = Dib::new(700, 200).unwrap();
            for (i, p) in shot.pixels_mut().iter_mut().enumerate() {
                *p = if stripes > 0 && i % 700 / stripes % 2 == 0 { 0 } else { 0xFFFFFF };
            }
            if stripes == 0 {
                unsafe { text_block(shot.dc, &Font::new(26), (60, 85), "110101199003078888 身份证号码 Secret 42", 0) };
            }
            for pts in [vec![(60, 100), (350, 101), (640, 100), (640, 100)], vec![(350, 100)]] {
                let mut d = shot.copy().unwrap();
                shape(Kind::Smudge, &pts, size).draw(&mut d, &shot, &shot.bounds());
                let core = (size * 0.4) as i32;
                let (l, r) = (pts[0].0 - core, pts[pts.len() - 1].0 + core);
                // The color may drift slowly along the stroke, not across it
                // and not from one pixel to the next.
                let luma = |x, y| (d.get(x, y).unwrap() >> 8 & 0xFF) as i32;
                let mut worst = 0;
                for x in l..r - 4 {
                    let v = (100 - core..100 + core).flat_map(|y| [luma(x, y), luma(x + 4, y)]);
                    let (lo, hi) = v.fold((255, 0), |a, v| (a.0.min(v), a.1.max(v)));
                    worst = worst.max(hi - lo);
                }
                assert!(worst < 12, "radius {size}, stripes {stripes}, {} points: {worst}", pts.len());
            }
        }
    }

    /// Point by point, as while drawing, or all at once: the same pixels.
    #[test]
    fn smudge_grows_without_changing() {
        let shot = noise();
        let (at, part) = ((10, 20), R::new(10, 20, 190, 150));
        let mut d = shot.crop(&part).unwrap();
        let mut s = shape(Kind::Smudge, &[(50, 50)], 19.0);
        s.follow(&shot);
        s.draw_at(&mut d, at, &shot, &part);
        for i in 0..200 {
            let a = i as f32 * 0.3;
            let before = d.copy().unwrap();
            let r = s.smudge_to((100 + (a.cos() * 80.0) as i32, 80 + (a.sin() * i as f32 * 0.4) as i32), &mut d, at, &shot);
            for y in part.t..part.b {
                for x in part.l..part.r {
                    let q = (x - at.0, y - at.1);
                    assert!(r.contains((x, y)) || d.get(q.0, q.1) == before.get(q.0, q.1));
                }
            }
        }
        let mut whole = shot.copy().unwrap();
        s.trail = Trail::default();
        s.draw(&mut whole, &shot, &shot.bounds());
        let whole = whole.crop(&part).unwrap();
        assert!(d.pixels().iter().zip(whole.pixels()).all(|(a, b)| (a ^ b) & 0xFF_FFFF == 0));
    }

    /// The text tool starts out empty; that must be harmless.
    #[test]
    fn empty_text_draws_nothing() {
        let shot = noise();
        let mut d = shot.crop(&shot.bounds()).unwrap();
        let mut s = shape(Kind::Text, &[(50, 50)], 24.0);
        s.text.clear();
        s.remeasure();
        s.draw(&mut d, &shot, &shot.bounds());
        s.caret();
        assert!(d.pixels() == shot.pixels());
        assert_eq!(measure(&Font::new(20), ""), (0, 0));
    }

    #[test]
    fn off_screen_and_tiny_shapes_are_safe() {
        let shot = noise();
        let mut d = shot.crop(&shot.bounds()).unwrap();
        for k in [Kind::Rect, Kind::Ellipse, Kind::Arrow, Kind::Pen, Kind::Mosaic, Kind::Smear, Kind::Smudge, Kind::Text, Kind::Number] {
            for p in [[(-50, -50), (300, 300)], [(0, 0), (0, 0)], [(199, 159), (199, 159)], [(900, 900), (950, 950)]] {
                shape(k, &p, 9.0).draw(&mut d, &shot, &shot.bounds());
            }
        }
    }
}
