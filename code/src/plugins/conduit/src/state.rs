//! The config in use, and reporting errors to the user.

use std::cell::RefCell;
use std::mem::ManuallyDrop;

use wp_ui::view::{Level, NotifyOptions, notify};

use crate::config::Config;

thread_local! {
    static CONFIG: ManuallyDrop<RefCell<Config>> = ManuallyDrop::new(RefCell::new(Config::default()));
}

/// The config in use (the default before `setup`).
pub fn config() -> Config {
    CONFIG.with(|c| c.borrow().clone())
}

/// Read one thing from the config without copying all of it.
pub fn with_config<T>(f: impl FnOnce(&Config) -> T) -> T {
    CONFIG.with(|c| f(&c.borrow()))
}

pub fn set_config(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = config);
}

/// Show `res`'s error, if any.
pub fn report<T>(res: wp_ui::Result<T>) {
    if let Err(e) = res {
        message(&e.to_string(), Level::Error);
    }
}

/// A notification titled "Conduit".
pub fn message(msg: &str, level: Level) {
    let opts = NotifyOptions { title: Some("Conduit".into()), level, width: 50, ..Default::default() };
    if notify(msg.to_string(), opts).is_err() {
        let _ = wl_nvim::lua::notify(&format!("Conduit: {msg}"), wl_nvim::lua::Level::Info);
    }
}

/// An ab-nui error from anything printable.
pub fn invalid(msg: impl std::fmt::Display) -> wp_ui::Error {
    wp_ui::Error::invalid(msg.to_string())
}
