//! Keeps the pins on disk so they are back after a restart, even after a crash.
//!
//! An image is written once and never changed: turning a pin makes a new image.
//! The index is replaced after the images it names are complete, and images
//! nobody names are deleted last, so every moment in between can be restored.

use crate::canvas::Dib;
use crate::{app, config, export, kv, log, pin};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Instant, SystemTime};

/// Changes are saved once there was none for this long (seconds).
const DELAY: f64 = 0.7;
const INDEX: &str = "pins.toml";

/// Everything about a pin except its pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub image: u64,
    /// The top left corner in points, measured from the main screen's.
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    /// Pixels of the picture per point: 2 for one from a Retina screen.
    pub density: i32,
    pub alpha: u8,
    pub topmost: bool,
    pub gray: bool,
    pub invert: bool,
}

enum Job {
    Save { images: Vec<(u64, Dib)>, index: String, keep: HashSet<u64> },
    Clear,
}

struct Session {
    jobs: Sender<Job>,
    worker: JoinHandle<()>,
    /// Images that are on disk or on their way there.
    written: HashSet<u64>,
    index: String,
    loading: Option<Receiver<(State, Dib)>>,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    /// Set while pins are being saved. Apart from SESSION because pins report
    /// changes at any time, also in the middle of being restored.
    static ON: Cell<bool> = const { Cell::new(false) };
    static CHANGES: Cell<u64> = const { Cell::new(0) };
}

/// A new image number, unique across runs.
pub fn new_id() -> u64 {
    static LAST: Mutex<u64> = Mutex::new(0);
    let now = SystemTime::UNIX_EPOCH.elapsed().map_or(1, |d| d.as_millis() as u64);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    *last = now.max(*last + 1);
    *last
}

fn image_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.png"))
}

/// Starts saving, after bringing back the pins of the last run.
pub fn start(on: bool) {
    let (jobs, rx) = channel();
    let worker = std::thread::spawn(move || {
        for job in rx {
            let t = Instant::now();
            let result = match &job {
                Job::Save { images, index, keep } => write(&config::pins_dir(), images, index, keep),
                Job::Clear => clear(&config::pins_dir()),
            };
            let what = match &job {
                Job::Save { images, keep, .. } => format!("{} pins, {} new images", keep.len(), images.len()),
                Job::Clear => "cleared".into(),
            };
            let ms = t.elapsed().as_secs_f64() * 1e3;
            log::write(&format!("session: {what} {} {ms:.1}ms", result.map_or_else(|e| e.to_string(), |_| "ok".into())));
        }
    });
    let loading = on.then(|| {
        let (tx, rx) = sync_channel(1);
        std::thread::spawn(move || {
            load(&config::pins_dir(), |s, p| tx.send((s, p)).is_ok() && {
                app::on_main(take_loaded);
                true
            });
            drop(tx);
            app::on_main(take_loaded);
        });
        rx
    });
    let s = Session { jobs, worker, written: HashSet::new(), index: String::new(), loading };
    SESSION.set(Some(s));
    if on {
        ON.set(true);
    } else if config::pins_dir().exists() {
        send(Job::Clear);
    }
}

fn send(job: Job) {
    SESSION.with_borrow(|s| {
        if let Some(s) = s {
            let _ = s.jobs.send(job);
        }
    });
}

/// Turns saving on or off; off deletes what was saved.
pub fn enable(on: bool) {
    if on == ON.get() || SESSION.with_borrow(|s| s.is_none()) {
        return;
    }
    SESSION.with_borrow_mut(|s| {
        if let Some(s) = s {
            s.written.clear();
            s.index.clear();
        }
    });
    ON.set(on);
    if on {
        changed();
    } else {
        send(Job::Clear);
    }
}

/// Call after any change to any pin; it is saved once things calm down.
pub fn changed() {
    if ON.get() {
        // Each change starts the wait anew.
        let n = CHANGES.get() + 1;
        CHANGES.set(n);
        app::after(DELAY, move || {
            if CHANGES.get() == n {
                save();
            }
        });
    }
}

/// Shows the pins read so far.
pub fn take_loaded() {
    loop {
        // The borrow must end before a window is created.
        let next = SESSION.with_borrow(|s| s.as_ref().and_then(|s| s.loading.as_ref()).map(|l| l.try_recv()));
        match next {
            Some(Ok((state, img))) => {
                let id = state.image;
                pin::revive(img, state);
                SESSION.with_borrow_mut(|s| s.as_mut().map(|s| s.written.insert(id)));
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                SESSION.with_borrow_mut(|s| s.as_mut().map(|s| s.loading = None));
                return save();
            }
            _ => return,
        }
    }
}

/// Hands the current state to the worker if it differs from the saved one.
pub fn save() {
    if !ON.get() {
        return;
    }
    // While old pins are still being read, saving would drop the rest.
    if SESSION.with_borrow(|s| s.as_ref().is_none_or(|s| s.loading.is_some())) {
        return;
    }
    let pins = pin::states();
    let index = render(&pins);
    SESSION.with_borrow_mut(|s| {
        let Some(s) = s.as_mut().filter(|s| s.index != index) else { return };
        let keep: HashSet<u64> = pins.iter().map(|p| p.image).collect();
        let mut images = Vec::new();
        for id in keep.difference(&s.written) {
            pin::with_image(*id, |d| images.extend(d.copy().map(|d| (*id, d))));
        }
        s.written = keep.clone();
        s.index = index.clone();
        let _ = s.jobs.send(Job::Save { images, index, keep });
    });
}

/// Saves what is pending and waits until it is on disk.
pub fn finish() {
    save();
    ON.set(false);
    if let Some(s) = SESSION.take() {
        drop(s.jobs);
        let _ = s.worker.join();
    }
}

fn render(pins: &[State]) -> String {
    let mut out = String::new();
    for p in pins {
        out += &format!(
            "[[pin]]\nimage = {}\nx = {:?}\ny = {:?}\nscale = {:?}\ndensity = {}\nalpha = {}\ntopmost = {}\ngray = {}\ninvert = {}\n\n",
            p.image, p.x, p.y, p.scale, p.density, p.alpha, p.topmost, p.gray, p.invert
        );
    }
    out
}

fn parse(text: &str) -> Result<Vec<State>, kv::Error> {
    let one = |s: &kv::Section| {
        let mut p = State { image: 0, x: 0.0, y: 0.0, scale: 1.0, density: 1, alpha: 255, topmost: true, gray: false, invert: false };
        s.plain("image", &mut p.image)?;
        s.plain("x", &mut p.x)?;
        s.plain("y", &mut p.y)?;
        s.plain("scale", &mut p.scale)?;
        s.plain("density", &mut p.density)?;
        s.plain("alpha", &mut p.alpha)?;
        s.plain("topmost", &mut p.topmost)?;
        s.plain("gray", &mut p.gray)?;
        s.plain("invert", &mut p.invert)?;
        Ok(p)
    };
    kv::parse(text)?.iter().skip(1).map(one).collect()
}

/// Writes through a temporary file, so `path` is never left half done.
fn replace(path: &Path, f: impl FnOnce(&mut BufWriter<fs::File>) -> std::io::Result<()>) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut b = BufWriter::new(fs::File::create(&tmp)?);
    f(&mut b)?;
    b.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    fs::rename(tmp, path)
}

fn write(dir: &Path, images: &[(u64, Dib)], index: &str, keep: &HashSet<u64>) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    for (id, p) in images {
        replace(&image_path(dir, *id), |b| {
            export::encode_png(b, p).map_err(std::io::Error::other)
        })?;
    }
    replace(&dir.join(INDEX), |b| b.write_all(index.as_bytes()))?;
    remove_images(dir, keep)
}

/// Deletes our images, except for `keep`. Other files are left alone.
fn remove_images(dir: &Path, keep: &HashSet<u64>) -> std::io::Result<()> {
    for f in fs::read_dir(dir)?.flatten() {
        let path = f.path();
        let ours = path.extension().is_some_and(|e| e == "png" || e == "tmp");
        let id = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u64>().ok());
        if ours && id.is_some_and(|id| !keep.contains(&id)) {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn clear(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    if dir.join(INDEX).exists() {
        fs::remove_file(dir.join(INDEX))?;
    }
    remove_images(dir, &HashSet::new())?;
    let _ = fs::remove_dir(dir); // stays if something else is in it
    Ok(())
}

/// Calls `f` for each saved pin, bottom one first, until it returns false.
fn load(dir: &Path, mut f: impl FnMut(State, Dib) -> bool) {
    let Ok(text) = fs::read_to_string(dir.join(INDEX)) else { return };
    let index = parse(&text).unwrap_or_else(|e| {
        log::write(&format!("session: bad index: {e}"));
        Vec::new()
    });
    for s in index {
        match fs::File::open(image_path(dir, s.image)).map_err(|e| e.to_string()).and_then(|f| read_png(f, s.density)) {
            Ok(p) => {
                if !f(s, p) {
                    return;
                }
            }
            Err(e) => log::write(&format!("session: image {} not restored: {e}", s.image)),
        }
    }
}

/// Reads a picture written by `export::encode_png`.
pub fn read_png(mut from: impl std::io::Read, density: i32) -> Result<Dib, String> {
    read(&mut from, density)
}

fn read(from: &mut dyn std::io::Read, density: i32) -> Result<Dib, String> {
    let mut r = png::Decoder::new(from).read_info().map_err(|e| e.to_string())?;
    let (w, h) = (r.info().width, r.info().height);
    if r.output_color_type() != (png::ColorType::Rgb, png::BitDepth::Eight) || w > 65_535 || h > 65_535 {
        return Err("unexpected format".into());
    }
    let mut d = Dib::new(w as i32, h as i32).ok_or("no memory")?;
    d.density = density.clamp(1, 2);
    for line in d.pixels_mut().chunks_exact_mut(w as usize) {
        let row = r.next_row().map_err(|e| e.to_string())?.ok_or("incomplete")?;
        for (o, p) in line.iter_mut().zip(row.data().chunks_exact(3)) {
            *o = (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32;
        }
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(image: u64) -> State {
        State { image, x: -5.5, y: 7.0, scale: 1.0 / 3.0, density: 2, alpha: 95, topmost: false, gray: true, invert: false }
    }
    fn image(c: u32) -> Dib {
        let mut d = Dib::new(3, 2).unwrap();
        d.pixels_mut().fill(c);
        d
    }
    fn loaded(dir: &Path) -> Vec<(State, u32)> {
        let mut v = Vec::new();
        load(dir, |s, p| {
            assert_eq!((p.w, p.h, p.density), (3, 2, 2));
            v.push((s, p.pixels()[0]));
            true
        });
        v
    }

    #[test]
    fn saves_replaces_and_clears() {
        let dir = std::env::temp_dir().join(format!("sniparuste-test-{}", new_id()));
        let keep = |v: &[u64]| v.iter().copied().collect::<HashSet<_>>();
        let two = [state(1), State { scale: 1.0, x: 0.0, ..state(2) }];
        write(&dir, &[(1, image(0x112233)), (2, image(0xFFFFFF))], &render(&two), &keep(&[1, 2])).unwrap();
        assert_eq!(loaded(&dir), [(two[0].clone(), 0x112233), (two[1].clone(), 0xFFFFFF)]);

        fs::write(dir.join("note.txt"), "not ours").unwrap();
        write(&dir, &[], &render(&two[1..]), &keep(&[2])).unwrap();
        assert_eq!(loaded(&dir), [(two[1].clone(), 0xFFFFFF)]);
        assert!(!image_path(&dir, 1).exists());

        // A damaged image must not take the others with it.
        write(&dir, &[(3, image(5))], &render(&[two[1].clone(), state(3)]), &keep(&[2, 3])).unwrap();
        fs::write(image_path(&dir, 2), "broken").unwrap();
        assert_eq!(loaded(&dir), [(state(3), 5)]);

        clear(&dir).unwrap();
        assert!(dir.join("note.txt").exists() && fs::read_dir(&dir).unwrap().count() == 1);
        fs::remove_dir_all(&dir).unwrap();
        clear(&dir).unwrap();
        assert!(loaded(&dir).is_empty());
    }

    #[test]
    fn ids_never_repeat() {
        let v: Vec<u64> = (0..1000).map(|_| new_id()).collect();
        assert!(v.windows(2).all(|w| w[0] < w[1]));
    }
}
