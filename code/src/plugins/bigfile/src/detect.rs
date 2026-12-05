//! Telling a big file. Pure: no Neovim here.

use crate::config::Config;

/// The filetype given to big files.
pub const FILETYPE: &str = "bigfile";

/// Whether a file of `size` bytes in `lines` lines is big: bigger than
/// `config.size`, or with lines longer than `config.line_length` on average
/// (line ends not counted).
pub fn is_big(size: u64, lines: u64, config: &Config) -> bool {
    if size == 0 {
        return false;
    }
    if size > config.size {
        return true;
    }
    let lines = lines.max(1);
    size.saturating_sub(lines) / lines > config.line_length
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config { size: 1000, line_length: 100, notify: false }
    }

    #[test]
    fn bigger_than_size() {
        assert!(is_big(1001, 500, &config()));
        assert!(!is_big(1000, 500, &config()));
    }

    #[test]
    fn long_lines_on_average() {
        // 2 lines of 300 bytes each: 301 bytes per line with its end.
        assert!(is_big(602 - 1, 2, &Config { size: 10_000, ..config() }));
        assert!(!is_big(202, 2, &Config { size: 10_000, ..config() }));
    }

    #[test]
    fn empty_is_never_big() {
        assert!(!is_big(0, 0, &config()));
        assert!(!is_big(0, 1, &config()));
    }
}
