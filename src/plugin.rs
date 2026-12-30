//! Plugins: separate programs that turn a picture into text.
//!
//! Each one is a folder in `plugins` in ~/Library/Application Support/Sniparuste,
//! with a `plugin.toml`:
//!
//! ```toml
//! api = 1
//! name = "Recognize text"
//! name_zh = "识别文字"     # optional
//! run = "ocr"              # a program in this folder
//! category = "ocr"         # ocr, translate, upload or other; optional
//! os = "macos"             # windows, macos or both with a comma; optional
//! timeout = 30             # seconds, optional
//! ```
//!
//! The program gets a PNG on its standard input and writes UTF-8 text to its
//! standard output. Exit code 0 puts the text on the clipboard; after any other
//! code the text is shown as the reason. A crash or a hang cannot take the pins down with it.

use crate::canvas::Dib;
use crate::lang::{tr, trf};
use crate::{app, config, export, kv, log};
use objc2_foundation::{NSFileManager, NSString, NSURL};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Keeps the toolbar and the menu short.
const MAX_PLUGINS: usize = 8;
/// More text than anyone wants on the clipboard.
const MAX_OUTPUT: u64 = 4 << 20;

/// What a plugin is for, in the order of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Ocr,
    Translate,
    Upload,
    Other,
}

impl Category {
    const ALL: [(Category, &str); 4] =
        [(Category::Ocr, "ocr"), (Category::Translate, "translate"), (Category::Upload, "upload"), (Category::Other, "other")];

    pub fn label(self) -> &'static str {
        match self {
            Category::Ocr => tr("文字识别", "Text recognition"),
            Category::Translate => tr("翻译", "Translation"),
            Category::Upload => tr("上传", "Upload"),
            Category::Other => tr("其他", "Other"),
        }
    }
}

/// Systems as written in the file and as shown.
const SYSTEMS: [(&str, &str); 2] = [("windows", "Windows"), ("macos", "macOS")];

#[derive(Debug, PartialEq)]
pub struct Plugin {
    pub category: Category,
    /// Empty if the file names none.
    systems: Vec<&'static str>,
    /// The name of its folder.
    pub id: String,
    name: String,
    name_zh: String,
    exe: PathBuf,
    timeout: Duration,
}

impl Plugin {
    pub fn label(&'static self) -> &'static str {
        tr(&self.name_zh, &self.name)
    }

    pub fn is_on(&self) -> bool {
        self.fits() && !app::config().plugins_off.contains(&self.id)
    }

    /// Whether it is made for this system.
    pub fn fits(&self) -> bool {
        self.systems.is_empty() || self.systems.contains(&"macOS")
    }

    /// The systems it is made for, as text; empty if unknown.
    pub fn systems(&self) -> String {
        self.systems.join(", ")
    }

    pub fn dir(&self) -> &Path {
        self.exe.parent().unwrap_or(&self.exe)
    }
}

static ALL: Mutex<Option<&'static [Plugin]>> = Mutex::new(None);
static DONE: Mutex<Vec<(&'static Plugin, Result<String, String>)>> = Mutex::new(Vec::new());

pub fn dir() -> PathBuf {
    config::support_dir().join("plugins")
}

/// The installed plugins, whether on or off.
pub fn installed() -> &'static [Plugin] {
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    // Texts and running jobs refer to plugins, so they are never freed. The list
    // changes only when the user adds or removes one.
    all.get_or_insert_with(|| find(&dir()).leak())
}

/// Reads the folder again; true if something has changed.
pub fn rescan() -> bool {
    let old = installed();
    let new = find(&dir());
    let changed = new != old;
    if changed {
        *ALL.lock().unwrap_or_else(|e| e.into_inner()) = Some(new.leak());
    }
    changed
}

/// The plugins that are turned on.
pub fn active() -> Vec<&'static Plugin> {
    installed().iter().filter(|p| p.is_on()).collect()
}

/// Moves the folder of the plugin to the Trash.
pub fn remove(p: &Plugin) -> Result<(), String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&p.dir().to_string_lossy()));
    let r = NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None);
    log::write(&format!("plugin {} removed: {}", p.id, r.is_ok()));
    rescan();
    r.map_err(|e| e.localizedDescription().to_string())
}

fn find(dir: &Path) -> Vec<Plugin> {
    let mut dirs: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    dirs.sort();
    let mut found = Vec::new();
    for d in dirs.iter().filter(|d| d.join("plugin.toml").is_file()) {
        match read(d) {
            Ok(_) if found.len() == MAX_PLUGINS => log::write(&format!("plugin {}: too many", d.display())),
            Ok(p) => found.push(p),
            Err(e) => log::write(&format!("plugin {} ignored: {e}", d.display())),
        }
    }
    found.sort_by(|a: &Plugin, b| (a.category, &a.id).cmp(&(b.category, &b.id)));
    found
}

fn read(dir: &Path) -> Result<Plugin, String> {
    let text = std::fs::read_to_string(dir.join("plugin.toml")).map_err(|e| e.to_string())?;
    let s = &kv::parse(&text)?[0];
    let (mut api, mut timeout) = (0u32, 30u64);
    let (mut name, mut run) = (String::new(), String::new());
    s.plain("api", &mut api)?;
    s.plain("timeout", &mut timeout)?;
    s.string("name", &mut name)?;
    s.string("run", &mut run)?;
    let mut name_zh = name.clone();
    s.string("name_zh", &mut name_zh)?;
    let (mut category, mut os) = (String::new(), String::new());
    s.string("category", &mut category)?;
    s.string("os", &mut os)?;
    // Categories may be added later, so an unknown one is no mistake.
    let category = Category::ALL.iter().find(|c| c.1 == category).map_or(Category::Other, |c| c.0);
    let mut systems = Vec::new();
    for o in os.split(',').map(str::trim).filter(|o| !o.is_empty()) {
        systems.push(SYSTEMS.iter().find(|s| s.0 == o).ok_or_else(|| format!("os = {os}"))?.1);
    }
    let fits = systems.is_empty() || systems.contains(&"macOS");
    if api != 1 {
        return Err(format!("api = {api}, expected 1"));
    }
    if name.is_empty() || name_zh.is_empty() {
        return Err("no name".into());
    }
    // Only a plain file name, so a plugin cannot point outside its folder.
    let plain = !run.contains(['/', '\0']);
    let exe = dir.join(&run);
    if !plain || run.is_empty() || run.starts_with('.') {
        return Err(format!("run = {run}"));
    }
    if fits && !exe.is_file() {
        return Err(format!("{} is missing", exe.display()));
    }
    if fits && !is_program(&exe) {
        return Err(format!("{} is not a program", exe.display()));
    }
    let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Ok(Plugin { category, systems, id, name, name_zh, exe, timeout: Duration::from_secs(timeout.clamp(1, 600)) })
}

/// Hands the picture to plugin `index` and returns at once.
pub fn run(index: usize, img: &Dib) {
    let Some(&p) = active().get(index) else { return };
    let (px, w, h, density) = (img.pixels().to_vec(), img.w as u32, img.h as u32, img.density);
    std::thread::spawn(move || {
        let t = Instant::now();
        let mut png = Vec::new();
        let r = match export::encode_png(&mut png, &px, w, h, density) {
            Ok(()) => execute(&p.exe, &png, p.timeout),
            Err(e) => Err(e.to_string()),
        };
        // The text itself is private and stays out of the log.
        let what = r.as_ref().map(|s| s.chars().count());
        log::write(&format!("plugin {} {w}x{h} characters={what:?} {:.0}ms", p.name, t.elapsed().as_secs_f64() * 1e3));
        if let Ok(mut d) = DONE.lock() {
            d.push((p, r));
        }
        app::on_main(deliver);
    });
}

/// Delivers what has finished; runs on the main thread.
fn deliver() {
    let done = DONE.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
    for (p, r) in done {
        match r {
            Ok(s) if s.is_empty() => app::notify(p.label(), tr("没有结果。", "No result.")),
            Ok(s) if export::copy_text(&s) => {
                app::notify(&trf!("{}：已复制", "{}: copied", p.label()), &s)
            }
            Ok(_) => app::notify(
                p.label(),
                tr("无法写入剪贴板。", "The clipboard could not be written."),
            ),
            Err(e) => app::notify(&trf!("{}：失败", "{}: failed", p.label()), &e),
        }
    }
}

fn is_program(p: &Path) -> bool {
    p.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// Runs the program with `input` and returns its text.
fn execute(exe: &Path, input: &[u8], timeout: Duration) -> Result<String, String> {
    let start = Instant::now();
    let mut child = Command::new(exe)
        .current_dir(exe.parent().unwrap_or(exe))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0) // whatever the plugin starts can be ended together with it
        .spawn()
        .map_err(|e| e.to_string())?;
    let group = child.id() as i32;
    let (Some(mut to), Some(from)) = (child.stdin.take(), child.stdout.take()) else { return Err("no pipe".into()) };
    std::thread::scope(|s| {
        // Both directions at once, or a full pipe would stop everything.
        s.spawn(move || {
            let _ = to.write_all(input); // a plugin may ignore its input
        });
        let text = s.spawn(move || {
            let mut out = Vec::new();
            let _ = from.take(MAX_OUTPUT).read_to_end(&mut out);
            out
        });
        let mut status = None;
        while status.is_none() && start.elapsed() < timeout {
            // Wait without reaping, so that the group number stays ours.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let flags = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
            let r = unsafe { libc::waitid(libc::P_PID, group as libc::id_t, &mut info, flags) };
            if r != 0 || info.si_pid != 0 {
                status = Some(());
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // Ends what is left, which also closes the pipes.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
        let code = child.wait().map_err(|e| e.to_string())?;
        let out = text.join().unwrap_or_default();
        if status.is_none() {
            return Err(trf!("{} 秒内没有完成。", "Not finished within {} seconds.", timeout.as_secs()));
        }
        let text = String::from_utf8_lossy(&out);
        let text = text.trim_start_matches('\u{feff}').trim_end();
        if code.success() {
            Ok(text.to_string())
        } else if text.is_empty() {
            Err(trf!("插件出错（{}）。", "The plugin failed ({}).", code))
        } else {
            Err(text.to_string())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub struct Temp(pub PathBuf);

    impl Temp {
        pub fn new(name: &str) -> Temp {
            let d = std::env::temp_dir().join(format!("sniparuste-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            Temp(d)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Temp {
        fn script(&self, body: &str) -> PathBuf {
            let p = self.0.join("a b"); // a space, as in "Application Support"
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();
            p
        }
    }

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn output_errors_and_large_data() {
        let t = Temp::new("run");
        assert_eq!(execute(&t.script("echo hello"), b"", LONG).unwrap(), "hello");
        // Input is not read at all, and is larger than the pipe.
        assert_eq!(execute(&t.script("echo ok"), &vec![65; 1 << 20], LONG).unwrap(), "ok");
        // Large input and output at the same time.
        let lines = b"0123456789abcdef\n".repeat(40_000);
        assert_eq!(execute(&t.script("cat"), &lines, LONG).unwrap().len(), lines.len() - 1);
        assert_eq!(execute(&t.script("echo why; exit 3"), b"", LONG).unwrap_err(), "why");
        assert!(execute(&t.script("exit 3"), b"", LONG).unwrap_err().contains('3'));
        assert!(execute(&t.0.join("missing"), b"", LONG).is_err());
    }

    #[test]
    fn a_hanging_plugin_is_ended_with_its_children() {
        let t = Temp::new("hang");
        let start = Instant::now();
        // sleep is a child that holds the output open.
        let r = execute(&t.script("sleep 40 & sleep 40"), b"", Duration::from_secs(1));
        assert!(r.is_err() && start.elapsed() < Duration::from_secs(15), "{r:?} {:?}", start.elapsed());
    }

    #[test]
    fn descriptions() {
        let t = Temp::new("find");
        let add = |name: &str, toml: &str| {
            let d = t.0.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("tool"), "").unwrap();
            std::fs::set_permissions(d.join("tool"), PermissionsExt::from_mode(0o755)).unwrap();
            std::fs::write(d.join("plugin.toml"), toml).unwrap();
        };
        add("1", "api = 1\nname = \"One\"\nname_zh = \"一\"\nrun = \"tool\"\ntimeout = 5");
        add("2", "api = 1\nname = \"Two\"\nrun = \"tool\"");
        add("0", "api = 1\nname = \"Win\"\nrun = \"a.exe\"\nos = \"windows\"\ncategory = \"new\"");
        add("3", "api = 1\nname = \"Three\"\nrun = \"tool\"\nos = \"macos, windows\"\ncategory = \"ocr\"");
        for (i, bad) in [
            "api = 1\nname = \"x\"\nrun = \"tool\"\nos = \"amiga\"",
            "api = 1\nname = \"x\"\nrun = \"a.exe\"\nos = \"macos\"",
            "api = 2\nname = \"x\"\nrun = \"tool\"",
            "api = 1\nrun = \"tool\"",
            "api = 1\nname = \"x\"\nrun = '../1/tool'",
            "api = 1\nname = \"x\"\nrun = \"missing\"",
            "api = 1\nname = \"x\"\nrun = \"plugin.toml\"",
            "nonsense",
        ]
        .iter()
        .enumerate()
        {
            add(&format!("bad{i}"), bad);
        }
        let all = find(&t.0);
        let names: Vec<_> = all.iter().map(|p| (p.id.as_str(), p.name.as_str(), p.name_zh.as_str(), p.timeout.as_secs())).collect();
        assert_eq!(names, [("3", "Three", "Three", 30), ("0", "Win", "Win", 30), ("1", "One", "一", 5), ("2", "Two", "Two", 30)]);
        assert_eq!(all[0].systems(), "macOS, Windows");
        assert_eq!(all.iter().map(|p| p.fits()).collect::<Vec<_>>(), [true, false, true, true]);
        assert!(all[0].category == Category::Ocr && all[1..].iter().all(|p| p.category == Category::Other));
        assert!(find(&t.0.join("none")).is_empty());
    }
}
