//! `--selftest <dir>`: runs the real drawing and window code on a made-up
//! screen, writing timings and pictures. Needs no permission.

use crate::annot::Kind;
use crate::canvas::Dib;
use crate::geom::R;
use crate::lang::{self, Language};
use crate::overlay::{self, Overlay};
use crate::screen::{self, Desktop};
use crate::toolbar::Tool;
use crate::{export, pin, plugin_list, settings, toast};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_core_foundation::{kCFRunLoopDefaultMode, CFRunLoop, CGPoint, CGRect, CGSize};
use std::fmt::Write;
use std::path::Path;
use std::time::Instant;

const W: i32 = 3840;
const H: i32 = 2160;

fn fake_screen() -> Dib {
    let mut d = Dib::new(W, H).expect("4K bitmap");
    for (i, p) in d.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i as u32 % W as u32, i as u32 / W as u32);
        let tile = (x / 120 + y / 120) % 2 * 24 + (x / 3 ^ y / 3) % 5 * 8;
        *p = (90 + tile + x * 90 / W as u32) << 16 | (120 + tile + y * 80 / H as u32) << 8 | (150 + tile);
    }
    d.density = 2;
    d
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn picture(dir: &Path, name: &str, d: &Dib) {
    let f = std::fs::File::create(dir.join(name)).expect("create png");
    export::encode_png(std::io::BufWriter::new(f), d).expect("encode png");
}

fn wait(seconds: f64) {
    CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, seconds, false);
}

/// Memory in use, in MB.
fn memory() -> f64 {
    let mut i: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    unsafe {
        libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, &mut i as *mut _ as _);
    }
    i.ri_phys_footprint as f64 / 1e6
}

pub fn run(dir: &str) {
    let mtm = MainThreadMarker::new().expect("main thread");
    NSApplication::sharedApplication(mtm).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let dir = Path::new(dir);
    let mut out = String::new();
    export::use_stand_in();

    let real = Desktop::now();
    let _ = writeln!(out, "{real:?}");
    if screen::allowed() {
        for i in 0..3 {
            let t = Instant::now();
            let live = screen::capture(&real);
            let _ = writeln!(out, "real capture {i}: ok={} {:.1}ms", live.is_some(), ms(t));
            if let Some(d) = live.filter(|_| i == 2) {
                let _ = writeln!(out, "{}", overlay::edges_of(&d));
            }
        }
        let t = Instant::now();
        let n = screen::windows().len();
        let _ = writeln!(out, "{n} windows listed in {:.2}ms", ms(t));
    } else {
        let _ = writeln!(out, "real capture: no permission");
    }

    if screen::allowed() {
        let _ = writeln!(out, "{}", objc2::rc::autoreleasepool(|_| overlay::usage(wait, memory)));
        let (line, seen) = objc2::rc::autoreleasepool(|_| overlay::live(wait));
        let _ = writeln!(out, "{line}");
        for (name, d) in seen {
            picture(dir, &format!("{name}.png"), &d);
        }
        pin::forget();
        let mut used = Vec::new();
        for _ in 0..12 {
            objc2::rc::autoreleasepool(|_| overlay::snip_and_pin(&wait));
            objc2::rc::autoreleasepool(|_| pin::close_all());
            pin::forget();
            wait(0.1);
            used.push(memory());
        }
        let _ = writeln!(out, "memory after each of 12 snips pinned, copied and closed: {used:.0?} MB");
    }

    // A Retina screen that is not there; its windows are never shown.
    let frame = CGRect::new(CGPoint::ZERO, CGSize::new(W as f64 / 2.0, H as f64 / 2.0));
    let desktop = Desktop { screens: vec![screen::Screen::made_up(frame, 2)], scale: 2 };
    // macOS lets go of what an event has used after each event; so do we here.
    for dim in [true, false] {
        objc2::rc::autoreleasepool(|_| {
            let shot = fake_screen();
            let t = Instant::now();
            let mut o = Overlay::new(shot, (0, 0), dim, &desktop.areas(), (500, 400), 2.0).expect("overlay");
            o.attach(&desktop);
            let _ = writeln!(out, "4K overlay dim={dim}: prepared in {:.1}ms", ms(t));
            o.mouse_down((600, 500));
            let (mut total, mut max) = (0f64, 0f64);
            for i in 1..=200 {
                let t = Instant::now();
                o.mouse_move((600 + i * 12, 500 + i * 6));
                let e = ms(t);
                total += e;
                max = max.max(e);
            }
            let _ = writeln!(out, "  drag step: avg {:.2}ms, max {max:.2}ms", total / 200.0);
            let show = |o: &Overlay, name: &str| picture(dir, &format!("{name}-dim-{dim}.png"), &o.picture().expect("picture"));
            show(&o, "drag");
            o.mouse_up((3000, 1700));
            show(&o, "selected");
            let _ = writeln!(out, "  {}", overlay::exercise(&mut o));
            show(&o, "annotated");
            if dim {
                for (tool, hide) in [(Tool::Pen, Kind::Smear), (Tool::Mosaic, Kind::Smear), (Tool::Mosaic, Kind::Smudge)] {
                    let _ = writeln!(out, "  {}", overlay::scribble(&mut o, tool, hide));
                }
                let _ = writeln!(out, "  {}", overlay::shift(&mut o));
                show(&o, "moved");
            }
        });
    }
    let mut hovered = None;
    let line = overlay::hover(fake_screen(), &desktop.areas(), &desktop, |o| hovered = o.picture()).expect("hover");
    let _ = writeln!(out, "{line}");
    picture(dir, "hover.png", &hovered.expect("picture"));

    let shot = fake_screen();
    let mut times = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        objc2::rc::autoreleasepool(|_| {
            pin::create(shot.crop(&shot.bounds()).expect("crop"), CGPoint::ZERO);
            times.push(ms(t));
            pin::close_all();
        });
    }
    let _ = writeln!(out, "4K pin, crop to shown: {times:.1?} ms");
    let (t, before) = (Instant::now(), memory());
    while pin::packed().is_none() && ms(t) < 5000.0 {
        wait(0.005);
    }
    let bytes = pin::packed().map(|b| b as f64 / 1e6);
    let _ = writeln!(out, "closed 4K pins packed after {:.0} ms: {bytes:.1?} MB, memory {before:.0} -> {:.0} MB", ms(t), memory());
    let mut times = Vec::new();
    loop {
        let t = Instant::now();
        if !objc2::rc::autoreleasepool(|_| pin::restore()) {
            break;
        }
        times.push(ms(t));
    }
    let shown = memory();
    objc2::rc::autoreleasepool(|_| pin::close_all());
    pin::forget();
    wait(0.3);
    let _ = writeln!(out, "restored in {times:.1?} ms; memory {shown:.0} MB, all closed and dropped {:.0} MB", memory());
    let small = || shot.crop(&R::new(300, 300, 700, 540)).expect("crop");
    let _ = writeln!(out, "{}", pin::exercise(small(), CGPoint::new(300.0, 300.0)));

    pin::create(small(), CGPoint::new(200.0, 200.0));
    toast::show("已复制 / Copied", "Sniparuste 中文 and English, long enough for a second line of text in the message.");
    for (l, name) in [(Language::Zh, "zh"), (Language::En, "en")] {
        lang::apply(l);
        settings::open();
        wait(0.4);
        if screen::allowed() {
            if let Some(d) = screen::capture(&real) {
                picture(dir, &format!("windows-{name}.png"), &d);
            }
        }
        settings::show_plugins();
        wait(0.6);
        if screen::allowed() {
            if let Some(d) = screen::capture(&real) {
                picture(dir, &format!("plugins-{name}.png"), &d);
            }
        }
        plugin_list::close();
        settings::close();
    }
    pin::close_all();
    pin::forget();

    let before = memory();
    for _ in 0..200 {
        objc2::rc::autoreleasepool(|_| {
            pin::create(shot.crop(&R::new(10, 10, 210, 210)).expect("crop"), CGPoint::ZERO);
            pin::close_all();
            pin::forget();
            let mut o = Overlay::new(Dib::new(640, 640).expect("small"), (0, 0), true, &desktop.areas(), (5, 5), 2.0).expect("overlay");
            o.attach(&desktop);
        });
        wait(0.001);
    }
    let _ = writeln!(out, "memory before/after 200 cycles: {before:.0} / {:.0} MB", memory());

    let t = Instant::now();
    let _ = export::encode_png(std::io::sink(), &shot);
    let _ = writeln!(out, "4K PNG encode (on another thread in the app): {:.1}ms", ms(t));
    print!("{out}");
    std::fs::write(dir.join("selftest.txt"), out).expect("write report");
}
