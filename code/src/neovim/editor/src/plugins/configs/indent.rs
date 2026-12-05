//! Indentation (src/plugins/indent): each buffer's indentation detected and
//! its options set to match, and the indent guides with the current scope.
//! Their defaults are Abstract's.

pub fn setup() {
    wp_indent::setup();
    wp_indent::guides::setup(wp_indent::guides::GuidesConfig::default());
}
