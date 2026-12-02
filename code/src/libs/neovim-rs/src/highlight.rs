//! Highlight groups: define, link and read them (`nvim_set_hl`,
//! `nvim_get_hl`).

use nvim_oxi::api::{
    self,
    opts::{GetHighlightOpts, SetHighlightOpts},
    types::GetHlInfos,
};

use crate::error::{Error, Result};
use crate::extmark::Namespace;

/// A highlight definition. Colours are `0xRRGGBB`; unset fields are left
/// out (so, set with [`set`], they are cleared: Neovim replaces the whole
/// definition unless [`update`](Self::update)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Highlight {
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    /// Special colour (underlines).
    pub sp: Option<u32>,
    /// Colours (0-255) for terminals without `termguicolors`.
    pub ctermfg: Option<u8>,
    pub ctermbg: Option<u8>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub undercurl: bool,
    pub strikethrough: bool,
    pub reverse: bool,
    pub nocombine: bool,
    /// 0 (opaque) to 100 (transparent), for floats and the popup menu.
    pub blend: Option<u8>,
    /// Link to this group instead (the other fields are ignored by Neovim).
    pub link: Option<String>,
    /// Only define the group when it isn't already (`:hi default`).
    pub default: bool,
    /// Merge into the existing definition instead of replacing it.
    pub update: bool,
}

impl Highlight {
    pub fn fg(rgb: u32) -> Self {
        Self { fg: Some(rgb), ..Default::default() }
    }

    pub fn link(to: impl Into<String>) -> Self {
        Self { link: Some(to.into()), ..Default::default() }
    }
}

fn hex(rgb: u32) -> String {
    format!("#{:06x}", rgb & 0xff_ffff)
}

/// Define `name` in the global namespace.
pub fn set(name: &str, hl: &Highlight) -> Result<()> {
    set_in(None, name, hl)
}

/// Define `name` in `ns` (global when `None`).
pub fn set_in(ns: Option<Namespace>, name: &str, hl: &Highlight) -> Result<()> {
    let mut b = SetHighlightOpts::builder();
    if let Some(to) = hl.link.as_deref() {
        b.link(to);
    }
    let (fg, bg, sp) = (hl.fg.map(hex), hl.bg.map(hex), hl.sp.map(hex));
    if let Some(c) = fg.as_deref() {
        b.foreground(c);
    }
    if let Some(c) = bg.as_deref() {
        b.background(c);
    }
    if let Some(c) = sp.as_deref() {
        b.special(c);
    }
    if let Some(c) = hl.ctermfg {
        b.ctermfg(c);
    }
    if let Some(c) = hl.ctermbg {
        b.ctermbg(c);
    }
    if let Some(blend) = hl.blend {
        b.blend(blend.min(100));
    }
    // Only the attributes that are on: an explicit `false` is the same as
    // leaving it out, and keeps an `update` from switching it off.
    if hl.bold {
        b.bold(true);
    }
    if hl.italic {
        b.italic(true);
    }
    if hl.underline {
        b.underline(true);
    }
    if hl.undercurl {
        b.undercurl(true);
    }
    if hl.strikethrough {
        b.strikethrough(true);
    }
    if hl.reverse {
        b.reverse(true);
    }
    if hl.nocombine {
        b.nocombine(true);
    }
    if hl.default {
        // nvim-oxi names the `default` setter `builder`.
        b.builder(true);
    }
    if hl.update {
        b.update(true);
    }
    let ns = ns.map_or(0, Namespace::id);
    Ok(api::set_hl(ns, name, &b.build())?)
}

/// Link `name` to `to`.
pub fn link(name: &str, to: &str) -> Result<()> {
    set(name, &Highlight::link(to))
}

/// The definition of `name` in the global namespace. With `resolve`, links
/// are followed to the group that defines the colours; without, a linked
/// group comes back as just its [`link`](Highlight::link). A group that
/// doesn't exist is empty (and isn't created).
pub fn get(name: &str, resolve: bool) -> Result<Highlight> {
    let opts = GetHighlightOpts::builder().name(name).link(!resolve).create(false).build();
    let GetHlInfos::Single(i) = api::get_hl(0, &opts)? else {
        return Err(Error::invalid(format!("highlight \"{name}\": expected one group")));
    };
    Ok(Highlight {
        fg: i.foreground,
        bg: i.background,
        sp: i.special,
        ctermfg: i.ctermfg.and_then(|c| u8::try_from(c).ok()),
        ctermbg: i.ctermbg.and_then(|c| u8::try_from(c).ok()),
        bold: i.bold.unwrap_or(false),
        italic: i.italic.unwrap_or(false),
        underline: i.underline.unwrap_or(false),
        undercurl: i.undercurl.unwrap_or(false),
        strikethrough: i.strikethrough.unwrap_or(false),
        reverse: i.reverse.unwrap_or(false),
        nocombine: i.nocombine.unwrap_or(false),
        blend: i.blend.map(|b| b.min(100) as u8),
        link: i.link,
        default: i.default.unwrap_or(false),
        update: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_hex() {
        assert_eq!(hex(0x178c94), "#178c94");
        assert_eq!(hex(0), "#000000");
        assert_eq!(hex(0xffff_ffff), "#ffffff");
    }
}
