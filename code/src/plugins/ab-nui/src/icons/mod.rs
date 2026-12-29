//! File icons, in each file type's own colour (a Nerd Font's glyphs).
//!
//! [`setup`] defines their highlight groups; a colorscheme that defines one
//! (`AbstractIconRust`) keeps its own. [`register_devicons`] lets Lua plugins
//! that ask nvim-web-devicons have them too.

mod data;

use std::cell::RefCell;

use mlua::{Function, IntoLuaMulti, Lua, Table, Value};
use wl_nvim::highlight::{self, Highlight};
use wl_nvim::option;

use crate::error::Result;
use crate::lua;
use data::{EXTENSIONS, FILES, FILETYPES, ICONS};

/// An icon, and its colour on a dark and on a light background.
#[derive(Debug, PartialEq, Eq)]
pub struct Icon {
    pub glyph: &'static str,
    pub name: &'static str,
    pub dark: u32,
    pub light: u32,
    pub cterm: u8,
}

impl Icon {
    /// Its highlight group.
    pub fn group(&self) -> String {
        format!("AbstractIcon{}", self.name)
    }

    /// Its colour on the background in use.
    fn color(&self) -> u32 {
        if on_light() { self.light } else { self.dark }
    }
}

fn on_light() -> bool {
    option::get::<String>("background").is_ok_and(|b| b == "light")
}

fn look_up(table: &'static [(&str, u16)], key: &str) -> Option<&'static Icon> {
    let i = table.binary_search_by(|(k, _)| (*k).cmp(key)).ok()?;
    ICONS.get(table[i].1 as usize)
}

/// What a file of no known type gets.
pub fn default_icon() -> &'static Icon {
    let i = ICONS.binary_search_by(|i| i.name.cmp("Default"));
    &ICONS[i.unwrap_or(0)]
}

/// The icon of a file, by its name (or path): by the whole name, else by
/// what follows a dot in it, the longest that is known (`a.test.js`).
pub fn find(name: &str) -> Option<&'static Icon> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let lower = name.to_lowercase();
    let after_dots = |s: &str| s.match_indices('.').map(|(i, _)| i + 1).find_map(|i| look_up(EXTENSIONS, s.get(i..)?));
    // `.C` isn't `.c`, but `.PNG` is `.png`.
    look_up(FILES, &lower).or_else(|| after_dots(name)).or_else(|| after_dots(&lower))
}

/// The icon and its highlight group for a file (by name or path).
pub fn file(name: &str) -> Option<(String, String)> {
    Some(find(name).unwrap_or(default_icon())).map(|i| (i.glyph.to_string(), i.group()))
}

/// The icon of a filetype.
pub fn filetype(filetype: &str) -> Option<&'static Icon> {
    look_up(FILETYPES, filetype)
}

/// Define the highlight groups, now and after every colorscheme.
pub fn setup() -> Result<()> {
    define()?;
    let group = crate::nvim::augroup("AbNuiIcons")?;
    crate::nvim::autocmd(&["ColorScheme"], None, Some(group), |_| {
        let _ = define();
    })?;
    Ok(())
}

thread_local! {
    /// Whether the groups are those of a light background.
    static DEFINED: RefCell<Option<bool>> = const { RefCell::new(None) };
}

fn define() -> Result<()> {
    let light = on_light();
    // Ours from before: `default` alone would keep the other colours.
    let changed = DEFINED.with(|d| d.replace(Some(light)).is_some_and(|was| was != light));
    for icon in ICONS {
        let fg = if light { icon.light } else { icon.dark };
        let hl = Highlight { default: !changed, ctermfg: Some(icon.cterm), ..Highlight::fg(fg) };
        highlight::set(&icon.group(), &hl)?;
    }
    Ok(())
}

// ============================================================================
// For Lua plugins
// ============================================================================

/// What a Lua plugin asked for: by name, else by extension.
fn asked(name: Option<&str>, ext: Option<&str>) -> Option<&'static Icon> {
    let by_ext = || look_up(EXTENSIONS, ext.filter(|e| !e.is_empty())?);
    match name.filter(|n| !n.is_empty()) {
        // As nvim-web-devicons: `rust` is `*.rust`, and a bare `rs` is Rust.
        Some(name) => find(name).or_else(by_ext).or_else(|| look_up(EXTENSIONS, &name.to_lowercase())),
        None => by_ext(),
    }
}

fn wants_default(opts: &Option<Table>) -> bool {
    opts.as_ref().and_then(|o| o.get::<Option<bool>>("default").ok().flatten()).unwrap_or(false)
}

/// Answer `require("nvim-web-devicons")` with these icons: for the Lua
/// plugins that ask it for theirs.
pub fn register_devicons() -> Result<()> {
    let l = lua::lua()?;
    let loader = l.create_function(|l, _: Value| devicons(l))?;
    let preload: Table = l.globals().get::<Table>("package")?.get("preload")?;
    preload.set("nvim-web-devicons", loader)?;
    Ok(())
}

type Asked = (Option<String>, Option<String>, Option<Table>);
type Of<T> = fn(&'static Icon) -> T;

fn hex(rgb: u32) -> String {
    format!("#{rgb:06x}")
}

fn devicons(l: &Lua) -> mlua::Result<Table> {
    let m = l.create_table()?;

    // Each by name and extension, and by filetype.
    fn getter<T: IntoLuaMulti + 'static>(l: &Lua, m: &Table, name: &str, of: Of<T>) -> mlua::Result<()> {
        let answer = move |l: &Lua, icon: Option<&'static Icon>| match icon {
            Some(icon) => of(icon).into_lua_multi(l),
            None => mlua::MultiValue::new().into_lua_multi(l),
        };
        let or_default =
            |icon: Option<&'static Icon>, opts: &Option<Table>| icon.or_else(|| wants_default(opts).then(default_icon));
        let by_name: Function = l.create_function(move |l, (name, ext, opts): Asked| {
            answer(l, or_default(asked(name.as_deref(), ext.as_deref()), &opts))
        })?;
        let by_type: Function = l.create_function(move |l, (ft, opts): (Option<String>, Option<Table>)| {
            answer(l, or_default(filetype(&ft.unwrap_or_default()), &opts))
        })?;
        m.set(name, by_name)?;
        m.set(format!("{name}_by_filetype"), by_type)
    }
    getter(l, &m, "get_icon", |i| (i.glyph, i.group()))?;
    getter(l, &m, "get_icon_color", |i| (i.glyph, hex(i.color())))?;
    getter(l, &m, "get_icon_cterm_color", |i| (i.glyph, i.cterm.to_string()))?;
    getter(l, &m, "get_icon_colors", |i| (i.glyph, hex(i.color()), i.cterm.to_string()))?;

    let table = |l: &Lua, icon: &Icon| -> mlua::Result<Table> {
        let t = l.create_table()?;
        t.set("icon", icon.glyph)?;
        t.set("color", hex(icon.color()))?;
        t.set("cterm_color", icon.cterm.to_string())?;
        t.set("name", icon.name)?;
        Ok(t)
    };
    let every = |l: &Lua, m: &Table, name: &str, of: &'static [&'static [(&str, u16)]]| {
        let f = l.create_function(move |l, ()| {
            let all = l.create_table()?;
            for (key, i) in of.iter().copied().flatten() {
                all.set(*key, table(l, &ICONS[*i as usize])?)?;
            }
            Ok(all)
        })?;
        m.set(name, f)
    };
    every(l, &m, "get_icons", &[EXTENSIONS, FILES])?;
    every(l, &m, "get_icons_by_filename", &[FILES])?;
    every(l, &m, "get_icons_by_extension", &[EXTENSIONS])?;
    m.set("get_default_icon", l.create_function(move |l, ()| table(l, default_icon()))?)?;
    m.set("has_loaded", l.create_function(|_, ()| Ok(true))?)?;
    // The icons are Abstract's: a plugin doesn't change them.
    for name in ["setup", "set_icon", "set_icon_by_filetype", "set_default_icon", "refresh", "set_up_highlights"] {
        m.set(name, l.create_function(|_, _: mlua::MultiValue| Ok(()))?)?;
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(file: &str) -> &str {
        find(file).map_or("none", |i| i.name)
    }

    #[test]
    fn the_tables_can_be_searched() {
        for table in [FILES, EXTENSIONS, FILETYPES] {
            assert!(table.windows(2).all(|w| w[0].0 < w[1].0));
            assert!(table.iter().all(|&(_, i)| (i as usize) < ICONS.len()));
        }
        assert!(ICONS.windows(2).all(|w| w[0].name < w[1].name));
        assert!(ICONS.iter().all(|i| !i.glyph.is_empty()));
        assert_eq!(default_icon().name, "Default");
    }

    #[test]
    fn by_name_then_by_extension() {
        assert_eq!(name("/a/b/main.rs"), "Rs");
        assert_eq!(name("Cargo.toml"), "Toml");
        assert_eq!(name("Dockerfile"), name("dockerfile"));
        assert_ne!(name("Dockerfile"), "none");
        assert_eq!(name("X.PNG"), "Png");
        assert_ne!(name("a.test.js"), name("a.js"));
        assert_eq!(name("a.b.js"), name("a.js"));
        assert_eq!([name("README"), name("what"), name("a."), name("")], [name("readme"), "none", "none", "none"]);
        assert_eq!(filetype("rust").map(|i| i.name), Some("Rs"));
    }
}
