use std::sync::LazyLock;

use strum::IntoStaticStr;
use wl_nvim::lua::lua;

use crate::plugins::spec::extract_section_raw;

const KEYMAPS: &str = include_str!("keymaps.lua");

#[allow(unused, clippy::enum_variant_names)]
#[derive(Hash, Eq, PartialEq, Debug, Clone, Copy, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum Key {
    Builtin,
    //
    CodeRunner,
    Dap,
    Kulala,
    LspConfig,
    Markview,
    Oil,
    Trouble,
}

// Global static keymap
pub static MAPPING: LazyLock<Mapping> = LazyLock::new(Mapping::new);

#[derive(Debug, Copy, Clone)]
pub struct Mapping;

impl Mapping {
    pub fn new() -> Self {
        let _ = lua().load(KEYMAPS).exec().inspect_err(|e| {
            eprintln!("{e}");
        });

        Self
    }

    pub fn set_map(&self, key: Key) -> wl_nvim::Result<()> {
        lua().load(self.set_map_str(key)).exec().inspect_err(|e| {
            eprintln!("{e}");
        })?;

        Ok(())
    }

    pub fn set_map_str(&self, key: Key) -> &'static str {
        Box::leak(format!("require'keys'.add({})", self.get_map(key)).into_boxed_str())
    }

    pub fn get_map(&self, key: Key) -> &'static str {
        let section: &'static str = key.into();
        extract_section_raw(KEYMAPS, section)
    }
}
