# Autogood

Abstract's editing defaults: a set of keymaps and autocommands that most
configs end up writing by hand. There are no options, commands or Lua
module; it is set up from Rust.

## Using it

```rust
wp_autogood::Init::new().keymaps().autocmds();
```

`keymaps()` and `autocmds()` each run once (calling one twice doesn't
compile), in either order; leave one out to skip it. `.build()` is there once
both have run and does nothing more. Abstract calls this at startup, before
the plugins are loaded.

If a mapping or autocommand can't be set, the rest of that step is skipped
without an error.

## Keymaps

| Mode            | Key              | Does                                                         |
| --------------- | ---------------- | ------------------------------------------------------------ |
| normal          | `dd`             | on a blank line (empty or whitespace only), deletes it into the black-hole register, so it doesn't replace what you yanked; otherwise a plain `dd` |
| visual          | `<` / `>`        | shift the selection and keep it selected                     |
| visual          | `J` / `K`        | move the selected lines down / up and reindent them          |
| visual          | `p`              | paste over the selection without putting the replaced text in the unnamed register (`"_dP`) |
| visual          | `/`              | search inside the selection (`\%V`)                          |
| normal, insert  | `<C-s>`          | `:update` (write if changed), ending in normal mode; the cursor goes back to mark `a`, which it sets first (overwriting yours) |
| normal          | `<C-d>` / `<C-u>` | scroll half a page and center the cursor line               |
| insert, cmdline | `<C-BS>`         | delete the word before the cursor (`<C-w>`)                  |
| terminal        | `<Esc>`          | leave terminal mode for normal mode                          |
| normal          | `<C-z>`          | nothing, so it doesn't suspend Neovim (set by an autocommand on `BufEnter`) |

Visual means visual mode only (`x`), not select mode.

## Autocommands

All in the `ABSTRACT_AUTOCMDS` augroup, for every buffer (`*`):

| Event          | Does                                                          |
| -------------- | ------------------------------------------------------------- |
| `TextYankPost` | highlights the yanked text with `Search` for 150 ms (`vim.hl.on_yank`, visual yanks too) |
| `BufWinEnter`  | in a file buffer (empty `buftype`), jumps to the last position you were at (`'"`), if that line still exists |
| `BufWinEnter`  | clears the last search pattern (`let @/ = ''`)                |
| `BufWritePre`  | deletes trailing whitespace on every line (`:%s/\s\+$//e`)    |
| `BufEnter`     | maps normal-mode `<C-z>` to nothing                           |

Trailing whitespace is removed from every buffer written, whatever its
filetype — including Markdown, where two trailing spaces are a line break.

## Turning one off

There are no switches; undo what you don't want after Abstract has set it up:

```lua
vim.keymap.del("x", "p")
vim.api.nvim_clear_autocmds({ group = "ABSTRACT_AUTOCMDS", event = "BufWritePre" })
```

## Layout of the code

| File          | What                                       |
| ------------- | ------------------------------------------ |
| `init.rs`     | `Init`, the builder that runs each step once |
| `keymaps.rs`  | the keymaps                                |
| `autocmds.rs` | the autocommands                           |
