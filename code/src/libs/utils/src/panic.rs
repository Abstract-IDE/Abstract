use std::panic::{self, AssertUnwindSafe};

use wl_nvim::{Command, editor};

/// Wrap a callback so a panic inside it is caught (and swallowed) instead of
/// unwinding into Neovim. The panic hook has already reported it by then.
pub fn safe_wrap<A, F>(f: F) -> impl Fn(A)
where
    F: Fn(A),
{
    move |args| {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| f(args)));
    }
}

// FOR TESTING

/// Registers `:PanicTest` (panics inside a caught callback), `:CrashTest`
/// (segfaults) and `:TestErr` (reports an error), to try the panic, crash and
/// error handlers by hand.
pub fn panic_test() -> wl_nvim::Result<()> {
    Command::new("PanicTest").desc("Panic Test").create(safe_wrap(|_args| {
        panic!("MANUAL TEST PANIC!");
    }))?;

    // A real segfault: Neovim dies, leaving `crate::crash`'s report.
    Command::new("CrashTest").desc("Crash Test (segfaults Neovim)").create(|_args| {
        let _stage = crate::crash::stage(":CrashTest");
        unsafe { libc::raise(libc::SIGSEGV) };
    })?;

    Command::new("TestErr").desc("Err Test").create(|_args| editor::err_writeln("Manual Error"))?;

    Ok(())
}
