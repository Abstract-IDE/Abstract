# Code actions

What the language servers offer at the cursor, or for the selection (quick
fixes, refactorings, organising imports), in Seek's picker, each with the
changes it makes shown as a diff before it is applied.

## Using it

| Key          | Mode           | Does                              |
| ------------ | -------------- | --------------------------------- |
| `<Leader>la` | normal, visual | list the code actions             |
| `<C-d>`      | in the list    | scroll the diff down (`<C-u>` up) |

`<Leader>la` is Abstract's. `<CR>` applies the action.

- `:AbstractCodeAction`, `require("codeaction").code_action()`; from Rust,
  `wp_codeaction::code_action()`

Code actions asked for any other way (`gra`, `vim.lsp.buf.code_action()`, a
plugin) have the previews too.

## Options

`wp_codeaction::setup(Config)`, or from Lua, over the current ones:

```lua
require("codeaction").setup({
  context = 3,       -- unchanged lines around each change
  max_lines = 2000,  -- of a diff, at most
})
```

## How it works

Neovim asks the servers, lists what they answer through `vim.ui.select`, and
applies the one chosen. This only gives that list a preview, the standard way
(`preview_item`); a picker that doesn't know it shows the list alone.

The diff is made by applying the action to a copy of each file, with Neovim's
own function, and comparing the two: what shows is what applying it does. A
server that sends an action's edit only when asked (`codeAction/resolve`) is
asked when the action is first looked at. An action that is a command of the
server's has no edit to show: the command is named instead.

`setup` is to be called once `vim.ui.select` is what it will be.

## Layout of the code

| File         | What                                                       |
| ------------ | ---------------------------------------------------------- |
| `changes.rs` | reading an action: its edits, its command                  |
| `preview.rs` | what an action changes, as a diff                          |
| `config.rs`  | `Config`                                                   |
| `setup.rs`   | `:AbstractCodeAction`, `require("codeaction")`, the list   |
