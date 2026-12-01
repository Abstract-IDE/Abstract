//! Core logic to determine the indentation style from text content.
//!
//! The `analyzer` module processes the content of a file (as bytes) to determine which indentation style is used.
//! It inspects each line's leading whitespace and classifies the file's indent style as tabs, spaces, mixed, none, or binary (the latter is typically flagged during scanning).
//!
//! The analysis logic handles different line endings (LF, CRLF, CR) and operates on raw bytes, making it robust even if the input is not valid UTF-8.

use super::types::IndentStyle;

/// Widths taken as an indent step; a 1-space step is alignment, not indentation.
const WIDTHS: std::ops::RangeInclusive<usize> = 2..=8;

/// Analyzer for indentation patterns.
pub struct IndentAnalyzer;

impl IndentAnalyzer {
    pub fn new() -> Self {
        Self
    }

    /// Analyze the given content bytes and determine the indentation style.
    ///
    /// Each indented line votes for tabs or spaces; the majority wins and a
    /// tie is [`IndentStyle::Mixed`]. Lines whose indent starts with a tab vote
    /// tabs, even when spaces follow to align. The space width is the most
    /// common step between one space-indented line and the line before it.
    /// Blank lines and block-comment continuations (` * text`) don't vote.
    ///
    /// This method assumes the input is not binary (for binary content,
    /// detection should be handled in the scanning phase).
    pub fn analyze(&self, content: &[u8]) -> IndentStyle {
        let mut tabs = 0usize;
        let mut spaces = 0usize;
        // steps[w] counts indent steps of `w` spaces.
        let mut steps = [0usize; 9];
        // The previous line's indent in spaces (0 after an unindented line).
        let mut prev = 0usize;

        for line in Self::split_lines(content) {
            let ws = line.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
            let Some(&first) = line.get(ws) else { continue };
            match line.first() {
                Some(b'\t') => tabs += 1,
                Some(b' ') => {
                    // Spaces then a tab, or a block comment's ` * ` gutter.
                    if line[..ws].contains(&b'\t') || first == b'*' {
                        continue;
                    }
                    spaces += 1;
                    let step = ws.abs_diff(prev);
                    if WIDTHS.contains(&step) {
                        steps[step] += 1;
                    }
                    prev = ws;
                },
                _ => prev = 0,
            }
        }

        match tabs.cmp(&spaces) {
            _ if tabs == 0 && spaces == 0 => IndentStyle::None,
            std::cmp::Ordering::Greater => IndentStyle::Tab,
            std::cmp::Ordering::Equal => IndentStyle::Mixed,
            // The most common step; on a tie, the narrower one.
            std::cmp::Ordering::Less => match WIDTHS.rev().max_by_key(|&w| steps[w]).filter(|&w| steps[w] > 0) {
                Some(width) => IndentStyle::Space(width),
                None => IndentStyle::None,
            },
        }
    }

    /// Split content into lines, handling different line terminators (LF, CRLF, CR).
    /// Returns a vector of lines, each a slice of its bytes (excluding newline characters).
    fn split_lines(content: &[u8]) -> Vec<&[u8]> {
        let mut lines = Vec::new();
        let len = content.len();
        if len == 0 {
            return lines;
        }
        let mut start = 0;
        let mut i = 0;
        while i < len {
            match content[i] {
                b'\n' => {
                    // LF found – mark end of line
                    let end = if i > 0 && content[i - 1] == b'\r' {
                        i - 1 // exclude the preceding CR from the line
                    } else {
                        i
                    };
                    lines.push(&content[start..end]);
                    start = i + 1;
                },
                b'\r' => {
                    if i == len - 1 {
                        // CR at EOF (no LF after), treat as line break
                        lines.push(&content[start..i]);
                        start = i + 1;
                    }
                    // If CR is followed by LF, the LF branch above will handle pushing the line.
                },
                _ => { /* normal character, continue */ },
            }
            i += 1;
        }
        // Push the last line if the file doesn't end with a newline
        if start < len {
            lines.push(&content[start..len]);
        }

        lines
    }
}

impl Default for IndentAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}
