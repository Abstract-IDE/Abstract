//! Notifier: `vim.notify` as toasts in the top-right corner, and a history
//! of every notification.
//!
//! - [`setup`] with a [`Config`] installs `vim.notify`, `require("notifier")`
//!   and `:AbstractNotifier history | dismiss`
//! - `require("notifier").notify(msg, level, opts)` (what `vim.notify` calls),
//!   `.hide(id?)`, `.history()` (the window), `.get_history()` (the records)
//!
//! What the language servers are busy with is shown the same way.
//!
//! Built on ab-nui's toast stack.

mod config;
mod history;
mod level;
mod notifier;
mod progress;
mod setup;
mod view;

pub use config::{Config, Icons};
pub use history::Key;
pub use level::Level;
pub use notifier::{Notification, hide, hide_all, is_showing, notify};
pub use setup::setup;
pub use view::show_history;
