//! Big files (src/plugins/bigfile): over 5 MiB, or minified (lines over
//! 1000 bytes on average), open without treesitter, language servers and
//! the rest of what makes them slow. Its defaults are those.

pub fn setup() {
    wp_bigfile::setup(wp_bigfile::Config::default());
}
