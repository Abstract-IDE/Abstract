//! Notifications (src/plugins/notifier): `vim.notify` as toasts, and their
//! history. Its defaults are Abstract's.

pub fn setup() {
    wp_notifier::setup(wp_notifier::Config::default());
}
