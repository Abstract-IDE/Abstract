//! Notifications (src/plugins/notifier): `vim.notify` as toasts, and their
//! history. Its defaults are Abstract's; noice hands its notifications to it
//! too (see `noice.lua`).

pub fn setup() {
    wp_notifier::setup(wp_notifier::Config::default());
}
