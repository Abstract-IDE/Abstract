//! What is in a plugin's directory, read straight from the filesystem.
//!
//! Nothing here touches Neovim: listing a plugin's Lua modules or its
//! `plugin/` scripts is a few `readdir`s, cheap enough to do at every
//! startup instead of keeping a cache that can go stale.

use std::fs;
use std::path::{Path, PathBuf};

/// The top-level Lua modules a plugin provides (`lua/<name>.lua`,
/// `lua/<name>/`): what `require` is matched against to load it on demand.
pub fn modules(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir.join("lua")) else {
        return Vec::new();
    };
    let mut mods: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let ty = e.file_type().ok()?;
            if ty.is_dir() || (ty.is_symlink() && e.path().is_dir()) {
                Some(name)
            } else {
                name.strip_suffix(".lua").map(str::to_string)
            }
        })
        .collect();
    mods.sort();
    mods.dedup();
    mods
}

/// The colorschemes a plugin ships: `colors/<name>.vim` / `.lua`.
pub fn colorschemes(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir.join("colors")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.strip_suffix(".vim").or_else(|| name.strip_suffix(".lua")).map(str::to_string)
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Whether the plugin has the file for module `modname` (`a.b` →
/// `lua/a/b.lua` or `lua/a/b/init.lua`).
pub fn has_module(dir: &Path, modname: &str) -> bool {
    let rel = modname.replace('.', "/");
    let base = dir.join("lua").join(&rel);
    base.with_extension("lua").is_file() || base.join("init.lua").is_file()
}

/// The scripts under `dir/sub` (recursively), in the order Neovim sources
/// them: `.vim` files first, then `.lua`, each sorted by path.
pub fn scripts(dir: &Path, sub: &str) -> Vec<PathBuf> {
    let mut vim = Vec::new();
    let mut lua = Vec::new();
    walk(&dir.join(sub), &mut |p| match p.extension().and_then(|e| e.to_str()) {
        Some("vim") => vim.push(p.to_path_buf()),
        Some("lua") => lua.push(p.to_path_buf()),
        _ => {},
    });
    vim.sort();
    lua.sort();
    vim.extend(lua);
    vim
}

fn walk(dir: &Path, f: &mut impl FnMut(&Path)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let path = e.path();
        if path.is_dir() {
            walk(&path, f);
        } else {
            f(&path);
        }
    }
}

/// lazy.nvim's rule for matching a plugin name with a module name: case
/// and punctuation don't count, nor do `nvim-`/`vim-` prefixes, `.nvim`/
/// `-nvim` suffixes, or `.lua`/`-lua`.
pub fn normalize(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut s = lower.as_str();
    for p in ["nvim-", "vim-"] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest;
            break;
        }
    }
    for suffix in [".nvim", "-nvim", ".vim", "-vim"] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest;
            break;
        }
    }
    s.replace(".lua", "").replace("-lua", "").chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// The module to call `setup(opts)` on: the one named like the plugin, or
/// the plugin's only module. `mini.comment` → `mini.comment`, `blink.cmp`
/// → `blink.cmp` (a namespace directory: `lua/blink/cmp/`).
pub fn main_module(name: &str, dir: &Path) -> Option<String> {
    let mut candidates = Vec::new();
    for top in modules(dir) {
        let sub = dir.join("lua").join(&top);
        // A namespace (`lua/blink/` with no `init.lua`): its children count.
        if sub.is_dir() && !sub.join("init.lua").is_file() {
            candidates.extend(modules_in(&sub).into_iter().map(|child| format!("{top}.{child}")));
        }
        candidates.push(top);
    }
    let want = normalize(name);
    if let Some(m) = candidates.iter().find(|m| normalize(m) == want) {
        return Some(m.clone());
    }
    let tops: Vec<_> = candidates.iter().filter(|m| !m.contains('.')).collect();
    match tops.as_slice() {
        [only] if has_module(dir, only) => Some((*only).clone()),
        _ => None,
    }
}

fn modules_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if e.path().is_dir() { Some(name) } else { name.strip_suffix(".lua").map(str::to_string) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "").unwrap();
    }

    #[test]
    fn finds_modules_scripts_and_main() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        touch(d, "lua/blink/cmp/init.lua");
        touch(d, "plugin/b.lua");
        touch(d, "plugin/a.vim");
        touch(d, "plugin/sub/c.vim");
        touch(d, "plugin/README");

        assert_eq!(modules(d), ["blink"]);
        assert!(has_module(d, "blink.cmp") && !has_module(d, "blink"));
        let names: Vec<_> =
            scripts(d, "plugin").iter().map(|p| p.strip_prefix(d).unwrap().display().to_string()).collect();
        assert_eq!(names, ["plugin/a.vim", "plugin/sub/c.vim", "plugin/b.lua"]);
        assert_eq!(main_module("blink.cmp", d).as_deref(), Some("blink.cmp"));
        touch(d, "colors/night.lua");
        touch(d, "colors/night.vim");
        touch(d, "colors/day.vim");
        assert_eq!(colorschemes(d), ["day", "night"]);
    }

    #[test]
    fn main_by_name_or_alone() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        touch(d, "lua/nvim-autopairs.lua");
        touch(d, "lua/nvim-autopairs/rule.lua");
        assert_eq!(main_module("nvim-autopairs", d).as_deref(), Some("nvim-autopairs"));

        let t = tempfile::tempdir().unwrap();
        touch(t.path(), "lua/gitsigns.lua");
        assert_eq!(main_module("gitsigns.nvim", t.path()).as_deref(), Some("gitsigns"));

        let t = tempfile::tempdir().unwrap();
        touch(t.path(), "lua/mini/comment.lua");
        touch(t.path(), "lua/mini/icons.lua");
        assert_eq!(main_module("mini.comment", t.path()).as_deref(), Some("mini.comment"));
    }

    #[test]
    fn normalizing() {
        assert_eq!(normalize("nvim-web-devicons"), "webdevicons");
        assert_eq!(normalize("which-key.nvim"), "whichkey");
        assert_eq!(normalize("nvim-colorizer.lua"), "colorizer");
        assert_eq!(normalize("LuaSnip"), "luasnip");
    }
}
