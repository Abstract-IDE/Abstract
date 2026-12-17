pub mod autocmd;
pub mod buffer;
pub mod command;
pub mod deprecated;
pub mod extmark;
pub mod helpers;
pub mod options;
pub mod tabpage;
pub mod vim;
pub mod vimscript;
pub mod win_config;
pub mod window;

/// What functions that write lines of text take: only a list of strings..
#[cfg(not(feature = "neovim-0-13"))] // Only on 0.11 and 0.12.
pub(crate) type Lines = types::Array;

/// ..or either a string or a list of strings.
#[cfg(feature = "neovim-0-13")] // On 0.13 and Nightly.
pub(crate) type Lines = types::Object;
