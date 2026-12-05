//! What kind of buffer a buffer is (`'buftype'`).

use std::fmt;
use std::str::FromStr;

use crate::buffer::Buffer;
use crate::error::{Error, Result};

/// A buffer's `'buftype'`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Buftype {
    /// A buffer for a file (`""`).
    Normal,
    /// Written with `BufWriteCmd` autocommands.
    Acwrite,
    Help,
    /// Not tied to a file and never written.
    Nofile,
    /// Never written.
    Nowrite,
    /// A quickfix or location list.
    Quickfix,
    Terminal,
    Prompt,
}

impl Buftype {
    pub const ALL: [Buftype; 8] = [
        Buftype::Normal,
        Buftype::Acwrite,
        Buftype::Help,
        Buftype::Nofile,
        Buftype::Nowrite,
        Buftype::Quickfix,
        Buftype::Terminal,
        Buftype::Prompt,
    ];

    /// The option's value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Buftype::Normal => "",
            Buftype::Acwrite => "acwrite",
            Buftype::Help => "help",
            Buftype::Nofile => "nofile",
            Buftype::Nowrite => "nowrite",
            Buftype::Quickfix => "quickfix",
            Buftype::Terminal => "terminal",
            Buftype::Prompt => "prompt",
        }
    }
}

impl fmt::Display for Buftype {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Buftype {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Buftype::ALL
            .into_iter()
            .find(|b| b.as_str() == s)
            .ok_or_else(|| Error::invalid(format!("unknown buftype \"{s}\"")))
    }
}

impl Buffer {
    pub fn buftype(self) -> Result<Buftype> {
        self.option::<String>("buftype")?.parse()
    }

    pub fn filetype(self) -> Result<String> {
        self.option("filetype")
    }
}

#[cfg(test)]
mod tests {
    use super::Buftype;

    #[test]
    fn round_trips_through_the_option_value() {
        for b in Buftype::ALL {
            assert_eq!(b.as_str().parse::<Buftype>().unwrap(), b);
        }
        assert!("scratch".parse::<Buftype>().is_err());
    }
}
