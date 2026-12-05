//! The scope the cursor is in, by treesitter: the syntax node at the
//! cursor's line, grown to whole lines. Treesitter is Lua-only, so this goes
//! through mlua (neovim-rs' Lua); it runs after the cursor settles, never
//! while redrawing.

use mlua::{AnyUserData, Function, ObjectLike, Table, Value};
use wl_nvim::Buffer;

use super::scope::{Nested, Scope, settle};
use super::source::{BufSource, Source, first_nonblank};

/// Fields that still count as blocks (a node in another field of its
/// parent is part of something bigger: a condition, a name...).
const FIELD_BLOCKS: [&str; 1] = ["local_declaration"];

/// The scope around the cursor (`lnum` 1-based, `col` 0-based byte) by
/// treesitter; `None` when the buffer has no parser or no node there.
pub fn find(buf: Buffer, src: &BufSource, lnum: usize, col: usize) -> Option<Scope> {
    find_node(buf, src, lnum, col).ok().flatten().map(settle)
}

fn find_node(buf: Buffer, src: &BufSource, lnum: usize, col: usize) -> mlua::Result<Option<TsScope<'_>>> {
    let l = wl_nvim::lua::lua();
    let ts: Table = l.globals().get::<Table>("vim")?.get("treesitter")?;
    let ft: String = buf.option("filetype").unwrap_or_default();
    if ft.is_empty() {
        return Ok(None);
    }
    let lang: Option<String> = ts.get::<Table>("language")?.get::<Function>("get_lang")?.call(ft.as_str())?;
    let lang = lang.unwrap_or(ft);

    let opts = l.create_table()?;
    opts.set("error", false)?;
    let parser: Value = ts.get::<Function>("get_parser")?.call((buf.id(), lang.as_str(), opts))?;
    // A LanguageTree is a table (none: no parser for the language).
    let Value::Table(parser) = parser else { return Ok(None) };

    let mut line = src.next_nonblank(lnum);
    if line == 0 {
        line = src.prev_nonblank(lnum);
    }
    if line == 0 {
        return Ok(None);
    }
    // Up to date with the text, injected languages on that line included
    // (incremental: cheap after the first time).
    parser.call_method::<Value>("parse", [line as i64 - 1, line as i64])?;
    let first = src.line(line).map_or(0, |t| first_nonblank(&t));

    let get = l.create_table()?;
    get.set("pos", [line as i64 - 1, first as i64])?;
    get.set("bufnr", buf.id())?;
    get.set("lang", lang)?;
    get.set("ignore_injections", false)?;
    let node: Option<AnyUserData> = ts.get::<Function>("get_node")?.call(get)?;
    let Some(mut node) = node else { return Ok(None) };
    let root: AnyUserData = node.call_method::<AnyUserData>("tree", ())?.call_method("root", ())?;
    let root_id = id(&root)?;

    // The cursor left of the line's text: the biggest node starting right of
    // the cursor (the scope of the column the cursor is in).
    let cursor = src.virtcol(lnum, col);
    let mut n = Some(node.clone());
    while let Some(cur) = n {
        if id(&cur)? == root_id {
            break;
        }
        let (row, col, _, _): (usize, usize, usize, usize) = cur.call_method("range", ())?;
        if src.virtcol(row + 1, col) <= cursor {
            break;
        }
        n = cur.call_method("parent", ())?;
        node = cur;
    }
    Ok(Some(TsScope::new(src, node, root_id)?))
}

/// A syntax node as a scope of whole lines.
struct TsScope<'s> {
    src: &'s BufSource,
    node: AnyUserData,
    root_id: NodeId,
    scope: Scope,
}

impl<'s> TsScope<'s> {
    /// The node, grown to the biggest one spanning the same lines that is
    /// not a field of its parent.
    fn new(src: &'s BufSource, node: AnyUserData, root_id: NodeId) -> mlua::Result<Self> {
        let (top, bottom) = rows(&node)?;
        let mut best = node.clone();
        let mut n = Some(node);
        while let Some(cur) = n {
            if rows(&cur)? != (top, bottom) || is_field(&cur, &root_id)? {
                break;
            }
            n = cur.call_method("parent", ())?;
            best = cur;
        }
        let (from, to) = (top + 1, bottom + 1);
        let indent = match (src.indent(from), src.indent(to)) {
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b).unwrap_or(0),
        };
        Ok(Self { src, node: best, root_id, scope: Scope { from, to, indent } })
    }

    fn is_field(&self) -> bool {
        is_field(&self.node, &self.root_id).unwrap_or(false)
    }
}

impl Nested for TsScope<'_> {
    fn scope(&self) -> Scope {
        self.scope
    }

    fn parent(&self) -> Option<Self> {
        let parent: AnyUserData = self.node.call_method::<Option<AnyUserData>>("parent", ()).ok()??;
        if id(&parent).ok()? == self.root_id {
            return None;
        }
        Self::new(self.src, parent, self.root_id.clone()).ok()
    }

    /// The node's own lines already open and close it: only a field is
    /// grown, to the nearest ancestor that isn't one.
    fn with_edge(&self) -> Self {
        let mut cur = Self { src: self.src, node: self.node.clone(), root_id: self.root_id.clone(), scope: self.scope };
        while cur.is_field() {
            match cur.parent() {
                Some(p) => cur = p,
                None => break,
            }
        }
        cur
    }
}

/// A node's identity (`TSNode:id()`: bytes, not text).
type NodeId = Vec<u8>;

fn id(node: &AnyUserData) -> mlua::Result<NodeId> {
    Ok(node.call_method::<mlua::String>("id", ())?.as_bytes().to_vec())
}

/// A node's first and last rows (0-based). A node ending at the start of a
/// line (its last newline included) ends on the line before.
fn rows(node: &AnyUserData) -> mlua::Result<(usize, usize)> {
    let (top, _, bottom, end_col): (usize, usize, usize, usize) = node.call_method("range", ())?;
    Ok((top, if end_col == 0 && bottom > top { bottom - 1 } else { bottom }))
}

/// Whether `node` is in a field of its parent (other than the fields that
/// are blocks); the root's children are not.
fn is_field(node: &AnyUserData, root_id: &[u8]) -> mlua::Result<bool> {
    let Some(parent) = node.call_method::<Option<AnyUserData>>("parent", ())? else { return Ok(false) };
    if id(&parent)? == root_id {
        return Ok(false);
    }
    let own = id(node)?;
    let next: Function = parent.call_method("iter_children", ())?;
    loop {
        let (child, field): (Option<AnyUserData>, Option<String>) = next.call(())?;
        let Some(child) = child else { return Ok(false) };
        if id(&child)? == own {
            return Ok(field.is_some_and(|f| !FIELD_BLOCKS.contains(&f.as_str())));
        }
    }
}
