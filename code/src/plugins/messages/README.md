# Messages

What Neovim says, shown as notifications, and a command line that takes no
row while it isn't used.

- `:echo`, `print()`, `:w`: a notification; the messages of one command are one
- errors: a red one; the same error again is counted (`Error (3)`)
- the output of a typed command, and of `:!cmd`: a notification when it is
  short, else the pager, a window at the bottom (`q` closes it)
- `n`, `/`: "[1/3]" beside the match, until the cursor leaves it
- the command line has an icon for what is typed in it: a command, Lua
  (`:lua`, `:=`), a shell command (`:!`), help, a search
- prompts (`:confirm`, `z=`, `input()`) are at the command line, with what was
  said just before them

## Using it

- `:messages`, `:AbstractMessages`, `require("messages").show()`: everything
  said so far, in the pager; `g<`: the last command's output again
- `:AbstractNotifier history`: the notifications

## Options

`wp_messages::setup(Config)`, or from Lua, over the current ones:

```lua
require("messages").setup({
  max_lines = 10,           -- a command's longer output opens in the pager
  skip = { "completion" },  -- kinds left out (:h ui-messages)
  icons = true,             -- on the command line
  search_count = true,      -- "[1/3]" beside a match
})
```

`'cmdheight'` is Neovim's: 0 (Abstract's) for no row while unused.

Highlight groups: `AbstractCmdlineIcon`, `AbstractCmdlineIconSearch`,
`AbstractSearchCount`; the notifications have the notifier's.

## How it works

Neovim's own message UI (`:h ui2`) draws the command line, the prompts and the
pager. This turns it on and takes the place of the one function in it that
decides where a message goes. Messages wait until Neovim is done with the
command that made them, then those that are alike are shown as one. If Neovim
asks something meanwhile, they go to its prompt instead.

ui2 is still an experiment of Neovim's: everything used of it is in `ui2.rs`.
If a Neovim without it (or with another one) is found, a warning says so and
Neovim's plain messages are used. Without a screen (`nvim --headless`),
messages are printed as ever.

Completion plugins can draw on the command line:
`require("messages").cmdline()` is `{ buf, row }`.

## Layout of the code

| File         | What                                                       |
| ------------ | ---------------------------------------------------------- |
| `route.rs`   | where each kind goes, joining texts, prompts (no Neovim)   |
| `show.rs`    | messages as notifications                                  |
| `ui2.rs`     | Neovim's message UI: turning it on, hooking into it        |
| `cmdline.rs` | the command line's icon                                    |
| `search.rs`  | the count beside a match                                   |
| `config.rs`  | `Config`                                                   |
| `setup.rs`   | `:AbstractMessages`, `require("messages")`                 |
