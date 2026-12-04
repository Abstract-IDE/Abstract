//! 'runtimepath': reset to the minimum at startup, then grown one plugin at
//! a time as plugins load.
//!
//! The order kept is Neovim's own: `[extra…, config, site, plugins…,
//! $VIMRUNTIME, …, plugins' after/…, site/after, config/after]`, so a
//! plugin's files override Neovim's and the user's `after/` overrides
//! everything.

use std::path::{Path, PathBuf};

use wl_nvim::{Result, editor, option, vimscript};

fn get() -> Result<Vec<String>> {
    let rtp: String = option::get("runtimepath")?;
    Ok(split(&rtp))
}

fn set(entries: &[String]) -> Result<()> {
    option::set("runtimepath", join(entries))
}

/// Split on commas, keeping escaped ones (`\,`) inside an entry.
fn split(rtp: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = rtp.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&',') => {
                cur.push(',');
                chars.next();
            },
            ',' => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn join(entries: &[String]) -> String {
    entries.iter().map(|e| e.replace(',', "\\,")).collect::<Vec<_>>().join(",")
}

fn vimruntime() -> Option<String> {
    std::env::var("VIMRUNTIME").ok().filter(|v| !v.is_empty())
}

/// Neovim's runtime, the user's config and data `site`, Neovim's bundled
/// parsers (`<prefix>/lib/nvim`), and `extra` first: everything else
/// (stray `XDG_DATA_DIRS` entries, other plugin managers) goes. 'packpath'
/// becomes `$VIMRUNTIME` alone.
pub fn reset(extra: &[PathBuf]) -> Result<()> {
    let config = editor_stdpath("config")?;
    let site = format!("{}/site", editor_stdpath("data")?);
    let runtime = vimruntime().unwrap_or_default();
    let progpath: String = vimscript::eval("v:progpath")?;
    let lib = Path::new(&progpath).parent().and_then(Path::parent).map(|p| p.join("lib/nvim"));

    let mut rtp: Vec<String> = extra.iter().map(|p| p.display().to_string()).collect();
    rtp.extend([config.clone(), site.clone(), runtime.clone()]);
    if let Some(lib) = lib.filter(|l| l.is_dir()) {
        rtp.push(lib.display().to_string());
    }
    rtp.extend([format!("{site}/after"), format!("{config}/after")]);
    rtp.dedup();
    set(&rtp)?;
    option::set("packpath", runtime)
}

fn editor_stdpath(what: &str) -> Result<String> {
    vimscript::call::<String>("stdpath", (what,))
}

/// Add a plugin: its directory before `$VIMRUNTIME`, its `after/` before
/// the first `after` directory (or last).
pub fn add(dir: &Path) -> Result<()> {
    let mut rtp = get()?;
    let entry = dir.display().to_string();
    if rtp.contains(&entry) {
        return Ok(());
    }
    let runtime = vimruntime();
    let at = rtp.iter().position(|e| Some(e) == runtime.as_ref()).unwrap_or(rtp.len());
    rtp.insert(at, entry);

    let after = dir.join("after");
    if after.is_dir() {
        let after = after.display().to_string();
        let at = rtp.iter().skip(at + 1).position(|e| e.ends_with("/after")).map(|i| i + at + 1).unwrap_or(rtp.len());
        rtp.insert(at, after);
    }
    set(&rtp)
}

/// Every entry now, for sourcing what isn't a plugin's.
pub fn entries() -> Vec<PathBuf> {
    get().unwrap_or_default().into_iter().map(PathBuf::from).collect()
}

/// `:source` a script, its errors returned rather than thrown at the user.
pub fn source(path: &Path) -> std::result::Result<(), String> {
    let p = path.to_string_lossy();
    let escaped: String = vimscript::call("fnameescape", (p.as_ref(),)).map_err(|e| e.to_string())?;
    vimscript::command(&format!("source {escaped}")).map_err(|e| format!("{}: {e}", path.display()))
}

/// Source `ftdetect/` scripts the way `:filetype on` does: in the
/// `filetypedetect` group.
pub fn source_ftdetect(scripts: &[PathBuf]) -> std::result::Result<(), String> {
    if scripts.is_empty() {
        return Ok(());
    }
    vimscript::command("augroup filetypedetect").map_err(|e| e.to_string())?;
    let mut errors = Vec::new();
    for s in scripts {
        if let Err(e) = source(s) {
            errors.push(e);
        }
    }
    let _ = vimscript::command("augroup END");
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

/// Echo a one-line progress message and draw it now (for work done while
/// Neovim waits, at startup).
pub fn progress(msg: &str) {
    let _ = editor::echo([(msg, Some("MoreMsg"))], false);
    let _ = vimscript::command("redraw");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_join_keep_escaped_commas() {
        let entries = split("/a,/b\\,c,/d");
        assert_eq!(entries, ["/a", "/b,c", "/d"]);
        assert_eq!(join(&entries), "/a,/b\\,c,/d");
    }
}
