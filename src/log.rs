//! Small append-only log: timings, failures and crash details.

use crate::config::log_path;
use std::io::Write;
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

/// Local time.
pub struct Time {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub milli: u32,
}

pub fn now() -> Time {
    let since = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
    let secs = since.as_secs() as libc::time_t;
    let t = unsafe {
        let mut t: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut t);
        t
    };
    Time {
        year: t.tm_year as u32 + 1900,
        month: t.tm_mon as u32 + 1,
        day: t.tm_mday as u32,
        hour: t.tm_hour as u32,
        minute: t.tm_min as u32,
        second: t.tm_sec as u32,
        milli: since.subsec_millis(),
    }
}

pub fn write(msg: &str) {
    let t = now();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = writeln!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {msg}",
            t.year, t.month, t.day, t.hour, t.minute, t.second, t.milli
        );
    }
}

/// Where a crash is noted; opened early, as a crashing program may do little.
static CRASH_LOG: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_crash(signal: i32) {
    let line = match signal {
        libc::SIGSEGV => "CRASH SIGSEGV\n",
        libc::SIGBUS => "CRASH SIGBUS\n",
        libc::SIGILL => "CRASH SIGILL\n",
        libc::SIGTRAP => "CRASH SIGTRAP\n",
        _ => "CRASH SIGABRT\n",
    };
    unsafe {
        libc::write(CRASH_LOG.load(Relaxed), line.as_ptr() as _, line.len());
        // The handler is gone by now, so macOS writes its own report as well.
        libc::raise(signal);
    }
}

fn watch_crashes() {
    use std::os::fd::IntoRawFd;
    let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) else { return };
    CRASH_LOG.store(f.into_raw_fd(), Relaxed);
    unsafe {
        let mut a: libc::sigaction = std::mem::zeroed();
        a.sa_sigaction = on_crash as *const () as usize;
        a.sa_flags = libc::SA_RESETHAND;
        for s in [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGTRAP, libc::SIGABRT] {
            libc::sigaction(s, &a, std::ptr::null_mut());
        }
    }
}

pub fn init() {
    let p = log_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if std::fs::metadata(&p).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&p, p.with_extension("old.log"));
    }
    std::panic::set_hook(Box::new(|i| write(&format!("PANIC {i}"))));
    watch_crashes();
}
