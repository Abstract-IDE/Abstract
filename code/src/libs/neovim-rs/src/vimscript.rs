//! Ex commands and vimscript: `:commands`, functions, expressions.

use nvim_oxi::api::{self, opts::ExecOpts};

use crate::backend::{self, Obj};
use crate::error::Result;
use crate::value::{FromValue, IntoArgs};

/// Run an Ex command line (`nvim_command`).
pub fn command(cmd: &str) -> Result<()> {
    Ok(api::command(cmd)?)
}

/// Run vimscript, possibly several lines (`nvim_exec2`).
pub fn exec(src: &str) -> Result<()> {
    api::exec2(src, &ExecOpts::default())?;
    Ok(())
}

/// Run vimscript and return what it printed (`nvim_exec2` with `output`).
pub fn exec_output(src: &str) -> Result<String> {
    let out = api::exec2(src, &ExecOpts::builder().output(true).build())?;
    Ok(out.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
}

/// Call a vimscript function (`nvim_call_function`):
/// `call::<usize>("line", ("w$", win.id()))`.
pub fn call<T: FromValue>(func: &str, args: impl IntoArgs) -> Result<T> {
    let out: Obj = api::call_function(func, backend::to_array(args.into_args()))?;
    T::from_value(backend::from_object(out.0))
}

/// Evaluate a vimscript expression (`nvim_eval`).
pub fn eval<T: FromValue>(expr: &str) -> Result<T> {
    let out: Obj = api::eval(expr)?;
    T::from_value(backend::from_object(out.0))
}
