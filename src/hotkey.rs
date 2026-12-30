//! Global hotkeys, and the names of keys. Carbon still is the usual way: it
//! needs no permission and the program sees nothing but its own hotkeys.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::{null_mut, NonNull};
use objc2_core_foundation::{CFArray, CFRetained};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

/// Modifier bits.
pub const OPTION: u32 = 1;
pub const CONTROL: u32 = 2;
pub const SHIFT: u32 = 4;
pub const COMMAND: u32 = 8;

/// In the order they are written.
const MODIFIERS: [(u32, &str, char); 4] =
    [(CONTROL, "Ctrl", '⌃'), (OPTION, "Option", '⌥'), (SHIFT, "Shift", '⇧'), (COMMAND, "Cmd", '⌘')];

/// Key codes, which mean places on a US keyboard.
const KEYS: [(u32, &str); 95] = [
    (0, "A"), (11, "B"), (8, "C"), (2, "D"), (14, "E"), (3, "F"), (5, "G"), (4, "H"), (34, "I"), (38, "J"),
    (40, "K"), (37, "L"), (46, "M"), (45, "N"), (31, "O"), (35, "P"), (12, "Q"), (15, "R"), (1, "S"), (17, "T"),
    (32, "U"), (9, "V"), (13, "W"), (7, "X"), (16, "Y"), (6, "Z"), (29, "0"), (18, "1"), (19, "2"), (20, "3"),
    (21, "4"), (23, "5"), (22, "6"), (26, "7"), (28, "8"), (25, "9"), (122, "F1"), (120, "F2"), (99, "F3"),
    (118, "F4"), (96, "F5"), (97, "F6"), (98, "F7"), (100, "F8"), (101, "F9"), (109, "F10"), (103, "F11"),
    (111, "F12"), (105, "F13"), (107, "F14"), (113, "F15"), (106, "F16"), (64, "F17"), (79, "F18"), (80, "F19"),
    (90, "F20"), (115, "Home"), (119, "End"), (116, "PgUp"), (121, "PgDn"), (114, "Insert"), (117, "Delete"),
    (49, "Space"), (123, "Left"), (124, "Right"), (125, "Down"), (126, "Up"), (27, "-"), (24, "="), (33, "["),
    (30, "]"), (41, ";"), (39, "'"), (43, ","), (47, "."), (44, "/"), (42, "\\"), (50, "`"), (82, "Num0"),
    (83, "Num1"), (84, "Num2"), (85, "Num3"), (86, "Num4"), (87, "Num5"), (88, "Num6"), (89, "Num7"),
    (91, "Num8"), (92, "Num9"), (65, "NumDecimal"), (67, "NumMultiply"), (69, "NumAdd"), (75, "NumDivide"),
    (78, "NumSubtract"), (81, "NumEquals"), (76, "NumEnter"),
];

pub fn key_name(code: u32) -> Option<&'static str> {
    KEYS.iter().find(|k| k.0 == code).map(|k| k.1)
}

/// Whether a key may be a hotkey without Control, Option or Command. Keys
/// needed for typing and basic editing may not.
pub fn works_alone(code: u32) -> bool {
    let n = key_name(code).unwrap_or("");
    matches!(n, "Home" | "End" | "PgUp" | "PgDn" | "Insert") || n.len() > 1 && n.starts_with('F')
}

/// Parses e.g. "Ctrl+Option+A" into modifier bits and a key code.
pub fn parse(s: &str) -> Option<(u32, u32)> {
    let (mut mods, mut key) = (0, None);
    for part in s.split('+').map(str::trim) {
        if let Some(m) = MODIFIERS.iter().find(|m| m.1.eq_ignore_ascii_case(part)) {
            mods |= m.0;
        } else if key.is_some() {
            return None;
        } else {
            key = Some(KEYS.iter().find(|k| k.1.eq_ignore_ascii_case(part))?.0);
        }
    }
    key.map(|k| (mods, k))
}

/// The inverse of `parse`; None for keys that cannot be hotkeys here.
pub fn name(mods: u32, code: u32) -> Option<String> {
    let k = key_name(code)?;
    Some(MODIFIERS.iter().filter(|m| mods & m.0 != 0).map(|m| format!("{}+", m.1)).collect::<String>() + k)
}

/// As macOS writes it in menus: ⌃⌥A.
pub fn symbols(s: &str) -> String {
    let Some((mods, code)) = parse(s) else { return s.into() };
    let signs = MODIFIERS.iter().filter(|m| mods & m.0 != 0).map(|m| m.2);
    signs.collect::<String>() + key_name(code).unwrap_or("")
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(target: *mut c_void, f: Handler, n: usize, types: *const EventType, data: *mut c_void, out: *mut *mut c_void) -> i32;
    fn GetEventParameter(event: *mut c_void, name: u32, kind: u32, actual: *mut u32, size: usize, got: *mut usize, out: *mut c_void) -> i32;
    fn RegisterEventHotKey(code: u32, mods: u32, id: HotKeyId, target: *mut c_void, options: u32, out: *mut *mut c_void) -> i32;
    fn UnregisterEventHotKey(key: *mut c_void) -> i32;
    fn CopySymbolicHotKeys(out: *mut *const CFArray) -> i32;
}

const fn four(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

/// Fails if the key is reserved. macOS does not tell when another program has
/// registered it the usual way: then both get it.
const EXCLUSIVE: u32 = 1;

thread_local! {
    static ACTIVE: RefCell<Vec<*mut c_void>> = const { RefCell::new(Vec::new()) };
    static PRESSED: Cell<Option<fn(u32)>> = const { Cell::new(None) };
}

extern "C" fn on_event(_: *mut c_void, event: *mut c_void, _: *mut c_void) -> i32 {
    let mut id = HotKeyId { signature: 0, id: 0 };
    let size = std::mem::size_of::<HotKeyId>();
    let r = unsafe {
        GetEventParameter(event, four(b"----"), four(b"hkid"), null_mut(), size, null_mut(), &mut id as *mut _ as _)
    };
    if let Some(f) = PRESSED.get().filter(|_| r == 0) {
        f(id.id);
    }
    0
}

/// Has `f` called with the number of each hotkey pressed.
pub fn listen(f: fn(u32)) {
    PRESSED.set(Some(f));
    let types = EventType { class: four(b"keyb"), kind: 5 };
    unsafe {
        InstallEventHandler(GetApplicationEventTarget(), on_event, 1, &types, null_mut(), null_mut());
    }
}

/// Modifiers as Carbon has them.
fn carbon(mods: u32) -> u32 {
    let all = [(COMMAND, 0x100), (SHIFT, 0x200), (OPTION, 0x800), (CONTROL, 0x1000)];
    all.iter().filter(|m| mods & m.0 != 0).map(|m| m.1).sum()
}

/// Whether macOS itself uses this key, as it does ⇧⌘4.
fn is_system(mods: u32, code: u32) -> bool {
    let mut list = std::ptr::null();
    if unsafe { CopySymbolicHotKeys(&mut list) } != 0 {
        return false;
    }
    let Some(list) = NonNull::new(list as *mut CFArray) else { return false };
    let list = unsafe { CFRetained::from_raw(list) };
    // Arrays and dictionaries are the same thing in Foundation.
    let list = unsafe { &*(&*list as *const CFArray as *const NSArray<NSDictionary<NSString, NSNumber>>) };
    let value = |d: &NSDictionary<NSString, NSNumber>, key: &str| d.objectForKey(&NSString::from_str(key)).map_or(0, |n| n.as_u32());
    let found = list.iter().any(|d| {
        value(&d, "kHISymbolicHotKeyEnabled") != 0
            && value(&d, "kHISymbolicHotKeyCode") == code
            && value(&d, "kHISymbolicHotKeyModifiers") & carbon(15) == carbon(mods)
    });
    found
}

fn register(id: u32, mods: u32, code: u32, options: u32) -> Option<*mut c_void> {
    let mods = carbon(mods);
    let mut key = null_mut();
    let id = HotKeyId { signature: four(b"SnpR"), id };
    let r = unsafe { RegisterEventHotKey(code, mods, id, GetApplicationEventTarget(), options, &mut key) };
    (r == 0).then_some(key)
}

/// Replaces all hotkeys, numbered from 0; empty ones are left out. Returns the
/// numbers of those that do not work or belong to macOS.
pub fn set(keys: &[&str]) -> Vec<usize> {
    clear();
    let mut failed = Vec::new();
    for (i, k) in keys.iter().enumerate().filter(|k| !k.1.is_empty()) {
        let key = parse(k);
        let system = key.is_some_and(|(m, c)| is_system(m, c));
        let made = key.and_then(|(m, c)| register(i as u32, m, c, 0));
        if system || made.is_none() {
            failed.push(i);
        }
        ACTIVE.with_borrow_mut(|a| a.extend(made));
    }
    failed
}

pub fn clear() {
    for h in ACTIVE.take() {
        unsafe {
            UnregisterEventHotKey(h);
        }
    }
}

/// Whether neither macOS nor another program is known to hold this hotkey.
pub fn is_free(mods: u32, code: u32) -> bool {
    if is_system(mods, code) {
        return false;
    }
    match register(u32::MAX, mods, code, EXCLUSIVE) {
        Some(h) => {
            unsafe {
                UnregisterEventHotKey(h);
            }
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys() {
        assert_eq!(parse("Ctrl+Option+A"), Some((CONTROL | OPTION, 0)));
        assert_eq!(parse("F1"), Some((0, 122)));
        assert_eq!(parse("shift + f12"), Some((SHIFT, 111)));
        assert_eq!(parse("cmd+pgdn"), Some((COMMAND, 121)));
        assert_eq!(symbols("Ctrl+Option+A"), "⌃⌥A");
        let code = |n: &str| parse(n).unwrap().1;
        assert!(["PgUp", "PgDn", "F5", "Home"].iter().all(|n| works_alone(code(n))));
        assert!(["A", "F", "Up", "Delete", "Space", "Num1"].iter().all(|n| !works_alone(code(n))));
        for bad in ["", "Ctrl", "A+B", "F25", "F0", "Ctrl+??", "截图"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn taken_hotkeys_are_seen() {
        let key = |s: &str| parse(s).unwrap();
        // On in every new account; the second is not used by anything.
        assert!(is_system(key("Cmd+Shift+4").0, key("Cmd+Shift+4").1) && !is_system(15, key("F19").1));
    }

    #[test]
    fn names_round_trip() {
        for mods in 0..16 {
            for code in 0..128 {
                if let Some(s) = name(mods, code) {
                    assert_eq!(parse(&s), Some((mods, code)), "{s}");
                }
            }
        }
    }
}
