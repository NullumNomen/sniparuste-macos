//! The program itself: menu bar icon, menus and hotkeys.

use crate::config::{Config, Dim};
use crate::lang::{self, tr, trf};
use crate::{export, hotkey, log, overlay, pin, plugin, screen, session, settings, superkey, toast};
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::{CGPoint, CGSize};
use objc2_foundation::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

static CONFIG: RwLock<Option<Arc<Config>>> = RwLock::new(None);

pub fn config() -> Arc<Config> {
    let c = CONFIG.read().ok().and_then(|c| c.clone());
    c.unwrap_or_default()
}

pub fn set_config(c: Config) {
    lang::apply(c.language);
    if let Ok(mut slot) = CONFIG.write() {
        *slot = Some(Arc::new(c));
    }
}

/// Runs `f` on the main thread, soon.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::main().exec_async(f);
}

/// Runs `f` on the main thread after some seconds.
pub fn after(seconds: f64, f: impl FnOnce() + Send + 'static) {
    let when = DispatchTime::try_from(Duration::from_secs_f64(seconds)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, f);
}

/// Lets go of `x` once the event being handled is over.
pub fn later(x: Retained<impl objc2::Message>) {
    let _ = Retained::autorelease_ptr(x);
}

/// A short message in the corner. Safe to call from any thread.
pub fn notify(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    on_main(move || toast::show(&title, &body));
}

pub fn save_done(r: Result<PathBuf, String>) {
    match r {
        Ok(p) => notify(tr("已保存", "Saved"), &p.display().to_string()),
        Err(e) => notify(tr("保存失败", "Could not save"), &e),
    }
}

/// How far the wheel turned, 120 for each notch and positive when turned away
/// from the user, whatever the scrolling direction in the system settings.
pub fn wheel(e: &NSEvent) -> i32 {
    let d = e.scrollingDeltaY() * if e.isDirectionInvertedFromDevice() { -1.0 } else { 1.0 };
    if e.hasPreciseScrollingDeltas() {
        (d * 5.0).round() as i32 // a trackpad, which counts in points
    } else {
        d.signum() as i32 * (d != 0.0) as i32 * 120
    }
}

/// Registers the hotkeys of `c`; what does not work comes back as text.
pub fn try_hotkeys(c: &Config) -> Option<String> {
    let all = c.hotkeys();
    let failed = hotkey::set(&all.map(|k| k.1));
    let name = |i: &usize| trf!("{}（{}）", "{} ({})", all[*i].0, hotkey::symbols(all[*i].1));
    (!failed.is_empty()).then(|| failed.iter().map(name).collect::<Vec<_>>().join(tr("、", ", ")))
}

pub fn resume_hotkeys() {
    let c = config();
    let failed = try_hotkeys(&c).map(|f| {
        trf!(
            "热键无效或已被占用：{}。可在菜单的“设置”里更换。",
            "Invalid or already in use: {}. You can change hotkeys under Settings in the menu.",
            f
        )
    });
    if let Some(s) = c.clash().or(failed) {
        log::write(&s);
        notify("Sniparuste", &s);
    }
}

pub fn apply_config(c: Config) {
    superkey::apply(c.super_key.bit());
    session::enable(c.restore_pins);
    set_config(c);
    pin::apply_config();
}

pub fn snip(quick: Option<CGPoint>, pin: bool) {
    let c = config();
    overlay::start(c.dim == Dim::Always, c.snap, quick, pin);
}

fn pin_clipboard() {
    if overlay::is_open() {
        return;
    }
    let number = export::clipboard_number();
    if pin::point_out_number(number) {
        return;
    }
    match export::paste_image() {
        Some(img) => {
            let p = screen::cursor();
            pin::from_clipboard(img, CGPoint::new(p.x.round(), p.y.round()), number);
        }
        None => notify(tr("没有可贴的图片", "Nothing to pin"), tr("剪贴板里没有图片。", "There is no image on the clipboard.")),
    }
}

pub fn open(path: &str, url: bool) {
    let s = NSString::from_str(path);
    let u = if url { NSURL::URLWithString(&s) } else { Some(NSURL::fileURLWithPath(&s)) };
    if let Some(u) = u {
        NSWorkspace::sharedWorkspace().openURL(&u);
    }
}

fn to_front() -> MainThreadMarker {
    let mtm = MainThreadMarker::new().expect("main thread");
    NSApplication::sharedApplication(mtm).activate();
    mtm
}

/// A message with buttons; true if the first one was chosen.
pub fn alert(title: &str, text: &str, buttons: &[&str]) -> bool {
    let a = NSAlert::new(to_front());
    a.setMessageText(&NSString::from_str(title));
    a.setInformativeText(&NSString::from_str(text));
    for b in buttons {
        a.addButtonWithTitle(&NSString::from_str(b));
    }
    a.window().setLevel(NSStatusWindowLevel + 2);
    a.runModal() == NSAlertFirstButtonReturn
}

/// Says why the permission is needed before macOS asks for it.
fn explain(title: &str, text: &str, ask: fn(), page: &str) {
    if alert(title, text, &[tr("打开系统设置", "Open System Settings"), tr("以后再说", "Not now")]) {
        ask(); // puts us on the list
        open(&format!("x-apple.systempreferences:com.apple.preference.security?{page}"), true);
    }
}

pub fn explain_capture() {
    on_main(|| {
        explain(
            tr("需要“录屏”权限", "Screen Recording permission needed"),
            tr(
                "没有这项权限，macOS 不允许任何程序截图。\n请在列表里打开 Sniparuste，然后重新启动它。\n\n图片只留在这台 Mac 上，Sniparuste 不联网。",
                "Without it, macOS lets no program take screenshots.\nTurn on Sniparuste in the list, then start it again.\n\nPictures stay on this Mac. Sniparuste never connects to a network.",
            ),
            screen::ask,
            "Privacy_ScreenCapture",
        );
    });
}

pub fn explain_super_key() {
    on_main(|| {
        explain(
            tr("需要“辅助功能”权限", "Accessibility permission needed"),
            &trf!(
                "按住 {} 拖动即可贴图，这需要 Sniparuste 在其他程序之前看到鼠标操作。\n请在列表里打开 Sniparuste，随后立即生效。\n\n它只留意这个键；按住它时才留意鼠标和 Esc。不需要此功能的话，可在设置里关闭。",
                "To pin by holding {} and dragging, Sniparuste has to see the mouse before other programs do.\nTurn on Sniparuste in the list; it works at once.\n\nIt watches only this key, and the mouse and Esc only while the key is held. You can turn this off in Settings.",
                config().super_key.name()
            ),
            superkey::ask,
            "Privacy_Accessibility",
        );
    });
}

/// The "save as" dialog.
pub fn ask_where_to_save() -> Option<PathBuf> {
    let p = NSSavePanel::savePanel(to_front());
    p.setNameFieldStringValue(&NSString::from_str(&format!("{}.png", export::stamp())));
    p.setLevel(NSStatusWindowLevel + 2);
    if p.runModal() != NSModalResponseOK {
        return None;
    }
    let path = PathBuf::from(p.URL()?.path()?.to_string());
    Some(if path.extension().is_some() { path } else { path.with_extension("png") })
}

pub fn menu() -> Retained<NSMenu> {
    let m = NSMenu::new(MainThreadMarker::new().expect("main thread"));
    m.setAutoenablesItems(false);
    m
}

pub fn menu_item(m: &NSMenu, title: &str, action: Sel, key: &str, mods: NSEventModifierFlags) -> Retained<NSMenuItem> {
    let i = unsafe { m.addItemWithTitle_action_keyEquivalent(&NSString::from_str(title), Some(action), &NSString::from_str(key)) };
    if !key.is_empty() {
        i.setKeyEquivalentModifierMask(mods);
    }
    i
}

pub fn menu_line(m: &NSMenu) {
    m.addItem(&NSMenuItem::separatorItem(MainThreadMarker::new().expect("main thread")));
}

/// What a menu needs to show a hotkey: a character and its modifiers.
fn shown_key(s: &str) -> (String, NSEventModifierFlags) {
    let Some((mods, code)) = hotkey::parse(s) else { return (String::new(), NSEventModifierFlags::empty()) };
    let name = hotkey::key_name(code).unwrap_or("");
    let special = match name {
        "Up" => Some(0xF700),
        "Down" => Some(0xF701),
        "Left" => Some(0xF702),
        "Right" => Some(0xF703),
        "Home" => Some(0xF729),
        "End" => Some(0xF72B),
        "PgUp" => Some(0xF72C),
        "PgDn" => Some(0xF72D),
        "Delete" => Some(0xF728),
        "Space" => Some(0x20),
        _ => name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).map(|n| 0xF703 + n),
    };
    let key = match special.and_then(char::from_u32) {
        Some(c) => c.to_string(),
        None if name.len() == 1 => name.to_lowercase(),
        None => String::new(),
    };
    let mut f = NSEventModifierFlags::empty();
    for (bit, flag) in [
        (hotkey::OPTION, NSEventModifierFlags::Option),
        (hotkey::CONTROL, NSEventModifierFlags::Control),
        (hotkey::SHIFT, NSEventModifierFlags::Shift),
        (hotkey::COMMAND, NSEventModifierFlags::Command),
    ] {
        if mods & bit != 0 {
            f |= flag;
        }
    }
    (key, f)
}

/// Fills the menu each time it opens, so it always fits language and settings.
fn fill_menu(m: &NSMenu, target: &Delegate) {
    m.removeAllItems();
    let c = config();
    let none = String::new();
    if c.super_key.bit() != 0 && !superkey::allowed() {
        let i = menu_item(m, tr("允许拖动贴图...", "Allow drag to pin..."), sel!(run:), "", NSEventModifierFlags::empty());
        i.setTag(10);
        unsafe { i.setTarget(Some(target)) };
        menu_line(m);
    }
    for (tag, title, key) in [
        (1, tr("截图", "Take screenshot"), &c.snip_hotkey),
        (11, tr("截图并贴图", "Snip and pin"), &c.snip_pin_hotkey),
        (2, tr("贴出剪贴板图片", "Pin clipboard image"), &c.pin_hotkey),
        (0, "", &none),
        (3, tr("显示/隐藏全部贴图", "Show/hide all pins"), &none),
        (4, tr("关闭全部贴图", "Close all pins"), &none),
        (9, tr("恢复刚关闭的贴图", "Restore last closed pin"), &none),
        (0, "", &none),
        (5, tr("打开保存目录", "Open save folder"), &none),
        (6, tr("设置...", "Settings..."), &none),
        (7, tr("查看日志", "View log"), &none),
        (0, "", &none),
        (8, tr("退出", "Quit"), &none),
    ] {
        if tag == 0 {
            menu_line(m);
            continue;
        }
        let (key, mods) = shown_key(key);
        let i = menu_item(m, title, sel!(run:), &key, mods);
        i.setTag(tag);
        unsafe { i.setTarget(Some(target)) };
    }
}

fn command(id: isize) {
    match id {
        // Give the menu time to fade so it is not in the picture.
        1 => after(0.2, || snip(None, false)),
        11 => after(0.2, || snip(None, true)),
        2 => pin_clipboard(),
        3 => pin::toggle_all(),
        4 => pin::close_all(),
        9 => {
            if !pin::restore() {
                notify(tr("没有可恢复的贴图", "Nothing to restore"), tr("最近没有关闭过贴图。", "No pins were closed recently."));
            }
        }
        5 => {
            let d = config().save_dir();
            let _ = std::fs::create_dir_all(&d);
            open(&d.to_string_lossy(), false);
        }
        6 => settings::open(),
        7 => open(&crate::config::log_path().to_string_lossy(), false),
        8 => NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread")).terminate(None),
        10 => explain_super_key(),
        _ => {}
    }
}

/// The two squares of the icon, in one color that macOS picks.
fn menu_bar_image() -> Retained<NSImage> {
    let svg = NSData::with_bytes(include_bytes!("../assets/menu-bar.svg"));
    let i = NSImage::initWithData(NSImage::alloc(), &svg).unwrap_or_else(|| NSImage::initWithSize(NSImage::alloc(), CGSize::new(18.0, 18.0)));
    i.setSize(CGSize::new(18.0, 18.0));
    i.setTemplate(true);
    i
}

thread_local! {
    static STATUS: RefCell<Option<Retained<NSStatusItem>>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniparusteDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _n: &NSNotification) {
            start(self);
        }

        /// Also comes when the user logs out.
        #[unsafe(method(applicationWillTerminate:))]
        fn ending(&self, _n: &NSNotification) {
            session::finish();
            export::wait_for_saves();
            log::write("exited");
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screens_changed(&self, _n: &NSNotification) {
            screen::changed();
            log::write(&format!("screens changed, desktop is now {:?}", screen::Desktop::now().bounds()));
            // The frozen picture no longer matches the desktop.
            overlay::cancel();
            pin::rescue_all();
        }

        /// The program was opened again although it runs already.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _app: &NSApplication, _visible: bool) -> bool {
            settings::open();
            false
        }
    }

    unsafe impl NSMenuDelegate for Delegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_opens(&self, m: &NSMenu) {
            fill_menu(m, self);
        }
    }

    impl Delegate {
        #[unsafe(method(run:))]
        fn run(&self, item: &NSMenuItem) {
            command(item.tag());
        }

        #[unsafe(method(windowMoved:))]
        fn window_moved(&self, _n: &NSNotification) {
            session::changed();
        }
    }
);

/// Never seen, but without it text fields would not know ⌘C and ⌘V.
fn edit_menu(app: &NSApplication) {
    let (bar, m) = (menu(), menu());
    let cmd = NSEventModifierFlags::Command;
    for (action, key) in [(sel!(cut:), "x"), (sel!(copy:), "c"), (sel!(paste:), "v"), (sel!(selectAll:), "a"), (sel!(performClose:), "w")] {
        menu_item(&m, key, action, key, cmd);
    }
    menu_item(&bar, "Edit", sel!(run:), "", cmd).setSubmenu(Some(&m));
    app.setMainMenu(Some(&bar));
}

fn start(d: &Delegate) {
    let mtm = MainThreadMarker::new().expect("main thread");
    edit_menu(&NSApplication::sharedApplication(mtm));
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
    if let Some(b) = item.button(mtm) {
        b.setImage(Some(&menu_bar_image()));
        b.setToolTip(Some(&NSString::from_str("Sniparuste")));
    }
    let m = menu();
    m.setDelegate(Some(ProtocolObject::from_ref(d)));
    item.setMenu(Some(&m));
    STATUS.set(Some(item));

    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            d,
            sel!(windowMoved:),
            Some(NSWindowDidMoveNotification),
            None,
        );
    }
    let (cfg, warning) = Config::load();
    let first_run = !crate::config::pins_dir().exists() && !screen::allowed();
    set_config(cfg);
    if let Some(w) = warning {
        log::write(&w);
        notify("Sniparuste", &w);
    }
    // In the order of `Config::hotkeys`.
    hotkey::listen(|n| match n {
        0 => snip(None, false),
        1 => snip(None, true),
        2 => pin_clipboard(),
        _ => {}
    });
    resume_hotkeys();
    let c = config();
    superkey::apply(c.super_key.bit());
    session::start(c.restore_pins);
    std::thread::spawn(plugin::installed); // so the first screenshot need not wait for it
    log::write(&format!("started, version {}, {:?}", env!("CARGO_PKG_VERSION"), screen::Desktop::now()));
    if first_run {
        notify("Sniparuste", &trf!("已在菜单栏运行。按 {} 截图。", "Running in the menu bar. Press {} to take a screenshot.", hotkey::symbols(&c.snip_hotkey)));
    }
    on_main(screen::prepare);
}

pub fn run() {
    let dir = crate::config::support_dir();
    let _ = std::fs::create_dir_all(&dir);
    // Kept locked until the process ends, however it does.
    let lock = std::fs::File::create(dir.join("lock"));
    if lock.as_ref().is_ok_and(|f| f.try_lock().is_err()) {
        return;
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let d: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*d)));
    app.run();
    drop(lock);
}
