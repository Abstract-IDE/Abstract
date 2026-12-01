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

/// Registers `:PanicTest` (panics inside a caught callback) and `:TestErr`
/// (reports an error), to try the panic and error handlers by hand.
pub fn panic_test() -> wl_nvim::Result<()> {
    Command::new("PanicTest").desc("Panic Test").create(safe_wrap(|_args| {
        panic!("MANUAL TEST PANIC!");
    }))?;

    Command::new("TestErr").desc("Err Test").create(|_args| editor::err_writeln("Manual Error"))?;

    Ok(())
}
