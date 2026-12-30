//! Pixel transforms for pinned images, on plain slices so they can be tested.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Left,
    Right,
    FlipH,
    FlipV,
}

impl Turn {
    pub fn swaps_sides(self) -> bool {
        matches!(self, Turn::Left | Turn::Right)
    }
}

/// Writes the transformed `src` (width `w`) into `dst`, which has equal length.
pub fn turn(src: &[u32], w: usize, op: Turn, dst: &mut [u32]) {
    let h = src.len() / w;
    let dw = if op.swaps_sides() { h } else { w };
    for (y, row) in dst.chunks_exact_mut(dw).enumerate() {
        match op {
            Turn::FlipV => row.copy_from_slice(&src[(h - 1 - y) * w..][..w]),
            Turn::FlipH => {
                for (o, i) in row.iter_mut().zip(src[y * w..][..w].iter().rev()) {
                    *o = *i;
                }
            }
            Turn::Right => {
                for (x, o) in row.iter_mut().enumerate() {
                    *o = src[(h - 1 - x) * w + y];
                }
            }
            Turn::Left => {
                for (x, o) in row.iter_mut().enumerate() {
                    *o = src[x * w + (w - 1 - y)];
                }
            }
        }
    }
}

pub fn recolor(px: &mut [u32], gray: bool, invert: bool) {
    for p in px {
        if gray {
            let (r, g, b) = (*p >> 16 & 0xFF, *p >> 8 & 0xFF, *p & 0xFF);
            *p = (r * 77 + g * 150 + b * 29 >> 8) * 0x01_0101;
        }
        if invert {
            *p ^= 0xFF_FFFF;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(op: Turn) -> Vec<u32> {
        // 1 2 3
        // 4 5 6
        let mut d = vec![0; 6];
        turn(&[1, 2, 3, 4, 5, 6], 3, op, &mut d);
        d
    }

    #[test]
    fn turns() {
        assert_eq!(run(Turn::Right), [4, 1, 5, 2, 6, 3]);
        assert_eq!(run(Turn::Left), [3, 6, 2, 5, 1, 4]);
        assert_eq!(run(Turn::FlipH), [3, 2, 1, 6, 5, 4]);
        assert_eq!(run(Turn::FlipV), [4, 5, 6, 1, 2, 3]);
    }

    #[test]
    fn colors() {
        let mut p = [0xFFFFFF, 0x000000, 0xFF0000];
        recolor(&mut p, true, false);
        assert_eq!(p, [0xFFFFFF, 0x000000, 0x4C4C4C]);
        recolor(&mut p, false, true);
        assert_eq!(p, [0x000000, 0xFFFFFF, 0xB3B3B3]);
    }
}
