//! Crash and session reporting.
//!
//! A windowed release build has no console, so a panic used to look like the
//! application simply vanishing. This module installs a panic hook that writes
//! a readable report, keeps a copy of the open project next to it, and leaves a
//! short session log so even an abort (no unwind) still says what the last
//! action was.
//!
//! Everything here is best-effort: a failure to write must never turn a
//! recoverable problem into a second panic.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Breadcrumbs kept in memory and mirrored to the session log.
const MAX_TRACE: usize = 64;
/// Lines kept in the session log before it is rolled over. Playback rebuilds
/// one breadcrumb per frame, so an uncapped file would grow without bound.
const MAX_LOG_LINES: usize = 2000;
/// Full reports written per run. A node that panics on every frame must not
/// fill the disk; the session log keeps recording after the cap.
const MAX_REPORTS: usize = 8;

struct State {
    /// Project the user is working on, used for the safety copy.
    project: Option<PathBuf>,
    trace: VecDeque<String>,
    log: Option<File>,
    log_lines: usize,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            project: None,
            trace: VecDeque::new(),
            log: None,
            log_lines: 0,
        })
    })
}

/// Where reports and the session log live. Same base as the preferences file,
/// so a portable run keeps everything together.
pub fn dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Noda").join("crashes");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("noda").join("crashes");
    }
    std::env::temp_dir().join("noda-crashes")
}

/// `YYYYMMDD-HHMMSS` in UTC. UTC keeps the report name stable regardless of the
/// machine's timezone database; the report body also carries epoch seconds.
fn stamp(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d, h, mi, s) = civil_from_unix(secs);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, m, d, h, mi, s)
}

/// Howard Hinnant's `civil_from_days`, so the report needs no date dependency.
fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let h = (rem / 3600) as u32;
    let mi = ((rem % 3600) / 60) as u32;
    let s = (rem % 60) as u32;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, h, mi, s)
}

/// Record the project the user is editing so a crash can keep a copy of it.
pub fn set_project(path: Option<&Path>) {
    if let Ok(mut state) = state().lock() {
        state.project = path.map(|p| p.to_path_buf());
    }
}

/// Append a breadcrumb. Called at meaningful boundaries only — opening a
/// project, loading media, starting a render — never per frame.
pub fn trace(message: impl Into<String>) {
    let message = message.into();
    let Ok(mut state) = state().lock() else {
        return;
    };
    let line = format!("{:>8.3}s  {}", uptime(), message);
    if state.trace.len() == MAX_TRACE {
        state.trace.pop_front();
    }
    state.trace.push_back(line.clone());
    // Tests keep the ring in memory only; they must not write to the real
    // crash directory.
    if cfg!(test) {
        return;
    }
    if state.log_lines >= MAX_LOG_LINES {
        // Roll over rather than delete: the newest run is what matters and a
        // stale file from an earlier session is no loss.
        state.log = File::create(dir().join("session.log")).ok();
        state.log_lines = 0;
        if let Some(file) = state.log.as_mut() {
            let _ = writeln!(file, "(log rolled over after {} lines)", MAX_LOG_LINES);
        }
    }
    if state.log.is_none() {
        state.log = open_log();
    }
    if let Some(file) = state.log.as_mut() {
        let _ = writeln!(file, "{}", line);
        let _ = file.flush();
        state.log_lines += 1;
    }
}

fn open_log() -> Option<File> {
    let dir = dir();
    fs::create_dir_all(&dir).ok()?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("session.log"))
        .ok()
}

fn uptime() -> f64 {
    static START: OnceLock<SystemTime> = OnceLock::new();
    let start = *START.get_or_init(SystemTime::now);
    SystemTime::now()
        .duration_since(start)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Install the panic hook. Safe to call once at startup; later calls replace
/// the previous hook, which keeps the tests independent.
pub fn install() {
    // Start each run with a fresh session log: the interesting part is the run
    // that died, not history from last week.
    let dir = dir();
    if fs::create_dir_all(&dir).is_ok() {
        let _ = fs::remove_file(dir.join("session.log"));
    }
    std::panic::set_hook(Box::new(|info| {
        // Take the pieces the report needs rather than the info type itself:
        // the hook signature changed name across Rust releases.
        let message = payload_message(info.payload());
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let report = write_report(&message, &location);
        // The default hook prints to stderr, which a windowed build does not
        // have. Keep the message in the report instead and stay quiet.
        if let Some(path) = report {
            eprintln!("Noda crashed. Report: {}", path.display());
        } else {
            eprintln!("Noda crashed and the report could not be written: {}", message);
        }
    }));
}

fn write_report(message: &str, location: &str) -> Option<PathBuf> {
    static WRITTEN: AtomicUsize = AtomicUsize::new(0);
    let index = WRITTEN.fetch_add(1, Ordering::Relaxed);
    if index >= MAX_REPORTS {
        // Still leave a trace: a node failing on every frame should be visible
        // in the session log without producing hundreds of files. Written
        // without the state lock, because the panic may have held it.
        if let Some(mut file) = open_log() {
            let _ = writeln!(file, "panic (report suppressed): {}", message);
            let _ = file.flush();
        }
        return None;
    }
    let dir = dir();
    fs::create_dir_all(&dir).ok()?;
    let now = SystemTime::now();
    let stamp = stamp(now);
    let path = dir.join(if index == 0 {
        format!("crash-{}.log", stamp)
    } else {
        format!("crash-{}-{}.log", stamp, index)
    });

    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("unnamed").to_string();

    // `try_lock`: the panic may have happened while the state lock was held.
    let (project, trace) = state()
        .try_lock()
        .map(|s| (s.project.clone(), s.trace.clone()))
        .unwrap_or((None, VecDeque::new()));

    let mut body = String::new();
    body.push_str("Noda crash report\n");
    body.push_str("=================\n\n");
    body.push_str(&format!("version      {}\n", env!("CARGO_PKG_VERSION")));
    body.push_str(&format!("timestamp    {} UTC (epoch {})\n", stamp, epoch(now)));
    body.push_str(&format!("thread       {}\n", thread_name));
    body.push_str(&format!("location     {}\n", location));
    body.push_str(&format!("message      {}\n", message));
    body.push_str(&format!(
        "project      {}\n",
        project
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(unsaved)".into())
    ));
    body.push_str(&format!("report dir   {}\n", dir.display()));
    body.push_str("\nLast actions\n------------\n");
    if trace.is_empty() {
        body.push_str("(no breadcrumbs recorded)\n");
    } else {
        for line in &trace {
            body.push_str(line);
            body.push('\n');
        }
    }
    body.push_str("\nBacktrace\n---------\n");
    body.push_str(&std::backtrace::Backtrace::force_capture().to_string());
    body.push('\n');

    fs::write(&path, body.as_bytes()).ok()?;

    // Keep the composition the user was working on. A crash during a save can
    // leave the live file half-written, so the copy is taken from the file on
    // disk at panic time; a failed copy never hides the report.
    if let Some(project) = project {
        if let Ok(bytes) = fs::read(&project) {
            let copy = dir.join(format!("project-{}.noda", stamp));
            let _ = fs::write(copy, bytes);
        }
    }
    Some(path)
}

fn payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// Readable text for a caught panic payload, for status messages.
pub fn payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload_message(payload)
}

fn epoch(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_match_known_values() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil_from_unix(1_700_000_000), (2023, 11, 14, 22, 13, 20));
        // Leap day, so a broken day-count shows up immediately.
        assert_eq!(civil_from_unix(1_709_164_800), (2024, 2, 29, 0, 0, 0));
    }

    #[test]
    fn stamp_is_sortable_and_second_resolution() {
        let a = stamp(UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000));
        let b = stamp(UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_001));
        assert_eq!(a, "20231114-221320");
        assert_eq!(b, "20231114-221321");
        assert!(a < b);
    }

    #[test]
    fn breadcrumbs_are_bounded() {
        for i in 0..(MAX_TRACE + 10) {
            trace(format!("step {}", i));
        }
        let state = state().lock().unwrap();
        assert_eq!(state.trace.len(), MAX_TRACE);
        assert!(state.trace.back().unwrap().contains("step 73"));
        // The oldest entries were dropped, so the ring starts at 10.
        assert!(state.trace.front().unwrap().contains("step 10"));
        assert!(!state.trace.iter().any(|line| line.contains("step 9")));
    }

    #[test]
    fn project_path_is_recorded_for_the_safety_copy() {
        set_project(Some(Path::new("C:/tmp/comp.noda")));
        assert_eq!(
            state().lock().unwrap().project.as_deref(),
            Some(Path::new("C:/tmp/comp.noda"))
        );
        set_project(None);
        assert!(state().lock().unwrap().project.is_none());
    }
}
