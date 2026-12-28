# Grapple

Tag the files you are working on, and go to each with a key; the cursor goes
back to where it was.

Every repository has tags of its own, kept between sessions (in Abstract's
database). Another scope can be chosen: each branch apart, the current
directory, or one set of tags everywhere.

## Using it

`:AbstractGrapple [what]`, or `require("grapple").what()`; from Rust,
`wp_grapple::…`:

| `what`         | Rust                          | What                                 |
| -------------- | ----------------------------- | ------------------------------------ |
| `toggle`       | `toggle`                      | tag the current file, or remove its tag |
| `tags`         | `tags`, `toggle_tags`         | list them (the default)              |
| `next`, `prev` | `cycle(forward)`              | go to the next, or the one before    |
| `scopes`       | `scopes`, `toggle_scopes`     | choose what has tags of its own      |
| `loaded`       | `loaded`                      | list everywhere there are tags       |
| a number       | `select(n)`                   | go to the nth (`.select(n)` in Lua)  |

In the list:

| Key                     | What                                  |
| ----------------------- | ------------------------------------- |
| `<CR>`, `1`…`9`         | open it                               |
| `<C-s>` `<C-v>` `<C-t>` | in a split, a vertical split, a tab   |
| `dd`, `x`               | remove its tag                        |
| `J`, `K`                | move it down, up                      |
| `q`, `<Esc>`            | close                                 |

`status(path)` is the tags at a glance, seen from a file: `1 [2] 3`.
Abstract's status line shows it.

## Options

`wp_grapple::setup(Config)`, or from Lua, over the current ones:

```lua
require("grapple").setup({
  scope = "git",  -- or "git_branch", "cwd", "global"
  icons = true,   -- the files' icons in the list
})
```

## Layout of the code

| File        | What                                                     |
| ----------- | -------------------------------------------------------- |
| `tags.rs`   | the tags of one place, in order (no Neovim)              |
| `scope.rs`  | whose tags: the repository, its branch… (no Neovim)      |
| `store.rs`  | the tags in the database                                 |
| `files.rs`  | tagging files and going to them                          |
| `list.rs`   | the lists                                                |
| `config.rs` | `Config`                                                 |
| `setup.rs`  | `:AbstractGrapple`, `require("grapple")`                 |
