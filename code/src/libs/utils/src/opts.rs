//! Plugin options from Lua.
//!
//! Every Abstract plugin is configured the same way: `setup(Config)` from
//! Rust, with a typed `Config`. Its Lua `require("<plugin>").setup({ .. })`
//! applies the table over the plugin's current `Config` (fields given
//! replace, the rest stay) and calls that same `setup`. These readers are
//! how every plugin reads the table, so they all accept the same shapes;
//! a missing or mistyped field is `None`, and keeps its value.

use mlua::{Table, Value};

/// Typed reads of an options table.
pub trait Opts {
    fn bool(&self, key: &str) -> Option<bool>;
    fn int(&self, key: &str) -> Option<i64>;
    /// A number (an integer is one too).
    fn float(&self, key: &str) -> Option<f64>;
    fn string(&self, key: &str) -> Option<String>;
    fn table(&self, key: &str) -> Option<Table>;
    /// A list of words, `{ "a", "b" }`, or a set, `{ a = true, b = false }`.
    fn words(&self, key: &str) -> Option<Vec<String>>;
}

impl Opts for Table {
    fn bool(&self, key: &str) -> Option<bool> {
        match self.get::<Value>(key).ok()? {
            Value::Boolean(b) => Some(b),
            _ => None,
        }
    }

    fn int(&self, key: &str) -> Option<i64> {
        match self.get::<Value>(key).ok()? {
            Value::Integer(n) => Some(n),
            Value::Number(n) if n.fract() == 0.0 => Some(n as i64),
            _ => None,
        }
    }

    fn float(&self, key: &str) -> Option<f64> {
        match self.get::<Value>(key).ok()? {
            Value::Integer(n) => Some(n as f64),
            Value::Number(n) => Some(n),
            _ => None,
        }
    }

    fn string(&self, key: &str) -> Option<String> {
        match self.get::<Value>(key).ok()? {
            Value::String(s) => Some(s.to_string_lossy()),
            _ => None,
        }
    }

    fn table(&self, key: &str) -> Option<Table> {
        match self.get::<Value>(key).ok()? {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }

    fn words(&self, key: &str) -> Option<Vec<String>> {
        let t = self.table(key)?;
        let mut out = Vec::new();
        for (k, v) in t.pairs::<Value, Value>().flatten() {
            match (k, v) {
                (Value::Integer(_), Value::String(s)) | (Value::String(s), Value::Boolean(true)) => {
                    out.push(s.to_string_lossy())
                },
                _ => {},
            }
        }
        // A list keeps its order (`pairs` doesn't promise one).
        if t.raw_len() == out.len() {
            out = t.sequence_values::<String>().filter_map(|v| v.ok()).collect();
        }
        Some(out)
    }
}

/// Put `value` in `slot`, when there is one.
pub fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(v) = value {
        *slot = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(src: &str) -> Table {
        // Kept alive for the test's tables.
        let lua: &'static mlua::Lua = Box::leak(Box::new(mlua::Lua::new()));
        lua.load(src).eval().unwrap()
    }

    #[test]
    fn reads_typed_fields() {
        let t = opts(r#"return { b = true, n = 3, f = 0.5, s = "x", t = {}, bad = "3" }"#);
        assert_eq!(t.bool("b"), Some(true));
        assert_eq!(t.int("n"), Some(3));
        assert_eq!(t.float("n"), Some(3.0));
        assert_eq!(t.float("f"), Some(0.5));
        assert_eq!(t.int("f"), None);
        assert_eq!(t.string("s").as_deref(), Some("x"));
        assert!(t.table("t").is_some());
        // Mistyped or missing: nothing.
        assert_eq!(t.int("bad"), None);
        assert_eq!(t.bool("s"), None);
        assert_eq!(t.string("missing"), None);
    }

    #[test]
    fn words_are_lists_or_sets() {
        let t = opts(r#"return { list = { "c", "a", "b" }, set = { x = true, y = false }, none = {} }"#);
        assert_eq!(t.words("list"), Some(vec!["c".into(), "a".into(), "b".into()]));
        assert_eq!(t.words("set"), Some(vec!["x".to_string()]));
        assert_eq!(t.words("none"), Some(vec![]));
        assert_eq!(t.words("missing"), None);
    }

    #[test]
    fn set_only_with_a_value() {
        let mut v = 1;
        set(&mut v, None);
        assert_eq!(v, 1);
        set(&mut v, Some(2));
        assert_eq!(v, 2);
    }
}
