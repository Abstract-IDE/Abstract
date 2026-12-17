/// Options passed to `nvim_del_keymap()` and `nvim_buf_del_keymap()`.
#[derive(Clone, Debug, Default)]
#[repr(C)]
pub(crate) struct DelKeymapOpts {
    mask: u64,
    /// Whether to only match mappings by their left-hand side.
    lhs: types::Boolean,
}
