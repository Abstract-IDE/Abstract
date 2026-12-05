# Indent

Finds the indentation a buffer already uses — spaces (and how many), or
tabs — and sets the buffer's options to match, so what you type is indented
the way the rest of the file is.

## What it does

When a buffer is read, it looks at the buffer's first 2000 lines, decides the
style, and sets:

| Detected          | Options set                                                        |
| ----------------- | ------------------------------------------------------------------ |
| spaces, width `N` | `expandtab`, `shiftwidth=N`, `tabstop=N`, `softtabstop=N`          |
| tabs              | `noexpandtab`, `shiftwidth=0` (follows `tabstop`); `tabstop` is left alone, so tabs keep the width you set |
| mixed, none, binary | nothing: the options stay as they were                           |

- It runs on `BufReadPost` and again on `FileType`, so an ftplugin that sets
  its own indent options doesn't undo the detection.
- A buffer unchanged since its last detection (same `changedtick`) gets the
  saved result again, without reading its lines.
- On `BufWritePost`, a buffer with no style found yet (a new file) is
  detected again, on each write until a style is found; a buffer already
  detected is left alone.
- Buffers with a `buftype` (terminals, help, quickfix, …) and `binary`
  buffers are skipped.
- The result is kept in `b:abstract_indent`:
  `{ tick = <changedtick>, style = "tab" | "space:N" }` — set only when the
  options were changed.

The autocommands are in the `ABSTRACT_INDENT` augroup.

## How the style is decided

Each indented, non-blank line votes:

- a line whose indent starts with a tab votes **tabs** (even when spaces
  follow it, to align);
- a line indented with spaces only votes **spaces**;
- a line indented with spaces then a tab, and a block comment's continuation
  (` * text`), don't vote.

More tab votes: tabs. As many of each: mixed. No indented lines: none.

More space votes: the width is the most common step between a space-indented
line and the line before it (from 0 after an unindented line). Only steps of
2 to 8 count — a one-space step is alignment, not indentation — and on a tie
the narrower width wins. So a stray line, or a ` * ` comment gutter, doesn't
skew the result. If no step of 2 to 8 is found, the style is none.

Content is taken as binary when its first 1024 bytes hold a NUL byte, their
entropy is above 7.5 bits per byte, or — when they aren't valid UTF-8 — less
than 30% of them are printable ASCII or common whitespace (UTF-8 text in any
script is text; so is mostly-ASCII Latin-1). UTF-16 files hold NUL bytes and
count as binary. Lines may end in LF or CRLF; the analysis works on bytes, so
invalid UTF-8 doesn't stop it.

## Using it

There are no commands, options or Lua module: once set up, it works on every
buffer you open. Abstract calls `wp_indent::setup()` at startup.

From Rust:

```rust
wp_indent::setup();                 // the autocommands
wp_indent::auto_detect_and_apply(); // detect and apply on the current buffer, now

use wp_indent::core::types::IndentConfig;
let style = wp_indent::detect_buffer_indent(&buf, IndentConfig::default())?; // first 2000 lines
let changed = wp_indent::apply_buffer_indent(&buf, style)?; // true if it set anything
```

## Detection without Neovim

`wp_indent::core` detects the style of a file on disk or of bytes in memory:

```rust
use wp_indent::core::indent::{Indent, IndentConfig, IndentStyle};
use wp_indent::core::types::SampleMode;

let indent = Indent::new(IndentConfig::default().with_sample_mode(SampleMode::Lines(500)));
match indent.detect_from_file("src/main.rs")? {
    IndentStyle::Space(n) => println!("{n} spaces"),
    IndentStyle::Tab => println!("tabs"),
    IndentStyle::Mixed | IndentStyle::None | IndentStyle::Binary => {},
}
let style = indent.detect_from_bytes(b"fn main() {\n    run();\n}\n")?;
```

`detect_indent_file(path, &config)` and `detect_indent_bytes(bytes, &config)`
do the same without an `Indent`. Errors are `IndentError`.

`IndentConfig` has one field, `sample_mode`:

| `SampleMode`        | Reads                                       |
| ------------------- | ------------------------------------------- |
| `Full` (default)    | the whole file                              |
| `Lines(n)`          | the first `n` lines                         |
| `Percent(p)`        | the first `p` percent of the file (1–100)   |

A whole file is memory-mapped when it can be, and read through a buffer
otherwise.

## Layout of the code

| File               | What                                                         |
| ------------------ | ------------------------------------------------------------ |
| `utils.rs`         | the Neovim side: autocommands, reading the buffer, setting options, `b:abstract_indent` |
| `core/indent.rs`   | `Indent`, `detect_indent_file`, `detect_indent_bytes`        |
| `core/scanner.rs`  | reading files and bytes, sampling, the binary check          |
| `core/analyzer.rs` | the votes and the width                                      |
| `core/types.rs`    | `IndentStyle`, `IndentConfig`, `SampleMode`                  |
| `core/error.rs`    | `IndentError`                                                |
| `lib.rs`           | the public modules and re-exports                            |

`tests/core_tests.rs` runs the detection on files and bytes.
