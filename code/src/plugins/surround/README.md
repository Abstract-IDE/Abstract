# Surround

Brackets, quotes, tags and calls around a text: added, changed and deleted.

## Keys

In normal mode (`|` is the cursor):

| Keys                 | What                           | Before        | After           |
| -------------------- | ------------------------------ | ------------- | --------------- |
| `ys{motion}{s}`      | add around a motion            | `on\|e two`   | `ysiw)` `(one) two` |
| `yss{s}`             | around the line                | `on\|e two`   | `yss)` `(one two)`  |
| `ds{s}`              | delete                         | `(on\|e)`     | `ds)` `one`     |
| `cs{s}{new}`         | change                         | `"on\|e"`     | `cs"'` `'one'`  |
| `S{s}` (visual)      | around the selection           |               |                 |
| `<C-g>s{s}` (insert) | at the cursor, left in between |               | `(\|)`          |

`yS`, `ySS`, `cS`, visual `gS` and insert `<C-g>S` do the same with the text
indented on lines of its own between the two; `S` on whole lines (`V`) does
too. Deleting such a pair removes its lines and takes the text back a level.

`.` repeats without asking again; `u` undoes it in one go. A count adds,
changes or deletes that many: `2ysiw)` is `((one))`.

## Surrounds

| `{s}`                    | What                                                       |
| ------------------------ | ---------------------------------------------------------- |
| `)` `]` `}` `>`          | the brackets                                               |
| `(` `[` `{` `<`          | the brackets and a space inside, `( one )`                 |
| `"` `'` `` ` ``          | quotes                                                     |
| `t`                      | a tag; asks for it (`div class="x"`). `cst` with only a name keeps the attributes, `csT` replaces them |
| `f`                      | a function call; asks for its name. `csf` renames it, `dsf` leaves the arguments |
| `i`                      | any two texts; asks for both                               |
| `b` `B` `r` `a`          | for `)` `}` `]` `>`                                        |
| `q`, `s`                 | the nearest quotes; the nearest of all brackets and quotes |
| any other character      | itself, on both sides                                      |

`ds` and `cs` take the innermost pair around the cursor, else the next one on
the line, else the one before. Brackets in strings don't pair up with those
outside; `->`, `=>` and comparisons aren't angle brackets.

## Tags

In the filetypes that have them:

- `>` closes the tag it ends: `<div|` becomes `<div>|</div>`. Not one that is
  closed already, or that has no end (`<br>`), nor what isn't a tag:
  `useState<string>`, a comparison in a script, code in Markdown.
- Changing the name in `<div>` or `</div>` changes it at the other end when
  you leave insert mode. One `u` undoes both.

No treesitter parser is needed: tags are found in the text.

## Options

`wp_surround::setup(Config)`, or from Lua, over the current ones:

```lua
require("surround").setup({
  keys = {  -- false: not mapped
    add = "ys", add_line = "yss", add_block = "yS", add_line_block = "ySS",
    delete = "ds", change = "cs", change_block = "cS",
    visual = "S", visual_block = "gS",
    insert = "<C-g>s", insert_block = "<C-g>S",
  },
  aliases = { b = ")", q = { '"', "'", "`" } },  -- several: the nearest
  surrounds = { ["*"] = { "**", "**" } },        -- pairs of your own
  highlight = true,       -- show what is about to change while asking
  move_cursor = "begin",  -- to where the surround begins; or "stay"
  close_tags = { "html", "vue" },   -- filetypes where `>` closes a tag; false: none
  rename_tags = { "html", "vue" },  -- where both ends are renamed as one
})
```

The highlight group is `AbstractSurround` (`Visual` unless set).

## How it works

- **Operators**: each key sets an 'operatorfunc' and types `g@`, so motions,
  `.` and macros are Neovim's. What was answered is kept in the operator.
- **The search is on the text alone**, up to 5000 lines either way; nothing
  moves the cursor or the marks to find a pair.
- **Edits are as small as they can be**: the text between isn't replaced, and
  marks and diagnostics in it stay.

## Layout of the code

| File        | What                                                        |
| ----------- | ----------------------------------------------------------- |
| `text.rs`   | the text around the cursor, edits, indentation (no Neovim)  |
| `find.rs`   | the pair to change or delete (no Neovim)                    |
| `tags.rs`   | tags, which belong together, what closes one (no Neovim)    |
| `change.rs` | the edits that add, change and delete one (no Neovim)       |
| `ask.rs`    | which surround: a character, and what it means              |
| `ops.rs`    | the operators                                               |
| `rename.rs` | renaming both ends of a tag                                 |
| `config.rs` | `Config`                                                    |
| `setup.rs`  | the keys, `require("surround")`                             |
