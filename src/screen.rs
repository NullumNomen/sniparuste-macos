//! The screens, what is on them, and taking pictures of them.
//!
//! macOS counts in points, and a Retina screen has 2 × 2 pixels in each. The
//! overlay works with one picture of all screens in pixels of the finest one;
//! a coarser screen beside it is enlarged, and what is taken from it reduced
//! again. All positions start at the top left corner of the main screen.

use crate::canvas::Dib;
use crate::geom::R;
use crate::{log, pin};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{NSEvent, NSScreen};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::*;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString};
use objc2_screen_capture_kit::*;
use std::cell::RefCell;
use std::sync::mpsc::channel;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Screen {
    id: CGDirectDisplayID,
    /// In points.
    pub frame: CGRect,
    pub density: i32,
}

#[derive(Clone, Debug)]
pub struct Desktop {
    pub screens: Vec<Screen>,
    /// Pixels per point in the common picture.
    pub scale: i32,
}

impl Screen {
    /// For `--selftest`.
    pub fn made_up(frame: CGRect, density: i32) -> Screen {
        Screen { id: 0, frame, density }
    }
}

impl Desktop {
    pub fn now() -> Desktop {
        let mtm = MainThreadMarker::new().expect("main thread");
        let mut screens = Vec::new();
        for s in NSScreen::screens(mtm) {
            let id = s.deviceDescription().objectForKey(&NSString::from_str("NSScreenNumber"));
            let Some(id) = id.and_then(|n| n.downcast::<NSNumber>().ok()) else { continue };
            let id = id.unsignedIntValue();
            screens.push(Screen { id, frame: CGDisplayBounds(id), density: (s.backingScaleFactor().round() as i32).max(1) });
        }
        let scale = screens.iter().map(|s| s.density).max().unwrap_or(1);
        Desktop { screens, scale }
    }

    /// From points to pixels.
    pub fn area(&self, r: &CGRect) -> R {
        let px = |v: f64| (v * self.scale as f64).round() as i32;
        R::new(px(r.origin.x), px(r.origin.y), px(r.origin.x + r.size.width), px(r.origin.y + r.size.height))
    }

    /// The pixel at a position in points.
    pub fn pixel(&self, p: CGPoint) -> (i32, i32) {
        let px = |v: f64| (v * self.scale as f64).floor() as i32;
        (px(p.x), px(p.y))
    }

    /// Pixels per point of the screen at `p`.
    pub fn density_at(&self, p: CGPoint) -> i32 {
        let p = self.pixel(p);
        self.screens.iter().find(|s| self.area(&s.frame).contains(p)).map_or(1, |s| s.density)
    }

    pub fn areas(&self) -> Vec<R> {
        self.screens.iter().map(|s| self.area(&s.frame)).collect()
    }

    pub fn bounds(&self) -> R {
        let all = self.areas();
        all.into_iter().reduce(|a, b| R::new(a.l.min(b.l), a.t.min(b.t), a.r.max(b.r), a.b.max(b.b))).unwrap_or_default()
    }

    /// How many pixels of the picture make up one of each screen.
    pub fn coarse(&self) -> Vec<i32> {
        self.screens.iter().map(|s| self.scale / s.density).collect()
    }
}

/// Turns a rectangle over between our coordinates and those of AppKit, which
/// start at the bottom left of the main screen.
pub fn flip(r: CGRect) -> CGRect {
    let h = CGDisplayBounds(CGMainDisplayID()).size.height;
    CGRect::new(CGPoint::new(r.origin.x, h - r.origin.y - r.size.height), r.size)
}

/// The mouse position in points.
pub fn cursor() -> CGPoint {
    flip(CGRect::new(NSEvent::mouseLocation(), CGSize::ZERO)).origin
}

pub fn allowed() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Asks macOS to ask the user; it does so once and later only opens nothing.
pub fn ask() {
    CGRequestScreenCaptureAccess();
}

/// Lets a value that is safe to hand over cross to another thread.
struct Hand<T>(T);
unsafe impl<T> Send for Hand<T> {}

thread_local! {
    /// Listing them takes longer than the picture itself, so keep them.
    static DISPLAYS: RefCell<Vec<Retained<SCDisplay>>> = const { RefCell::new(Vec::new()) };
}

const PATIENCE: Duration = Duration::from_secs(5);

/// Forgets the screens; call it when they change.
pub fn changed() {
    DISPLAYS.take();
}

fn displays() -> Vec<Retained<SCDisplay>> {
    let known = DISPLAYS.with_borrow(|d| d.clone());
    if !known.is_empty() {
        return known;
    }
    let (tx, rx) = channel();
    let done = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        if let Some(e) = unsafe { error.as_ref() } {
            log::write(&format!("screens could not be listed: {}", e.localizedDescription()));
        }
        let found = unsafe { content.as_ref().map(|c| c.displays().to_vec()) };
        let _ = tx.send(Hand(found.unwrap_or_default()));
    });
    unsafe {
        SCShareableContent::getShareableContentWithCompletionHandler(&done);
    }
    let found = rx.recv_timeout(PATIENCE).map_or(Vec::new(), |d| d.0);
    DISPLAYS.set(found.clone());
    found
}

/// Looks up the screens ahead of the first picture.
pub fn prepare() {
    if allowed() {
        displays();
    }
}

/// Copies all screens into one picture. Its corner is at `desktop.bounds()`.
pub fn capture(desktop: &Desktop) -> Option<Dib> {
    let all = desktop.bounds();
    let mut out = Dib::new(all.w(), all.h())?;
    out.density = desktop.scale;
    let displays = displays();
    let (tx, rx) = channel();
    let mut waiting = 0;
    for (i, s) in desktop.screens.iter().enumerate() {
        let Some(d) = displays.iter().find(|d| unsafe { d.displayID() } == s.id) else {
            log::write(&format!("screen {} is not available", s.id));
            changed();
            continue;
        };
        let tx = tx.clone();
        let done = RcBlock::new(move |buffer: *mut CMSampleBuffer, error: *mut NSError| {
            if let Some(e) = unsafe { error.as_ref() } {
                log::write(&format!("capture failed: {}", e.localizedDescription()));
            }
            let image = unsafe { buffer.as_ref().and_then(|b| b.image_buffer()) };
            let _ = tx.send(Hand((i, image)));
        });
        unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), d, &NSArray::new());
            let c = SCStreamConfiguration::new();
            c.setWidth(s.frame.size.width as usize * s.density as usize);
            c.setHeight(s.frame.size.height as usize * s.density as usize);
            c.setShowsCursor(false);
            c.setPixelFormat(kCVPixelFormatType_32BGRA);
            c.setColorSpaceName(kCGColorSpaceSRGB);
            SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(&filter, &c, Some(&done));
        }
        waiting += 1;
    }
    if waiting == 0 {
        return None;
    }
    let mut taken = 0;
    for _ in 0..waiting {
        let Ok(Hand((i, image))) = rx.recv_timeout(PATIENCE) else {
            log::write("capture timed out");
            break;
        };
        let s = &desktop.screens[i];
        let at = desktop.area(&s.frame).offset(-all.l, -all.t);
        if image.is_some_and(|b| unsafe { copy(&b, &mut out, &at, desktop.scale / s.density) }) {
            taken += 1;
        }
    }
    if taken == 0 {
        changed(); // the list may be out of date
        return None;
    }
    Some(out)
}

/// Copies a captured picture to `at`, enlarged `n` times.
unsafe fn copy(b: &CVPixelBuffer, out: &mut Dib, at: &R, n: i32) -> bool {
    if CVPixelBufferLockBaseAddress(b, CVPixelBufferLockFlags::ReadOnly) != 0 {
        return false;
    }
    let base = CVPixelBufferGetBaseAddress(b) as *const u8;
    let (stride, bw, bh) = (CVPixelBufferGetBytesPerRow(b), CVPixelBufferGetWidth(b), CVPixelBufferGetHeight(b));
    if !base.is_null() {
        let (w, n) = (out.w as usize, n as usize);
        let columns = bw.min(at.w() as usize / n);
        let px = out.pixels_mut();
        for y in 0..bh.min(at.h() as usize / n) {
            let from = std::slice::from_raw_parts(base.add(y * stride) as *const u32, columns);
            for line in 0..n {
                let to = &mut px[(at.t as usize + y * n + line) * w + at.l as usize..][..columns * n];
                if n == 1 {
                    to.copy_from_slice(from);
                } else {
                    to.chunks_exact_mut(n).zip(from).for_each(|(o, p)| o.fill(*p));
                }
            }
        }
    }
    CVPixelBufferUnlockBaseAddress(b, CVPixelBufferLockFlags::ReadOnly);
    !base.is_null()
}

/// Visible windows from front to back, in points.
pub fn windows() -> Vec<CGRect> {
    let options = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(options, 0) else { return Vec::new() };
    // CFArray and NSArray are the same thing.
    let list: &NSArray<NSDictionary<NSString, AnyObject>> = unsafe { &*(&*list as *const _ as *const _) };
    let skip = pin::glows();
    let screens: Vec<CGRect> = NSScreen::screens(MainThreadMarker::new().expect("main thread"))
        .iter()
        .map(|s| flip(s.frame()))
        .collect();
    let mut found = Vec::new();
    for w in list {
        let number = |d: &NSDictionary<NSString, AnyObject>, key: &str| {
            let n = d.objectForKey(&NSString::from_str(key)).and_then(|n| n.downcast::<NSNumber>().ok());
            n.map(|n| n.doubleValue())
        };
        let get = |key: &str| number(&w, key).unwrap_or(0.0);
        let layer = get("kCGWindowLayer");
        if layer < 0.0 || get("kCGWindowAlpha") == 0.0 || skip.contains(&(get("kCGWindowNumber") as isize)) {
            continue;
        }
        let Some(b) = w.objectForKey(&NSString::from_str("kCGWindowBounds")) else { continue };
        let b: &NSDictionary<NSString, AnyObject> = unsafe { &*(Retained::as_ptr(&b) as *const _) };
        let side = |key: &str| number(b, key).unwrap_or(0.0);
        let r = CGRect::new(CGPoint::new(side("X"), side("Y")), CGSize::new(side("Width"), side("Height")));
        // The Dock and others keep invisible windows over a whole screen.
        if r.size.width < 8.0 || r.size.height < 8.0 || (layer > 0.0 && screens.contains(&r)) {
            continue;
        }
        found.push(r);
    }
    found
}
