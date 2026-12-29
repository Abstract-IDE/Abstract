# Autopairs

Brackets and quotes close themselves as you type.

## What the keys do

In insert mode (`|` is the cursor):

| Key                  | Before     | After                  |
| -------------------- | ---------- | ---------------------- |
| `(` `[` `{`          | `f\|`      | `f(\|)`                |
| `)` `]` `}`          | `f(a\|)`   | `f(a)\|`               |
| `"` `'` `` ` ``      | `x = \|`   | `x = "\|"`             |
| the same, closing    | `"a\|"`    | `"a"\|`                |
| `<BS>`               | `f(\|)`    | `f\|`                  |
| `<CR>`               | `{\|}`     | three lines, the cursor on the indented one between |

They only close where that helps:

- **Before a word, a string or an opening bracket** they don't: `(` before
  `foo` is there to wrap it.
- **Brackets stay balanced** on the line: `(` before a `)` that nothing opens
  opens that one, and `)` in `((a|)` adds the one missing instead of going
  past. Brackets in `"strings"` are counted apart.
- **Quotes** don't close after a word (`don't`; string prefixes such as `f"`
  and `b'` do), after a backslash, in a string of another quote, or when they
  end the one open.
- **Three quotes** open a string of their own in the languages that have them
  (`"""`, `'''`), and ```` ``` ```` everywhere; `<CR>` after a fence's
  language opens it up, and so it does between two tags (`<p>|</p>`).
- **By language**: `'` in Rust leaves lifetimes alone (`&'a`, `<'a>`,
  `T: 'a`, `+ 'a`); it doesn't close in Nix, Lisps, OCaml, Haskell or TeX, nor
  a `"` that starts a comment in Vim script. `<!--` closes in HTML, XML,
  Markdown, Vue, Svelte and Astro.

Nothing closes itself in Replace mode, in prompts (unnamed `nofile` buffers:
rename, filter…), or where `b:autopairs` is `false`.

## Using it

- `:AbstractAutopairs [toggle | enable | disable]` — `toggle` when left out
- `vim.b.autopairs = false` — off in one buffer
- `require("autopairs").toggle()`, `.enable()`, `.disable()`

From Rust: `wp_autopairs::toggle()`, `set_enabled(bool)`, `is_enabled()`.

## Options

`wp_autopairs::setup(Config)`, or from Lua, over the current ones:

```lua
require("autopairs").setup({
  brackets = { ["("] = ")", ["["] = "]", ["{"] = "}" },
  quotes = { '"', "'", "`" },
  cr = true,                      -- <CR> opens a pair over three lines
  bs = true,                      -- <BS> deletes an empty pair
  ignore_filetypes = { "seek" },  -- nothing closes itself in these
})
```

## How it works

- **A mapping per key**, which looks at the cursor's line and answers with the
  keys to type. The text isn't edited behind Neovim's back, so one `u` undoes
  the insert and `.` repeats it.
- **Completion**: the mappings are global, so a completion plugin's own
  buffer mapping for `<CR>` comes first and falls back to this one.
- **Abbreviations** before a mapped character still expand.

## Layout of the code

| File        | What                                                       |
| ----------- | ---------------------------------------------------------- |
| `pairs.rs`  | what a key does, from the text of the line (no Neovim)     |
| `keys.rs`   | the mappings, and the keys they answer with                |
| `config.rs` | `Config`                                                   |
| `setup.rs`  | `:AbstractAutopairs`, `require("autopairs")`, on and off   |
| `lib.rs`    | the modules and re-exports                                 |
