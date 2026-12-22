//! What went wrong when Neovim dies of a signal (a segfault, an abort).
//!
//! A panic unwinds and the panic hook reports it; a fatal signal does not:
//! without this Neovim just disappears ("terminated by signal SIGSEGV").
//! [`install`] sets a handler for SIGSEGV, SIGBUS, SIGILL, SIGFPE and SIGABRT
//! that, before Neovim dies, writes a report to a file (and its summary to
//! the terminal):
//!
//! - the signal and the faulting address,
//! - what Abstract was doing ([`stage`]: "abspm: config of Abstract-cs", ...),
//! - the native backtrace, each frame as `library(+offset)`.
//!
//! The release library is stripped: resolve its offsets with
//! `addr2line -fipCe <libabstract.so built with symbols> <offset>...`
//! (`CARGO_PROFILE_RELEASE_STRIP=false CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release`).
//!
//! Then the signal goes on to whatever handled it before (the default: Neovim
//! dies, a core dump is taken), so the exit status is unchanged.
//!
//! The handler only does what is safe in one: `write`, `open`, and glibc's
//! `backtrace` (loaded beforehand). [`pending_report`] hands the next start
//! the report the last one left, to show it in the editor.

use std::{
    ffi::CString,
    fs,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
};

/// The first line of every report (how [`pending_report`] knows one).
const HEADER: &str = "=== Abstract: Neovim was killed by a fatal signal ===";

const SIGNALS: [libc::c_int; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT];

/// Where the report goes, built before any crash (no allocation in the handler).
static REPORT_PATH: OnceLock<CString> = OnceLock::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// Each signal's handler before ours, to hand the signal on to.
static PREVIOUS: [OnceLock<libc::sigaction>; SIGNALS.len()] = [const { OnceLock::new() }; SIGNALS.len()];
/// Re-entry guard: a crash inside the handler goes straight to the default.
static IN_HANDLER: AtomicBool = AtomicBool::new(false);

const STAGE_CAP: usize = 256;
/// What Abstract is doing now, as bytes the handler can read without a lock.
/// Only the main thread writes it; a torn read just garbles the text.
static STAGE: [AtomicU8; STAGE_CAP] = [const { AtomicU8::new(0) }; STAGE_CAP];
static STAGE_LEN: AtomicUsize = AtomicUsize::new(0);

/// Install the handler; the report is written to `report`. Once is enough;
/// later calls do nothing.
pub fn install(report: &Path) {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Ok(path) = CString::new(report.as_os_str().as_encoded_bytes()) else {
        return;
    };
    let _ = REPORT_PATH.set(path);
    if let Some(dir) = report.parent() {
        let _ = fs::create_dir_all(dir);
    }
    // glibc's backtrace() loads libgcc_s (and allocates) on its first call:
    // do that now, not in the handler.
    warm_backtrace();
    unsafe {
        alt_stack();
        for (i, &sig) in SIGNALS.iter().enumerate() {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigemptyset(&mut action.sa_mask);
            let mut old: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(sig, &action, &mut old) == 0 {
                let _ = PREVIOUS[i].set(old);
            }
        }
    }
}

/// Record what Abstract is doing, until the returned guard goes out of scope
/// (it puts back what was there before). A crash report names the stage it
/// happened in.
#[must_use = "the stage lasts as long as the guard"]
pub fn stage(what: impl AsRef<str>) -> Stage {
    let prev = current_stage();
    set_stage(what.as_ref());
    Stage { prev }
}

/// Puts the previous stage back when dropped.
pub struct Stage {
    prev: String,
}

impl Drop for Stage {
    fn drop(&mut self) {
        set_stage(&self.prev);
    }
}

fn set_stage(s: &str) {
    let bytes = s.as_bytes();
    let n = bytes.len().min(STAGE_CAP);
    STAGE_LEN.store(0, Ordering::Relaxed);
    for (slot, &b) in STAGE.iter().zip(&bytes[..n]) {
        slot.store(b, Ordering::Relaxed);
    }
    STAGE_LEN.store(n, Ordering::Release);
}

fn current_stage() -> String {
    let n = STAGE_LEN.load(Ordering::Acquire).min(STAGE_CAP);
    let bytes: Vec<u8> = STAGE[..n].iter().map(|b| b.load(Ordering::Relaxed)).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Where [`pending_report`] keeps the last crash's report: `<report>.prev`.
pub fn previous_report(report: &Path) -> PathBuf {
    let mut prev = report.as_os_str().to_owned();
    prev.push(".prev");
    PathBuf::from(prev)
}

/// The report the last session left (if it died of a signal), moved aside
/// to `<report>.prev` so it is handed over once. Returns the moved file's
/// path and the report's summary (its lines before the backtrace).
pub fn pending_report(report: &Path) -> Option<(PathBuf, String)> {
    let text = fs::read_to_string(report).ok()?;
    let text = text.trim_start();
    if !text.starts_with(HEADER) {
        return None;
    }
    let prev = previous_report(report);
    fs::rename(report, &prev).ok()?;
    let summary = text
        .lines()
        .skip(1)
        .take_while(|l| !l.starts_with("backtrace"))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Some((prev, summary))
}

// --- The handler ---

extern "C" fn handler(sig: libc::c_int, info: *mut libc::siginfo_t, _ctx: *mut libc::c_void) {
    if !IN_HANDLER.swap(true, Ordering::SeqCst) {
        report(sig, info);
    }
    // Hand the signal on: put the previous handler back and raise it again.
    // For a fault, returning re-runs the faulting instruction, which faults
    // again into that handler; raise() covers abort() and the rest.
    unsafe {
        let i = SIGNALS.iter().position(|&s| s == sig);
        match i.and_then(|i| PREVIOUS[i].get()) {
            Some(old) => {
                libc::sigaction(sig, old, std::ptr::null_mut());
            },
            None => {
                libc::signal(sig, libc::SIG_DFL);
            },
        }
        libc::raise(sig);
    }
}

fn report(sig: libc::c_int, info: *mut libc::siginfo_t) {
    let file = REPORT_PATH.get().map_or(-1, |p| unsafe {
        libc::open(p.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC, 0o644)
    });
    // The summary goes to the file and to the terminal; the backtrace only
    // to the file. The terminal is still in the TUI's raw mode (a bare `\n`
    // doesn't return the cursor) and its colours: reset them, end lines
    // with `\r\n`.
    let out = |s: &[u8]| {
        if file >= 0 {
            write_all(file, s);
        }
        write_all(libc::STDERR_FILENO, s);
    };
    let nl = || {
        if file >= 0 {
            write_all(file, b"\n");
        }
        write_all(libc::STDERR_FILENO, b"\r\n");
    };

    // The UI never gets to restore the terminal: leave the alternate screen
    // (the report then lands in the shell's scrollback, not over the last
    // frame), show the cursor in its default shape, and stop mouse
    // reporting, bracketed paste and focus events (or the shell gets their
    // escape codes as input).
    if unsafe { libc::isatty(libc::STDERR_FILENO) } == 1 {
        write_all(
            libc::STDERR_FILENO,
            b"\x1b[?1049l\x1b[?25h\x1b[0 q\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1004l",
        );
    }
    write_all(libc::STDERR_FILENO, b"\x1b[0m\r\n");
    out(HEADER.as_bytes());
    nl();
    out(b"signal: ");
    out(signal_name(sig).as_bytes());
    if matches!(sig, libc::SIGSEGV | libc::SIGBUS | libc::SIGILL | libc::SIGFPE) && !info.is_null()
        // si_code > 0: the kernel's own fault (raise()/kill have no address).
        && unsafe { (*info).si_code } > 0
    {
        out(b" at address ");
        out(hex(fault_addr(info), &mut [0; 18]));
    }
    nl();
    out(b"while: ");
    let n = STAGE_LEN.load(Ordering::Acquire).min(STAGE_CAP);
    if n == 0 {
        out(b"(no stage recorded: Neovim itself, or a Lua plugin)");
    } else {
        let mut buf = [0u8; STAGE_CAP];
        for (b, slot) in buf.iter_mut().zip(&STAGE[..n]) {
            *b = slot.load(Ordering::Relaxed);
        }
        out(&buf[..n]);
    }
    nl();
    write_all(libc::STDERR_FILENO, b"full report (with backtrace): ");
    if let Some(p) = REPORT_PATH.get() {
        write_all(libc::STDERR_FILENO, p.as_bytes());
    }
    write_all(libc::STDERR_FILENO, b"\r\nthe next start shows it: :AbstractCrashReport\r\n");
    if file >= 0 {
        write_all(
            file,
            b"backtrace (library(+offset); resolve a stripped one with addr2line -fipCe <unstripped lib> <offset>):\n",
        );
        backtrace_to(file);
        write_all(file, b"=== end of report ===\n");
        unsafe { libc::close(file) };
    }
}

fn fault_addr(info: *mut libc::siginfo_t) -> usize {
    #[cfg(target_os = "linux")]
    return unsafe { (*info).si_addr() } as usize;
    #[cfg(not(target_os = "linux"))]
    return unsafe { (*info).si_addr } as usize;
}

fn write_all(fd: libc::c_int, mut s: &[u8]) {
    while !s.is_empty() {
        let n = unsafe { libc::write(fd, s.as_ptr().cast(), s.len()) };
        if n <= 0 {
            return;
        }
        s = &s[n as usize..];
    }
}

/// `0x...` without allocating.
fn hex(mut n: usize, buf: &mut [u8; 18]) -> &[u8] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b"0123456789abcdef"[n & 0xf];
        n >>= 4;
        if n == 0 {
            break;
        }
    }
    i -= 2;
    buf[i] = b'0';
    buf[i + 1] = b'x';
    &buf[i..]
}

fn signal_name(sig: libc::c_int) -> &'static str {
    match sig {
        libc::SIGSEGV => "SIGSEGV (invalid memory access)",
        libc::SIGBUS => "SIGBUS (bus error)",
        libc::SIGILL => "SIGILL (illegal instruction)",
        libc::SIGFPE => "SIGFPE (arithmetic error)",
        libc::SIGABRT => "SIGABRT (abort)",
        _ => "fatal signal",
    }
}

/// An alternate stack for the handler, so a stack overflow can be reported
/// too. Kept if the thread already has one. Leaked: it lives as long as the
/// process.
unsafe fn alt_stack() {
    unsafe {
        let mut cur: libc::stack_t = std::mem::zeroed();
        if libc::sigaltstack(std::ptr::null(), &mut cur) == 0 && cur.ss_flags & libc::SS_DISABLE == 0 {
            return;
        }
        let size = 64 * 1024;
        let mem = Box::leak(vec![0u8; size].into_boxed_slice());
        let stack = libc::stack_t { ss_sp: mem.as_mut_ptr().cast(), ss_flags: 0, ss_size: size };
        libc::sigaltstack(&stack, std::ptr::null_mut());
    }
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos"))]
unsafe extern "C" {
    fn backtrace(buf: *mut *mut libc::c_void, size: libc::c_int) -> libc::c_int;
    fn backtrace_symbols_fd(buf: *const *mut libc::c_void, size: libc::c_int, fd: libc::c_int);
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos"))]
fn warm_backtrace() {
    let mut frames = [std::ptr::null_mut(); 4];
    unsafe { backtrace(frames.as_mut_ptr(), frames.len() as libc::c_int) };
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos"))]
fn backtrace_to(fd: libc::c_int) {
    let mut frames = [std::ptr::null_mut(); 64];
    unsafe {
        let n = backtrace(frames.as_mut_ptr(), frames.len() as libc::c_int);
        backtrace_symbols_fd(frames.as_ptr(), n, fd);
    }
}

#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos")))]
fn warm_backtrace() {}

#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos")))]
fn backtrace_to(fd: libc::c_int) {
    write_all(fd, b"(no backtrace on this platform)\n");
}
