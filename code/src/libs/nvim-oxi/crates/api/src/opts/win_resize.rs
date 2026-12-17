/// Options passed to [`Window::resize()`](crate::Window::resize).
#[derive(Clone, Debug, Default, macros::OptsBuilder)]
#[repr(C)]
pub struct WinResizeOpts {
    #[builder(mask)]
    mask: u64,

    /// The edge that stays fixed while the opposite one moves.
    #[builder(argtype = "WinResizeAnchor", inline = "{0}.as_str().into()")]
    anchor: types::String,
}

/// The edge of a window that stays fixed when it's resized.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum WinResizeAnchor {
    Top,
    Bottom,
    Left,
    Right,
}

impl WinResizeAnchor {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}
