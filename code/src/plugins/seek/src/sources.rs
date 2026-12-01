//! The list modes: recent files, commands, keymaps, help tags and projects.
//! What each lists (read once, when the mode is first shown), what its
//! preview shows, and what choosing a result does.
//!
//! Neovim is called through nvim-oxi (its C API) wherever it has the call.
//! Keymaps are the exception: nvim-oxi's keymap type leaves out `desc`, so
//! they are listed through Lua.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use mlua::Table;
use nvim_oxi::api::opts::{ExecOpts, GetCommandsOpts};
use nvim_oxi::api::types::CommandNArgs;
use nvim_oxi::{Array, api};
use wp_ui::{Error, Result, lua};

use crate::actions::How;
use crate::entry::{Entry, Mode, Target};
use crate::store;

/// The results of a list mode. `origin` is the buffer seek was opened from.
pub fn list(mode: Mode, origin: i64) -> Vec<Entry> {
    match mode {
        Mode::Recent => recent(),
        Mode::Commands => commands(),
        Mode::Keymaps => keymaps(origin),
        Mode::Help => help_tags(),
        Mode::Projects => projects(),
        _ => Vec::new(),
    }
}

fn oxi_err(e: impl std::fmt::Display) -> Error {
    Error::invalid(e.to_string())
}

/// `path` with the home directory as `~`.
pub fn tilde(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) && path[home.len()..].starts_with('/') => {
            format!("~{}", &path[home.len()..])
        },
        _ => path.to_string(),
    }
}

// -----------------------------------------------------------------------------
// Recent files
// -----------------------------------------------------------------------------

/// Files used before, anywhere: seek's frecency first, then `v:oldfiles`.
/// Only files that still exist.
fn recent() -> Vec<Entry> {
    let oldfiles: Vec<String> = api::get_vvar("oldfiles").unwrap_or_default();
    let visits = store::visits().into_iter().map(|(p, _)| p);
    let mut seen = HashSet::new();
    visits
        .chain(oldfiles)
        .filter(|p| p.starts_with('/') && seen.insert(p.clone()) && Path::new(p).is_file())
        .map(|p| {
            let text = tilde(&p);
            Entry::new(Target::File { path: p }, text)
        })
        .collect()
}

// -----------------------------------------------------------------------------
// Commands
// -----------------------------------------------------------------------------

fn nargs(n: &CommandNArgs) -> &'static str {
    match n {
        CommandNArgs::Zero => "0",
        CommandNArgs::One => "1",
        CommandNArgs::ZeroOrOne => "?",
        CommandNArgs::OneOrMore => "+",
        CommandNArgs::Any => "*",
        _ => "*",
    }
}

/// User commands (with what they run, or their description), then the
/// built-in ones.
fn commands() -> Vec<Entry> {
    let mut out = Vec::new();
    let mut user = HashSet::new();
    let opts = GetCommandsOpts::builder().builtin(false).build();
    if let Ok(cmds) = api::get_commands(&opts) {
        let mut cmds: Vec<_> = cmds.collect();
        cmds.sort_by(|a, b| a.name.cmp(&b.name));
        for c in cmds {
            let what = c.definition.unwrap_or_default();
            let text = if what.is_empty() { c.name.clone() } else { format!("{}  {}", c.name, one_line(&what)) };
            user.insert(c.name.clone());
            out.push(Entry::new(Target::Command { name: c.name, nargs: nargs(&c.nargs).into(), builtin: false }, text));
        }
    }
    let all: Vec<String> = api::call_function("getcompletion", Array::from_iter(["", "command"])).unwrap_or_default();
    for name in all.into_iter().filter(|n| !user.contains(n)) {
        out.push(Entry::new(Target::Command { name: name.clone(), nargs: String::new(), builtin: true }, name));
    }
    out
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// -----------------------------------------------------------------------------
// Keymaps
// -----------------------------------------------------------------------------

const MAP_MODES: [&str; 8] = ["n", "i", "v", "x", "s", "o", "c", "t"];

/// Every mapping: the origin buffer's own first, then the global ones.
/// `<Plug>` and `<SNR>` targets are internal and left out.
fn keymaps(origin: i64) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for mode in MAP_MODES {
        let local: Vec<Table> = lua::call_api("nvim_buf_get_keymap", (origin, mode)).unwrap_or_default();
        let global: Vec<Table> = lua::call_api("nvim_get_keymap", (mode,)).unwrap_or_default();
        for m in local.into_iter().chain(global) {
            let lhs: String = m.get("lhs").unwrap_or_default();
            let map_mode: String = m.get("mode").unwrap_or_default();
            let buffer: i64 = m.get("buffer").unwrap_or(0);
            if lhs.starts_with("<Plug>")
                || lhs.starts_with("<SNR>")
                || !seen.insert((map_mode.clone(), lhs.clone(), buffer))
            {
                continue;
            }
            let lhs: String = api::call_function("keytrans", Array::from_iter([lhs.as_str()])).unwrap_or(lhs);
            let desc: String = m.get("desc").unwrap_or_default();
            let rhs: String = m.get("rhs").unwrap_or_default();
            let what = if !desc.is_empty() {
                desc
            } else if !rhs.is_empty() {
                rhs
            } else {
                "<Lua function>".into()
            };
            let shown_mode = if map_mode.trim().is_empty() { "nvo".to_string() } else { map_mode.clone() };
            let local = if buffer != 0 { " @buffer" } else { "" };
            let text = format!("{shown_mode:<3} {lhs}  {}{local}", one_line(&what));
            out.push(Entry::new(Target::Keymap { mode: map_mode, lhs }, text));
        }
    }
    out
}

/// The `:map` command listing mappings of `mode`.
fn map_cmd(mode: &str) -> String {
    match mode.trim() {
        "" => "map".into(),
        "!" => "map!".into(),
        m => format!("{}map", &m[..1]),
    }
}

// -----------------------------------------------------------------------------
// Help
// -----------------------------------------------------------------------------

/// Every help tag on the runtimepath (from each `doc/tags`), first one wins.
fn help_tags() -> Vec<Entry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for rtp in api::list_runtime_paths().map(|i| i.collect::<Vec<_>>()).unwrap_or_default() {
        let doc = rtp.join("doc");
        let Ok(tags) = fs::read_to_string(doc.join("tags")) else { continue };
        for line in tags.lines() {
            let mut cols = line.split('\t');
            let (Some(tag), Some(file)) = (cols.next(), cols.next()) else { continue };
            if tag.starts_with("!_TAG_") || !seen.insert(tag.to_string()) {
                continue;
            }
            let file = doc.join(file).to_string_lossy().into_owned();
            out.push(Entry::new(Target::Help { tag: tag.to_string(), file }, tag));
        }
    }
    out
}

/// The 1-based line of a help file defining `*tag*`.
fn tag_line(lines: &[String], tag: &str) -> Option<usize> {
    let needle = format!("*{tag}*");
    lines.iter().position(|l| l.contains(&needle)).map(|i| i + 1)
}

// -----------------------------------------------------------------------------
// Projects
// -----------------------------------------------------------------------------

/// The projects (roots, by abstract-root) of the files used, the most used
/// first. Roots that are gone are left out.
fn projects() -> Vec<Entry> {
    let mut scores: HashMap<PathBuf, f64> = HashMap::new();
    let mut order = Vec::new();
    // Roots of nearby files are found once per directory.
    let mut by_dir: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    for (path, score) in store::visits() {
        let Some(dir) = Path::new(&path).parent() else { continue };
        let root = by_dir.entry(dir.to_path_buf()).or_insert_with(|| wp_root::root_of(Path::new(&path))).clone();
        let Some(root) = root.filter(|r| r.is_dir()) else { continue };
        let total = scores.entry(root.clone()).or_insert_with(|| {
            order.push(root.clone());
            0.0
        });
        *total += score;
    }
    order.sort_by(|a, b| scores[b].total_cmp(&scores[a]));
    order
        .into_iter()
        .map(|root| {
            let path = root.to_string_lossy().into_owned();
            let text = tilde(&path);
            Entry::new(Target::Project { path }, text)
        })
        .collect()
}

// -----------------------------------------------------------------------------
// Preview
// -----------------------------------------------------------------------------

/// What the preview shows for a list-mode result.
pub enum Show {
    /// Lines made here; `key` tells when they are the same as shown.
    Text { key: String, lines: Vec<String>, ft: String, line: Option<usize> },
    /// A file, scrolled to `line`.
    File { path: PathBuf, line: usize },
}

/// The preview of `target`, when it is a list-mode result (not a file).
pub fn preview(target: &Target) -> Option<Show> {
    Some(match target {
        Target::Command { name, builtin: true, .. } => help_show(&format!(":{name}"))
            .unwrap_or_else(|| text(format!("cmd:{name}"), vec![format!(":{name}"), String::new(), "Built in".into()])),
        Target::Command { name, nargs, .. } => {
            let out = verbose(&format!("command {name}"));
            source_of(&out).unwrap_or_else(|| {
                let mut lines = vec![format!(":{name}"), format!("arguments: {nargs}"), String::new()];
                lines.extend(out);
                text(format!("cmd:{name}"), lines)
            })
        },
        Target::Keymap { mode, lhs } => {
            let out = verbose(&format!("{} {lhs}", map_cmd(mode)));
            source_of(&out).unwrap_or_else(|| text(format!("map:{mode}:{lhs}"), out))
        },
        Target::Help { tag, file } => help_file(tag, file),
        Target::Project { path } => text(format!("dir:{path}"), listing(Path::new(path))),
        _ => return None,
    })
}

fn text(key: String, lines: Vec<String>) -> Show {
    Show::Text { key, lines, ft: String::new(), line: None }
}

/// A help file, scrolled to where `tag` is defined.
fn help_file(tag: &str, file: &str) -> Show {
    let lines: Vec<String> = fs::read_to_string(file).unwrap_or_default().lines().map(str::to_string).collect();
    let line = tag_line(&lines, tag);
    Show::Text { key: format!("help:{file}"), lines, ft: "help".into(), line }
}

/// The help for `tag`, if it has one.
fn help_show(tag: &str) -> Option<Show> {
    help_tags().into_iter().find_map(|e| match e.target {
        Target::Help { tag: t, file } if t == tag => Some(help_file(&t, &file)),
        _ => None,
    })
}

/// `:verbose <cmd>`'s output, as lines.
fn verbose(cmd: &str) -> Vec<String> {
    let opts = ExecOpts::builder().output(true).build();
    match api::exec2(&format!("verbose {cmd}"), &opts) {
        Ok(Some(out)) => out.to_string_lossy().lines().map(str::to_string).collect(),
        Ok(None) => Vec::new(),
        Err(e) => vec![e.to_string()],
    }
}

/// Where `:verbose` says it was set: "Last set from <file> line <n>".
fn source_of(out: &[String]) -> Option<Show> {
    out.iter().rev().find_map(|l| {
        let rest = l.trim().strip_prefix("Last set from ")?;
        let (file, lnum) = rest.rsplit_once(" line ")?;
        let path = PathBuf::from(shellexpand_home(file));
        let line = lnum.trim().parse().ok()?;
        path.is_file().then_some(Show::File { path, line })
    })
}

fn shellexpand_home(p: &str) -> String {
    match (p.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => p.to_string(),
    }
}

/// A directory's entries: directories first (with a `/`), then files.
fn listing(dir: &Path) -> Vec<String> {
    let Ok(read) = fs::read_dir(dir) else { return vec!["  Can't read the directory".into()] };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            dirs.push(format!("{name}/"));
        } else {
            files.push(name);
        }
    }
    dirs.sort();
    files.sort();
    dirs.into_iter().chain(files).collect()
}

// -----------------------------------------------------------------------------
// Choosing a result
// -----------------------------------------------------------------------------

/// Run a command or a mapping, open help, or go to a project.
pub fn choose(target: &Target, how: How) -> Result<()> {
    match target {
        // A command that takes nothing runs; the others wait in the cmdline.
        Target::Command { name, nargs, builtin: false } if nargs == "0" => api::command(name).map_err(oxi_err),
        Target::Command { name, .. } => api::input(format!(":{name} ")).map(|_| ()).map_err(oxi_err),
        Target::Keymap { mode, lhs } => run_mapping(mode, lhs),
        Target::Help { tag, .. } => {
            let cmd = match how {
                How::Edit | How::Split => "help",
                How::VSplit => "vertical help",
                How::Tab => "tab help",
            };
            api::command(&format!("{cmd} {tag}")).map_err(oxi_err)
        },
        Target::Project { path } => {
            if how == How::Tab {
                api::command("tabnew").map_err(oxi_err)?;
            }
            let escaped: String =
                api::call_function("fnameescape", Array::from_iter([path.as_str()])).map_err(oxi_err)?;
            api::command(&format!("tcd {escaped}")).map_err(oxi_err)?;
            crate::open(Some(Mode::Files), None, Some(PathBuf::from(path)))
        },
        _ => Ok(()),
    }
}

/// Type a mapping's keys, as if pressed, in the mode it is for.
fn run_mapping(mode: &str, lhs: &str) -> Result<()> {
    let keys = match mode.trim() {
        "" | "n" => lhs.to_string(),
        // From normal mode: reselect, then the keys.
        "v" | "x" => format!("gv{lhs}"),
        m => return Err(Error::invalid(format!("a mapping for mode \"{m}\" can't run from here"))),
    };
    api::input(keys).map(|_| ()).map_err(oxi_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_line_finds_the_definition() {
        let lines: Vec<String> = ["intro", "text |foo| ref", "*bar*  *foo*", "body"].map(String::from).to_vec();
        assert_eq!(tag_line(&lines, "foo"), Some(3));
        assert_eq!(tag_line(&lines, "nope"), None);
    }

    #[test]
    fn map_cmd_by_mode() {
        assert_eq!(map_cmd(" "), "map");
        assert_eq!(map_cmd("n"), "nmap");
        assert_eq!(map_cmd("!"), "map!");
        assert_eq!(map_cmd("x"), "xmap");
    }

    #[test]
    fn source_of_reads_last_set_from() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("k.lua");
        fs::write(&file, "x").unwrap();
        let out = vec!["n  <Space>f  * <Lua 12>".to_string(), format!("\tLast set from {} line 7", file.display())];
        match source_of(&out) {
            Some(Show::File { path, line }) => {
                assert_eq!(path, file);
                assert_eq!(line, 7);
            },
            _ => panic!("no source"),
        }
        assert!(source_of(&["Last set from Lua (run Nvim with -V1 for more details)".to_string()]).is_none());
    }
}
