//! Reading an action: its `WorkspaceEdit`, in the order it is done, and its
//! command.

use mlua::{Table, Value};

/// One thing an edit does. Files by URI.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// `TextEdit`s in a file.
    Text {
        uri: String,
        edits: Table,
    },
    Create(String),
    Rename {
        from: String,
        to: String,
    },
    Delete(String),
}

/// What `edit` does. `documentChanges` counts when there is one, as when
/// Neovim applies it; `changes` has no order, so its files are sorted.
pub fn read(edit: &Table) -> Vec<Change> {
    if let Ok(Value::Table(changes)) = edit.get::<Value>("documentChanges") {
        return changes.sequence_values::<Table>().flatten().filter_map(|c| document_change(&c)).collect();
    }
    let Ok(Value::Table(changes)) = edit.get::<Value>("changes") else { return Vec::new() };
    let mut files: Vec<(String, Table)> = changes.pairs().flatten().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.into_iter().map(|(uri, edits)| Change::Text { uri, edits }).collect()
}

fn document_change(change: &Table) -> Option<Change> {
    match change.get::<Option<String>>("kind").ok()?.as_deref() {
        None => Some(Change::Text {
            uri: change.get::<Table>("textDocument").ok()?.get("uri").ok()?,
            edits: change.get("edits").ok()?,
        }),
        Some("create") => Some(Change::Create(change.get("uri").ok()?)),
        Some("delete") => Some(Change::Delete(change.get("uri").ok()?)),
        Some("rename") => Some(Change::Rename { from: change.get("oldUri").ok()?, to: change.get("newUri").ok()? }),
        Some(_) => None,
    }
}

/// The command an action runs, as a person would name it: its title, or its
/// name.
pub fn command(action: &Table) -> Option<String> {
    match action.get::<Value>("command").ok()? {
        Value::String(s) => Some(s.to_string_lossy()),
        Value::Table(t) => {
            t.get::<String>("command").ok().filter(|c| !c.is_empty()).or_else(|| t.get::<String>("title").ok())
        },
        _ => None,
    }
}

/// Lines as a file has them. A single empty one is a file without any.
pub fn text(lines: &[String]) -> String {
    match lines {
        [only] if only.is_empty() => String::new(),
        lines => lines.iter().flat_map(|l| [l.as_str(), "\n"]).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_lua(code: &str) -> Vec<String> {
        let lua = mlua::Lua::new();
        read(&lua.load(code).eval().unwrap())
            .into_iter()
            .map(|c| match c {
                Change::Text { uri, edits } => format!("text {uri} {}", edits.raw_len()),
                Change::Create(uri) => format!("create {uri}"),
                Change::Delete(uri) => format!("delete {uri}"),
                Change::Rename { from, to } => format!("rename {from} {to}"),
            })
            .collect()
    }

    #[test]
    fn plain_changes_are_sorted_by_file() {
        assert_eq!(read_lua("{ changes = { b = { {} }, a = { {}, {} } } }"), ["text a 2", "text b 1"]);
        assert_eq!(read_lua("{}"), Vec::<String>::new());
    }

    #[test]
    fn document_changes_keep_their_order_and_come_first() {
        let code = "{ changes = { x = { {} } }, documentChanges = {
            { kind = 'create', uri = 'new' },
            { textDocument = { uri = 'new', version = 1 }, edits = { {} } },
            { kind = 'rename', oldUri = 'a', newUri = 'b' },
            { kind = 'unheard of' },
            { kind = 'delete', uri = 'c' },
        } }";
        assert_eq!(read_lua(code), ["create new", "text new 1", "rename a b", "delete c"]);
    }

    #[test]
    fn an_empty_buffer_is_an_empty_file() {
        assert_eq!(text(&[String::new()]), "");
        assert_eq!(text(&["a".into(), String::new()]), "a\n\n");
    }

    #[test]
    fn the_command_is_named() {
        let lua = mlua::Lua::new();
        let named = |code: &str| command(&lua.load(code).eval().unwrap());
        assert_eq!(named("{ command = 'fix.all' }").as_deref(), Some("fix.all"));
        assert_eq!(named("{ command = { title = 'Fix', command = 'fix' } }").as_deref(), Some("fix"));
        assert_eq!(named("{ command = { title = 'Fix', command = '' } }").as_deref(), Some("Fix"));
        assert_eq!(named("{}"), None);
    }
}
