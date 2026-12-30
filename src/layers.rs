//! Small helpers around Core Animation. The graphics chip puts the layers
//! together, so moving something costs next to nothing.

use crate::canvas::{srgb, Dib};
use crate::geom::R;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFRetained, CGFloat, CGRect};
use objc2_core_graphics::{CGColor, CGImage};
use objc2_quartz_core::*;

/// A new layer in front of the others in `parent`.
pub fn add(parent: &CALayer) -> Retained<CALayer> {
    let l = CALayer::new();
    // Pixels stay pixels when enlarged.
    l.setMagnificationFilter(unsafe { kCAFilterNearest });
    parent.addSublayer(&l);
    l
}

pub fn color(rgb: u32, alpha: f64) -> CFRetained<CGColor> {
    let part = |s: u32| (rgb >> s & 0xFF) as CGFloat / 255.0;
    let parts = [part(16), part(8), part(0), alpha];
    unsafe { CGColor::new(Some(&srgb()), parts.as_ptr()) }.expect("color")
}

pub fn set_image(l: &CALayer, image: Option<CFRetained<CGImage>>) {
    // Layers take a CGImage wherever they ask for "any object".
    let object = image.as_deref().map(|i| unsafe { &*(i as *const CGImage as *const AnyObject) });
    unsafe {
        l.setContents(object);
    }
}

pub fn set_picture(l: &CALayer, d: &Dib) {
    set_image(l, d.image(&d.bounds()));
}

/// Shows the layer at `r`, or hides it.
pub fn place(l: &CALayer, r: Option<CGRect>) {
    l.setHidden(r.is_none());
    if let Some(r) = r {
        l.setFrame(r);
    }
}

/// Changes made in `f` appear together and at once, without fading.
pub fn at_once<T>(f: impl FnOnce() -> T) -> T {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    let t = f();
    CATransaction::commit();
    t
}

/// The parts of `all` around `hole`: above, below, left and right.
pub fn around(all: &R, hole: &R) -> [R; 4] {
    let h = hole.intersect(all);
    if h.is_empty() {
        return [*all, R::default(), R::default(), R::default()];
    }
    [
        R::new(all.l, all.t, all.r, h.t),
        R::new(all.l, h.b, all.r, all.b),
        R::new(all.l, h.t, h.l, h.b),
        R::new(h.r, h.t, all.r, h.b),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn around_covers_everything_once() {
        let all = R::new(0, 0, 20, 10);
        for hole in [R::new(5, 2, 9, 7), R::new(0, 0, 20, 10), R::new(-5, -5, 3, 3), R::new(30, 0, 40, 9)] {
            let parts = around(&all, &hole);
            for y in 0..10 {
                for x in 0..20 {
                    let n = parts.iter().filter(|r| r.contains((x, y))).count();
                    assert_eq!(n, !hole.contains((x, y)) as usize, "{hole:?} {x},{y}");
                }
            }
        }
    }
}
