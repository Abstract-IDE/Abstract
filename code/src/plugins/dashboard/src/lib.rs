//! Dashboard: Abstract's start screen — the logo, a menu of actions (each on
//! its own key) and how the session started.
//!
//! Built with ab-nui: a [`Surface`](wp_ui::view::Surface) shown in the
//! window Neovim starts in (the empty startup buffer it replaces is wiped),
//! holding a widget tree — the logo, a `List` of items, each also on its own
//! key, and the footer — centred and laid out again as the window resizes.
//! Closed once something else takes its window. The status line is hidden
//! while it is on screen.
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
mod setup;
mod view;

pub use config::{Action, Config, Footer, Item, LOGO};
pub use dashboard::FILETYPE;
pub use setup::{config, open, setup};
