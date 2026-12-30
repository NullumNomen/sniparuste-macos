//! Short messages in the corner of the screen. Notifications of the system
//! would need a permission and stay around in a list.

use crate::app;
use crate::layers::color;
use crate::panel::Panel;
use crate::screen::{cursor, flip};
use crate::toolbar::{INK, PANEL};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;
use objc2_quartz_core::CALayer;
use std::cell::{Cell, RefCell};

thread_local! {
    static SHOWN: RefCell<Option<Retained<Panel>>> = const { RefCell::new(None) };
    static NUMBER: Cell<u64> = const { Cell::new(0) };
}

/// Longer texts end in an ellipsis.
const MAX_CHARS: usize = 220;

pub fn show(title: &str, body: &str) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let mut text: String = body.chars().take(MAX_CHARS).collect();
    if text.len() < body.len() {
        text.push('…');
    }
    let (width, pad) = (320.0, 14.0);
    let ink = |a: f64| NSColor::colorWithSRGBRed_green_blue_alpha((INK >> 16) as f64 / 255.0, (INK >> 8 & 255) as f64 / 255.0, (INK & 255) as f64 / 255.0, a);
    let label = |s: &str, font: &NSFont, alpha: f64| {
        let l = NSTextField::wrappingLabelWithString(&NSString::from_str(s), mtm);
        l.setFont(Some(font));
        l.setTextColor(Some(&ink(alpha)));
        l.setSelectable(false);
        let room = CGRect::new(CGPoint::ZERO, CGSize::new(width - 2.0 * pad, 200.0));
        let h = l.cell().map_or(20.0, |c| c.cellSizeForBounds(room).height.ceil());
        (l, h)
    };
    let (head, hh) = label(title, &NSFont::boldSystemFontOfSize(13.0), 1.0);
    let (rest, rh) = label(&text, &NSFont::systemFontOfSize(12.0), 0.85);
    let height = 2.0 * pad + hh + 4.0 + rh;

    // Under the menu bar of the screen in use.
    let mouse = flip(CGRect::new(cursor(), CGSize::ZERO)).origin;
    let screens = NSScreen::screens(mtm);
    let inside = |r: CGRect| {
        mouse.x >= r.origin.x && mouse.x < r.origin.x + r.size.width && mouse.y >= r.origin.y && mouse.y <= r.origin.y + r.size.height
    };
    let Some(screen) = screens.iter().find(|s| inside(s.frame())).or_else(|| screens.firstObject()) else { return };
    let v = flip(screen.visibleFrame());
    let at = CGPoint::new(v.origin.x + v.size.width - width - 12.0, v.origin.y + 12.0);
    let panel = Panel::new(CGRect::new(at, CGSize::new(width, height)), NSStatusWindowLevel + 1);
    panel.setIgnoresMouseEvents(true);
    let view = NSView::initWithFrame(NSView::alloc(mtm), CGRect::new(CGPoint::ZERO, CGSize::new(width, height)));
    let back = CALayer::new();
    back.setBackgroundColor(Some(&color(PANEL, 0.96)));
    back.setCornerRadius(12.0);
    view.setLayer(Some(&back));
    view.setWantsLayer(true);
    head.setFrame(CGRect::new(CGPoint::new(pad, height - pad - hh), CGSize::new(width - 2.0 * pad, hh)));
    rest.setFrame(CGRect::new(CGPoint::new(pad, pad), CGSize::new(width - 2.0 * pad, rh)));
    view.addSubview(&head);
    view.addSubview(&rest);
    panel.setContentView(Some(&view));
    panel.orderFrontRegardless();
    if let Some(old) = SHOWN.replace(Some(panel)) {
        old.orderOut(None);
    }
    let n = NUMBER.get() + 1;
    NUMBER.set(n);
    app::after(2.5 + text.chars().count() as f64 / 40.0, move || {
        if NUMBER.get() == n {
            if let Some(p) = SHOWN.take() {
                p.orderOut(None);
            }
        }
    });
}
