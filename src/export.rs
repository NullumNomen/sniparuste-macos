//! Clipboard access and PNG saving.

use crate::canvas::{text_picture, Dib};
use crate::lang::tr;
use crate::log;
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_app_kit::*;
use objc2_foundation::{NSData, NSString};
use std::cell::RefCell;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Instant;

thread_local! {
    /// Takes the place of the clipboard in `--selftest`.
    static STAND_IN: RefCell<Option<Retained<NSPasteboard>>> = const { RefCell::new(None) };
}

fn clipboard() -> Retained<NSPasteboard> {
    STAND_IN.with_borrow(|b| b.clone()).unwrap_or_else(NSPasteboard::generalPasteboard)
}

/// Leaves the user's clipboard alone from now on.
pub fn use_stand_in() {
    STAND_IN.set(Some(NSPasteboard::pasteboardWithUniqueName()));
}

/// Changes whenever something is copied, in any program.
pub fn clipboard_number() -> isize {
    clipboard().changeCount()
}

/// Puts the picture on the clipboard as PNG, which every program on a Mac takes.
pub fn copy_image(img: &Dib) -> bool {
    let t = Instant::now();
    let mut png = Vec::new();
    let encoded = encode_png(&mut png, img);
    let board = clipboard();
    board.clearContents();
    let ok = encoded.is_ok() && board.setData_forType(Some(&NSData::with_bytes(&png)), unsafe { NSPasteboardTypePNG });
    log::write(&format!("copy {}x{} ok={ok} {:.1}ms", img.w, img.h, t.elapsed().as_secs_f64() * 1e3));
    ok
}

pub fn copy_text(s: &str) -> bool {
    let board = clipboard();
    board.clearContents();
    board.setString_forType(&NSString::from_str(s), unsafe { NSPasteboardTypeString })
}

/// The picture on the clipboard, or else its text as a picture for a screen of
/// the given density.
pub fn paste_image(density: i32) -> Option<Dib> {
    picture().or_else(|| text_picture(&plain_text()?, density))
}

fn plain_text() -> Option<String> {
    let board = clipboard();
    let types = board.types()?;
    // Of copied files the text is only the name. Passwords, which password
    // managers mark, must not end up among the saved pins.
    let secret = NSString::from_str("org.nspasteboard.ConcealedType");
    if types.containsObject(unsafe { NSPasteboardTypeFileURL }) || types.containsObject(&secret) {
        return None;
    }
    Some(board.stringForType(unsafe { NSPasteboardTypeString })?.to_string())
}

/// Also when a picture file was copied.
fn picture() -> Option<Dib> {
    let board = clipboard();
    let image = NSImage::initWithPasteboard(NSImage::alloc(), &board)?;
    // Of several sizes, as in icons, the largest.
    let rep = image.representations().iter().max_by_key(|r| r.pixelsWide())?;
    let (w, h) = (rep.pixelsWide(), rep.pixelsHigh());
    let points = rep.size().width;
    let picture = unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) };
    if w <= 0 || h <= 0 {
        // A drawing without pixels, such as a PDF.
        return Dib::from_image(&*picture?, 2);
    }
    let rep = rep.downcast::<NSBitmapImageRep>().ok();
    let exact = rep.and_then(|r| r.CGImage()).or(picture)?;
    // Pictures copied from a Retina screen say so through their size in points.
    let density = if points > 0.0 && w as f64 / points > 1.5 { 2 } else { 1 };
    Dib::from_image(&exact, density)
}

/// The density is noted as the resolution, so Retina pictures open at their size.
pub fn encode_png(mut out: impl Write, img: &Dib) -> Result<(), png::EncodingError> {
    encode(&mut out, img)
}

/// Apart, so that the program holds the PNG library only once.
fn encode(out: &mut dyn Write, img: &Dib) -> Result<(), png::EncodingError> {
    let mut e = png::Encoder::new(out, img.w as u32, img.h as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    // 72 or 144 dots per inch, in dots per meter.
    let ppu = if img.density == 2 { 5669 } else { 2835 };
    e.set_pixel_dims(Some(png::PixelDimensions { xppu: ppu, yppu: ppu, unit: png::Unit::Meter }));
    let mut w = e.write_header()?;
    // Line by line, so it needs hardly any memory.
    let mut s = w.stream_writer_with_size(64 << 10)?;
    let mut line = vec![0u8; img.w as usize * 3];
    for row in img.pixels().chunks_exact(img.w as usize) {
        for (o, p) in line.chunks_exact_mut(3).zip(row) {
            o.copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
        s.write_all(&line)?;
    }
    s.finish()?;
    w.finish()
}

/// File name stem from the current time.
pub fn stamp() -> String {
    let t = log::now();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        t.year, t.month, t.day, t.hour, t.minute, t.second, t.milli
    )
}

fn write_png(dir: &Path, img: &Dib) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let base = stamp();
    for n in 0..100 {
        let name = if n == 0 { format!("{base}.png") } else { format!("{base}-{n}.png") };
        let path = dir.join(name);
        // create_new: never overwrite an existing screenshot
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => {
                let mut b = BufWriter::new(f);
                encode_png(&mut b, img).map_err(|e| e.to_string())?;
                b.flush().map_err(|e| e.to_string())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(tr("找不到可用的文件名。", "No free file name was found.").into())
}

static PENDING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Encodes and writes on a worker thread so the UI never waits; `done` runs there.
pub fn save(img: &Dib, dir: PathBuf, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
    spawn(img, move |img| write_png(&dir, img), done);
}

/// Saves to a path the user picked, replacing the file if it exists.
pub fn save_as(img: &Dib, path: PathBuf, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
    let write = move |img: &Dib| {
        let mut b = BufWriter::new(std::fs::File::create(&path).map_err(|e| e.to_string())?);
        encode_png(&mut b, img).map_err(|e| e.to_string())?;
        b.flush().map_err(|e| e.to_string())?;
        Ok(path)
    };
    spawn(img, write, done);
}

fn spawn(
    img: &Dib,
    write: impl FnOnce(&Dib) -> Result<PathBuf, String> + Send + 'static,
    done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
) {
    let Some(img) = img.copy() else { return done(Err(tr("内存不足。", "Out of memory.").into())) };
    let job = std::thread::spawn(move || {
        let t = Instant::now();
        let r = write(&img);
        log::write(&format!("save {}x{} {r:?} {:.1}ms", img.w, img.h, t.elapsed().as_secs_f64() * 1e3));
        done(r);
    });
    if let Ok(mut p) = PENDING.lock() {
        p.retain(|j| !j.is_finished());
        p.push(job);
    }
}

/// Called on exit so a save in progress is not cut off.
pub fn wait_for_saves() {
    let jobs = PENDING.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default();
    for j in jobs {
        let _ = j.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_round_trip() {
        let mut out = Vec::new();
        let mut d = Dib::new(2, 1).unwrap();
        d.pixels_mut().copy_from_slice(&[0xFF112233, 0x00445566]);
        encode_png(&mut out, &d).unwrap();
        let mut r = png::Decoder::new(&out[..]).read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size()];
        r.next_frame(&mut buf).unwrap();
        assert_eq!(buf, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
    }
}
