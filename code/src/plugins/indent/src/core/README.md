# Indentation Detection Library

# Features

- **Indentation Style Detection:** Distinguishes between space indentation (and the typical indent width), tab indentation, mixed indentation, no indentation, or binary content.
- **Memory Mapping:** Uses `memmap2` to efficiently memory-map files for fast reading of large files (with a fallback to normal I/O if mapping is not possible).
- **Voting Analysis:** Each indented line votes for tabs or spaces, and the space width is the most common step between consecutive indented lines, so a stray line or a ` * ` comment gutter doesn't skew the result.
- **Encoding Handling:** Reads UTF-8 files as text, and falls back to byte-based analysis for files that aren't valid UTF-8 (Latin-1 and the like). UTF-16 files contain NUL bytes and are reported as binary.
- **Binary Detection:** Looks at the first 1 KiB: a NUL byte, or entropy above 7.5 bits per byte, means binary; content that isn't valid UTF-8 is binary when less than 30% of it is printable ASCII or common whitespace.
- **Configurable Sampling:** Supports analyzing the entire file or only a sample (first N lines or first N% of the file) for performance.

# How it Works

The library reads the file (via memory map or buffered I/O) and inspects the beginning of each line to count leading whitespace characters.
It determines if the indentation is consistently spaces or tabs, or if both are used.
It also treats files with no indentation as `IndentStyle::None`, and uses the heuristics above (NUL bytes, Shannon entropy, the share of printable ASCII in non-UTF-8 content) to mark a file as `IndentStyle::Binary` if it's not likely text.
For files with invalid UTF-8 sequences, it will fall back to analyzing the raw bytes to still detect indentation correctly.
