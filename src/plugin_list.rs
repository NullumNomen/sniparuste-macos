//! The sheet behind Settings > Plugins: turns plugins on and off and removes
//! them. Everything here takes effect at once.

use crate::lang::{tr, trf};
use crate::plugin::{self, Plugin};
use crate::{app, settings};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::*;
use std::cell::{OnceCell, RefCell};

const WIDTH: f64 = 560.0;
const HEIGHT: f64 = 340.0;

struct Sheet {
    window: Retained<NSWindow>,
    table: Retained<NSTableView>,
    remove: Retained<NSButton>,
    note: Retained<NSTextField>,
}

thread_local! {
    static OPEN: RefCell<Option<Retained<Controller>>> = const { RefCell::new(None) };
}

fn title() -> &'static str {
    tr("插件管理", "Plugins")
}

fn warn(s: &str) {
    app::alert(title(), s, &[tr("好", "OK")]);
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniparustePlugins"]
    #[ivars = OnceCell<Sheet>]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSControlTextEditingDelegate for Controller {}

    unsafe impl NSTableViewDataSource for Controller {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn rows(&self, _t: &NSTableView) -> NSInteger {
            plugin::installed().len() as NSInteger
        }
    }

    unsafe impl NSTableViewDelegate for Controller {
        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn cell(&self, t: &NSTableView, column: Option<&NSTableColumn>, row: NSInteger) -> Option<Retained<NSView>> {
            let column = column.map_or(0, |c| t.columnWithIdentifier(&c.identifier()));
            plugin::installed().get(row as usize).map(|p| cell(self, p, column, row))
        }

        #[unsafe(method(tableViewSelectionDidChange:))]
        fn selected(&self, _n: &NSNotification) {
            if let Some(s) = self.ivars().get() {
                s.remove.setEnabled(s.table.selectedRow() >= 0);
            }
        }
    }

    unsafe impl NSWindowDelegate for Controller {
        /// Back from the Finder, where a plugin may have been added.
        #[unsafe(method(windowDidBecomeKey:))]
        fn active(&self, _n: &NSNotification) {
            if plugin::rescan() {
                self.fill();
            }
        }
    }

    impl Controller {
        #[unsafe(method(toggle:))]
        fn toggle(&self, b: &NSButton) {
            let on = b.state() == NSControlStateValueOn;
            if let Some(p) = plugin::installed().get(b.tag() as usize) {
                if !switch(&p.id, on) {
                    b.setState(if on { NSControlStateValueOff } else { NSControlStateValueOn });
                }
            }
        }

        #[unsafe(method(remove:))]
        fn remove(&self, _sender: Option<&AnyObject>) {
            let row = self.ivars().get().map_or(-1, |s| s.table.selectedRow());
            if let Some(p) = usize::try_from(row).ok().and_then(|r| plugin::installed().get(r)) {
                remove(p);
                self.fill();
            }
        }

        #[unsafe(method(folder:))]
        fn folder(&self, _sender: Option<&AnyObject>) {
            let d = plugin::dir();
            match std::fs::create_dir_all(&d) {
                Ok(()) => app::open(&d.to_string_lossy(), false),
                Err(e) => warn(&trf!("无法创建文件夹：\n{}", "Could not create the folder:\n{}", e)),
            }
        }

        #[unsafe(method(done:))]
        fn done(&self, _sender: Option<&AnyObject>) {
            close();
        }
    }
);

impl Controller {
    /// One row per plugin, in the order of plugin::installed().
    fn fill(&self) {
        let Some(s) = self.ivars().get() else { return };
        s.table.reloadData();
        s.remove.setEnabled(s.table.selectedRow() >= 0);
        s.note.setStringValue(&NSString::from_str(if plugin::installed().is_empty() {
            tr(
                "还没有插件。把插件的文件夹放进插件文件夹，它就会出现在这里。",
                "No plugins yet. Put the folder of a plugin into the plugins folder and it appears here.",
            )
        } else {
            tr(
                "勾选的插件会出现在截图工具栏和贴图菜单里，改动立即生效。",
                "Checked plugins appear in the snipping toolbar and the menu of pins. Changes apply at once.",
            )
        }));
    }
}

fn cell(c: &Controller, p: &'static Plugin, column: isize, row: isize) -> Retained<NSView> {
    let mtm = c.mtm();
    if column == 0 {
        let label = NSString::from_str(p.label());
        let b = unsafe { NSButton::checkboxWithTitle_target_action(&label, Some(c), Some(sel!(toggle:)), mtm) };
        b.setState(if p.is_on() { NSControlStateValueOn } else { NSControlStateValueOff });
        b.setEnabled(p.fits());
        b.setTag(row);
        return b.into_super().into_super();
    }
    let text = match column {
        1 => p.category.label().to_string(),
        2 => match p.systems() {
            s if !p.fits() => trf!("仅 {}", "{} only", s),
            s if s.is_empty() => "-".into(),
            s => s,
        },
        _ => p.id.clone(),
    };
    let l = NSTextField::labelWithString(&NSString::from_str(&text), mtm);
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    if !p.fits() {
        l.setTextColor(Some(&NSColor::disabledControlTextColor()));
    }
    l.into_super().into_super()
}

/// Remembers whether the plugin is on; false if that could not be saved.
fn switch(id: &str, on: bool) -> bool {
    let mut c = (*app::config()).clone();
    c.plugins_off.retain(|p| p != id);
    if !on {
        c.plugins_off.push(id.into());
    }
    if let Err(e) = c.store() {
        warn(&trf!("无法写入配置文件：\n{}", "Could not write the settings file:\n{}", e));
        return false;
    }
    app::set_config(c);
    true
}

fn remove(p: &'static Plugin) {
    let question = trf!(
        "要移除插件“{}”吗？\n它的文件夹会放进废纸篓：\n{}",
        "Remove the plugin \"{}\"?\nIts folder goes to the Trash:\n{}",
        p.label(),
        p.dir().display()
    );
    if app::alert(title(), &question, &[tr("取消", "Cancel"), tr("移除", "Remove")]) {
        return;
    }
    match plugin::remove(p) {
        Ok(()) => {
            switch(&p.id, true); // on again if it is ever installed again
        }
        Err(e) => warn(&trf!("无法移除：\n{}", "It could not be removed:\n{}", e)),
    }
}

fn sheet(c: &Controller) -> Sheet {
    let mtm = c.mtm();
    let rect = |x: f64, y: f64, w: f64, h: f64| CGRect::new(CGPoint::new(x, HEIGHT - y - h), CGSize::new(w, h));
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, WIDTH, HEIGHT),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let content = window.contentView().expect("content view");
    let table = NSTableView::initWithFrame(NSTableView::alloc(mtm), CGRect::ZERO);
    let columns = [
        (tr("插件", "Plugin"), 160.0),
        (tr("功能", "Category"), 110.0),
        (tr("系统", "System"), 95.0),
        (tr("文件夹", "Folder"), 90.0),
    ];
    for (i, (name, width)) in columns.into_iter().enumerate() {
        let id = NSString::from_str(&i.to_string());
        let k = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &id);
        k.setTitle(&NSString::from_str(name));
        k.setWidth(width);
        table.addTableColumn(&k);
    }
    table.setRowHeight(18.0);
    unsafe {
        table.setDataSource(Some(ProtocolObject::from_ref(c)));
        table.setDelegate(Some(ProtocolObject::from_ref(c)));
    }
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(20.0, 20.0, WIDTH - 40.0, 218.0));
    scroll.setBorderType(NSBorderType::BezelBorder);
    scroll.setHasVerticalScroller(true);
    scroll.setDocumentView(Some(&table));
    content.addSubview(&scroll);
    let note = NSTextField::wrappingLabelWithString(&NSString::new(), mtm);
    note.setFrame(rect(20.0, 246.0, WIDTH - 40.0, 34.0));
    note.setFont(Some(&NSFont::systemFontOfSize(11.0)));
    note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    content.addSubview(&note);
    let button = |s: &str, action: Sel, x: f64, w: f64| {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(s), Some(c), Some(action), mtm) };
        b.setFrame(rect(x, 292.0, w, 30.0));
        content.addSubview(&b);
        b
    };
    let remove = button(tr("移除...", "Remove..."), sel!(remove:), 14.0, 100.0);
    button(tr("打开插件文件夹", "Open plugins folder"), sel!(folder:), 122.0, 170.0);
    button(tr("完成", "Done"), sel!(done:), WIDTH - 106.0, 92.0).setKeyEquivalent(&NSString::from_str("\r"));
    Sheet { window, table, remove, note }
}

/// Opens the sheet over the settings, which wait until it is closed.
pub fn open(parent: &NSWindow) {
    if OPEN.with_borrow(|o| o.is_some()) {
        return;
    }
    plugin::rescan();
    let mtm = MainThreadMarker::new().expect("main thread");
    let c: Retained<Controller> = unsafe { msg_send![super(Controller::alloc(mtm).set_ivars(OnceCell::new())), init] };
    let s = sheet(&c);
    s.window.setDelegate(Some(ProtocolObject::from_ref(&*c)));
    let window = s.window.clone();
    let _ = c.ivars().set(s);
    c.fill();
    OPEN.set(Some(c));
    parent.beginSheet_completionHandler(&window, None);
}

pub fn close() {
    let Some(c) = OPEN.take() else { return };
    if let Some(s) = c.ivars().get() {
        if let Some(p) = s.window.sheetParent() {
            p.endSheet(&s.window);
        }
        s.window.orderOut(None);
    }
    settings::plugins_changed();
    // Not while one of its buttons is still busy.
    app::later(c);
}
