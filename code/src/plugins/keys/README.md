# Keys

After the start of a mapping (`<Leader>`, `g`, `<C-w>`…) and a moment, a popup
lists the keys that can come next: mappings, and Neovim's own.

```
╭────────────────────── 󱁐 l  LSP ───────────────────────╮
│ a ➜ Code action         f ➜ Format document           │
│ d ➜ Jumps to definition w ➜ +Workspace                │
│                                                       │
│                <Esc> close  <BS> back                 │
╰───────────────────────────────────────────────────────╯
```

- After an operator (`d`, `y`, `gc`…): the motions and text objects.
- `"` and, in insert mode and on the command line, `<C-r>`: the registers.
  `'` and `` ` ``: the marks. `z=`: spelling suggestions. These show at once.
- `<BS>` goes back, `<Esc>` closes, `<C-d>` and `<C-u>` scroll. Any other key
  does what it does without the popup.
- Without a key for five seconds it closes, as with `<Esc>` (not while a macro
  is recorded).
- Counts, registers, macros and `.` work as ever. Keys typed fast, replayed
  or fed never wait and show nothing.
- A mapping that is also the start of others (`gc`, `gcc`) runs after
  `'timeoutlen'`, as in Neovim.
- Letters that do something alone (`d`, `c`, `y`…) are left to Neovim, but for
  `g`, `z` and `Z`; so are keys that type something, where one types.

## Using it

- `:AbstractKeys [prefix]` shows it now: `:AbstractKeys <Leader>g`
- From Rust, `wp_keys::group(modes, lhs, name)` names the keys that start with
  `lhs`; `wp_keys::show(Show { keys, local })`
- From Lua, mapping and naming at once:

```lua
require("keys").add({
  { "<Leader>l", group = "LSP" },
  { "<Leader>lf", vim.lsp.buf.format, desc = "Format", mode = { "n", "x" } },
  { mode = "i", { "<M-x>", "<Cmd>x<CR>", desc = "Save and quit" } },
})
require("keys").show({ keys = "<Leader>l", buffer = false })
```

Options (`mode`, `buffer`, `nowait`, `silent`, `remap`, `expr`) are also those
of the entries inside. Mappings need nothing of this: any one with a `desc`
is listed by it.

## Options

`wp_keys::setup(Config)`, or from Lua, over the current ones:

```lua
require("keys").setup({
  delay_ms = 200,           -- before the popup
  close_after_ms = 5000,    -- the popup, without a key; 0: never
  presets = true,           -- Neovim's own keys too
  spelling_suggestions = 20,
  ignore_filetypes = {},    -- buffers where keys are left alone
})
```

Highlight groups: `AbstractKeysKey`, `AbstractKeysArrow`, `AbstractKeysDesc`,
`AbstractKeysGroup`, `AbstractKeysValue`.

## Inside

| File          | What                                                       |
| ------------- | ---------------------------------------------------------- |
| `keys.rs`     | keys as text: taken apart, and shown (no Neovim)           |
| `tree.rs`     | what keys lead to, the popup's rows, where to stop (no Neovim) |
| `presets.rs`  | Neovim's own keys                                          |
| `spec.rs`     | Lua lists of keys; the names of groups                     |
| `lists.rs`    | registers, marks, spelling                                 |
| `triggers.rs` | the prefixes mapped in each buffer                         |
| `session.rs`  | reading the keys, and running what they come to            |
| `popup.rs`    | the window                                                 |
