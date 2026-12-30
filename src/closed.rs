//! Pictures of closed pins, kept for restoring. A thread packs each one as PNG,
//! which takes a fraction of the memory and never delays closing.

use crate::canvas::Dib;
use crate::{export, log, session};
use std::sync::{Arc, Mutex, MutexGuard};

/// A picture stays raw until its turn comes, or if packing would not help.
enum Kept {
    Raw(Dib),
    Packed(Vec<u8>),
}

pub struct Closed {
    /// Empty once the picture has been taken back.
    kept: Arc<Mutex<Option<Kept>>>,
    density: i32,
    pub pixels: i64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Closed {
    pub fn new(img: Dib) -> Closed {
        let (density, pixels) = (img.density, img.w as i64 * img.h as i64);
        let kept = Arc::new(Mutex::new(Some(Kept::Raw(img))));
        let k = Arc::downgrade(&kept);
        std::thread::spawn(move || {
            // One at a time, or closing many pins would need much memory at once.
            static TURN: Mutex<()> = Mutex::new(());
            let _turn = lock(&TURN);
            // Nothing to do if it has been dropped or taken back meanwhile.
            if let Some(k) = k.upgrade() {
                pack(&mut lock(&k));
            }
        });
        Closed { kept, density, pixels }
    }

    /// The picture. Waits if it is being packed right now.
    pub fn take(self) -> Option<Dib> {
        let kept = lock(&self.kept).take()?;
        match kept {
            Kept::Raw(d) => Some(d),
            Kept::Packed(png) => session::read_png(&png[..], self.density)
                .map_err(|e| log::write(&format!("closed pin not restored: {e}")))
                .ok(),
        }
    }

    /// Bytes in use, once packed.
    pub fn packed(&self) -> Option<usize> {
        match &*lock(&self.kept) {
            Some(Kept::Packed(p)) => Some(p.len()),
            _ => None,
        }
    }
}

fn pack(k: &mut Option<Kept>) {
    let Some(Kept::Raw(d)) = k else { return };
    let mut png = Vec::new();
    if export::encode_png(&mut png, d).is_ok() && png.len() < d.pixels().len() * 4 {
        png.shrink_to_fit();
        *k = Some(Kept::Packed(png));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> Dib {
        let mut d = Dib::new(301, 200).unwrap();
        d.density = 2;
        d.pixels_mut().iter_mut().enumerate().for_each(|(i, p)| *p = (i as u32).wrapping_mul(0x9E37) & 0xFF_FFFF);
        d
    }

    #[test]
    fn comes_back_unchanged_before_and_after_packing() {
        let same = |d: Dib| (d.w, d.h, d.density) == (301, 200, 2) && d.pixels() == picture().pixels();
        assert!(same(Closed::new(picture()).take().unwrap()));
        let c = Closed::new(picture());
        while c.packed().is_none() {
            std::thread::yield_now();
        }
        assert!(same(c.take().unwrap()));
    }
}
