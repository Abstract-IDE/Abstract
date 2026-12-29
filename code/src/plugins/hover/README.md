# Hover

What is known about the word under the cursor, in a popup beside it. Its title
lists the sources that may know the word; one is shown at a time:

- **LSP**: the language servers' answer
- **Man**: the word's man page, in C, shell, Tcl and Make files
- **Dictionary**: what the word means in English

## Using it

| Key                 | Does                                                |
| ------------------- | --------------------------------------------------- |
| `K`                 | show the popup; again: go into it                   |
| `<Tab>` `<S-Tab>`   | the next source, the one before (while it is open)  |
| `<C-d>` `<C-u>`     | scroll it (while it is open)                        |
| `q` `<Esc>`         | close it (inside)                                   |

`K` is Abstract's. Moving the cursor closes the popup, and the keys do again
what they did before.

- `:AbstractHover [show | next | prev | enter | close]`;
  `require("hover")` has a function for each, and `.is_open()`. From Rust,
  `wp_hover::show()` and so on.

## Options

`wp_hover::setup(Config)`, or from Lua, over the current ones:

```lua
require("hover").setup({
  sources = { "lsp", "man", "dictionary" },  -- in this order
  max_width = 80,    -- the popup fits the text, up to these
  max_height = 20,
  scroll = 2,        -- lines <C-d> and <C-u> scroll
  man_filetypes = { "c", "sh", "bash", "zsh", "fish", "tcl", "make" },
})
```

## How it works

Only the source being shown is asked, and what it answered is kept while the
popup is open. A slow one (over 250 ms) has the popup say it is being asked.

**The network**: the dictionary is dictionaryapi.dev, asked through `curl`.
Only the word is sent, and only when the dictionary is shown: when you go to
it, or when no other source is there for the word (a plain text file). Leave
`"dictionary"` out of `sources` and nothing is ever sent.

## Layout of the code

| File            | What                                                    |
| --------------- | ------------------------------------------------------- |
| `popup.rs`      | asking, showing, switching, closing                     |
| `lsp.rs`        | the language servers' answer                            |
| `man.rs`        | man pages                                               |
| `dictionary.rs` | the dictionary                                          |
| `markdown.rs`   | tidying markdown to show it                             |
| `config.rs`     | `Config`                                                |
| `setup.rs`      | `:AbstractHover`, `require("hover")`                    |
