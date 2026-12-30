//! The settings window. Changes apply as soon as they are saved.

use crate::config::{Config, Dim, Super};
use crate::lang::{tr, trf, Language};
use crate::{app, autostart, hotkey, log, plugin, plugin_list, superkey};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::Path;

const WIDTH: f64 = 460.0;
const HEIGHT: f64 = 526.0;

/// The controls that hold the settings.
struct Form {
    window: Retained<NSWindow>,
    /// In the order of `Config::hotkeys`.
    hotkeys: [Retained<HotkeyButton>; 3],
    super_key: Retained<NSPopUpButton>,
    snap: Retained<NSButton>,
    dim: Retained<NSButton>,
    border: Retained<NSButton>,
    shadow: Retained<NSButton>,
    restore: Retained<NSButton>,
    autostart: Retained<NSButton>,
    dir: Retained<NSTextField>,
    language: Retained<NSPopUpButton>,
    plugins: Retained<NSTextField>,
}

thread_local! {
    static OPEN: RefCell<Option<Retained<Controller>>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct Hotkey {
    value: RefCell<String>,
    remark: OnceCell<Retained<NSTextField>>,
    recording: Cell<bool>,
}

define_class!(
    /// Shows a hotkey; after a click, the next key press replaces it.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniparusteHotkeyButton"]
    #[ivars = Hotkey]
    struct HotkeyButton;

    impl HotkeyButton {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _e: &NSEvent) {
            if let Some(w) = self.window() {
                w.makeFirstResponder(Some(self));
            }
            self.ivars().recording.set(true);
            self.setTitle(&NSString::from_str(tr("请按下新的热键...", "Press the new hotkey...")));
            self.say(tr("按 ⌫ 清除", "⌫ clears it"));
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            if self.ivars().recording.get() {
                self.stop();
                refresh();
            }
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) {
            if self.ivars().recording.get() {
                self.take(e);
            } else {
                unsafe { msg_send![super(self), keyDown: e] }
            }
        }

        /// Combinations with Command come here first.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, e: &NSEvent) -> bool {
            let on = self.ivars().recording.get();
            if on {
                self.take(e);
            }
            on
        }
    }
);

impl HotkeyButton {
    fn new(mtm: MainThreadMarker, value: &str, remark: Retained<NSTextField>) -> Retained<HotkeyButton> {
        let b = HotkeyButton::alloc(mtm).set_ivars(Hotkey::default());
        let b: Retained<HotkeyButton> = unsafe { msg_send![super(b), initWithFrame: CGRect::ZERO] };
        b.setBezelStyle(NSBezelStyle::Push);
        b.ivars().value.replace(value.into());
        let _ = b.ivars().remark.set(remark);
        b.stop();
        b
    }

    fn say(&self, s: &str) {
        if let Some(r) = self.ivars().remark.get() {
            r.setStringValue(&NSString::from_str(s));
        }
    }

    fn stop(&self) {
        self.ivars().recording.set(false);
        let s = hotkey::symbols(&self.ivars().value.borrow());
        self.setTitle(&NSString::from_str(if s.is_empty() { tr("无", "None") } else { &s }));
    }

    /// Takes a pressed combination, with a remark on whether it works.
    fn take(&self, e: &NSEvent) {
        let f = e.modifierFlags();
        let mods = [
            (hotkey::OPTION, NSEventModifierFlags::Option),
            (hotkey::CONTROL, NSEventModifierFlags::Control),
            (hotkey::SHIFT, NSEventModifierFlags::Shift),
            (hotkey::COMMAND, NSEventModifierFlags::Command),
        ];
        let mods: u32 = mods.iter().filter(|m| f.contains(m.1)).map(|m| m.0).sum();
        let code = e.keyCode() as u32;
        if code == 53 && mods == 0 {
            self.stop(); // Esc: leave it as it was
            return refresh();
        }
        // A key needed for typing must not be taken from every other program.
        let safe = mods & !hotkey::SHIFT != 0 || hotkey::works_alone(code);
        let new = match hotkey::name(mods, code) {
            _ if code == 51 && mods == 0 => String::new(), // Backspace
            None => return self.say(tr("这个键不支持", "This key can't be used")),
            Some(_) if !safe => return self.say(tr("请加上 ⌃、⌥ 或 ⌘", "Add ⌃, ⌥ or ⌘")),
            Some(s) => s,
        };
        self.ivars().value.replace(new);
        self.stop();
        refresh();
    }
}

/// Says beside each hotkey whether it works. When the window is `new`, those
/// that do get a hint on how to change them instead.
fn remarks(f: &Form, new: bool) {
    let keys = f.hotkeys.each_ref().map(|b| hotkey::parse(&b.ivars().value.borrow()));
    let names = app::config().hotkeys().map(|k| k.0);
    for (i, b) in f.hotkeys.iter().enumerate() {
        let same = (0..3).find(|&n| n != i && keys[i].is_some() && keys[n] == keys[i]);
        b.say(&match (keys[i], same) {
            (_, Some(n)) => trf!("✗ 与“{}”冲突", "✗ Same as “{}”", names[n]),
            (Some((m, k)), _) if !hotkey::is_free(m, k) => tr("✗ 已被系统或其他程序占用", "✗ Used by macOS or an app").into(),
            _ if new => tr("点击后按下新的组合键", "Click, then press keys").into(),
            (Some(_), _) => tr("✓ 未发现冲突", "✓ No clash found").into(),
            _ => tr("未设置", "Not set").into(),
        });
    }
}

fn refresh() {
    let c = OPEN.with(|o| o.try_borrow().ok().and_then(|o| o.clone()));
    if let Some(f) = c.as_ref().and_then(|c| c.ivars().get()) {
        remarks(f, false);
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniparusteSettings"]
    #[ivars = OnceCell<Form>]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSWindowDelegate for Controller {
        #[unsafe(method(windowWillClose:))]
        fn closing(&self, _n: &NSNotification) {
            app::resume_hotkeys();
            // Not while macOS is still busy with the window.
            app::on_main(|| {
                let shown = |c: &Retained<Controller>| c.ivars().get().is_some_and(|f| f.window.isVisible());
                OPEN.with_borrow_mut(|o| *o = o.take().filter(shown)); // it may be open again
            });
        }
    }

    impl Controller {
        #[unsafe(method(save:))]
        fn save(&self, _sender: Option<&AnyObject>) {
            if let Some(f) = self.ivars().get() {
                save(f);
            }
        }

        #[unsafe(method(cancel:))]
        fn cancel(&self, _sender: Option<&AnyObject>) {
            if let Some(f) = self.ivars().get() {
                f.window.close();
            }
        }

        #[unsafe(method(plugins:))]
        fn plugins(&self, _sender: Option<&AnyObject>) {
            if let Some(f) = self.ivars().get() {
                plugin_list::open(&f.window);
            }
        }

        #[unsafe(method(browse:))]
        fn browse(&self, _sender: Option<&AnyObject>) {
            let p = NSOpenPanel::openPanel(self.mtm());
            p.setCanChooseDirectories(true);
            p.setCanChooseFiles(false);
            p.setCanCreateDirectories(true);
            if p.runModal() != NSModalResponseOK {
                return;
            }
            if let (Some(f), Some(path)) = (self.ivars().get(), p.URL().and_then(|u| u.path())) {
                f.dir.setStringValue(&path);
            }
        }
    }
);

fn form(c: &Controller) -> Form {
    let mtm = MainThreadMarker::new().expect("main thread");
    let cfg = app::config();
    let rect = |x: f64, y: f64, w: f64, h: f64| CGRect::new(CGPoint::new(x, HEIGHT - y - h), CGSize::new(w, h));
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, WIDTH, HEIGHT),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(tr("Sniparuste 设置", "Sniparuste settings")));
    // Above the pins, which would hide it.
    window.setLevel(NSStatusWindowLevel + 1);
    let content = window.contentView().expect("content view");
    let text = |s: &str| NSString::from_str(s);
    let put = |v: &NSView, x: f64, y: f64, w: f64, h: f64| {
        v.setFrame(rect(x, y, w, h));
        content.addSubview(v);
    };
    let label = |s: &str, x: f64, y: f64, w: f64| {
        let l = NSTextField::labelWithString(&text(s), mtm);
        put(&l, x, y, w, 18.0);
        l
    };
    let faint = |s: &str, y: f64| {
        let l = label(s, 278.0, y, WIDTH - 288.0);
        l.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        l.setTextColor(Some(&NSColor::secondaryLabelColor()));
        l
    };
    let button = |s: &str, action: Sel, x: f64, y: f64, w: f64| {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&text(s), Some(c), Some(action), mtm) };
        put(&b, x, y, w, 30.0);
        b
    };
    let hot = |s: &str, value: &str, y: f64| {
        label(s, 20.0, y + 5.0, 84.0);
        let b = HotkeyButton::new(mtm, value, faint("", y + 5.0));
        put(&b, 104.0, y, 166.0, 28.0);
        b
    };
    let list = |names: &[&str], chosen: usize, y: f64| {
        let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), CGRect::ZERO, false);
        names.iter().for_each(|n| p.addItemWithTitle(&text(n)));
        p.selectItemAtIndex(chosen as isize);
        put(&p, 104.0, y, 166.0, 28.0);
        p
    };
    let check = |s: &str, on: bool, y: f64| {
        let b = unsafe { NSButton::checkboxWithTitle_target_action(&text(s), None, None, mtm) };
        b.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        put(&b, 20.0, y, WIDTH - 40.0, 22.0);
        b
    };

    let mut y = 18.0 - 34.0;
    let hotkeys = cfg.hotkeys().map(|(name, value)| {
        y += 34.0;
        hot(name, value, y)
    });
    label(tr("拖动贴图", "Drag to pin"), 20.0, 125.0, 84.0);
    let names = Super::ALL.map(|k| k.0.name());
    let super_key = list(&names, Super::ALL.iter().position(|k| k.0 == cfg.super_key).unwrap_or(0), 120.0);
    faint(
        if superkey::allowed() {
            tr("按住拖出范围，松开即贴", "Hold, drag, release to pin")
        } else {
            tr("需要“辅助功能”权限", "Needs Accessibility")
        },
        125.0,
    );
    let snap = check(tr("截图时自动识别窗口和边框（滚轮切换范围）", "Detect windows and boxes (scroll for larger areas)"), cfg.snap, 164.0);
    let dim = check(tr("截图时让选区外变暗", "Dim the screen outside the selection"), cfg.dim == Dim::Always, 190.0);
    let border = check(tr("贴图显示细边框", "Show a thin border around pins"), cfg.pin_border, 216.0);
    let shadow = check(tr("贴图显示发光阴影", "Show a glow around pins"), cfg.pin_shadow, 242.0);
    let restore = check(tr("启动时恢复上次的贴图（图片会存在本机）", "Restore pins on startup (stores them on this Mac)"), cfg.restore_pins, 268.0);
    let start = check(tr("登录时自动启动", "Start at login"), autostart::is_on(), 294.0);
    label(tr("保存目录（留空则存到“图片/Sniparuste”）", "Save folder (leave empty for Pictures/Sniparuste)"), 20.0, 332.0, WIDTH - 40.0);
    let dir = NSTextField::textFieldWithString(&text(&cfg.save_dir), mtm);
    put(&dir, 20.0, 356.0, 324.0, 24.0);
    button(tr("浏览...", "Browse..."), sel!(browse:), 350.0, 353.0, 94.0);
    label(tr("界面语言", "Language"), 20.0, 397.0, 84.0);
    let names = Language::ALL.map(|l| l.2);
    let language = list(&names, Language::ALL.iter().position(|l| l.0 == cfg.language).unwrap_or(0), 392.0);
    label(tr("插件", "Plugins"), 20.0, 433.0, 84.0);
    button(tr("管理插件...", "Manage plugins..."), sel!(plugins:), 104.0, 427.0, 166.0);
    let plugins = faint(&plugin_count(), 433.0);
    button(tr("取消", "Cancel"), sel!(cancel:), 252.0, 480.0, 92.0).setKeyEquivalent(&text("\u{1b}"));
    button(tr("保存", "Save"), sel!(save:), 350.0, 480.0, 92.0).setKeyEquivalent(&text("\r"));
    Form { window, hotkeys, super_key, snap, dim, border, shadow, restore, autostart: start, dir, language, plugins }
}

fn plugin_count() -> String {
    match plugin::installed().len() {
        0 => tr("未安装", "None installed").into(),
        n => trf!("已启用 {} / {}", "{} of {} turned on", plugin::active().len(), n),
    }
}

/// The plugin window was closed.
pub fn plugins_changed() {
    OPEN.with_borrow(|o| {
        if let Some(f) = o.as_ref().and_then(|c| c.ivars().get()) {
            f.plugins.setStringValue(&NSString::from_str(&plugin_count()));
        }
    });
}

/// Shows the list of plugins over the settings; for `--selftest`.
pub fn show_plugins() {
    let w = OPEN.with_borrow(|o| o.as_ref().and_then(|c| c.ivars().get()).map(|f| f.window.clone()));
    if let Some(w) = w {
        plugin_list::open(&w);
    }
}

/// Opens the window, or brings the open one to the front.
pub fn open() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    if OPEN.with_borrow(|o| o.is_none()) {
        // Otherwise pressing the current hotkey would act instead of being read.
        hotkey::clear();
        let c: Retained<Controller> = unsafe { msg_send![super(Controller::alloc(mtm).set_ivars(OnceCell::new())), init] };
        let f = form(&c);
        f.window.setDelegate(Some(ProtocolObject::from_ref(&*c)));
        f.window.center();
        remarks(&f, true);
        let _ = c.ivars().set(f);
        OPEN.set(Some(c));
    }
    app.activate();
    OPEN.with_borrow(|o| {
        if let Some(f) = o.as_ref().and_then(|c| c.ivars().get()) {
            f.window.makeKeyAndOrderFront(None);
            f.window.orderFrontRegardless();
        }
    });
}

pub fn close() {
    if let Some(c) = OPEN.take() {
        if let Some(f) = c.ivars().get() {
            f.window.close();
        }
    }
}

fn save(f: &Form) {
    let warn = |s: &str| {
        app::alert(tr("Sniparuste 设置", "Sniparuste settings"), s, &[tr("好", "OK")]);
    };
    let on = |b: &NSButton| b.state() == NSControlStateValueOn;
    let chosen = |p: &NSPopUpButton| p.indexOfSelectedItem().max(0) as usize;
    let dir = f.dir.stringValue().to_string();
    let dir = dir.trim().trim_matches('"');
    let [snip_hotkey, snip_pin_hotkey, pin_hotkey] = f.hotkeys.each_ref().map(|b| b.ivars().value.borrow().clone());
    let c = Config {
        snip_hotkey,
        snip_pin_hotkey,
        pin_hotkey,
        super_key: Super::ALL.get(chosen(&f.super_key)).map_or(Super::Off, |k| k.0),
        snap: on(&f.snap),
        dim: if on(&f.dim) { Dim::Always } else { Dim::Never },
        save_dir: match dir.strip_prefix("~/") {
            Some(rest) => std::env::home_dir().unwrap_or_default().join(rest).to_string_lossy().into(),
            None => dir.into(),
        },
        pin_border: on(&f.border),
        pin_shadow: on(&f.shadow),
        restore_pins: on(&f.restore),
        plugins_off: app::config().plugins_off.clone(),
        language: Language::ALL.get(chosen(&f.language)).map_or(Language::Auto, |l| l.0),
    };
    if !c.save_dir.is_empty() && !Path::new(&c.save_dir).is_absolute() {
        return warn(tr("保存目录要写完整路径，例如 /Users/me/截图。", "Enter the full path of the save folder, for example /Users/me/Screenshots."));
    }
    if let Some(s) = c.clash() {
        return warn(&s);
    }
    let taken = app::try_hotkeys(&c);
    hotkey::clear();
    if let Some(t) = taken {
        return warn(&trf!(
            "热键已被系统或其他程序占用：{}。请换一个，或先停用占用它的那一个。",
            "Already used by macOS or another program: {}. Choose another hotkey, or turn that one off first.",
            t
        ));
    }
    if let Err(e) = c.store() {
        return warn(&trf!("无法写入配置文件：\n{}", "Could not write the settings file:\n{}", e));
    }
    let needs_permission = c.super_key != Super::Off && !superkey::allowed();
    let newly = needs_permission && c.super_key != app::config().super_key;
    app::apply_config(c);
    if !autostart::apply(on(&f.autostart)) {
        log::write("start at login could not be changed");
        warn(tr("无法修改登录启动设置，其他设置已保存。", "The login setting could not be changed. Everything else was saved."));
    }
    f.window.close();
    if newly {
        app::explain_super_key();
    }
}
