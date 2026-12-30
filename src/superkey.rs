//! Hold a modifier and drag: the area is pinned at once.
//!
//! An event tap sees the input before other programs do. It lives on a thread
//! of its own that does nothing else, so taking or saving a picture never
//! delays anyone's input. The mouse, and the keyboard for Esc, are only watched
//! while the modifier is down.

use crate::{app, log, overlay};
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use std::ffi::c_void;
use std::ptr::{null_mut, NonNull};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;

const NONE: u32 = 0;
const DRAG: u32 = 1;
/// Cancelled, but the button is still down.
const DONE: u32 = 2;

/// The modifier to watch, as a bit of `hotkey`; 0 for none.
static KEY: AtomicU32 = AtomicU32::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static STATE: AtomicU32 = AtomicU32::new(NONE);
static KEYS: AtomicPtr<CFMachPort> = AtomicPtr::new(null_mut());
static MOUSE: AtomicPtr<CFMachPort> = AtomicPtr::new(null_mut());
/// Whether the mouse is meant to be watched right now.
static MOUSE_ON: AtomicBool = AtomicBool::new(false);
/// Where the mouse is, if the main thread has not heard of it yet.
static MOVED: Mutex<Option<CGPoint>> = Mutex::new(None);

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    static kAXTrustedCheckOptionPrompt: &'static CFString;
}

/// Whether macOS lets us see the input.
pub fn allowed() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Lets macOS show its question.
pub fn ask() {
    unsafe {
        let options = CFDictionary::from_slices(&[kAXTrustedCheckOptionPrompt], &[CFBoolean::new(true)]);
        AXIsProcessTrustedWithOptions(&*options as *const _ as _);
    }
}

/// Watches for `key`, a modifier bit of `hotkey`; 0 turns the feature off.
/// Without the permission it starts as soon as that is given.
pub fn apply(key: u32) {
    KEY.store(key, Relaxed);
    if key == 0 {
        watch_mouse(false);
        enable(&KEYS, false);
    } else if RUNNING.load(Relaxed) {
        enable(&KEYS, true);
    } else if allowed() {
        RUNNING.store(true, Relaxed);
        std::thread::spawn(watch);
    } else {
        app::after(2.0, || {
            if KEY.load(Relaxed) != 0 && !RUNNING.load(Relaxed) {
                apply(KEY.load(Relaxed));
            }
        });
    }
}

/// Does nothing if the tap is in that state already: turning a tap off sends
/// it an event about that, even if it was off.
fn enable(tap: &AtomicPtr<CFMachPort>, on: bool) {
    if let Some(t) = unsafe { tap.load(Relaxed).as_ref() } {
        if CGEvent::tap_is_enabled(t) != on {
            CGEvent::tap_enable(t, on);
        }
    }
}

fn watch_mouse(on: bool) {
    MOUSE_ON.store(on, Relaxed);
    enable(&MOUSE, on);
}

fn watch() {
    let bit = |t: CGEventType| 1u64 << t.0;
    let mouse = bit(CGEventType::LeftMouseDown)
        | bit(CGEventType::LeftMouseUp)
        | bit(CGEventType::LeftMouseDragged)
        | bit(CGEventType::KeyDown);
    let taps = [(&KEYS, bit(CGEventType::FlagsChanged)), (&MOUSE, mouse)];
    for (slot, events) in taps {
        let made = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                events,
                Some(on_event),
                null_mut(),
            )
        };
        let Some(tap) = made else {
            log::write("super key: event tap failed");
            RUNNING.store(false, Relaxed);
            return;
        };
        let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0);
        if let Some(l) = CFRunLoop::current() {
            l.add_source(source.as_deref(), unsafe { kCFRunLoopCommonModes });
        }
        // Kept for the rest of the run.
        slot.store(CFRetained::into_raw(tap).as_ptr(), Relaxed);
    }
    watch_mouse(false);
    log::write("super key: watching");
    CFRunLoop::run();
}

/// The modifiers held, as bits of `hotkey`.
fn held(e: &CGEvent) -> u32 {
    let f = CGEvent::flags(Some(e));
    [CGEventFlags::MaskAlternate, CGEventFlags::MaskControl, CGEventFlags::MaskShift, CGEventFlags::MaskCommand]
        .iter()
        .enumerate()
        .filter(|(_, m)| f.contains(**m))
        .map(|(i, _)| 1 << i)
        .sum()
}

extern "C-unwind" fn on_event(_: CGEventTapProxy, kind: CGEventType, e: NonNull<CGEvent>, _: *mut c_void) -> *mut CGEvent {
    let pass = e.as_ptr();
    let e = unsafe { e.as_ref() };
    let state = STATE.load(Relaxed);
    let key = KEY.load(Relaxed);
    match kind {
        CGEventType::FlagsChanged => {
            // Watch until the button is up as well.
            watch_mouse(state != NONE || key != 0 && held(e) == key);
        }
        CGEventType::LeftMouseDown if state == NONE && key != 0 && held(e) == key && !overlay::is_open() => {
            STATE.store(DRAG, Relaxed);
            let p = CGEvent::location(Some(e));
            app::on_main(move || app::snip(Some(p), true));
            return null_mut(); // the window below must not notice the drag
        }
        CGEventType::LeftMouseDragged if state == DRAG => {
            // The main thread may be behind: it needs only the newest position.
            let p = CGEvent::location(Some(e));
            if let Ok(mut m) = MOVED.lock() {
                if m.replace(p).is_none() {
                    app::on_main(|| {
                        if let Some(p) = MOVED.lock().ok().and_then(|mut m| m.take()) {
                            overlay::quick_move(p);
                        }
                    });
                }
            }
        }
        CGEventType::LeftMouseUp if state != NONE => {
            STATE.store(NONE, Relaxed);
            if state == DRAG {
                let p = CGEvent::location(Some(e));
                app::on_main(move || overlay::quick_end(Some(p)));
            }
            watch_mouse(held(e) == key);
            return null_mut();
        }
        CGEventType::KeyDown if state == DRAG => {
            const ESCAPE: i64 = 53;
            if CGEvent::integer_value_field(Some(e), CGEventField::KeyboardEventKeycode) == ESCAPE {
                STATE.store(DONE, Relaxed);
                app::on_main(|| overlay::quick_end(None));
                return null_mut();
            }
        }
        // macOS turns taps off now and then, for example after a hiccup.
        // This also comes after turning one off ourselves.
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
            if key != 0 {
                enable(&KEYS, true);
                enable(&MOUSE, MOUSE_ON.load(Relaxed));
            }
        }
        _ => {}
    }
    pass
}
