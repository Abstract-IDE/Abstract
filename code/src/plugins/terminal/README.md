# Terminal

Floating terminals, built on ab-nui. Each terminal is a real terminal buffer
in its own ab-nui `Popup`; one is on screen at a time, the others keep
running hidden and can be cycled through.

- A terminal starts its shell in the directory it is given (or Neovim's
  working directory). In Abstract, the terminal keys pass the current file's
  directory; from a buffer that isn't a file, the project's root.
- Hidden and shown again, a terminal comes back as it was: in terminal mode
  if you left it in terminal mode.
- The float is placed within the windows' area by default, so at the bottom
  it sits above the status line, not on it (`bounds`).
- It can fade the editor behind it (`backdrop`), and opens above other ab-nui
  floats (Seek), which stay visible under it.

## Using it

- `:AbstractTerminal toggle [dir]` — show / hide the terminal; with none, a
  new one in `dir`
- `:AbstractTerminal new [dir]` — a new terminal in `dir`
- `:AbstractTerminal next` / `prev` — the next / previous one
- `:AbstractTerminal close` — close the one on screen (its job ends)

`dir` is expanded like a path (`~`, `%:h`, `$VAR`) and completes as one.

```lua
local term = require("terminal")
term.toggle()                     -- or term.toggle({ cwd = "~/code" })
term.new({ cwd = vim.fn.expand("%:p:h") })
term.next()
term.prev()
term.close()
```

From Rust: `wp_terminal::toggle(Some(dir))`, `new(None)`, `next()`, `prev()`,
`close()`.

In Abstract: `<M-t><M-t>` toggles (normal, insert and terminal mode), and in
a terminal `<M-t>n` opens a new one, `<M-t><M-h>` / `<M-t><M-l>` go to the
previous / next.

## Configuration

```lua
require("terminal").setup({
    width = 0.6,              -- fraction of the area
    height = 0.4,
    offset_row = 1.0,         -- placement in the free space: 0 top, 1 bottom
    offset_col = 0.5,         -- 0 left, 1 right
    bounds = "windows",       -- "windows": above the status line | "editor": the whole editor
    border = "rounded",       -- "single" | "double" | "rounded" | "solid" | "shadow" | "none"
    backdrop = false,         -- fade the editor behind it: how much shows through (0–100), or false
    title = "Terminal",       -- shown as "Terminal 1/2"
    title_pos = "right",      -- "left" | "center" | "right"
    keymap = { toggle = false }, -- a key toggling it in normal, insert and terminal mode
})
```

`setup()` applies the table over the current options; new options apply to
terminals opened afterwards. From Rust, `wp_terminal::setup(Config)`;
Abstract sets `backdrop: Some(Backdrop { blend: 25 })` in `init.rs`.
