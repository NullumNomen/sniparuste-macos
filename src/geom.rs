//! Pure geometry, kept free of system calls so it can be unit tested.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct R {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

pub const LEFT: u8 = 1;
pub const TOP: u8 = 2;
pub const RIGHT: u8 = 4;
pub const BOTTOM: u8 = 8;
pub const INSIDE: u8 = 16;

impl R {
    pub fn new(l: i32, t: i32, r: i32, b: i32) -> R {
        R { l, t, r, b }
    }
    pub fn w(&self) -> i32 {
        self.r - self.l
    }
    pub fn h(&self) -> i32 {
        self.b - self.t
    }
    pub fn is_empty(&self) -> bool {
        self.w() <= 0 || self.h() <= 0
    }
    pub fn contains(&self, p: (i32, i32)) -> bool {
        p.0 >= self.l && p.0 < self.r && p.1 >= self.t && p.1 < self.b
    }
    pub fn inflate(&self, d: i32) -> R {
        R::new(self.l - d, self.t - d, self.r + d, self.b + d)
    }
    pub fn offset(&self, dx: i32, dy: i32) -> R {
        R::new(self.l + dx, self.t + dy, self.r + dx, self.b + dy)
    }
    pub fn intersect(&self, o: &R) -> R {
        R::new(self.l.max(o.l), self.t.max(o.t), self.r.min(o.r), self.b.min(o.b))
    }
    /// Rectangle covering both pixels, inclusive.
    pub fn from_points(a: (i32, i32), b: (i32, i32)) -> R {
        R::new(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0) + 1, a.1.max(b.1) + 1)
    }
    /// Shifts the rectangle inside `bounds` without resizing it.
    pub fn shift_into(&self, bounds: &R) -> R {
        let dx = (bounds.l - self.l).max(0) + (bounds.r - self.r).min(0);
        let dy = (bounds.t - self.t).max(0) + (bounds.b - self.b).min(0);
        self.offset(dx, dy)
    }
    /// Border strips of thickness `d` lying entirely outside the rectangle.
    pub fn frame(&self, d: i32) -> [R; 4] {
        [
            R::new(self.l - d, self.t - d, self.r + d, self.t),
            R::new(self.l - d, self.b, self.r + d, self.b + d),
            R::new(self.l - d, self.t, self.l, self.b),
            R::new(self.r, self.t, self.r + d, self.b),
        ]
    }
    pub fn handles(&self, half: i32) -> [R; 8] {
        let (mx, my) = ((self.l + self.r) / 2, (self.t + self.b) / 2);
        [
            (self.l, self.t),
            (mx, self.t),
            (self.r, self.t),
            (self.l, my),
            (self.r, my),
            (self.l, self.b),
            (mx, self.b),
            (self.r, self.b),
        ]
        .map(|(x, y)| R::new(x - half, y - half, x + half, y + half))
    }
}

/// Which part of the selection a point touches: edge bits, INSIDE, or 0.
pub fn hit(sel: &R, p: (i32, i32), tol: i32) -> u8 {
    if !sel.inflate(tol).contains(p) {
        return 0;
    }
    // On a tiny selection both edges are in reach, so take the closer one.
    let axis = |v: i32, lo: i32, hi: i32, lo_bit: u8, hi_bit: u8| {
        let (a, b) = ((v - lo).abs(), (v - hi).abs());
        if a.min(b) > tol {
            0
        } else if a < b {
            lo_bit
        } else {
            hi_bit
        }
    };
    let e = axis(p.0, sel.l, sel.r, LEFT, RIGHT) | axis(p.1, sel.t, sel.b, TOP, BOTTOM);
    if e == 0 {
        INSIDE
    } else {
        e
    }
}

/// Drags the given edges of `orig` to `p`; edges may cross over each other.
pub fn resize(orig: &R, edges: u8, p: (i32, i32), bounds: &R) -> R {
    let mut r = *orig;
    if edges & LEFT != 0 {
        r.l = p.0;
    }
    if edges & RIGHT != 0 {
        r.r = p.0;
    }
    if edges & TOP != 0 {
        r.t = p.1;
    }
    if edges & BOTTOM != 0 {
        r.b = p.1;
    }
    let mut n = R::new(r.l.min(r.r), r.t.min(r.b), r.l.max(r.r), r.t.max(r.b)).intersect(bounds);
    if n.w() < 1 {
        n.l = n.l.min(bounds.r - 1);
        n.r = n.l + 1;
    }
    if n.h() < 1 {
        n.t = n.t.min(bounds.b - 1);
        n.b = n.t + 1;
    }
    n
}

/// Below the selection, else above it, else inside its bottom edge.
pub fn place_toolbar(sel: &R, w: i32, h: i32, gap: i32, mon: &R) -> R {
    let t = if sel.b + gap + h <= mon.b {
        sel.b + gap
    } else if sel.t - gap - h >= mon.t {
        sel.t - gap - h
    } else {
        sel.b - gap - h
    };
    R::new(sel.r - w, t, sel.r, t + h).shift_into(mon)
}

/// Beside the cursor, flipped at monitor edges so it never covers the cursor.
pub fn place_magnifier(p: (i32, i32), w: i32, h: i32, gap: i32, mon: &R) -> R {
    let l = if p.0 + gap + w <= mon.r { p.0 + gap } else { p.0 - gap - w };
    let t = if p.1 + gap + h <= mon.b { p.1 + gap } else { p.1 - gap - h };
    R::new(l, t, l + w, t + h)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MON: R = R { l: 0, t: 0, r: 3840, b: 2160 };

    #[test]
    fn points_are_inclusive_in_any_direction() {
        assert_eq!(R::from_points((10, 20), (5, 30)), R::new(5, 20, 11, 31));
        assert_eq!(R::from_points((3, 3), (3, 3)).w(), 1);
    }

    #[test]
    fn hit_finds_edges_corners_and_inside() {
        let s = R::new(100, 100, 300, 300);
        assert_eq!(hit(&s, (100, 100), 5), LEFT | TOP);
        assert_eq!(hit(&s, (300, 200), 5), RIGHT);
        assert_eq!(hit(&s, (200, 200), 5), INSIDE);
        assert_eq!(hit(&s, (50, 200), 5), 0);
    }

    #[test]
    fn tiny_selection_can_still_grow_right() {
        assert_eq!(hit(&R::new(100, 100, 102, 102), (103, 103), 6), RIGHT | BOTTOM);
    }

    #[test]
    fn resize_crosses_over_and_never_collapses() {
        let s = R::new(100, 100, 200, 200);
        assert_eq!(resize(&s, LEFT, (250, 0), &MON), R::new(200, 100, 250, 200));
        for p in [(200, 200), (-50, -50), (9999, 9999)] {
            let n = resize(&s, LEFT | TOP, p, &MON);
            assert!(!n.is_empty() && n.intersect(&MON) == n, "{n:?}");
        }
        let edge = R::new(3800, 2100, 3840, 2160);
        let n = resize(&edge, LEFT | TOP, (3840, 2160), &MON);
        assert!(!n.is_empty() && n.intersect(&MON) == n, "{n:?}");
    }

    #[test]
    fn toolbar_stays_on_monitor() {
        for s in [MON, R::new(0, 0, 10, 10), R::new(0, 2100, 3840, 2160), R::new(5, 5, 50, 2155)] {
            let t = place_toolbar(&s, 400, 40, 8, &MON);
            assert_eq!(t.intersect(&MON), t, "{s:?}");
            assert_eq!((t.w(), t.h()), (400, 40));
        }
    }

    #[test]
    fn magnifier_never_covers_cursor() {
        for p in [(0, 0), (3839, 2159), (0, 2159), (3839, 0), (1900, 1000)] {
            let m = place_magnifier(p, 200, 200, 20, &MON);
            assert!(!m.contains(p));
            assert_eq!(m.intersect(&MON), m);
        }
    }

    #[test]
    fn works_with_negative_monitor_coordinates() {
        let mon = R::new(-2560, -200, 0, 1400);
        let m = place_magnifier((-5, 1390), 200, 200, 20, &mon);
        assert_eq!(m.intersect(&mon), m);
        let out = R::new(5000, 5000, 5100, 5100).shift_into(&mon);
        assert_eq!(out, R::new(-100, 1300, 0, 1400));
    }

    #[test]
    fn frame_lies_outside_and_does_not_overlap() {
        let s = R::new(10, 10, 20, 20);
        let f = s.frame(2);
        for (i, a) in f.iter().enumerate() {
            assert!(a.intersect(&s).is_empty());
            for b in &f[i + 1..] {
                assert!(a.intersect(b).is_empty());
            }
        }
    }
}
