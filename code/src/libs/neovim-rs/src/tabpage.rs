//! Tab pages.

use nvim_oxi::api;

use crate::Window;
use crate::backend::{self, Obj};
use crate::error::Result;
use crate::value::{FromValue, IntoValue};

/// A tab page, by handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct TabPage(i32);

impl TabPage {
    pub const fn from_id(id: i64) -> Self {
        TabPage(id as i32)
    }

    pub(crate) const fn from_raw(raw: i32) -> Self {
        TabPage(raw)
    }

    pub(crate) const fn raw(self) -> i32 {
        self.0
    }

    pub const fn id(self) -> i64 {
        self.0 as i64
    }

    pub fn current() -> Self {
        backend::from_tab(&api::get_current_tabpage())
    }

    pub fn list() -> Vec<Self> {
        api::list_tabpages().map(|t| backend::from_tab(&t)).collect()
    }

    /// How many tab pages there are.
    pub fn count() -> usize {
        api::list_tabpages().count()
    }

    pub fn is_valid(self) -> bool {
        backend::tab(self).is_valid()
    }

    /// The tab page number (1-based, as `:tabnext` counts).
    pub fn number(self) -> Result<u32> {
        Ok(backend::tab(self).get_number()?)
    }

    pub fn windows(self) -> Result<Vec<Window>> {
        Ok(backend::tab(self).list_wins()?.map(|w| backend::from_win(&w)).collect())
    }

    /// The tab page's current window.
    pub fn window(self) -> Result<Window> {
        Ok(backend::from_win(&backend::tab(self).get_win()?))
    }

    /// A tab-local variable (`t:name`).
    pub fn var<T: FromValue>(self, name: &str) -> Result<T> {
        let v: Obj = backend::tab(self).get_var(name)?;
        T::from_value(backend::from_object(v.0))
    }

    pub fn set_var(self, name: &str, value: impl IntoValue) -> Result<()> {
        Ok(backend::tab(self).set_var(name, Obj(backend::to_object(value.into_value())))?)
    }

    pub fn del_var(self, name: &str) -> Result<()> {
        Ok(backend::tab(self).del_var(name)?)
    }
}
