//! Values crossing into and out of Neovim: option values, variables, what a
//! vimscript function returns.
//!
//! [`Value`] is owned and plain. The hot paths (lines, extmarks, highlights)
//! never go through it; it is for the many small values everything else
//! passes around. [`FromValue`] / [`IntoValue`] convert Rust types.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::{Buffer, TabPage, Window};

/// A Neovim value.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Dict(Dict),
}

impl Value {
    /// The kind's name, for messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Int(_) => "integer",
            Value::Float(_) => "float",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Dict(_) => "dictionary",
        }
    }

    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match *self {
            Value::Int(i) => Some(i),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&Dict> {
        match self {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }

    /// Convert to `T`.
    pub fn into<T: FromValue>(self) -> Result<T> {
        T::from_value(self)
    }
}

/// A dictionary, in Neovim's order. Lookups are linear: Neovim's
/// dictionaries are small (an option set, a `getpos()`, a view).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dict(Vec<(String, Value)>);

impl Dict {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `key` converted to `T`; `None` when missing or of another type.
    pub fn get_as<T: FromValue>(&self, key: &str) -> Option<T> {
        self.get(key).cloned().and_then(|v| T::from_value(v).ok())
    }

    /// Set `key` (replacing its value if present).
    pub fn insert(&mut self, key: impl Into<String>, value: impl IntoValue) {
        let (key, value) = (key.into(), value.into_value());
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => *v = value,
            None => self.0.push((key, value)),
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let i = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(i).1)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }
}

impl IntoIterator for Dict {
    type Item = (String, Value);
    type IntoIter = std::vec::IntoIter<(String, Value)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<K: Into<String>, V: IntoValue> FromIterator<(K, V)> for Dict {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut d = Dict::new();
        for (k, v) in iter {
            d.insert(k, v);
        }
        d
    }
}

// -----------------------------------------------------------------------------
// Conversions
// -----------------------------------------------------------------------------

/// Convert from a [`Value`].
pub trait FromValue: Sized {
    fn from_value(value: Value) -> Result<Self>;
}

/// Convert into a [`Value`].
pub trait IntoValue {
    fn into_value(self) -> Value;
}

fn mismatch<T>(expected: &'static str, got: &Value) -> Result<T> {
    Err(Error::Type { expected, got: got.kind() })
}

impl FromValue for Value {
    fn from_value(value: Value) -> Result<Self> {
        Ok(value)
    }
}

impl IntoValue for Value {
    fn into_value(self) -> Value {
        self
    }
}

impl FromValue for () {
    fn from_value(_: Value) -> Result<Self> {
        Ok(())
    }
}

impl IntoValue for () {
    fn into_value(self) -> Value {
        Value::Nil
    }
}

impl FromValue for bool {
    /// Also from `0`/`1`: vimscript has no booleans.
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Bool(b) => Ok(b),
            Value::Int(i) => Ok(i != 0),
            other => mismatch("boolean", &other),
        }
    }
}

impl IntoValue for bool {
    fn into_value(self) -> Value {
        Value::Bool(self)
    }
}

macro_rules! int_value {
    ($($t:ty),*) => {$(
        impl FromValue for $t {
            fn from_value(value: Value) -> Result<Self> {
                match value {
                    Value::Int(i) => <$t>::try_from(i)
                        .map_err(|_| Error::invalid(format!("{i} is out of range for {}", stringify!($t)))),
                    Value::Bool(b) => Ok(b as $t),
                    other => mismatch("integer", &other),
                }
            }
        }

        impl IntoValue for $t {
            fn into_value(self) -> Value {
                Value::Int(self as i64)
            }
        }
    )*};
}

int_value!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize);

impl FromValue for f64 {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Float(f) => Ok(f),
            Value::Int(i) => Ok(i as f64),
            other => mismatch("float", &other),
        }
    }
}

impl IntoValue for f64 {
    fn into_value(self) -> Value {
        Value::Float(self)
    }
}

impl IntoValue for f32 {
    fn into_value(self) -> Value {
        Value::Float(self as f64)
    }
}

impl FromValue for String {
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::String(s) => Ok(s),
            other => mismatch("string", &other),
        }
    }
}

impl IntoValue for String {
    fn into_value(self) -> Value {
        Value::String(self)
    }
}

impl IntoValue for &str {
    fn into_value(self) -> Value {
        Value::String(self.to_string())
    }
}

impl IntoValue for &String {
    fn into_value(self) -> Value {
        Value::String(self.clone())
    }
}

impl IntoValue for char {
    fn into_value(self) -> Value {
        Value::String(self.to_string())
    }
}

impl<T: FromValue> FromValue for Option<T> {
    /// `nil` is `None`.
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Nil => Ok(None),
            v => T::from_value(v).map(Some),
        }
    }
}

impl<T: IntoValue> IntoValue for Option<T> {
    fn into_value(self) -> Value {
        self.map_or(Value::Nil, IntoValue::into_value)
    }
}

impl<T: FromValue> FromValue for Vec<T> {
    /// An empty dictionary is an empty list too: Lua's `{}` is both.
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Array(a) => a.into_iter().map(T::from_value).collect(),
            Value::Dict(d) if d.is_empty() => Ok(Vec::new()),
            other => mismatch("array", &other),
        }
    }
}

impl<T: IntoValue> IntoValue for Vec<T> {
    fn into_value(self) -> Value {
        Value::Array(self.into_iter().map(IntoValue::into_value).collect())
    }
}

impl<T: IntoValue + Clone> IntoValue for &[T] {
    fn into_value(self) -> Value {
        Value::Array(self.iter().cloned().map(IntoValue::into_value).collect())
    }
}

impl<T: IntoValue, const N: usize> IntoValue for [T; N] {
    fn into_value(self) -> Value {
        Value::Array(self.into_iter().map(IntoValue::into_value).collect())
    }
}

impl FromValue for Dict {
    /// An empty list is an empty dictionary too: Lua's `{}` is both.
    fn from_value(value: Value) -> Result<Self> {
        match value {
            Value::Dict(d) => Ok(d),
            Value::Array(a) if a.is_empty() => Ok(Dict::new()),
            other => mismatch("dictionary", &other),
        }
    }
}

impl IntoValue for Dict {
    fn into_value(self) -> Value {
        Value::Dict(self)
    }
}

impl<T: FromValue> FromValue for HashMap<String, T> {
    fn from_value(value: Value) -> Result<Self> {
        Dict::from_value(value)?.into_iter().map(|(k, v)| Ok((k, T::from_value(v)?))).collect()
    }
}

impl<T: IntoValue> IntoValue for HashMap<String, T> {
    fn into_value(self) -> Value {
        Value::Dict(self.into_iter().collect())
    }
}

macro_rules! handle_value {
    ($($t:ident),*) => {$(
        impl FromValue for $t {
            fn from_value(value: Value) -> Result<Self> {
                i64::from_value(value).map($t::from_id)
            }
        }

        impl IntoValue for $t {
            fn into_value(self) -> Value {
                Value::Int(self.id())
            }
        }
    )*};
}

handle_value!(Buffer, Window, TabPage);

macro_rules! tuple_value {
    ($($name:ident),+) => {
        impl<$($name: FromValue),+> FromValue for ($($name,)+) {
            /// From an array of exactly this many items.
            fn from_value(value: Value) -> Result<Self> {
                let Value::Array(items) = value else { return mismatch("array", &value) };
                let mut items = items.into_iter();
                let t = ($($name::from_value(items.next().unwrap_or_default())?,)+);
                Ok(t)
            }
        }
    };
}

tuple_value!(A, B);
tuple_value!(A, B, C);
tuple_value!(A, B, C, D);

/// Arguments to a function call: a tuple of up to eight [`IntoValue`]s, an
/// array, or a `Vec<Value>`.
pub trait IntoArgs {
    fn into_args(self) -> Vec<Value>;
}

impl IntoArgs for Vec<Value> {
    fn into_args(self) -> Vec<Value> {
        self
    }
}

impl<T: IntoValue, const N: usize> IntoArgs for [T; N] {
    fn into_args(self) -> Vec<Value> {
        self.into_iter().map(IntoValue::into_value).collect()
    }
}

macro_rules! tuple_args {
    ($($name:ident),*) => {
        impl<$($name: IntoValue),*> IntoArgs for ($($name,)*) {
            #[allow(non_snake_case)]
            fn into_args(self) -> Vec<Value> {
                let ($($name,)*) = self;
                vec![$($name.into_value()),*]
            }
        }
    };
}

tuple_args!();
tuple_args!(A);
tuple_args!(A, B);
tuple_args!(A, B, C);
tuple_args!(A, B, C, D);
tuple_args!(A, B, C, D, E);
tuple_args!(A, B, C, D, E, F);
tuple_args!(A, B, C, D, E, F, G);
tuple_args!(A, B, C, D, E, F, G, H);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalars_round_trip() {
        assert!(bool::from_value(true.into_value()).unwrap());
        assert_eq!(u32::from_value(7u32.into_value()).unwrap(), 7);
        assert_eq!(String::from_value("x".into_value()).unwrap(), "x");
        assert_eq!(f64::from_value(Value::Int(2)).unwrap(), 2.0);
    }

    #[test]
    fn vimscript_numbers_are_booleans() {
        assert!(bool::from_value(Value::Int(1)).unwrap());
        assert!(!bool::from_value(Value::Int(0)).unwrap());
    }

    #[test]
    fn wrong_kinds_say_what_they_got() {
        let err = i64::from_value(Value::String("a".into())).unwrap_err();
        assert_eq!(err.to_string(), "expected integer, got string");
        assert!(u8::from_value(Value::Int(300)).is_err());
    }

    #[test]
    fn empty_tables_are_both_lists_and_dicts() {
        assert!(Vec::<i64>::from_value(Value::Dict(Dict::new())).unwrap().is_empty());
        assert!(Dict::from_value(Value::Array(Vec::new())).unwrap().is_empty());
    }

    #[test]
    fn dicts_keep_order_and_replace_keys() {
        let mut d: Dict = [("b", 1), ("a", 2)].into_iter().collect();
        d.insert("b", 3);
        assert_eq!(d.iter().map(|(k, _)| k).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(d.get_as::<i64>("b"), Some(3));
        assert_eq!(d.get_as::<String>("b"), None);
    }

    #[test]
    fn tuples_from_arrays_and_into_args() {
        let v = Value::Array(vec![Value::Int(1), Value::String("x".into())]);
        assert_eq!(<(i64, String)>::from_value(v).unwrap(), (1, "x".to_string()));
        assert_eq!((1, "a", true).into_args(), vec![Value::Int(1), Value::String("a".into()), Value::Bool(true)]);
        assert!(().into_args().is_empty());
    }

    #[test]
    fn options_and_handles() {
        assert_eq!(Option::<i64>::from_value(Value::Nil).unwrap(), None);
        assert_eq!(Buffer::from_value(Value::Int(3)).unwrap(), Buffer::from_id(3));
        assert_eq!(Window::from_id(1000).into_value(), Value::Int(1000));
    }
}
