//! The kind of window used for the overlay, pins and messages: no title bar,
//! and it takes the keyboard without bringing this program to the front.

use crate::screen::flip;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::CGRect;
use objc2_foundation::NSRect;

define_class!(
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniparustePanel"]
    pub struct Panel;

    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        /// macOS would move windows out from under the menu bar.
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain(&self, frame: NSRect, _screen: Option<&NSScreen>) -> NSRect {
            frame
        }
    }
);

impl Panel {
    /// `frame` in points from the top left. Not shown yet.
    pub fn new(frame: CGRect, level: NSWindowLevel) -> Retained<Panel> {
        let mtm = MainThreadMarker::new().expect("main thread");
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let p: Retained<Panel> = unsafe {
            msg_send![
                super(Panel::alloc(mtm).set_ivars(())),
                initWithContentRect: flip(frame),
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        unsafe {
            p.setReleasedWhenClosed(false);
        }
        p.setLevel(level);
        p.setOpaque(false);
        p.setBackgroundColor(Some(&NSColor::clearColor()));
        p.setHasShadow(false);
        p.setHidesOnDeactivate(false);
        p.setAnimationBehavior(NSWindowAnimationBehavior::None);
        // On every space, also beside full-screen programs.
        p.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        p
    }
}
