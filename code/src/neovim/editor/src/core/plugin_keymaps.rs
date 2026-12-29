//! Keys for Abstract's own plugins, mapped straight to their Rust APIs: a
//! C-API mapping with a Rust callback, no Lua on the way. The popup of
//! abstract-keys lists them by their `desc`, and the keys they start with by
//! the names given here ([`GROUPS`]).

use std::path::PathBuf;

use wl_nvim::{KeymapOpts, Mode, keymap, vimscript};
use wp_lists::List;
use wp_seek::Mode as Seek;
use wp_ui::Result;
use wp_ui::view::{Level, NotifyOptions, notify};

use Mode::{Insert as I, Normal as N, OperatorPending as O, Terminal as T, Visual as X};

struct Key {
    modes: &'static [Mode],
    lhs: &'static str,
    desc: &'static str,
    run: fn() -> Result<()>,
}

/// The names of the keys that start so.
const GROUPS: &[(&[Mode], &str, &str)] = &[
    (&[N, X, I], "<M-g>", "Find"),
    (&[I, N, T], "<M-t>", "Terminal"),
    (&[N], "<M-q>", "Close"),
    (&[N], "<Leader>L", "Logs"),
    (&[N], "<Leader>g", "Go"),
    (&[N, X], "<Leader>l", "LSP"),
    (&[N], "<Leader>lp", "Preview"),
    (&[N], "<Leader>lt", "Lists"),
    (&[N], "<Leader>m", "Manager"),
    (&[N], "<Leader>ms", "Session"),
    (&[N, X], "<Leader>v", "Version Control - Git"),
];

const fn key(modes: &'static [Mode], lhs: &'static str, desc: &'static str, run: fn() -> Result<()>) -> Key {
    Key { modes, lhs, desc, run }
}

fn seek(mode: Seek) -> Result<()> {
    wp_seek::open(Some(mode), None, None)
}

/// The directory of the current file (the cwd when there is none).
fn file_dir() -> Option<PathBuf> {
    vimscript::call::<String>("expand", ("%:p:h",)).ok().filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// Where a terminal opened from here starts: the current file's directory.
/// `None` for a buffer that isn't a file on disk: Neovim's working
/// directory, which abstract-root keeps at the project's root.
fn buffer_dir() -> Option<PathBuf> {
    let buf = wl_nvim::Buffer::current();
    if buf.buftype().ok()? != wl_nvim::Buftype::Normal {
        return None;
    }
    let name = buf.name().ok().filter(|n| !n.is_empty())?;
    PathBuf::from(name).parent().filter(|d| d.is_dir()).map(PathBuf::from)
}

fn terminal_toggle() -> Result<()> {
    wp_terminal::toggle(buffer_dir().as_deref())
}

fn terminal_new() -> Result<()> {
    wp_terminal::new(buffer_dir().as_deref())
}

/// Pressed again from Seek's prompt (insert mode), a key closes it.
const SEEK: &[Key] = &[
    key(&[N, I], "<M-f>", "Find Files /project", || seek(Seek::Files)),
    key(&[N, I], "<M-F>", "Find Files /current", || wp_seek::open(Some(Seek::Files), None, file_dir())),
    key(&[N, I], "<M-b>", "Buffers", || seek(Seek::Buffers)),
    key(&[N, I], "<M-g><M-g>", "Find word /project", || seek(Seek::Grep)),
    key(&[N, I], "<M-g>g", "Find word /project", || seek(Seek::Grep)),
    key(&[N, X, I], "<M-g><M-w>", "Find under Visual selection or word", wp_seek::grep_word),
    key(&[N, X, I], "<M-g>w", "Find under Visual selection or word", wp_seek::grep_word),
    key(&[N, I], "<M-g>l", "Search Buffer Lines", || seek(Seek::Lines)),
    key(&[N, I], "<M-g>r", "Recent Files", || seek(Seek::Recent)),
    key(&[N, I], "<M-g>c", "Commands", || seek(Seek::Commands)),
    key(&[N, I], "<M-g>m", "Mappings", || seek(Seek::Keymaps)),
    key(&[N, I], "<M-g>h", "Help", || seek(Seek::Help)),
    key(&[N], "<Leader>mp", "Projects", || seek(Seek::Projects)),
];

const EXPLORER: &[Key] = &[
    key(&[N], ";f", "File Explorer(toggle)", wp_explorer::toggle),
    key(&[N], "-", "Edit the directory as text", || wp_explorer::edit(None)),
    key(&[N], "<Leader>vd", "Review changes (diff)", wp_explorer::review),
];

const CONDUIT: &[Key] = &[
    key(&[N], ";c", "Connections manager (toggle)", wp_conduit::toggle_manager),
    key(&[N], ";d", "Databases & brokers sidebar (toggle)", wp_conduit::toggle),
    key(&[N], ";D", "Query results (toggle)", wp_conduit::toggle_results),
];

const NOTIFIER: &[Key] = &[key(&[N], "<Leader>Ln", "Notification history", wp_notifier::show_history)];

const HOP: &[Key] = &[key(&[N], "f", "Jump anywhere", wp_hop::words)];

/// Pressed again, it moves into the popup.
const HOVER: &[Key] = &[key(&[N], "K", "Hover", wp_hover::show)];

const GIT: &[Key] = &[
    key(&[N, X], "]c", "Next change", wp_git::next),
    key(&[N, X], "[c", "Previous change", wp_git::previous),
    key(&[X, O], "ih", "Change (git)", wp_git::select),
    key(&[N], "<Leader>vs", "Stage change /unstage", || wp_git::stage(None)),
    key(&[X], "<Leader>vs", "Stage selected lines /unstage", || wp_git::stage(selected()?)),
    key(&[N], "<Leader>vr", "Reset change", || wp_git::reset(None)),
    key(&[X], "<Leader>vr", "Reset selected lines", || wp_git::reset(selected()?)),
    key(&[N], "<Leader>vS", "Stage file", wp_git::stage_file),
    key(&[N], "<Leader>vU", "Unstage file", wp_git::unstage_file),
    key(&[N], "<Leader>vR", "Reset file", wp_git::reset_file),
    key(&[N], "<Leader>vp", "Preview change", wp_git::preview),
    key(&[N], "<Leader>vb", "Blame line", wp_git::blame),
    key(&[N], "<Leader>vB", "Blame file /toggle", wp_git::blame_file),
    key(&[N], "<Leader>vt", "Blame after the line /toggle", wp_git::toggle_line_blame),
    key(&[N], "<Leader>vf", "Diff this file", || wp_git::diff("")),
    key(&[N], "<Leader>vl", "List all changes", wp_git::list),
];

/// The selected lines, the selection ended.
fn selected() -> Result<wp_git::Lines> {
    let line = |mark: &str| vimscript::call::<usize>("line", (mark,));
    let lines = (line("v")?, line(".")?);
    vimscript::command("execute \"normal! \\<Esc>\"")?;
    Ok(Some(lines))
}

const GRAPPLE: &[Key] = &[
    key(&[N], "<Leader>gt", "Show tags", wp_grapple::tags),
    key(&[N], "<Leader>gl", "Show everywhere with tags", wp_grapple::loaded),
    key(&[N], "<Leader>gs", "Show scopes", wp_grapple::scopes),
    key(&[N], "<Leader>ga", "Tag /toggle", wp_grapple::toggle),
    key(&[N], "<Leader>gk", "Tags /toggle", wp_grapple::toggle_tags),
    key(&[N], "<Leader>gK", "Scopes /toggle", wp_grapple::toggle_scopes),
    key(&[N], "<Leader>gn", "Goto next tag", || wp_grapple::cycle(true)),
    key(&[N], "<Leader>gp", "Goto previous tag", || wp_grapple::cycle(false)),
    key(&[N], "<M-1>", "Goto tag 1", || wp_grapple::select(1)),
    key(&[N], "<M-2>", "Goto tag 2", || wp_grapple::select(2)),
    key(&[N], "<M-3>", "Goto tag 3", || wp_grapple::select(3)),
    key(&[N], "<M-4>", "Goto tag 4", || wp_grapple::select(4)),
    key(&[N], "<M-5>", "Goto tag 5", || wp_grapple::select(5)),
];

const SESSION: &[Key] = &[
    key(&[N], "<Leader>mS", "Session commands", wp_session::actions),
    key(&[N], "<Leader>msc", "Session commands", wp_session::actions),
    key(&[N], "<Leader>msl", "Load sessions", wp_session::pick),
    key(&[N], "<Leader>msL", "Load current dir session", wp_session::load_here),
    key(&[N], "<Leader>mss", "Save current session", wp_session::save),
    key(&[N], "<Leader>msd", "Delete sessions", wp_session::delete),
    key(&[N], "<Leader>msD", "Delete current dir session", wp_session::delete_here),
];

/// Among the LSP keys (`lsp_config` in `keymaps.lua` has their group).
const CODEACTION: &[Key] = &[key(&[N, X], "<Leader>la", "Code action", wp_codeaction::code_action)];

/// Among the LSP keys too.
const RENAMER: &[Key] = &[key(&[N], "<Leader>lR", "Rename symbol", wp_renamer::rename)];

/// Definitions and such in a window over the text, to read and to edit.
const PEEK: &[Key] = &[
    key(&[N], "<Leader>lpd", "Definition preview", || wp_peek::peek(wp_peek::Kind::Definition)),
    key(&[N], "<Leader>lpt", "Type definition preview", || wp_peek::peek(wp_peek::Kind::TypeDefinition)),
    key(&[N], "<Leader>lpi", "Implementation preview", || wp_peek::peek(wp_peek::Kind::Implementation)),
    key(&[N], "<Leader>lpD", "Declaration preview", || wp_peek::peek(wp_peek::Kind::Declaration)),
    key(&[N], "<Leader>lpr", "References preview", || wp_peek::peek(wp_peek::Kind::References)),
    key(&[N], "<Leader>lpQ", "Close all window preview", || {
        wp_peek::close_all();
        Ok(())
    }),
];

const WINBAR: &[Key] = &[key(&[N], "<Leader>lk", "Pick a symbol of the winbar", wp_winbar::pick)];

const LISTS: &[Key] = &[
    key(&[N], "<Leader>ltt", "Diagnostics /project", || wp_lists::toggle(List::Diagnostics)),
    key(&[N], "<Leader>ltT", "Diagnostics /buffer", || wp_lists::toggle(List::BufferDiagnostics)),
    key(&[N], "<Leader>lts", "Symbols", || wp_lists::toggle(List::Symbols)),
    key(&[N], "<Leader>ltl", "LSP Definitions/references/...", || wp_lists::toggle(List::Lsp)),
    key(&[N], "<Leader>ltq", "Quickfix List", || wp_lists::toggle(List::Quickfix)),
    key(&[N], "<Leader>ltL", "Location List", || wp_lists::toggle(List::Location)),
];

const KEYS: &[Key] = &[key(&[N], "<Leader>?", "This buffer's keys", || {
    wp_keys::show(wp_keys::Show { local: true, ..Default::default() })
})];

/// The window stays; another buffer takes its place.
const BUFDELETE: &[Key] = &[
    key(&[N], "<M-q><M-q>", "Delete current buffer", || bufdelete(wp_bufdelete::delete)),
    key(&[N], "<M-q><S-q>", "Delete all buffers except the current one", || bufdelete(wp_bufdelete::other)),
];

fn bufdelete(f: fn(wp_bufdelete::Opts) -> wl_nvim::Result<()>) -> Result<()> {
    f(Default::default()).map_err(|e| wp_ui::Error::invalid(e.to_string()))
}

const WINDOW: &[Key] = &[key(&[I, N, T], "<M-m>", "Window maximizer /toggle", wp_window::toggle_maximize)];

const TERMINAL: &[Key] = &[
    key(&[I, N, T], "<M-t><M-t>", "Terminal /toggle", terminal_toggle),
    key(&[T], "<M-t>n", "Open new terminal", terminal_new),
    key(&[T], "<M-t><M-h>", "Goto previous terminal", wp_terminal::prev),
    key(&[T], "<M-t><M-l>", "Goto next terminal", wp_terminal::next),
];

fn map(plugin: &'static str, keys: &[Key]) -> wl_nvim::Result<()> {
    for k in keys {
        let opts = KeymapOpts { silent: true, desc: Some(k.desc.into()), ..Default::default() };
        for &mode in k.modes {
            let run = k.run;
            keymap::set_fn(mode, k.lhs, &opts, move || report(plugin, run()))?;
        }
    }
    Ok(())
}

/// Show an error from a key, where there is no caller to return it to.
fn report(plugin: &str, res: Result<()>) {
    if let Err(e) = res {
        let opts = NotifyOptions { title: Some(plugin.into()), level: Level::Error, ..Default::default() };
        if notify(e.to_string(), opts).is_err() {
            wl_nvim::editor::err_writeln(&format!("{plugin}: {e}"));
        }
    }
}

pub fn seek_keys() -> wl_nvim::Result<()> {
    map("Seek", SEEK)
}

pub fn explorer_keys() -> wl_nvim::Result<()> {
    map("Explorer", EXPLORER)
}

pub fn conduit_keys() -> wl_nvim::Result<()> {
    map("Conduit", CONDUIT)
}

pub fn notifier_keys() -> wl_nvim::Result<()> {
    map("Notifier", NOTIFIER)
}

pub fn bufdelete_keys() -> wl_nvim::Result<()> {
    map("Bufdelete", BUFDELETE)
}

pub fn codeaction_keys() -> wl_nvim::Result<()> {
    map("Code action", CODEACTION)
}

pub fn peek_keys() -> wl_nvim::Result<()> {
    map("Peek", PEEK)
}

pub fn lists_keys() -> wl_nvim::Result<()> {
    map("Lists", LISTS)
}

pub fn winbar_keys() -> wl_nvim::Result<()> {
    map("Winbar", WINBAR)
}

/// And the names of all groups.
pub fn keys_keys() -> wl_nvim::Result<()> {
    for (modes, lhs, name) in GROUPS {
        report("Keys", wp_keys::group(modes, lhs, name));
    }
    map("Keys", KEYS)
}

pub fn renamer_keys() -> wl_nvim::Result<()> {
    map("Renamer", RENAMER)
}

pub fn hop_keys() -> wl_nvim::Result<()> {
    map("Hop", HOP)
}

pub fn hover_keys() -> wl_nvim::Result<()> {
    map("Hover", HOVER)
}

pub fn git_keys() -> wl_nvim::Result<()> {
    map("Git", GIT)
}

pub fn grapple_keys() -> wl_nvim::Result<()> {
    map("Grapple", GRAPPLE)
}

pub fn session_keys() -> wl_nvim::Result<()> {
    map("Session", SESSION)
}

/// Commenting is Neovim's own (`gc`, `gcc`): by the language at the cursor,
/// embedded ones included. `cc` is `gcc`, in reach of one finger.
pub fn comment_keys() -> wl_nvim::Result<()> {
    let opts = KeymapOpts { noremap: false, desc: Some("Comment line /toggle".into()), ..Default::default() };
    keymap::set(N, "cc", "gcc", &opts)
}

pub fn window_keys() -> wl_nvim::Result<()> {
    map("Window", WINDOW)
}

pub fn terminal_keys() -> wl_nvim::Result<()> {
    map("Terminal", TERMINAL)
}
