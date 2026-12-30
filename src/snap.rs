//! Finds areas in the screenshot that look like boxes, which the user may want
//! to capture. Only the picture is analyzed, so this works
//! for web pages and images, and no other program is ever asked anything.

use crate::geom::R;

/// A straight edge between pixel `at - 1` and pixel `at`, reaching from `a` to `b`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seg {
    at: i32,
    a: i32,
    b: i32,
}

/// All long straight edges of a picture.
pub struct Edges {
    across: Vec<Seg>,
    down: Vec<Seg>,
    scale: f32,
}

/// Smallest brightness step that counts as an edge.
const STEP: i16 = 6;
/// Edges looked at in each direction, nearest first.
const REACH: usize = 24;

pub fn brightness(px: &[u32]) -> Vec<u8> {
    px.iter().map(|p| (((p >> 16 & 255) * 2 + (p >> 8 & 255) * 5 + (p & 255)) >> 3) as u8).collect()
}

/// 1 where `b` is brighter than `a`, 2 where it is darker, else 0. Keeping the
/// direction apart rules out textures, where it changes from pixel to pixel.
fn compare(a: &[u8], b: &[u8], out: &mut [u8]) {
    for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
        let d = *b as i16 - *a as i16;
        *o = (d >= STEP) as u8 | ((d <= -STEP) as u8) << 1;
    }
}

impl Edges {
    pub fn find(gray: &[u8], w: usize, h: usize, scale: f32) -> Edges {
        let mut e = Edges { across: Vec::new(), down: Vec::new(), scale };
        if w < 2 || h < 2 || gray.len() < w * h {
            return e;
        }
        let long = |v: f32| (v * scale) as usize;
        let (min_across, min_down) = (long(24.0), long(12.0));
        let row = |y: usize| &gray[y * w..][..w];
        let mut line = vec![0u8; w];
        for y in 1..h {
            compare(row(y - 1), row(y), &mut line);
            runs(&line, min_across, |a, b| e.across.push(Seg { at: y as i32, a, b }));
        }
        // Columns are followed row by row, touching only those that change.
        let (mut old, mut start) = (vec![0u8; w], vec![0u32; w]);
        for y in 0..=h {
            if y < h {
                compare(&row(y)[..w - 1], &row(y)[1..], &mut line[1..]);
                line[0] = 0;
            } else {
                line.fill(0);
            }
            for (i, (new, was)) in line.chunks(16).zip(old.chunks_mut(16)).enumerate() {
                if new == &was[..] {
                    continue;
                }
                for (j, (n, o)) in new.iter().zip(was).enumerate().filter(|(_, (n, o))| *n != &**o) {
                    let x = i * 16 + j;
                    if *o != 0 && y - start[x] as usize >= min_down {
                        e.down.push(Seg { at: x as i32, a: start[x] as i32, b: y as i32 });
                    }
                    start[x] = y as u32;
                    *o = *n;
                }
            }
        }
        e
    }

    pub fn len(&self) -> usize {
        self.across.len() + self.down.len()
    }

    /// Boxes around `p` inside `outer`, smallest first. The smallest may be
    /// bounded by lines that run on, like a table cell; the others have to be
    /// boxes in their own right, or every group of cells would be offered.
    pub fn boxes(&self, p: (i32, i32), outer: &R) -> Vec<R> {
        let px = |v: f32| (v * self.scale).round() as i32;
        let (tol, min) = (px(10.0), px(20.0));
        let line = px(2.0).max(2);
        // The sides of `outer` count as edges too.
        let side = |all: &[Seg], x: i32, y: i32, lo: Seg, hi: Seg| {
            let (mut before, mut after) = (vec![lo], vec![hi]);
            for s in all.iter().filter(|s| s.a <= y && y < s.b && s.at > lo.at && s.at < hi.at) {
                if s.at <= x { &mut before } else { &mut after }.push(*s);
            }
            (nearest(before, x, line), nearest(after, x, line))
        };
        let (l, t, r, b) = (outer.l, outer.t, outer.r, outer.b);
        let seg = |at, a, b| Seg { at, a, b };
        let (lefts, rights) = side(&self.down, p.0, p.1, seg(l, t, b), seg(r, t, b));
        let (tops, bottoms) = side(&self.across, p.1, p.0, seg(t, l, r), seg(b, l, r));
        // Rounded corners leave a gap, hence the tolerance.
        let starts = |s: &Seg, at: i32| s.a <= at + tol;
        let ends = |s: &Seg, at: i32| s.b >= at - tol;
        // A side of `outer` may always run on.
        let own_start = |s: &Seg, at: i32, edge: bool| edge || s.a >= at - tol;
        let own_end = |s: &Seg, at: i32, edge: bool| edge || s.b <= at + tol;
        let mut tight: Option<R> = None;
        let mut own = Vec::new();
        for l in &lefts {
            for t in tops.iter().filter(|t| starts(t, l.at) && starts(l, t.at)) {
                let (le, te) = (l.at == outer.l, t.at == outer.t);
                let own_lt = own_start(l, t.at, le) && own_start(t, l.at, te);
                for r in rights.iter().filter(|r| r.at - l.at >= min && ends(t, r.at) && starts(r, t.at)) {
                    let re = r.at == outer.r;
                    let own_ltr = own_lt && own_end(t, r.at, te) && own_start(r, t.at, re);
                    for (i, b) in bottoms
                        .iter()
                        .filter(|b| b.at - t.at >= min && starts(b, l.at) && ends(b, r.at) && ends(l, b.at) && ends(r, b.at))
                        .enumerate()
                    {
                        let found = R::new(l.at, t.at, r.at, b.at);
                        if i == 0 && tight.is_none_or(|t| area(&found) < area(&t)) {
                            tight = Some(found);
                        }
                        if !own_ltr {
                            break;
                        }
                        let be = b.at == outer.b;
                        if own_start(b, l.at, be) && own_end(b, r.at, be) && own_end(l, b.at, le) && own_end(r, b.at, re) {
                            own.push(found);
                        }
                    }
                }
            }
        }
        let mut all: Vec<R> = tight.into_iter().chain(own).collect();
        all.sort_by_key(area);
        // Of boxes that are practically the same keep the outermost one.
        let near = px(4.0);
        let same = |a: &R, b: &R| {
            [a.l - b.l, a.t - b.t, a.r - b.r, a.b - b.b].iter().all(|d| d.abs() <= near)
        };
        let mut out: Vec<R> = Vec::new();
        for r in all.into_iter().filter(|r| !same(r, outer)) {
            match out.last_mut() {
                Some(last) if same(last, &r) => *last = r,
                _ => out.push(r),
            }
        }
        out
    }
}

fn area(r: &R) -> i64 {
    r.w() as i64 * r.h() as i64
}

/// Sorted by distance from `x`. The two edges of a thin line become one, at the
/// far side, so that a box includes its border.
fn nearest(mut v: Vec<Seg>, x: i32, line: i32) -> Vec<Seg> {
    v.sort_by_key(|s| (s.at - x).abs());
    let mut out: Vec<Seg> = Vec::new();
    let mut from = 0;
    for s in v {
        let full = out.len() == REACH;
        match out.last_mut() {
            Some(o) if (s.at - from).abs() <= line => {
                *o = Seg { at: s.at, a: o.a.min(s.a), b: o.b.max(s.b) };
            }
            _ if full => break,
            _ => {
                from = s.at;
                out.push(s);
            }
        }
    }
    out
}

/// Calls `f` for every stretch of equal, non-zero values of at least `min`.
fn runs(line: &[u8], min: usize, mut f: impl FnMut(i32, i32)) {
    let (mut x, mut start) = (0, 0);
    while x < line.len() {
        let c = line[start];
        while line.get(x..x + 16).is_some_and(|s| s == [c; 16]) {
            x += 16;
        }
        while x < line.len() && line[x] == c {
            x += 1;
        }
        if c != 0 && x - start >= min {
            f(start as i32, x as i32);
        }
        start = x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: i32 = 800;
    const H: i32 = 600;
    const ALL: R = R { l: 0, t: 0, r: W, b: H };

    struct Pic(Vec<u8>);

    impl Pic {
        fn new() -> Pic {
            Pic(vec![250; (W * H) as usize])
        }
        fn fill(&mut self, r: R, c: u8) -> &mut Pic {
            for y in r.t..r.b {
                self.0[(y * W + r.l) as usize..(y * W + r.r) as usize].fill(c);
            }
            self
        }
        fn frame(&mut self, r: R, c: u8) -> &mut Pic {
            for f in r.inflate(-1).frame(1) {
                self.fill(f, c);
            }
            self
        }
        fn boxes(&self, p: (i32, i32)) -> Vec<R> {
            Edges::find(&self.0, W as usize, H as usize, 1.0).boxes(p, &ALL)
        }
    }

    #[test]
    fn finds_nested_boxes_including_their_borders() {
        let (big, small) = (R::new(100, 100, 700, 500), R::new(200, 200, 320, 232));
        let mut p = Pic::new();
        p.frame(big, 220).frame(small, 100);
        assert_eq!(p.boxes((250, 210)), [small, big]);
        assert_eq!(p.boxes((500, 400)), [big]);
        assert_eq!(p.boxes((50, 50)), []);
    }

    #[test]
    fn finds_filled_boxes_with_faint_contrast_and_round_corners() {
        let r = R::new(300, 200, 500, 280);
        let mut p = Pic::new();
        p.fill(r, 243);
        for i in 0..8 {
            for (x, y) in [(r.l, r.t + i), (r.r - 8 + i, r.t + i), (r.l, r.b - 1 - i), (r.r - 8 + i, r.b - 1 - i)] {
                p.fill(R::new(x, y, x + 8 - i, y + 1), 250);
            }
        }
        assert_eq!(p.boxes((400, 240)), [r]);
    }

    #[test]
    fn a_table_offers_the_cell_and_the_table() {
        let mut p = Pic::new();
        for i in 0..=5 {
            p.fill(R::new(100, 100 + i * 40, 601, 101 + i * 40), 180);
            p.fill(R::new(100 + i * 100, 100, 101 + i * 100, 301), 180);
        }
        assert_eq!(p.boxes((250, 200)), [R::new(200, 180, 301, 221), R::new(100, 100, 601, 301)]);
    }

    #[test]
    fn one_line_splits_the_window() {
        let mut p = Pic::new();
        p.fill(R::new(0, 60, W, 61), 200);
        assert_eq!(p.boxes((400, 30)), [R::new(0, 0, W, 61)]);
        assert_eq!(p.boxes((400, 300)), [R::new(0, 60, W, H)]);
    }

    #[test]
    fn noise_is_not_a_box() {
        let mut p = Pic::new();
        let mut s = 1u32;
        for v in p.0.iter_mut() {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = (s >> 24) as u8;
        }
        assert_eq!(p.boxes((400, 300)), []);
    }

    #[test]
    fn runs_of_every_length_and_position() {
        for a in 0..40 {
            for b in a + 1..70 {
                let mut line = [0u8; 70];
                line[a..b].fill(1);
                line[b..].fill(2);
                let mut got = Vec::new();
                runs(&line, 1, |a, b| got.push((a, b)));
                let mut want = vec![(a as i32, b as i32), (b as i32, 70)];
                want.retain(|r| r.0 < r.1);
                assert_eq!(got, want);
            }
        }
    }
}
