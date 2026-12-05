//! Completion in query buffers: what each connection's driver offers
//! (tables, columns, commands, keys, topics…), fetched once per connection
//! and served to `omnifunc` and to blink.cmp (`require("conduit.blink")`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use crate::core::{Completion, CompletionKind};
use wl_nvim::Buffer;

use crate::connections;
use crate::{pool, runtime};

enum Entry {
    Loading,
    Ready(Rc<Vec<Completion>>),
}

thread_local! {
    /// Resolved URL → its completions.
    static CACHE: ManuallyDrop<RefCell<HashMap<String, Entry>>> = ManuallyDrop::new(RefCell::new(HashMap::new()));
}

/// Fetch `buf`'s connection's completions, unless they are (being) fetched.
pub fn prefetch(buf: Buffer) {
    let Some(conn) = connections::of_buffer(buf) else { return };
    let url = conn.resolved_url();
    if CACHE.with(|c| c.borrow().contains_key(&url)) {
        return;
    }
    CACHE.with(|c| c.borrow_mut().insert(url.clone(), Entry::Loading));
    let key = url.clone();
    runtime::task(
        async move {
            match pool::get(&url).await {
                Ok(d) => d.completions().await.unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        },
        move |items| {
            CACHE.with(|c| c.borrow_mut().insert(key, Entry::Ready(Rc::new(items))));
        },
    );
}

/// Forget every connection's completions (fetched again on next use).
pub fn clear() {
    CACHE.with(|c| c.borrow_mut().clear());
}

/// `buf`'s connection's completions, when fetched (fetching them if not).
pub fn items(buf: Buffer) -> Option<Rc<Vec<Completion>>> {
    let url = connections::of_buffer(buf)?.url_now();
    let found = CACHE.with(|c| match c.borrow().get(&url) {
        Some(Entry::Ready(items)) => Some(Some(items.clone())),
        Some(Entry::Loading) => Some(None),
        None => None,
    });
    match found {
        Some(items) => items,
        None => {
            prefetch(buf);
            None
        },
    }
}

/// The LSP completion kind blink.cmp shows for `kind`.
pub fn lsp_kind(kind: CompletionKind) -> &'static str {
    match kind {
        CompletionKind::Keyword => "Keyword",
        CompletionKind::Command | CompletionKind::Function => "Function",
        CompletionKind::Database | CompletionKind::Schema => "Module",
        CompletionKind::Table | CompletionKind::Collection => "Class",
        CompletionKind::View => "Interface",
        CompletionKind::Column => "Field",
        CompletionKind::Key => "Variable",
        CompletionKind::Topic | CompletionKind::Queue => "Event",
    }
}

/// The one-letter kind `omnifunc` items show.
fn omni_kind(kind: CompletionKind) -> &'static str {
    match kind {
        CompletionKind::Keyword | CompletionKind::Command => "k",
        CompletionKind::Function => "f",
        CompletionKind::Column | CompletionKind::Key => "m",
        CompletionKind::Database | CompletionKind::Schema => "d",
        _ => "t",
    }
}

/// `omnifunc`: with `findstart`, where the word before the cursor starts
/// (0-based byte); else the items starting with `base` (any case).
pub fn omnifunc(lua: &mlua::Lua, findstart: i64, base: String) -> mlua::Result<mlua::Value> {
    if findstart == 1 {
        let line = wl_nvim::vimscript::call::<String>("getline", (".",)).unwrap_or_default();
        let col = wl_nvim::Window::current().cursor().map(|(_, c)| c).unwrap_or(0).min(line.len());
        let start = line[..col]
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '$' | '-' | ':'))
            .last()
            .map_or(col, |(i, _)| i);
        return Ok(mlua::Value::Integer(start as i64));
    }
    let out = lua.create_table()?;
    let Some(items) = items(Buffer::current()) else { return Ok(mlua::Value::Table(out)) };
    let base = base.to_lowercase();
    for item in items.iter().filter(|i| i.label.to_lowercase().starts_with(&base)) {
        let t = lua.create_table()?;
        t.set("word", item.label.as_str())?;
        t.set("kind", omni_kind(item.kind))?;
        if let Some(d) = &item.detail {
            t.set("menu", d.as_str())?;
        }
        t.set("icase", 1)?;
        out.push(t)?;
    }
    Ok(mlua::Value::Table(out))
}

/// blink.cmp's source, as `require("conduit.blink")`: enabled in buffers
/// with a connection.
pub const BLINK_SOURCE: &str = r#"
local M = {}
function M.new(opts)
  return setmetatable({ opts = opts or {} }, { __index = M })
end
function M:enabled()
  return require("conduit").has_connection(vim.api.nvim_get_current_buf())
end
function M:get_trigger_characters()
  return { "." }
end
function M:get_completions(ctx, callback)
  local items = require("conduit").completions(ctx.bufnr) or {}
  local kinds = require("blink.cmp.types").CompletionItemKind
  local out = {}
  for _, it in ipairs(items) do
    out[#out + 1] = {
      label = it.label,
      kind = kinds[it.kind] or kinds.Text,
      detail = it.detail,
      insertText = it.label,
    }
  end
  callback({ items = out, is_incomplete_forward = false, is_incomplete_backward = false })
end
return M
"#;
