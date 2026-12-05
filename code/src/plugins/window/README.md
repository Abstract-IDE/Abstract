# Window

Maximizes the current window, and puts it back to the size it had.

Replaces abstract-plugs.nvim's `window` module.

## Using it

| Key     | Mode                     | Does                                  |
| ------- | ------------------------ | ------------------------------------- |
| `<M-m>` | normal, insert, terminal | maximize the current window / restore it |

`<M-m>` is Abstract's key. The same toggle:

- `:AbstractWindow toggle-win-max`
- `require("window").maximize()`

From Rust: `wp_window::setup()` registers the command and the Lua module;
`wp_window::toggle_maximize()` is the toggle.

## How it works

- **Maximize** remembers the window's width and height, then makes it as tall
  and as wide as Neovim allows (`:wincmd _`, `:wincmd |`).
- **The same window again** gets back the height and width it had. Only that
  window's size is set; the others take what is left.
- **Only one window is remembered.** Toggling in another window maximizes that
  one instead, and the size saved for the first is forgotten.

There are no options. Errors are shown in a notification titled "Window".

## Layout of the code

| File     | What                                                          |
| -------- | ------------------------------------------------------------- |
| `lib.rs` | the toggle, `:AbstractWindow`, `require("window")`            |
