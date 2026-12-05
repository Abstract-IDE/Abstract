//! Dashboard: Abstract's start screen — the logo, a menu of actions (each on
//! its own key) and how the session started.
//!
//! Shown when Neovim starts with nothing to edit, in the startup buffer
//! itself (so it leaves no `[No Name]` buffer behind), and wiped once
//! something else takes its window. The status line is hidden while it is on
//! screen. It is laid out for its window and drawn again when that resizes.
//!
//! - `:AbstractDashboard`, `require("dashboard").open()` or [`open`]
//! - [`setup`] with a [`Config`]: logo, items ([`Item`]: icon, description,
//!   key, [`Action`]), menu width and footer ([`footer`] has ready-made
//!   lines)
//! - Highlights: `AbstractDashboard{Header,Icon,Desc,Key,Footer,Special}`
//!
//! Replaces snacks.nvim's dashboard.

mod config;
mod dashboard;
pub mod footer;
mod hl;
mod layout;
mod setup;

pub use config::{Action, Config, Footer, Item, LOGO};
pub use dashboard::FILETYPE;
pub use setup::{config, open, setup};
