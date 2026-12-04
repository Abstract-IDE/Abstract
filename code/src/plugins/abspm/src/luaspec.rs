//! Plugin specs written in Lua (lazy.nvim's format), read without running
//! Lua.
//!
//! A spec file declares its plugin in its first table — `return { … }` or
//! `local spec = { … }` — and configures it in the same table or after it
//! (`spec.opts = …`, `spec.config = function … end`):
//!
//! ```lua
//! local spec = {
//!     "saghen/blink.cmp",
//!     version = "1.*",
//!     lazy = { event = { "InsertEnter", "CmdlineEnter" } },
//!     dependencies = { "xzbdmw/colorful-menu.nvim", { "L3MON4D3/LuaSnip", build = "make", opts = {} } },
//! }
//! spec.opts = { … }
//! return spec
//! ```
//!
//! At startup this module reads that table straight from the source: the
//! declaration fields must be written out (strings, numbers, booleans,
//! tables of them). Everything else in the file — `opts`, `config`, `init`
//! — is code, skipped here and run only when the plugin loads. Two fields
//! may be code and are evaluated on their own at startup: `lazy.keys`
//! (mappings with Lua right-hand sides) and `cond` (a condition).
//!
//! Declaration fields: `[1]` (`"owner/repo"`, a host prefix, or a URL),
//! `url`, `dir`, `name`, `branch`, `tag`, `commit`, `version`, `priority`,
//! `enabled`, `cond`, `build` (`":Cmd"` or a shell command), `main`, `lazy`
//! (`true`, or `{ enable?, event(s), cmd(s), ft, keys, file(s), lsp,
//! root(s) }`), and `dependencies` (names, `"owner/repo"`, or nested specs,
//! configured or not: a nested spec's `opts`/`config` are found again in the
//! file's table when it loads).

use crate::spec::{self, Build, Chunk, Lua, Spec};

/// A problem in a spec file, at a line of the (templated) source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecError {
    pub line: usize,
    pub message: String,
}

type Result<T> = std::result::Result<T, SpecError>;

fn err<T>(line: usize, message: impl Into<String>) -> Result<T> {
    Err(SpecError { line, message: message.into() })
}

// ---------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Str(String),
    Num(f64),
    Sym(&'static str),
    Eof,
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    start: usize,
    end: usize,
    line: usize,
}

const SYMS: &[&str] = &[
    "...", "==", "~=", "<=", ">=", "..", "::", "//", "<<", ">>", "{", "}", "(", ")", "[", "]", ",", ";", "=", ".", ":",
    "+", "-", "*", "/", "%", "^", "#", "<", ">", "&", "|", "~",
];

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    line: usize,
}

impl<'a> Lexer<'a> {
    fn bytes(&self) -> &'a [u8] {
        self.src.as_bytes()
    }

    fn peek_byte(&self, off: usize) -> Option<u8> {
        self.bytes().get(self.pos + off).copied()
    }

    /// `[[`, `[==[`: the level, if a long bracket opens at `pos`.
    fn long_open(&self, pos: usize) -> Option<usize> {
        let b = self.bytes();
        if b.get(pos) != Some(&b'[') {
            return None;
        }
        let mut i = pos + 1;
        while b.get(i) == Some(&b'=') {
            i += 1;
        }
        (b.get(i) == Some(&b'[')).then_some(i - pos - 1)
    }

    /// Skip a long bracket opened at `pos` with `level`; its contents.
    fn long_body(&mut self, level: usize) -> Result<String> {
        let start_line = self.line;
        self.pos += level + 2;
        let close = format!("]{}]", "=".repeat(level));
        match self.src[self.pos..].find(&close) {
            Some(i) => {
                let body = &self.src[self.pos..self.pos + i];
                self.line += body.matches('\n').count();
                self.pos += i + close.len();
                // A newline right after the opening bracket is not part of it.
                Ok(body.strip_prefix('\n').unwrap_or(body).to_string())
            },
            None => err(start_line, "unfinished long string or comment"),
        }
    }

    fn skip_space_and_comments(&mut self) -> Result<()> {
        loop {
            match self.peek_byte(0) {
                Some(b'\n') => {
                    self.line += 1;
                    self.pos += 1;
                },
                Some(c) if c.is_ascii_whitespace() => self.pos += 1,
                Some(b'-') if self.peek_byte(1) == Some(b'-') => {
                    self.pos += 2;
                    if let Some(level) = self.long_open(self.pos) {
                        self.long_body(level)?;
                    } else {
                        while let Some(c) = self.peek_byte(0) {
                            if c == b'\n' {
                                break;
                            }
                            self.pos += 1;
                        }
                    }
                },
                _ => return Ok(()),
            }
        }
    }

    fn next(&mut self) -> Result<Token> {
        self.skip_space_and_comments()?;
        let (start, line) = (self.pos, self.line);
        let tok = match self.peek_byte(0) {
            None => Tok::Eof,
            Some(c) if c == b'_' || c.is_ascii_alphabetic() || c >= 0x80 => {
                while self.peek_byte(0).is_some_and(|c| c == b'_' || c.is_ascii_alphanumeric() || c >= 0x80) {
                    self.pos += 1;
                }
                Tok::Name(self.src[start..self.pos].to_string())
            },
            Some(c) if c.is_ascii_digit() || (c == b'.' && self.peek_byte(1).is_some_and(|d| d.is_ascii_digit())) => {
                let hex = c == b'0' && matches!(self.peek_byte(1), Some(b'x' | b'X'));
                if hex {
                    self.pos += 2;
                }
                // Exponents: `e` for decimals, `p` for hex (`0xe-1` is 0xe minus 1).
                let exp = if hex { [b'p', b'P'] } else { [b'e', b'E'] };
                while let Some(c) = self.peek_byte(0) {
                    let digit = if hex { c.is_ascii_hexdigit() } else { c.is_ascii_digit() };
                    if digit || c == b'.' {
                        self.pos += 1;
                    } else if exp.contains(&c) {
                        self.pos += 1;
                        if matches!(self.peek_byte(0), Some(b'+' | b'-')) {
                            self.pos += 1;
                        }
                    } else {
                        break;
                    }
                }
                // LuaJIT's suffixes: 1LL, 2ULL, 3i.
                while self.peek_byte(0).is_some_and(|c| matches!(c, b'L' | b'U' | b'l' | b'u' | b'i')) {
                    self.pos += 1;
                }
                let text = self.src[start..self.pos].trim_end_matches(['L', 'U', 'l', 'u', 'i']);
                let num = if hex {
                    i64::from_str_radix(&text[2..], 16).ok().map(|n| n as f64)
                } else {
                    text.parse::<f64>().ok()
                };
                match num {
                    Some(n) => Tok::Num(n),
                    None => return err(line, format!("malformed number `{}`", &self.src[start..self.pos])),
                }
            },
            Some(q @ (b'"' | b'\'')) => Tok::Str(self.short_string(q)?),
            Some(b'[') if self.long_open(self.pos).is_some() => {
                let level = self.long_open(self.pos).unwrap_or(0);
                Tok::Str(self.long_body(level)?)
            },
            Some(_) => {
                let rest = &self.src[self.pos..];
                match SYMS.iter().find(|s| rest.starts_with(**s)) {
                    Some(s) => {
                        self.pos += s.len();
                        Tok::Sym(s)
                    },
                    None => return err(line, format!("unexpected character `{}`", rest.chars().next().unwrap_or(' '))),
                }
            },
        };
        Ok(Token { tok, start, end: self.pos, line })
    }

    /// A quoted string. Escapes are Lua's: decimal and `\x` escapes are
    /// bytes (`"\195\169"` is `é`), `\u{…}` a code point, `\z` skips
    /// whitespace, a backslash before a line break continues the string.
    fn short_string(&mut self, quote: u8) -> Result<String> {
        let line = self.line;
        self.pos += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(c) = self.src[self.pos..].chars().next() else {
                return err(line, "unfinished string");
            };
            self.pos += c.len_utf8();
            match c {
                '\n' | '\r' => return err(line, "unfinished string"),
                c if c as u32 == quote as u32 => return Ok(String::from_utf8_lossy(&out).into_owned()),
                '\\' => {
                    let Some(e) = self.src[self.pos..].chars().next() else {
                        return err(line, "unfinished string");
                    };
                    self.pos += e.len_utf8();
                    match e {
                        'n' => out.push(b'\n'),
                        't' => out.push(b'\t'),
                        'r' => out.push(b'\r'),
                        'a' => out.push(0x07),
                        'b' => out.push(0x08),
                        'f' => out.push(0x0c),
                        'v' => out.push(0x0b),
                        '\n' | '\r' => {
                            // `\r\n` / `\n\r` count as one line break.
                            let other = if e == '\n' { b'\r' } else { b'\n' };
                            if self.peek_byte(0) == Some(other) {
                                self.pos += 1;
                            }
                            self.line += 1;
                            out.push(b'\n');
                        },
                        'z' => {
                            while self.peek_byte(0).is_some_and(|c| c.is_ascii_whitespace()) {
                                if self.peek_byte(0) == Some(b'\n') {
                                    self.line += 1;
                                }
                                self.pos += 1;
                            }
                        },
                        'x' => {
                            // Two hex digits; never steps into a multi-byte character.
                            let digits: String =
                                self.src[self.pos..].chars().take(2).take_while(|c| c.is_ascii_hexdigit()).collect();
                            self.pos += digits.len();
                            match u8::from_str_radix(&digits, 16) {
                                Ok(b) if digits.len() == 2 => out.push(b),
                                _ => return err(self.line, "`\\x` needs two hex digits"),
                            }
                        },
                        'u' => {
                            let rest = &self.src[self.pos..];
                            let code = rest
                                .strip_prefix('{')
                                .and_then(|r| r.split_once('}'))
                                .filter(|(hex, _)| !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()));
                            let Some((hex, _)) = code else {
                                return err(self.line, "`\\u` needs `{hex}`");
                            };
                            self.pos += hex.len() + 2;
                            let ch = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{FFFD}');
                            out.extend(ch.to_string().as_bytes());
                        },
                        d if d.is_ascii_digit() => {
                            let mut n = d.to_digit(10).unwrap_or(0);
                            for _ in 0..2 {
                                match self.peek_byte(0) {
                                    Some(c) if c.is_ascii_digit() => {
                                        n = n * 10 + (c - b'0') as u32;
                                        self.pos += 1;
                                    },
                                    _ => break,
                                }
                            }
                            match u8::try_from(n) {
                                Ok(b) => out.push(b),
                                Err(_) => return err(self.line, format!("`\\{n}`: a byte is at most 255")),
                            }
                        },
                        other => {
                            let mut buf = [0u8; 4];
                            out.extend(other.encode_utf8(&mut buf).as_bytes());
                        },
                    }
                },
                c => {
                    let mut buf = [0u8; 4];
                    out.extend(c.encode_utf8(&mut buf).as_bytes());
                },
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/// A value as written: a literal, a table of values, or code (kept as its
/// source span).
#[derive(Clone, Debug)]
enum Val {
    Str(String),
    Num(f64),
    Bool(bool),
    Nil,
    Table(Table),
    Code { start: usize, end: usize },
}

#[derive(Clone, Debug, Default)]
struct Table {
    /// Positional entries.
    items: Vec<(Val, usize)>,
    /// `key = value` entries: the line, and the value's source span.
    fields: Vec<(String, Val, usize, (usize, usize))>,
}

impl Table {
    fn get(&self, key: &str) -> Option<(&Val, usize)> {
        // Written twice: Lua keeps the last.
        self.fields.iter().rev().find(|(k, ..)| k == key).map(|(_, v, l, _)| (v, *l))
    }

    fn span(&self, key: &str) -> Option<(usize, usize)> {
        self.fields.iter().rev().find(|(k, ..)| k == key).map(|(.., span)| *span)
    }
}

struct Parser<'a> {
    lex: Lexer<'a>,
    tok: Token,
    /// Where the last consumed token ends.
    prev_end: usize,
}

const OPENERS: &[&str] = &["function", "if", "do", "repeat"];
const CLOSERS: &[&str] = &["end", "until"];

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Result<Self> {
        // A `#!` first line is skipped, as Lua does.
        let pos = if src.starts_with('#') { src.find('\n').unwrap_or(src.len()) } else { 0 };
        let mut lex = Lexer { src, pos, line: 1 };
        let tok = lex.next()?;
        Ok(Self { lex, tok, prev_end: 0 })
    }

    fn bump(&mut self) -> Result<Token> {
        let next = self.lex.next()?;
        self.prev_end = self.tok.end;
        Ok(std::mem::replace(&mut self.tok, next))
    }

    fn is_keyword(&self, k: &str) -> bool {
        matches!(&self.tok.tok, Tok::Name(n) if n == k)
    }

    fn is_sym(&self, s: &str) -> bool {
        matches!(self.tok.tok, Tok::Sym(t) if t == s)
    }

    /// Find the spec table: the first `return {` or `local name = {` outside
    /// any block, and stop on its `{`.
    fn seek_spec(&mut self) -> Result<()> {
        let mut depth = 0i32;
        loop {
            match &self.tok.tok {
                Tok::Eof => return err(self.tok.line, "no spec table (`return { … }` or `local spec = { … }`)"),
                Tok::Name(n) if depth == 0 && n == "return" => {
                    self.bump()?;
                    if self.is_sym("{") {
                        return Ok(());
                    }
                    continue;
                },
                Tok::Name(n) if depth == 0 && n == "local" => {
                    self.bump()?;
                    // `local function f() … end`: a block, counted by the opener arm.
                    if self.is_keyword("function") {
                        continue;
                    }
                    if matches!(self.tok.tok, Tok::Name(_)) {
                        self.bump()?;
                        if self.is_sym("=") {
                            self.bump()?;
                            if self.is_sym("{") {
                                return Ok(());
                            }
                        }
                    }
                    continue;
                },
                Tok::Name(n) if OPENERS.contains(&n.as_str()) => depth += 1,
                Tok::Name(n) if CLOSERS.contains(&n.as_str()) => depth -= 1,
                Tok::Sym("{" | "(" | "[") => depth += 1,
                Tok::Sym("}" | ")" | "]") => depth -= 1,
                _ => {},
            }
            self.bump()?;
        }
    }

    /// A table constructor, at its `{`.
    fn table(&mut self) -> Result<Table> {
        self.bump()?; // {
        let mut t = Table::default();
        loop {
            if self.is_sym("}") {
                self.bump()?;
                return Ok(t);
            }
            if self.tok.tok == Tok::Eof {
                return err(self.tok.line, "unfinished table");
            }
            let line = self.tok.line;
            // `name = value`?
            let key = match &self.tok.tok {
                Tok::Name(n) if !is_keyword(n) => {
                    let save = (self.lex.pos, self.lex.line, self.tok.clone());
                    let name = n.clone();
                    self.bump()?;
                    if self.is_sym("=") {
                        self.bump()?;
                        Some(name)
                    } else {
                        // An expression starting with a name: rewind.
                        (self.lex.pos, self.lex.line, self.tok) = save;
                        None
                    }
                },
                Tok::Sym("[") => {
                    // `["key"] = value`
                    self.bump()?;
                    let k = match self.bump()?.tok {
                        Tok::Str(s) => s,
                        _ => return err(line, "only string keys are understood in a spec (`[\"key\"] =`)"),
                    };
                    if !self.is_sym("]") {
                        return err(line, "expected `]`");
                    }
                    self.bump()?;
                    if !self.is_sym("=") {
                        return err(line, "expected `=`");
                    }
                    self.bump()?;
                    Some(k)
                },
                _ => None,
            };
            let start = self.tok.start;
            let value = self.value()?;
            match key {
                Some(k) => t.fields.push((k, value, line, (start, self.prev_end))),
                None => t.items.push((value, line)),
            }
            if self.is_sym(",") || self.is_sym(";") {
                self.bump()?;
            } else if !self.is_sym("}") {
                return err(self.tok.line, "expected `,` or `}`");
            }
        }
    }

    /// A value: a literal or table when it is just that, code otherwise.
    fn value(&mut self) -> Result<Val> {
        let start = self.tok.start;
        let save = (self.lex.pos, self.lex.line, self.tok.clone());
        let literal = match &self.tok.tok {
            Tok::Str(s) => Some(Val::Str(s.clone())),
            Tok::Num(n) => Some(Val::Num(*n)),
            Tok::Name(n) if n == "true" => Some(Val::Bool(true)),
            Tok::Name(n) if n == "false" => Some(Val::Bool(false)),
            Tok::Name(n) if n == "nil" => Some(Val::Nil),
            Tok::Sym("{") => None,
            Tok::Sym("-") => {
                self.bump()?;
                match self.tok.tok {
                    Tok::Num(n) => Some(Val::Num(-n)),
                    _ => {
                        (self.lex.pos, self.lex.line, self.tok) = save;
                        return self.code(start);
                    },
                }
            },
            _ => return self.code(start),
        };
        let val = match literal {
            Some(v) => {
                self.bump()?;
                v
            },
            // Computed keys (`[vim.log.levels.ERROR] = …`) and the like: not
            // something a declaration has, so the table is code.
            None => match self.table() {
                Ok(t) => Val::Table(t),
                Err(_) => {
                    (self.lex.pos, self.lex.line, self.tok) = save;
                    return self.code(start);
                },
            },
        };
        if self.at_value_end() {
            return Ok(val);
        }
        // More follows (`"a" .. b`, `{} or x`): the whole thing is code.
        (self.lex.pos, self.lex.line, self.tok) = save;
        self.code(start)
    }

    fn at_value_end(&self) -> bool {
        self.is_sym(",") || self.is_sym(";") || self.is_sym("}")
    }

    /// Skip an expression up to the `,`/`;`/`}` that ends it.
    fn code(&mut self, start: usize) -> Result<Val> {
        let mut depth = 0i32;
        let mut end = start;
        loop {
            match &self.tok.tok {
                Tok::Eof => return err(self.tok.line, "unfinished expression"),
                Tok::Sym("," | ";" | "}") if depth == 0 => return Ok(Val::Code { start, end }),
                Tok::Sym("{" | "(" | "[") => depth += 1,
                Tok::Sym("}" | ")" | "]") => depth -= 1,
                Tok::Name(n) if OPENERS.contains(&n.as_str()) => depth += 1,
                Tok::Name(n) if CLOSERS.contains(&n.as_str()) => depth -= 1,
                _ => {},
            }
            end = self.tok.end;
            self.bump()?;
        }
    }
}

fn is_keyword(n: &str) -> bool {
    matches!(
        n,
        "and"
            | "break"
            | "do"
            | "else"
            | "elseif"
            | "end"
            | "false"
            | "for"
            | "function"
            | "goto"
            | "if"
            | "in"
            | "local"
            | "nil"
            | "not"
            | "or"
            | "repeat"
            | "return"
            | "then"
            | "true"
            | "until"
            | "while"
    )
}

// ---------------------------------------------------------------------------
// Specs
// ---------------------------------------------------------------------------

/// The specs a spec file declares: its plugin (configured by the whole file,
/// `chunk`), and the nested specs among its `dependencies`. `code` is the
/// chunk's (templated) source.
pub fn parse(code: &str, chunk: Chunk) -> Result<Vec<Spec>> {
    let mut p = Parser::new(code)?;
    p.seek_spec()?;
    let line = p.tok.line;
    let table = p.table()?;
    let mut out = Vec::new();
    let main = convert(&table, code, line, None, &mut out, chunk)?;
    out.insert(0, main);
    Ok(out)
}

/// A field that is a string or a list of strings, written out.
fn list_of(t: &Table, key: &str) -> Result<Vec<String>> {
    match t.get(key) {
        None | Some((Val::Nil, _)) => Ok(Vec::new()),
        Some((Val::Str(s), _)) => Ok(vec![s.clone()]),
        Some((Val::Table(tt), l)) => tt
            .items
            .iter()
            .map(|(v, _)| match v {
                Val::Str(s) => Ok(s.clone()),
                _ => err(l, format!("`{key}` must list strings")),
            })
            .collect(),
        Some((_, l)) => err(l, format!("`{key}` must be a string or a list of strings, written out")),
    }
}

/// `key` or its plural alias (`event`/`events`), both if both are there.
fn list_either(t: &Table, one: &str, many: &str) -> Result<Vec<String>> {
    let mut v = list_of(t, one)?;
    v.extend(list_of(t, many)?);
    Ok(v)
}

/// What loads a lazy plugin, outside `lazy = { … }`: an error.
const TRIGGERS: &[&str] = &["event", "events", "cmd", "cmds", "ft", "keys", "file", "files", "lsp", "root", "roots"];

/// A spec table into a [`Spec`] (and its nested dependencies into `out`).
/// `path` is where a nested spec sits: `dependencies[i]` of
/// `dependencies[j]` … of the file's table (`None` for the file's own).
fn convert(
    t: &Table,
    code: &str,
    line: usize,
    path: Option<&[usize]>,
    out: &mut Vec<Spec>,
    chunk: Chunk,
) -> Result<Spec> {
    let file = chunk.name;
    let nested = path.is_some();
    let src = |start: usize, end: usize| code[start..end].to_string();
    let field_str = |key: &str| -> Result<Option<String>> {
        match t.get(key) {
            None | Some((Val::Nil, _)) => Ok(None),
            Some((Val::Str(s), _)) => Ok(Some(s.clone())),
            Some((_, l)) => err(l, format!("`{key}` must be a string")),
        }
    };
    let repo = match t.items.first() {
        Some((Val::Str(s), _)) => Some(s.clone()),
        Some((_, l)) => return err(*l, "the first entry must be the plugin's \"owner/repo\" or URL"),
        None => None,
    };
    let mut s = match (repo.or(field_str("url")?), field_str("dir")?) {
        (_, Some(dir)) => {
            let name = field_str("name")?.unwrap_or_else(|| spec::name_of(&dir));
            spec::local(&name, dir)
        },
        (Some(repo), None) => spec::plugin(&repo),
        (None, None) => return err(line, "a spec needs \"owner/repo\", `url` or `dir`"),
    };
    if let Some(name) = field_str("name")? {
        s.name = name;
    }
    if let Some(b) = field_str("branch")? {
        s = s.branch(&b);
    }
    if let Some(tag) = field_str("tag")? {
        s = s.tag(&tag);
    }
    if let Some(c) = field_str("commit")? {
        s = s.commit(&c);
    }
    match t.get("version") {
        None | Some((Val::Nil | Val::Bool(false), _)) => {},
        Some((Val::Str(v), _)) => s = s.version(v),
        Some((_, l)) => return err(l, "`version` must be a string (`\"1.*\"`, `\"^6\"`) or false"),
    }
    let flag = |key: &str| -> Result<Option<bool>> {
        match t.get(key) {
            None | Some((Val::Nil, _)) => Ok(None),
            Some((Val::Bool(b), _)) => Ok(Some(*b)),
            Some((_, l)) => err(l, format!("`{key}` must be true or false")),
        }
    };
    if let Some(e) = flag("enabled")? {
        s.enabled = e;
    }
    match t.get("priority") {
        None => {},
        Some((Val::Num(n), _)) => s.priority = *n as i32,
        Some((_, l)) => return err(l, "`priority` must be a number"),
    }
    match t.get("cond") {
        None | Some((Val::Nil | Val::Bool(true), _)) => {},
        Some((Val::Bool(false), _)) => s.enabled = false,
        Some((Val::Code { start, end }, _)) => {
            s.cond = Some(Lua::Text { name: file.to_string(), code: format!("return {}", src(*start, *end)) });
        },
        Some((_, l)) => return err(l, "`cond` must be a boolean or a function"),
    }
    for key in TRIGGERS {
        if let Some((_, l)) = t.get(key) {
            return err(l, format!("`{key}` goes inside `lazy = {{ {key} = … }}`"));
        }
    }
    match t.get("lazy") {
        None | Some((Val::Nil, _)) => {},
        Some((Val::Bool(b), _)) => s.lazy = Some(*b),
        Some((Val::Table(lt), l)) => {
            s.lazy = Some(match lt.get("enable") {
                None | Some((Val::Nil, _)) => true,
                Some((Val::Bool(b), _)) => *b,
                Some((_, el)) => return err(el, "`lazy.enable` must be true or false"),
            });
            for (k, _, kl, _) in &lt.fields {
                if !TRIGGERS.contains(&k.as_str()) && k != "enable" {
                    return err(*kl, format!("`lazy` has no `{k}`; it takes enable, {}", TRIGGERS.join(", ")));
                }
            }
            if !lt.items.is_empty() {
                return err(l, "`lazy` is `true`, `false`, or a table of triggers (`{ event = …, ft = … }`)");
            }
            s.events = list_either(lt, "event", "events")?;
            s.cmds = list_either(lt, "cmd", "cmds")?;
            s.fts = list_of(lt, "ft")?;
            s.files = list_either(lt, "file", "files")?;
            s.lsp = list_of(lt, "lsp")?;
            s.roots = list_either(lt, "root", "roots")?;
            match lt.get("keys") {
                None | Some((Val::Nil, _)) => {},
                Some((Val::Str(k), _)) => s.keys.push(("n".into(), k.clone())),
                // Plain key names: stubs; anything more (modes, right-hand
                // sides, descriptions, Lua functions): a key list, read at startup.
                Some((Val::Table(tt), _))
                    if tt.fields.is_empty() && tt.items.iter().all(|(v, _)| matches!(v, Val::Str(_))) =>
                {
                    for (v, _) in &tt.items {
                        if let Val::Str(k) = v {
                            s.keys.push(("n".into(), k.clone()));
                        }
                    }
                },
                Some((_, _)) => {
                    let (start, end) = lt.span("keys").unwrap_or((0, 0));
                    s.key_specs =
                        Some(Lua::Text { name: file.to_string(), code: format!("return {}", src(start, end)) });
                },
            }
        },
        Some((_, l)) => return err(l, "`lazy` is `true`, `false`, or a table of triggers (`{ event = …, ft = … }`)"),
    }
    match t.get("build") {
        None | Some((Val::Nil | Val::Bool(false), _)) => {},
        Some((Val::Str(b), _)) => s.build = Some(Build::parse(b)),
        Some((_, l)) => return err(l, "`build` must be a string (`\":TSUpdate\"`, `\"make\"`)"),
    }
    if let Some(m) = field_str("main")? {
        s = s.main(&m);
    }
    match t.get("dependencies") {
        None | Some((Val::Nil, _)) => {},
        Some((Val::Str(d), _)) => s.deps.push(d.clone()),
        Some((Val::Table(deps), l)) => {
            for (i, (v, dl)) in deps.items.iter().enumerate() {
                match v {
                    Val::Str(d) => s.deps.push(d.clone()),
                    Val::Table(nested_t) => {
                        let mut at = path.unwrap_or(&[]).to_vec();
                        at.push(i + 1);
                        let dep = convert(nested_t, code, *dl, Some(&at), out, chunk)?;
                        s.deps.push(dep.name.clone());
                        out.push(dep);
                    },
                    _ => return err(l, "`dependencies` must list names, \"owner/repo\" or specs"),
                }
            }
        },
        Some((_, l)) => return err(l, "`dependencies` must be a list, written out"),
    }
    // Configured by this file: the file's own spec always (its statements
    // may set `opts`/`config` after the table), a nested one when it has
    // something to run, found again at `path` when it loads.
    let configured = ["opts", "config", "init"].iter().any(|k| t.get(k).is_some());
    if !nested || configured {
        s.config = Some(chunk);
        s.config_path = path.unwrap_or(&[]).to_vec();
    }
    s.nested = nested;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{Source, Version};

    fn chunk() -> Chunk {
        Chunk { name: "test.lua", file: "t.rs", line: 1, code: String::new }
    }

    fn one(code: &str) -> Vec<Spec> {
        parse(code, chunk()).unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn local_spec_with_config_after() {
        let specs = one(r#"
--[[ banner ]]
local spec = {
    "saghen/blink.cmp",
    version = "1.*",
    lazy = { event = { "InsertEnter", "CmdlineEnter" } },
    priority = 1000,
    build = 'make',
}
spec.opts = { a = function() return { 1, 2 } end, b = "x" }
return spec
"#);
        let s = &specs[0];
        assert_eq!(s.name, "blink.cmp");
        assert_eq!(s.version, Version::Range("1.*".into()));
        assert_eq!(s.lazy, Some(true));
        assert_eq!(s.events, ["InsertEnter", "CmdlineEnter"]);
        assert_eq!(s.priority, 1000);
        assert_eq!(s.build, Some(Build::Shell("make".into())));
        assert!(s.config.is_some());
    }

    #[test]
    fn return_table_with_code_fields_skipped() {
        let specs = one(r#"
return {
    "folke/noice.nvim",
    lazy = { ft = "lua", cmds = { "Noice" } },
    config = function()
        local a, b = 1, 2
        if a then for i = 1, 2 do print(i, b) end end
        local t = { x = "}", [ [[y]] ] = 1 }
    end,
    opts = { nested = { deep = true }, s = [==[ ]] } ]==] },
}
"#);
        let s = &specs[0];
        assert_eq!(s.fts, ["lua"]);
        assert_eq!(s.cmds, ["Noice"]);
        assert_eq!(s.lazy, Some(true));
    }

    #[test]
    fn dependencies_names_and_nested_specs() {
        let specs = one(r#"
return {
    "L3MON4D3/LuaSnip",
    dependencies = {
        "rafamadriz/friendly-snippets",
        { "Neevash/awesome-flutter-snippets", lazy = { ft = "dart" } },
        { "nvim-telescope/telescope-fzf-native.nvim", build = "make", lazy = true },
    },
}
"#);
        assert_eq!(specs.len(), 3);
        assert_eq!(
            specs[0].deps,
            ["rafamadriz/friendly-snippets", "awesome-flutter-snippets", "telescope-fzf-native.nvim"]
        );
        assert!(specs[1].nested && specs[1].fts == ["dart"] && specs[1].config.is_none());
        assert_eq!(specs[1].lazy, Some(true));
        assert_eq!(specs[2].build, Some(Build::Shell("make".into())));
    }

    #[test]
    fn lazy_forms() {
        assert_eq!(one(r#"return { "a/b" }"#)[0].lazy, None);
        assert_eq!(one(r#"return { "a/b", lazy = true }"#)[0].lazy, Some(true));
        let off = &one(r#"return { "a/b", lazy = { enable = false, events = { "X", "Y" } } }"#)[0];
        assert_eq!(off.lazy, Some(false));
        assert_eq!(off.events, ["X", "Y"]);
    }

    #[test]
    fn nested_dependencies_can_be_configured() {
        let specs = one(r#"
return {
    "mfussenegger/nvim-dap",
    dependencies = {
        "nvim-neotest/nvim-nio",
        { "rcarriga/nvim-dap-ui", opts = {}, dependencies = { { "x/deeper", config = function() end } } },
        { "theHamsta/nvim-dap-virtual-text" },
    },
    config = function() end,
}
"#);
        let by = |n: &str| specs.iter().find(|s| s.name == n).unwrap();
        assert!(by("nvim-dap").config.is_some() && by("nvim-dap").config_path.is_empty());
        assert!(by("nvim-dap-ui").config.is_some());
        assert_eq!(by("nvim-dap-ui").config_path, [2]);
        assert_eq!(by("deeper").config_path, [2, 1]);
        // Nothing to run: no config.
        assert!(by("nvim-dap-virtual-text").config.is_none());
        assert_eq!(by("nvim-dap").deps, ["nvim-neotest/nvim-nio", "nvim-dap-ui", "nvim-dap-virtual-text"]);
    }

    #[test]
    fn keys_plain_and_with_lua() {
        let plain = one(r#"return { "kylechui/nvim-surround", lazy = { keys = { "c", "s" } } }"#);
        assert_eq!(plain[0].keys, [("n".to_string(), "c".to_string()), ("n".into(), "s".into())]);

        let code = r#"return {
    "smoka7/hop.nvim",
    lazy = {
        keys = {
            { "f", function() require("hop").hint_words() end, desc = "Jump, anywhere" },
        },
    },
}"#;
        let lua = one(code);
        let Some(Lua::Text { code: k, .. }) = &lua[0].key_specs else { panic!("no key list") };
        assert!(k.starts_with("return {") && k.contains("hint_words") && k.trim_end().ends_with('}'), "{k}");
    }

    #[test]
    fn cond_and_new_triggers() {
        let s = &one(
            r#"return { "a/b", cond = function() return vim.fn.executable("x") == 1 end, lazy = { file = { "*.rs" }, lsp = "lua_ls", root = { "Cargo.toml" } } }"#,
        )[0];
        assert!(matches!(&s.cond, Some(Lua::Text { code, .. }) if code.starts_with("return function()")));
        assert_eq!(s.files, ["*.rs"]);
        assert_eq!(s.lsp, ["lua_ls"]);
        assert_eq!(s.roots, ["Cargo.toml"]);
        assert!(matches!(&one(r#"return { "a/b", dir = "/x/y" }"#)[0].source, Source::Dir(d) if d == "/x/y"));
    }

    #[test]
    fn odd_escapes_and_unicode_do_not_panic() {
        // Lua's escapes: bytes, code points, line continuation (also CRLF).
        let s = &one("return { \"a/b\", name = \"x\\u{41}y\\195\\169\\x41\\\r\nz\" }")[0];
        assert_eq!(s.name, "xAyéA\nz");
        // Invalid escapes and stray characters: errors, never panics.
        assert!(parse("return { \"a/b\", name = \"\\xé\" }", chunk()).is_err());
        assert!(parse("return { \"a/b\", name = \"\\999\" }", chunk()).is_err());
        // LuaJIT takes non-ASCII names: `¤` is a variable here, not a crash.
        assert_eq!(one("return { \"a/b\", ¤ }")[0].name, "b");
    }

    #[test]
    fn found_by_review() {
        // A local function before the spec: its `return { … }` is not the spec.
        let s = &one("local function helper()\n  return { \"x/inner\" }\nend\nreturn { \"a/real\" }")[0];
        assert_eq!(s.name, "real");
        // Computed keys inside configuration don't break the file.
        let s = &one(
            "return { \"a/b\", lazy = true, opts = { signs = { [vim.diagnostic.severity.ERROR] = \"E\" }, [1] = \"x\", [\"a\" .. \"b\"] = 1 } }",
        )[0];
        assert_eq!(s.lazy, Some(true));
        // Written twice: the last one, as in Lua.
        assert_eq!(one("return { \"a/b\", lazy = true, lazy = false }")[0].lazy, Some(false));
        // Numbers: negative, hex (no `e` exponent in hex), LuaJIT suffixes.
        assert_eq!(one("return { \"a/b\", priority = -1 }")[0].priority, -1);
        assert_eq!(one("return { \"a/b\", priority = 0xe }")[0].priority, 14);
        assert_eq!(one("return { \"a/b\", priority = 10LL }")[0].priority, 10);
        let e = parse("return { \"a/b\", priority = 0xe-1 }", chunk()).unwrap_err();
        assert!(e.message.contains("priority"), "{}", e.message);
        assert!(parse("return { \"a/b\", priority = 1..2 }", chunk()).is_err());
        // A `#!` line, non-ASCII identifiers.
        assert_eq!(one("#!/usr/bin/env lua\nreturn { \"a/b\", opts = { é = 1 } }")[0].name, "b");
    }

    #[test]
    fn errors_point_at_lines() {
        let e = parse("return {\n  \"a/b\",\n  lazy = { event = some_var },\n}", chunk()).unwrap_err();
        assert_eq!(e.line, 3);
        assert!(e.message.contains("event"), "{}", e.message);

        // Triggers belong inside `lazy`.
        let e = parse("return {\n  \"a/b\",\n  event = \"InsertEnter\",\n}", chunk()).unwrap_err();
        assert_eq!(e.line, 3);
        assert!(e.message.contains("inside `lazy"), "{}", e.message);
        let e = parse("return { \"a/b\", lazy = { evnt = \"X\" } }", chunk()).unwrap_err();
        assert!(e.message.contains("no `evnt`"), "{}", e.message);

        assert!(parse("print('no spec')", chunk()).unwrap_err().message.contains("no spec table"));
    }
}
