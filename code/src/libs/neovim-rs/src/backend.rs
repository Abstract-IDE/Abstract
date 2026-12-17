//! The backend: today, Neovim's C API through the vendored nvim-oxi.
//!
//! This module and the private bodies of the API modules are the only code
//! that names nvim-oxi; nothing of it is in the crate's public API. Moving
//! to our own FFI means rewriting what is behind those bodies, not the
//! callers.

use nvim_oxi::api;
use nvim_oxi::{Array, Dictionary, Object, ObjectKind};

use crate::error::Error;
use crate::value::{Dict, Value};
use crate::{Buffer, TabPage, Window};

// -----------------------------------------------------------------------------
// Errors
// -----------------------------------------------------------------------------

impl From<api::Error> for Error {
    fn from(e: api::Error) -> Self {
        Error::Api(e.to_string())
    }
}

impl From<nvim_oxi::Error> for Error {
    fn from(e: nvim_oxi::Error) -> Self {
        Error::Api(e.to_string())
    }
}

impl From<nvim_oxi::conversion::Error> for Error {
    fn from(e: nvim_oxi::conversion::Error) -> Self {
        Error::Api(e.to_string())
    }
}

/// The error nvim-oxi callbacks return (they need a `std::error::Error`).
pub(crate) type CbError = nvim_oxi::Error;

// -----------------------------------------------------------------------------
// Handles
// -----------------------------------------------------------------------------

pub(crate) fn buf(b: Buffer) -> api::Buffer {
    api::Buffer::from(b.raw())
}

pub(crate) fn win(w: Window) -> api::Window {
    api::Window::from(w.raw())
}

pub(crate) fn tab(t: TabPage) -> api::TabPage {
    api::TabPage::from(t.raw())
}

pub(crate) fn from_buf(b: &api::Buffer) -> Buffer {
    Buffer::from_raw(b.handle())
}

pub(crate) fn from_win(w: &api::Window) -> Window {
    Window::from_raw(w.handle())
}

pub(crate) fn from_tab(t: &api::TabPage) -> TabPage {
    TabPage::from_raw(t.handle())
}

// -----------------------------------------------------------------------------
// Values
// -----------------------------------------------------------------------------

pub(crate) fn to_object(value: Value) -> Object {
    match value {
        Value::Nil => Object::nil(),
        Value::Bool(b) => b.into(),
        Value::Int(i) => i.into(),
        Value::Float(f) => f.into(),
        Value::String(s) => s.into(),
        Value::Array(a) => Array::from_iter(a.into_iter().map(to_object)).into(),
        Value::Dict(d) => Dictionary::from_iter(d.into_iter().map(|(k, v)| (k, to_object(v)))).into(),
    }
}

pub(crate) fn to_array(values: Vec<Value>) -> Array {
    Array::from_iter(values.into_iter().map(to_object))
}

pub(crate) fn from_object(obj: Object) -> Value {
    // SAFETY: each accessor matches the kind just checked.
    unsafe {
        match obj.kind() {
            ObjectKind::Nil | ObjectKind::Unset | ObjectKind::LuaRef => Value::Nil,
            ObjectKind::Boolean => Value::Bool(obj.as_boolean_unchecked()),
            ObjectKind::Integer | ObjectKind::Buffer | ObjectKind::Window | ObjectKind::TabPage => {
                Value::Int(obj.as_integer_unchecked())
            },
            ObjectKind::Float => Value::Float(obj.as_float_unchecked()),
            ObjectKind::String => Value::String(obj.into_string_unchecked().to_string_lossy().into_owned()),
            ObjectKind::Array => Value::Array(obj.into_array_unchecked().into_iter().map(from_object).collect()),
            ObjectKind::Dictionary => Value::Dict(
                obj.into_dictionary_unchecked()
                    .into_iter()
                    .map(|(k, v)| (k.to_string_lossy().into_owned(), from_object(v)))
                    .collect::<Dict>(),
            ),
        }
    }
}

/// `Value` as an nvim-oxi object, for nvim-oxi functions generic over its
/// conversion traits (options, variables).
pub(crate) struct Obj(pub Object);

impl nvim_oxi::conversion::ToObject for Obj {
    fn to_object(self) -> Result<Object, nvim_oxi::conversion::Error> {
        Ok(self.0)
    }
}

impl nvim_oxi::conversion::FromObject for Obj {
    fn from_object(obj: Object) -> Result<Self, nvim_oxi::conversion::Error> {
        Ok(Obj(obj))
    }
}

impl nvim_oxi::lua::Poppable for Obj {
    unsafe fn pop(lstate: *mut nvim_oxi::lua::ffi::State) -> Result<Self, nvim_oxi::lua::Error> {
        unsafe { Object::pop(lstate).map(Obj) }
    }
}

impl nvim_oxi::lua::Pushable for Obj {
    unsafe fn push(self, lstate: *mut nvim_oxi::lua::ffi::State) -> Result<std::ffi::c_int, nvim_oxi::lua::Error> {
        unsafe { self.0.push(lstate) }
    }
}
