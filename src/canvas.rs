//! Pictures in memory, and drawing into them. Everything but text and foreign
//! images is drawn by our own code; those two go through Core Graphics.

use crate::geom::R;
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_core_text::*;
use objc2_quartz_core::CALayer;
use std::ffi::c_void;
use std::ptr::{null_mut, NonNull};

/// Where to draw: the pixels of a `Dib`, limited to `clip`.
#[derive(Clone, Copy)]
pub struct Dc {
    bits: *mut u32,
    w: i32,
    h: i32,
    clip: R,
}

/// A picture with its top row first. Pixels are 0x??RRGGBB.
pub struct Dib {
    /// Valid as long as the picture is.
    pub dc: Dc,
    pub w: i32,
    pub h: i32,
    /// Pixels per point: 2 for pictures from a Retina screen.
    pub density: i32,
}

/// From this size on, memory comes straight from macOS and goes straight back.
/// The allocator would keep large blocks for later use, after a few pictures
/// far more than the rest of the program needs.
const LARGE: usize = 256 << 10;

/// Zeroed memory; None if there is not enough.
fn reserve(bytes: usize) -> Option<*mut c_void> {
    unsafe {
        let p = if bytes < LARGE {
            libc::calloc(bytes, 1)
        } else {
            let access = libc::PROT_READ | libc::PROT_WRITE;
            libc::mmap(null_mut(), bytes, access, libc::MAP_ANON | libc::MAP_PRIVATE, -1, 0)
        };
        (!p.is_null() && p != libc::MAP_FAILED).then_some(p)
    }
}

// It owns its pixels.
unsafe impl Send for Dib {}

impl Dib {
    pub fn new(w: i32, h: i32) -> Option<Dib> {
        if w <= 0 || h <= 0 {
            return None;
        }
        let bits = reserve(w as usize * h as usize * 4)? as *mut u32;
        Some(Dib { dc: Dc { bits, w, h, clip: R::new(0, 0, w, h) }, w, h, density: 1 })
    }

    pub fn bounds(&self) -> R {
        R::new(0, 0, self.w, self.h)
    }

    fn len(&self) -> usize {
        self.w as usize * self.h as usize
    }

    pub fn pixels(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.dc.bits, self.len()) }
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.dc.bits, self.len()) }
    }

    pub fn get(&self, x: i32, y: i32) -> Option<u32> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        Some(self.pixels()[y as usize * self.w as usize + x as usize] & 0xFF_FFFF)
    }

    pub fn crop(&self, r: &R) -> Option<Dib> {
        let r = r.intersect(&self.bounds());
        let mut d = Dib::new(r.w(), r.h())?;
        d.density = self.density;
        unsafe {
            blit(d.dc, &d.bounds(), self, r.l, r.t);
        }
        Some(d)
    }

    /// `r` at 1/`n` of its size, each pixel being the average of n × n.
    pub fn shrink(&self, r: &R, n: i32) -> Option<Dib> {
        let mut d = Dib::new(r.w() / n, r.h() / n)?;
        d.density = (self.density / n).max(1);
        let (w, count) = (d.w, (n * n) as u32);
        for (i, o) in d.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (r.l + i as i32 % w * n, r.t + i as i32 / w * n);
            let mut sum = [0u32; 3];
            for p in (0..n).flat_map(|b| (0..n).map(move |a| (a, b))) {
                let c = self.get(x + p.0, y + p.1).unwrap_or(0);
                sum[0] += c >> 16;
                sum[1] += c >> 8 & 0xFF;
                sum[2] += c & 0xFF;
            }
            *o = (sum[0] / count) << 16 | (sum[1] / count) << 8 | sum[2] / count;
        }
        Some(d)
    }

    /// A copy of `r` for the screen; empty if `r` reaches outside.
    pub fn image(&self, r: &R) -> Option<CFRetained<CGImage>> {
        if r.is_empty() || r.intersect(&self.bounds()) != *r {
            return None;
        }
        self.crop(r)?.into_image(FORMAT)
    }

    /// Like `image`, taking the top byte as opacity (colors premultiplied).
    pub fn image_with_alpha(&self) -> Option<CFRetained<CGImage>> {
        self.copy()?.into_image(CGBitmapInfo(CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0))
    }

    /// The whole picture at another size; with `hard` pixels stay squares.
    pub fn scaled(&self, w: i32, h: i32, hard: bool) -> Option<Dib> {
        if (w, h) == (self.w, self.h) {
            return self.copy();
        }
        let mut d = Dib::new(w, h)?;
        d.density = self.density;
        let c = context(d.dc)?;
        let quality = if hard { CGInterpolationQuality::None } else { CGInterpolationQuality::High };
        CGContext::set_interpolation_quality(Some(&c), quality);
        let all = CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64));
        CGContext::draw_image(Some(&c), all, self.image(&self.bounds()).as_deref());
        Some(d)
    }

    pub fn copy(&self) -> Option<Dib> {
        self.crop(&self.bounds())
    }

    fn into_image(self, format: CGBitmapInfo) -> Option<CFRetained<CGImage>> {
        unsafe extern "C-unwind" fn release(d: *mut c_void, _: NonNull<c_void>, _: usize) {
            drop(unsafe { Box::from_raw(d as *mut Dib) });
        }
        // The image owns the picture from here on.
        let d: &Dib = Box::leak(Box::new(self));
        let provider = unsafe { CGDataProvider::with_data(d as *const Dib as _, d.dc.bits as _, d.len() * 4, Some(release)) }?;
        let space = srgb();
        unsafe {
            CGImage::new(
                d.w as usize, d.h as usize, 8, 32, d.w as usize * 4, Some(&space), format,
                Some(&provider), std::ptr::null(), false, CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
    }

    /// Transparent parts become white.
    pub fn from_image(image: &CGImage, density: i32) -> Option<Dib> {
        let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
        if w > 65_535 || h > 65_535 {
            return None;
        }
        let mut d = Dib::new(w as i32, h as i32)?;
        d.density = density;
        d.pixels_mut().fill(0xFF_FFFF);
        let c = context(d.dc)?;
        CGContext::draw_image(Some(&c), CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64)), Some(image));
        Some(d)
    }
}

impl Dib {
    /// Draws a layer and all in it, `scale` pixels per point; for `--selftest`.
    pub fn render(&self, layer: &CALayer, scale: f64) {
        let Some(c) = context(self.dc) else { return };
        // Layers here count from the top, Core Graphics from the bottom.
        CGContext::translate_ctm(Some(&c), 0.0, self.h as f64);
        CGContext::scale_ctm(Some(&c), scale, -scale);
        layer.renderInContext(&c);
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            match self.len() * 4 {
                bytes if bytes < LARGE => libc::free(self.dc.bits as _),
                bytes => {
                    libc::munmap(self.dc.bits as _, bytes);
                }
            }
        }
    }
}

const FORMAT: CGBitmapInfo = CGBitmapInfo(CGImageAlphaInfo::NoneSkipFirst.0 | CGImageByteOrderInfo::Order32Little.0);

pub fn srgb() -> CFRetained<CGColorSpace> {
    unsafe { CGColorSpace::with_name(Some(kCGColorSpaceSRGB)) }.expect("sRGB")
}

/// Core Graphics on the same pixels. Its y axis points up.
fn context(dc: Dc) -> Option<CFRetained<CGContext>> {
    let space = srgb();
    unsafe {
        CGBitmapContextCreate(dc.bits as *mut c_void, dc.w as usize, dc.h as usize, 8, dc.w as usize * 4, Some(&space), FORMAT.0)
    }
}

/// The font of the system, which has Chinese as well.
pub struct Font {
    font: CFRetained<CTFont>,
    px: i32,
}

impl Font {
    pub fn new(px: i32) -> Font {
        let px = px.max(1);
        let font = unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, px as f64, None) };
        Font { font: font.expect("system font"), px }
    }

    /// Height of a line, and of its baseline below the top. Fixed, because the
    /// fonts used for Chinese and Latin letters disagree.
    fn line(&self) -> (i32, i32) {
        ((self.px as f32 * 1.4).round() as i32, (self.px as f32 * 1.06).round() as i32)
    }

    fn typeset(&self, s: &str) -> CFRetained<CTLine> {
        unsafe { CTLine::with_attributed_string(&self.attributed(s)) }
    }

    fn attributed(&self, s: &str) -> CFRetained<CFAttributedString> {
        unsafe {
            let yes = CFBoolean::new(true);
            // Otherwise macOS may mix in Japanese shapes, which are bolder.
            let kana = s.chars().any(|c| ('\u{3041}'..='\u{30FF}').contains(&c));
            let language = CFString::from_static_str(if kana { "ja" } else { "zh-Hans" });
            let keys: [&CFString; 3] = [kCTFontAttributeName, kCTForegroundColorFromContextAttributeName, kCTLanguageAttributeName];
            let values: [&CFType; 3] = [&self.font, yes, &language];
            let attributes = CFDictionary::from_slices(&keys, &values);
            let text = CFAttributedString::new(None, Some(&CFString::from_str(s)), Some(attributes.as_opaque()));
            text.expect("attributed string")
        }
    }
}

fn width(line: &CTLine) -> i32 {
    unsafe { line.typographic_bounds(null_mut(), null_mut(), null_mut()) }.ceil() as i32
}

/// Runs `f` with drawing limited to `clip`.
pub unsafe fn clipped(dc: Dc, clip: &R, f: impl FnOnce(Dc)) {
    f(Dc { clip: dc.clip.intersect(clip), ..dc });
}

pub unsafe fn fill(dc: Dc, r: &R, color: u32) {
    let r = r.intersect(&dc.clip);
    if r.is_empty() {
        return;
    }
    for y in r.t..r.b {
        std::slice::from_raw_parts_mut(dc.bits.add(y as usize * dc.w as usize + r.l as usize), r.w() as usize).fill(color);
    }
}

/// Copies from `src`, starting at (sx, sy), to `r`.
pub unsafe fn blit(dc: Dc, r: &R, src: &Dib, sx: i32, sy: i32) {
    let (dx, dy) = (sx - r.l, sy - r.t);
    let q = r.intersect(&dc.clip).intersect(&src.bounds().offset(-dx, -dy));
    if q.is_empty() {
        return;
    }
    for y in q.t..q.b {
        let from = src.dc.bits.add((y + dy) as usize * src.w as usize + (q.l + dx) as usize);
        std::ptr::copy(from, dc.bits.add(y as usize * dc.w as usize + q.l as usize), q.w() as usize);
    }
}

/// Draws lines whose tops and left ends are given.
unsafe fn draw_lines(dc: Dc, font: &Font, color: u32, lines: impl Iterator<Item = (i32, i32, CFRetained<CTLine>)>) {
    if dc.clip.is_empty() {
        return;
    }
    let Some(c) = context(dc) else { return };
    let c = Some(&*c);
    let k = dc.clip;
    let area = CGRect::new(CGPoint::new(k.l as f64, (dc.h - k.b) as f64), CGSize::new(k.w() as f64, k.h() as f64));
    CGContext::clip_to_rect(c, area);
    // Gray edges only: colored ones look wrong in a picture.
    CGContext::set_should_smooth_fonts(c, false);
    let part = |s: u32| (color >> s & 0xFF) as f64 / 255.0;
    CGContext::set_rgb_fill_color(c, part(16), part(8), part(0), 1.0);
    for (x, y, line) in lines {
        CGContext::set_text_position(c, x as f64, (dc.h - y - font.line().1) as f64);
        line.draw(c.unwrap());
    }
}

/// One line, centered in `r`.
pub unsafe fn text(dc: Dc, font: &Font, r: &R, s: &str, color: u32) {
    let line = font.typeset(s);
    let (x, y) = (r.l + (r.w() - width(&line)) / 2, r.t + (r.h() - font.line().0) / 2);
    clipped(dc, r, |dc| draw_lines(dc, font, color, std::iter::once((x, y, line))));
}

/// Several lines of text starting at `at`.
pub unsafe fn text_block(dc: Dc, font: &Font, at: (i32, i32), s: &str, color: u32) {
    let lines = s.split('\n').enumerate().map(|(i, l)| (at.0, at.1 + i as i32 * font.line().0, font.typeset(l)));
    draw_lines(dc, font, color, lines);
}

pub fn measure(font: &Font, s: &str) -> (i32, i32) {
    if s.is_empty() {
        return (0, 0);
    }
    let w = s.split('\n').map(|l| width(&font.typeset(l))).max().unwrap_or(0);
    (w, s.split('\n').count() as i32 * font.line().0)
}

/// Text as a picture: dark on white, wrapped. None if there is only space.
pub fn text_picture(s: &str, density: i32) -> Option<Dib> {
    const CHARS: usize = 20_000;
    let (pad, wide, high) = (12 * density, 720 * density, 4000 * density);
    let mut cut = s.chars().nth(CHARS).is_some();
    let clean: String = s.chars().take(CHARS).filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).collect();
    let clean = clean.replace('\t', "    ");
    let lines: Vec<&str> = clean.split('\n').map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.is_empty())?;
    let last = lines.iter().rposition(|l| !l.is_empty())?;
    let font = Font::new(15 * density);
    let (step, max) = (font.line().0, wide - 2 * pad);
    let most = ((high - 2 * pad) / step) as usize;
    let mut rows = Vec::new();
    'all: for l in &lines[first..=last] {
        let setter = unsafe { CTTypesetter::with_attributed_string(&font.attributed(l)) };
        let (mut at, end) = (0, l.encode_utf16().count() as isize);
        loop {
            if rows.len() == most {
                cut = true;
                break 'all;
            }
            let n = unsafe { setter.suggest_line_break(at, max as f64) }.max(1);
            rows.push(unsafe { setter.line(CFRange { location: at, length: n.min(end - at) }) });
            at += n;
            if at >= end {
                break;
            }
        }
    }
    if cut {
        rows.truncate(most - 1);
        rows.push(font.typeset("…"));
    }
    let w = rows.iter().map(|l| width(l)).max().unwrap_or(0).min(max);
    let mut d = Dib::new(w + 2 * pad, rows.len() as i32 * step + 2 * pad)?;
    d.density = density;
    d.pixels_mut().fill(0xFF_FFFF);
    let rows = rows.into_iter().enumerate().map(|(i, l)| (pad, pad + i as i32 * step, l));
    unsafe {
        draw_lines(d.dc, &font, 0x202428, rows);
    }
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_becomes_a_picture() {
        let size = |s: &str| text_picture(s, 1).map(|d| (d.w, d.h));
        assert_eq!((size(""), size(" \n\t\r\n ")), (None, None));
        let one = size("Hello 你好").unwrap();
        assert_eq!(size("\r\n\nHello 你好  \n\n").unwrap(), one);
        assert!(size("\tHello 你好").unwrap().0 > one.0);
        let line = size("a\nb").unwrap().1 - size("a").unwrap().1;
        assert_eq!(size("a\n\nb").unwrap().1, one.1 + 2 * line);
        let long = size(&"word 文字 ".repeat(100)).unwrap();
        assert!(long.0 <= 720 && long.0 > 600 && long.1 > 3 * line);
        assert!(size(&"x\n".repeat(19_000)).unwrap().1 <= 4000);
        assert!(size(&"😀".repeat(30_000)).unwrap().1 <= 4000);
        let d = text_picture("Hello", 2).unwrap();
        assert!(d.density == 2 && d.pixels().iter().any(|p| p & 0xFF < 0x60));
    }

    #[test]
    fn blit_and_fill_stay_inside() {
        let mut a = Dib::new(4, 3).unwrap();
        a.pixels_mut().iter_mut().enumerate().for_each(|(i, p)| *p = i as u32);
        let b = Dib::new(4, 3).unwrap();
        unsafe {
            blit(b.dc, &R::new(-1, -1, 9, 9), &a, 0, 0);
            assert_eq!(b.pixels(), [5, 6, 7, 0, 9, 10, 11, 0, 0, 0, 0, 0]);
            clipped(b.dc, &R::new(0, 0, 1, 9), |dc| fill(dc, &R::new(-5, 2, 9, 9), 7));
        }
        assert_eq!(b.pixels()[8..], [7, 0, 0, 0]);
    }

    #[test]
    fn shrinking_undoes_doubling() {
        let mut big = Dib::new(4, 2).unwrap();
        big.density = 2;
        big.pixels_mut().copy_from_slice(&[0xFF112233, 0x112233, 0x445566, 0x445566, 0x112233, 0x112233, 0x445566, 0x445566]);
        let small = big.shrink(&big.bounds(), 2).unwrap();
        assert_eq!((small.pixels(), small.density), (&[0x112233, 0x445566][..], 1));
    }

    #[test]
    fn images_keep_their_pixels() {
        let mut a = Dib::new(3, 2).unwrap();
        a.pixels_mut().copy_from_slice(&[0xFF0000, 0x00FF00, 0x0000FF, 0x123456, 0xFFFFFF, 0]);
        let b = Dib::from_image(&a.image(&a.bounds()).unwrap(), 1).unwrap();
        assert!(b.pixels().iter().zip(a.pixels()).all(|(x, y)| x & 0xFF_FFFF == *y));
        let c = Dib::from_image(&a.image(&R::new(0, 1, 2, 2)).unwrap(), 1).unwrap();
        assert_eq!((c.w, c.h, c.get(0, 0)), (2, 1, Some(0x123456)));
    }
}
