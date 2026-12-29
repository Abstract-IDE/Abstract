//! What differs between two texts, by Neovim's own diff library (the one git
//! uses).

use std::ops::Range;

use crate::error::Result;
use crate::lua;

/// Lines of the old text that others took the place of in the new one, as
/// 0-based, end-exclusive ranges. An empty range is where the lines of the
/// other were taken out, or put in: before the line it starts at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// The hunks that make `new` out of `old`, first to last. No two touch. A
/// last line without a newline differs from the same one with it.
///
/// The same hunks as `git diff`'s by default. `histogram` can take a hundred
/// times as long when there are many.
pub fn hunks(old: &[u8], new: &[u8]) -> Result<Vec<Hunk>> {
    if old == new {
        return Ok(Vec::new());
    }
    let l = lua::lua();
    let opts = l.create_table()?;
    opts.set("result_type", "indices")?;
    opts.set("indent_heuristic", true)?;
    let found: Vec<[usize; 4]> =
        lua::vim_fn("text.diff")?.call((l.create_string(old)?, l.create_string(new)?, opts))?;
    // 1-based; without lines, the line before.
    let range = |start: usize, count: usize| {
        let first = if count == 0 { start } else { start - 1 };
        first..first + count
    };
    Ok(found.into_iter().map(|[a, an, b, bn]| Hunk { old: range(a, an), new: range(b, bn) }).collect())
}
