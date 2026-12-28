# Hop

Jump to any word on the screen: each gets a label, and typing it goes there.
The nearer the word, the shorter its label. `<C-o>` comes back.

`<Esc>` gives up; a key that is no label does too, and then does what it
always does.

## Using it

- `:AbstractHop`, `require("hop").words()`; from Rust, `wp_hop::words()`

It moves the cursor, so it is a motion too when mapped in operator-pending or
visual mode.

## Options

`wp_hop::setup(Config)`, or from Lua, over the current ones:

```lua
require("hop").setup({
  keys = "qwertyuiopasdfghjklzxcvbnm",  -- what labels are made of, the best first
  dim = true,                           -- gray out the text meanwhile
  jump_to_only_one = false,             -- a single word needs no label
})
```

Highlight groups (hop.nvim's, which colorschemes know): `HopNextKey` (a label
of one key), `HopNextKey1` and `HopNextKey2` (the first key of a longer one,
and the rest), `HopUnmatched` (the text meanwhile).

## Layout of the code

| File        | What                                                      |
| ----------- | --------------------------------------------------------- |
| `labels.rs` | the labels, and where words start (no Neovim)             |
| `jump.rs`   | showing them, reading the one typed, going there          |
| `config.rs` | `Config`                                                  |
| `setup.rs`  | `:AbstractHop`, the highlight groups, `require("hop")`    |
