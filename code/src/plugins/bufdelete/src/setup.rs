//! `:AbstractBufDelete` and `require("bufdelete")`.

use mlua::{Table, Value};
use wl_nvim::Buffer;
use wp_ui::nvim::{self, CommandOpts};
use wp_ui::view::{Level, NotifyOptions, notify};
use wp_ui::{Error, Result, lua};

use crate::delete::{self, Opts};

/// Register `:AbstractBufDelete` and `require("bufdelete")`.
pub fn setup() {
    report(try_setup());
}

fn try_setup() -> Result<()> {
    nvim::user_command(
        "AbstractBufDelete",
        &CommandOpts {
            nargs: Some("?"),
            bang: true,
            desc: Some("AbstractBufDelete[!] current | other | all".into()),
            choices: vec!["current".into(), "other".into(), "all".into()],
            ..Default::default()
        },
        |args| {
            let opts = Opts { force: args.bang, ..Default::default() };
            report(run(args.args.trim(), opts));
        },
    )?;
    export_api()
}

/// `:AbstractBufDelete <which>`.
fn run(which: &str, opts: Opts) -> Result<()> {
    let res = match which {
        "" | "current" => delete::delete(opts),
        "other" => delete::other(opts),
        "all" => delete::all(opts),
        other => return Err(Error::invalid(format!("unknown command \"{other}\""))),
    };
    res.map_err(|e| Error::invalid(e.to_string()))
}

/// `{ buf, force, wipe }` (a buffer number alone is `{ buf = n }`).
fn opts_from(value: Option<Value>) -> Opts {
    let mut opts = Opts::default();
    match value {
        Some(Value::Integer(n)) => opts.buf = buf(n),
        Some(Value::Table(t)) => {
            opts.buf = t.get::<Option<i64>>("buf").ok().flatten().and_then(buf);
            opts.force = t.get::<Option<bool>>("force").ok().flatten().unwrap_or(false);
            opts.wipe = t.get::<Option<bool>>("wipe").ok().flatten().unwrap_or(false);
        },
        _ => {},
    }
    opts
}

/// `0` is the current buffer, as in Neovim's API.
fn buf(n: i64) -> Option<Buffer> {
    (n > 0).then(|| Buffer::from_id(n))
}

/// Make the plugin available as `require("bufdelete")`.
fn export_api() -> Result<()> {
    let l = lua::lua()?;
    let api = l.create_table()?;
    type Run = fn(Opts) -> wl_nvim::Result<()>;
    let fns: [(&str, Run); 3] = [("delete", delete::delete), ("other", delete::other), ("all", delete::all)];
    for (name, f) in fns {
        api.set(
            name,
            l.create_function(move |_, opts: Option<Value>| {
                report(f(opts_from(opts)).map_err(|e| Error::invalid(e.to_string())));
                Ok(())
            })?,
        )?;
    }
    let loaded: Table = l.globals().get::<Table>("package")?.get("loaded")?;
    loaded.set("bufdelete", api)?;
    Ok(())
}

/// Show an error from a callback, where there is no caller to return it to.
fn report(res: Result<()>) {
    if let Err(e) = res {
        let opts = NotifyOptions { title: Some("Bufdelete".into()), level: Level::Error, ..Default::default() };
        if notify(e.to_string(), opts).is_err() {
            eprintln!("AbstractBufDelete: {e}");
        }
    }
}
