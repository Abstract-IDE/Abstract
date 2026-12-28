//! What a server's `WorkspaceEdit` changes, and where each change is once it
//! has been applied.

use mlua::{Table, Value};

/// How a server counts characters in a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
    Utf32,
}

impl Encoding {
    pub fn parse(name: &str) -> Self {
        match name {
            "utf-8" => Encoding::Utf8,
            "utf-32" => Encoding::Utf32,
            // The protocol's default.
            _ => Encoding::Utf16,
        }
    }

    fn width(self, c: char) -> usize {
        match self {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
            Encoding::Utf32 => 1,
        }
    }

    pub fn len(self, text: &str) -> usize {
        text.chars().map(|c| self.width(c)).sum()
    }

    /// The byte column of character `at` of `line` (its end when past it).
    pub fn byte(self, line: &str, at: usize) -> usize {
        let mut seen = 0;
        for (i, c) in line.char_indices() {
            if seen >= at {
                return i;
            }
            seen += self.width(c);
        }
        line.len()
    }
}

/// A place in a file: line and character, 0-based, as the server counts.
pub type Pos = (usize, usize);

/// A range's start and end (`{ start, ["end"] }`).
pub fn range(t: &Table) -> Option<(Pos, Pos)> {
    let pos = |key: &str| {
        let p: Table = t.get(key).ok()?;
        Some((p.get("line").ok()?, p.get("character").ok()?))
    };
    Some((pos("start")?, pos("end")?))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

impl Edit {
    fn read(t: &Table) -> Option<Self> {
        let (start, end) = range(&t.get::<Table>("range").ok()?)?;
        Some(Self { start, end, text: t.get("newText").ok()? })
    }
}

/// The edits to each file, under the name it has afterwards.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub files: Vec<(String, Vec<Edit>)>,
    /// Files (or directories) renamed.
    pub renamed: usize,
}

impl Changes {
    /// Read a `WorkspaceEdit`; `path` turns a URI into a file name.
    pub fn read(edit: &Table, path: impl Fn(&str) -> Option<String>) -> Self {
        let mut out = Self::default();
        // As Neovim applies it: `documentChanges`, when there, wins.
        if let Ok(Value::Table(changes)) = edit.get::<Value>("documentChanges") {
            for change in changes.sequence_values::<Table>().flatten() {
                out.document_change(&change, &path);
            }
        } else if let Ok(Value::Table(changes)) = edit.get::<Value>("changes") {
            for (uri, edits) in changes.pairs::<String, Table>().flatten() {
                out.add(path(&uri), &edits);
            }
        }
        out.files.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn document_change(&mut self, change: &Table, path: &impl Fn(&str) -> Option<String>) {
        let file = |key: &str| change.get::<String>(key).ok().and_then(|uri| path(&uri));
        match change.get::<Option<String>>("kind").ok().flatten().as_deref() {
            Some("rename") => {
                self.renamed += 1;
                if let (Some(old), Some(new)) = (file("oldUri"), file("newUri")) {
                    self.moved(&old, &new);
                }
            },
            Some(_) => {},
            None => {
                let doc = change.get::<Table>("textDocument").and_then(|d| d.get::<String>("uri"));
                if let (Ok(uri), Ok(edits)) = (doc, change.get::<Table>("edits")) {
                    self.add(path(&uri), &edits);
                }
            },
        }
    }

    fn add(&mut self, file: Option<String>, edits: &Table) {
        let Some(file) = file else { return };
        let edits: Vec<Edit> = edits.sequence_values::<Table>().flatten().filter_map(|e| Edit::read(&e)).collect();
        if edits.is_empty() {
            return;
        }
        match self.files.iter_mut().find(|(f, _)| *f == file) {
            Some((_, all)) => all.extend(edits),
            None => self.files.push((file, edits)),
        }
    }

    /// `old`, a file or a directory, is now `new`.
    fn moved(&mut self, old: &str, new: &str) {
        for (file, _) in &mut self.files {
            let Some(rest) = file.strip_prefix(old) else { continue };
            if rest.is_empty() || rest.starts_with('/') {
                *file = format!("{new}{rest}");
            }
        }
    }

    /// Places changed.
    pub fn count(&self) -> usize {
        self.files.iter().map(|(_, edits)| edits.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.renamed == 0
    }
}

/// Where each edit's new text is (start and end) once all of a file's are
/// applied, in the order they come in the file: an edit moves the ones after
/// it on its line, and the lines below when it adds or removes some.
pub fn places_after(edits: &[Edit], encoding: Encoding) -> Vec<(Pos, Pos)> {
    let mut edits: Vec<&Edit> = edits.iter().collect();
    edits.sort_by_key(|e| e.start);
    // The end of the last edit: before, and after.
    let mut last: (Pos, Pos) = ((0, 0), (0, 0));
    edits
        .into_iter()
        .map(|e| {
            let ((old_line, old_char), (new_line, new_char)) = last;
            let line = (e.start.0 + new_line).saturating_sub(old_line);
            let start = if e.start.0 == old_line {
                (line, (e.start.1 + new_char).saturating_sub(old_char))
            } else {
                (line, e.start.1)
            };
            let end = match e.text.rsplit_once('\n') {
                None => (start.0, start.1 + encoding.len(&e.text)),
                Some((_, tail)) => (start.0 + e.text.matches('\n').count(), encoding.len(tail)),
            };
            last = (e.end, end);
            (start, end)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(line: usize, from: usize, to: usize, text: &str) -> Edit {
        Edit { start: (line, from), end: (line, to), text: text.into() }
    }

    fn read(src: &str) -> Changes {
        let lua = mlua::Lua::new();
        let t: Table = lua.load(src).eval().unwrap();
        Changes::read(&t, |uri| uri.strip_prefix("file://").map(String::from))
    }

    const EDIT: &str = r#"{ range = { start = { line = 1, character = 2 }, ["end"] = { line = 1, character = 5 } }, newText = "new" }"#;

    #[test]
    fn edits_on_a_line_move_the_ones_after_them() {
        // `v.push(v.len())` with `v` now `list`; given out of order.
        let edits = [edit(3, 11, 12, "list"), edit(3, 4, 5, "list"), edit(7, 0, 1, "list")];
        let at = places_after(&edits, Encoding::Utf16);
        assert_eq!(at, [((3, 4), (3, 8)), ((3, 14), (3, 18)), ((7, 0), (7, 4))]);
        // Shorter names move them back.
        let edits = [edit(0, 4, 8, "v"), edit(0, 14, 18, "v")];
        assert_eq!(places_after(&edits, Encoding::Utf16), [((0, 4), (0, 5)), ((0, 11), (0, 12))]);
    }

    #[test]
    fn edits_that_change_the_number_of_lines_move_the_lines_below() {
        let edits = [
            Edit { start: (1, 0), end: (3, 2), text: "x".into() },
            edit(3, 5, 6, "y"),
            edit(5, 1, 2, "a\nbc"),
            edit(5, 4, 5, "z"),
        ];
        let at = places_after(&edits, Encoding::Utf8);
        assert_eq!(at, [((1, 0), (1, 1)), ((1, 4), (1, 5)), ((3, 1), (4, 2)), ((4, 4), (4, 5))]);
    }

    #[test]
    fn characters_are_counted_as_the_server_does() {
        let line = "é😀x";
        assert_eq!(Encoding::Utf8.byte(line, 6), 6);
        assert_eq!(Encoding::Utf16.byte(line, 3), 6);
        assert_eq!(Encoding::Utf32.byte(line, 2), 6);
        assert_eq!(Encoding::Utf16.byte(line, 99), line.len());
        assert_eq!(Encoding::parse("utf-8").len(line), 7);
        assert_eq!(Encoding::parse("").len(line), 4);
    }

    #[test]
    fn reads_changes_by_file() {
        let c = read(&format!(
            r#"return {{ changes = {{ ["file:///b"] = {{ {EDIT}, {EDIT} }}, ["file:///a"] = {{ {EDIT} }} }} }}"#
        ));
        assert_eq!(c.files.iter().map(|(f, e)| (f.as_str(), e.len())).collect::<Vec<_>>(), [("/a", 1), ("/b", 2)]);
        assert_eq!(c.files[0].1[0], edit(1, 2, 5, "new"));
        assert_eq!((c.count(), c.renamed), (3, 0));
        assert!(read("return {}").is_empty());
    }

    #[test]
    fn files_go_by_the_name_they_end_up_with() {
        let doc = |uri: &str| format!(r#"{{ textDocument = {{ uri = "{uri}" }}, edits = {{ {EDIT} }} }}"#);
        let c = read(&format!(
            r#"return {{ documentChanges = {{ {}, {}, {}, {{ kind = "rename", oldUri = "file:///s/m", newUri = "file:///s/n" }} }} }}"#,
            doc("file:///s/m/a.rs"),
            doc("file:///s/mod.rs"),
            doc("file:///s/m"),
        ));
        let files: Vec<_> = c.files.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(files, ["/s/mod.rs", "/s/n", "/s/n/a.rs"]);
        assert_eq!(c.renamed, 1);
    }
}
