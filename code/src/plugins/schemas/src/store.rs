//! Where the catalog is: the copy built in, and over it the last one
//! downloaded.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use mlua::Table;
use wl_nvim::lua::{self, vim_fn};
use wl_nvim::vimscript;
use wp_ui::{Error, Result};

use crate::catalog::{self, Choice, Schema};
use crate::setup::{config, inform, report, warn};

/// Made of SchemaStore's catalog (see the README).
pub const BUILT_IN: &str = include_str!("catalog.json");

thread_local! {
    /// This Neovim has looked for a newer one: not again, should it fail.
    static LOOKED: Cell<bool> = const { Cell::new(false) };
    static DOWNLOADING: Cell<bool> = const { Cell::new(false) };
    /// The names that mean nothing were told.
    static WARNED: Cell<bool> = const { Cell::new(false) };
}

/// The last one downloaded.
fn path() -> Result<PathBuf> {
    let cache: String = vimscript::call("stdpath", ("cache",))?;
    Ok(Path::new(&cache).join("schemas").join("catalog.json"))
}

fn downloaded() -> Option<Vec<Schema>> {
    catalog::read(&fs::read_to_string(path().ok()?).ok()?)
}

fn catalog() -> Vec<Schema> {
    downloaded().or_else(|| catalog::read(BUILT_IN)).unwrap_or_default()
}

/// How long ago the last one was downloaded.
fn age() -> Option<Duration> {
    let at = fs::metadata(path().ok()?).ok()?.modified().ok()?;
    // One from the future (a clock set back) is of no known age.
    SystemTime::now().duration_since(at).ok()
}

/// The schemas of the catalog, as configured. A newer catalog is looked for
/// when it is time to: it is there the next time.
pub fn schemas() -> Vec<Schema> {
    let config = config();
    let due = Duration::from_secs(u64::from(config.update_days) * 24 * 60 * 60);
    if !due.is_zero() && age().is_none_or(|age| age >= due) && !LOOKED.replace(true) {
        // Nobody asked for it: when it fails, the one there is will do.
        let _ = download(&config.url, |_| {});
    }
    let choice = Choice { select: &config.select, ignore: &config.ignore, extra: &config.extra };
    let (schemas, unknown) = catalog::choose(catalog(), choice);
    if !unknown.is_empty() && !WARNED.replace(true) {
        warn(&format!("Not in the catalog: {}", unknown.join(", ")));
    }
    schemas
}

/// A new setup: its names are looked at anew.
pub fn reset() {
    WARNED.set(false);
}

/// Download the catalog now, and say how it went.
pub fn update() -> Result<()> {
    if DOWNLOADING.get() {
        inform("The catalog is being downloaded already");
        return Ok(());
    }
    let before = catalog().len();
    download(&config().url, move |result| match result {
        Ok(now) => inform(&format!("{now} schemas (there were {before}), for language servers started from now on")),
        Err(e) => report(Err(e)),
    })
}

/// Say which catalog is in use.
pub fn info() -> Result<()> {
    let (schemas, from) = match (downloaded(), age()) {
        (Some(schemas), Some(age)) => {
            let from = match age.as_secs() / (24 * 60 * 60) {
                0 => "downloaded today".to_string(),
                1 => "downloaded yesterday".into(),
                days => format!("downloaded {days} days ago"),
            };
            (schemas, from)
        },
        (Some(schemas), None) => (schemas, "downloaded".into()),
        (None, _) => (catalog(), "built in".into()),
    };
    inform(&format!("{} schemas, {from}", schemas.len()));
    Ok(())
}

/// Download the catalog in the background; `done` gets how many schemas it
/// has. What there is stays unless a whole one came.
fn download(url: &str, done: impl FnOnce(Result<usize>) + 'static) -> Result<()> {
    let l = lua::lua();
    let command =
        ["curl", "--silent", "--show-error", "--fail", "--location", "--proto-redir", "=https", "--compressed"];
    let command: Vec<&str> = command.into_iter().chain(["--max-time", "60", "--", url]).collect();
    let done = Cell::new(Some(done));
    let exited = l.create_function(move |_, result: Table| {
        let code: i32 = result.get("code")?;
        let said = |key: &str| result.get::<mlua::String>(key).map(|s| s.to_string_lossy()).unwrap_or_default();
        let result = if code == 0 { Ok(said("stdout")) } else { Err(said("stderr").trim().to_string()) };
        let Some(done) = done.take() else { return Ok(()) };
        // A fast event: little can be called here.
        lua::schedule(move || {
            DOWNLOADING.set(false);
            done(result.map_err(|e| Error::invalid(format!("no new catalog: {e}"))).and_then(|json| save(&json)));
        })
        .map_err(mlua::Error::external)
    })?;
    let opts = l.create_table()?;
    vim_fn("system")?.call::<mlua::Value>((command, opts, exited))?;
    DOWNLOADING.set(true);
    Ok(())
}

fn save(json: &str) -> Result<usize> {
    let schemas = catalog::read(json).ok_or_else(|| Error::invalid("no new catalog: what came isn't one"))?;
    let path = path()?;
    let failed = |e: std::io::Error| Error::invalid(format!("can't save the catalog: {e}"));
    fs::create_dir_all(path.parent().unwrap_or(&path)).map_err(failed)?;
    // Another Neovim may be reading it, or saving its own.
    let new = path.with_extension(format!("{}.new", std::process::id()));
    fs::write(&new, catalog::write(&schemas)).and_then(|()| fs::rename(&new, &path)).map_err(|e| {
        let _ = fs::remove_file(&new);
        failed(e)
    })?;
    Ok(schemas.len())
}
