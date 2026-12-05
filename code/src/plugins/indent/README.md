# Indent

Finds the indentation a buffer already uses — spaces (and how many), or
tabs — and sets the buffer's options to match, so what you type is indented
the way the rest of the file is. And draws **indent guides**, with the scope
the cursor is in drawn brighter (see [Indent guides](#indent-guides)).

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

Detection has no commands, options or Lua module: once set up, it works on
every buffer you open. Abstract calls `wp_indent::setup()` at startup.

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

## Indent guides

A `│` at each indentation level, on the lines in view, and the **scope** the
cursor is in drawn brighter, its first line underlined. When the scope
changes, its guide grows out from the cursor (300 ms at most).

- **Levels** are `shiftwidth` apart (`tabstop` when it is 0). A blank line
  takes the smaller indentation of the lines around it, one level more when
  they differ — so blank lines inside a block keep its guides. Going down the
  view, a line gets at most one level more than the run of lines before it:
  a continuation aligned far to the right isn't given a guide for every
  level it skipped. Scrolled sideways, the guides scroll with the text; on
  wrapped lines with `breakindent`, they repeat.
- **The scope** comes from treesitter when the buffer has a parser: the
  syntax node at the cursor's line, grown to the biggest node on the same
  lines that isn't a field of its parent (a condition, a name), then to the
  smallest one of two lines or more. Its guide is at the indentation of its
  first and last lines (a node ending at the start of a line ends on the
  line before). The injected languages on the cursor's line are parsed
  first, so a code block in markdown has its own scopes. Without a parser, the scope is by indentation: the
  lines around the cursor indented at least as far, with the lines that open
  and close them. A blank line belongs to the deeper of its neighbours; the
  cursor in the indentation narrows the scope to its column. The scope is
  found again 30 ms after the cursor stops.
- **Where**: buffers with no `buftype` (files), unless
  `vim.g.abstract_indent_guides` or `vim.b.abstract_indent_guides` is
  `false`. A scope whose first line is in a closed fold isn't drawn (in
  other windows: as the fold was when the scope was found).
- **Colours**: `AbstractIndent` and `AbstractIndentScope` link to the
  colorscheme's `Indent` and `IndentScope` when it has them, to `NonText`
  and `Special` otherwise (unless something defined them already); the
  underline (`AbstractIndentScopeUnderline`) takes the scope's colour.

Drawn while Neovim redraws (a decoration provider), on the lines in view
only: nothing is stored in the buffer, and the indents of a buffer are
worked out once per change (`changedtick`).

`:AbstractIndentGuides toggle | enable | disable`. From Rust:

```rust
use wp_indent::guides::{self, GuidesConfig, Switch};

guides::setup(GuidesConfig::default());
guides::set_enabled(Switch::Toggle)?; // returns whether they are on
```

| `GuidesConfig` field | Default | What                                          |
| -------------------- | ------- | --------------------------------------------- |
| `indent.enabled`     | `true`  | the guides at each level                      |
| `indent.char`        | `"│"`   |                                               |
| `indent.only_scope`  | `false` | only the guides inside the scope              |
| `indent.only_current`| `false` | only in the current window                    |
| `scope.enabled`      | `true`  | the scope's guide                             |
| `scope.char`         | `"│"`   |                                               |
| `scope.underline`    | `true`  | underline the scope's first line              |
| `scope.only_current` | `false` | only in the current window                    |
| `animate.enabled`    | `true`  | grow a new scope's guide                      |
| `animate.style`      | `Out`   | `Out` from the cursor, `Up`, `Down`, `UpDown` (towards the farther end) |
| `animate.step_ms` / `total_ms` | `20` / `300` | ms per line, and in all at most |
| `treesitter`         | `true`  | find the scope with treesitter when there is a parser |
| `debounce_ms`        | `30`    | wait after the cursor stops                   |

Priorities (`indent.priority` 1, `scope.priority` 200) put the scope over
the guides.

## Layout of the code

| File               | What                                                         |
| ------------------ | ------------------------------------------------------------ |
| `utils.rs`         | the Neovim side: autocommands, reading the buffer, setting options, `b:abstract_indent` |
| `core/indent.rs`   | `Indent`, `detect_indent_file`, `detect_indent_bytes`        |
| `core/scanner.rs`  | reading files and bytes, sampling, the binary check          |
| `core/analyzer.rs` | the votes and the width                                      |
| `core/types.rs`    | `IndentStyle`, `IndentConfig`, `SampleMode`                  |
| `core/error.rs`    | `IndentError`                                                |
| `guides/setup.rs`  | the guides: provider, scope tracking, highlights, `:AbstractIndentGuides` |
| `guides/render.rs` | drawing a window while it redraws: guides, scope, underline  |
| `guides/levels.rs` | which guides a line gets (pure, tested)                      |
| `guides/scope.rs`  | the scope by indentation, and growing any scope (pure, tested) |
| `guides/treesitter.rs` | the scope by treesitter                                  |
| `guides/animate.rs`| growing a new scope's guide                                  |
| `guides/source.rs` | lines and Vim's measures of them (`indent()`, `virtcol()`, ...) |
| `guides/state.rs`  | what the guides keep between redraws                         |
| `guides/config.rs` | `GuidesConfig`                                               |
| `lib.rs`           | the public modules and re-exports                            |

`tests/core_tests.rs` runs the detection on files and bytes.
