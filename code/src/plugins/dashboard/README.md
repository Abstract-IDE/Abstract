# Dashboard

Abstract's start screen: the logo, a menu of actions (each also on its own
key), and footer lines (in Abstract: how many plugins loaded and how fast,
Neovim's version and the time).

- Shown when Neovim starts with nothing to edit (no file arguments, nothing
  on stdin), in the window Neovim starts in. The empty startup buffer it
  replaces is wiped, so no `[No Name]` buffer is left behind.
- Closed once something else is shown in its window (a file opened from it,
  `:edit`, `:enew`).
- The status line is hidden while it is on screen, and comes back when it
  closes.
- Centred in the window, and laid out again when the window is resized.

It is built with ab-nui: a `Surface` shown in an existing window
(`Surface::window`), holding a widget tree — the logo as `Text`, the menu as a
`List` (each item's key bound through `Keyed`), the footer as `Text`, centred
with `Center`. The window shows no line numbers, signs or cursor line for the
dashboard's buffer only (`WindowOptions::bare()`); a file opened in that
window gets its usual options back. Nothing on it can be edited: its buffer
is not modifiable and keeps no undo, the keys that would edit (`i`, `a`, `o`,
`x`, `d`, `p`, `u`, `v`…) do nothing unless an item uses them, and the cursor
is hidden there (`hide_cursor`) — the selection shows where you are.

## Using it

- `:AbstractDashboard` — show it in the current window
- `require("dashboard").open()`
- On the dashboard: an item's key runs it; `j`/`k` and the arrows move the
  selection, `<CR>` runs the selected item.

Abstract's items (`src/neovim/editor/src/plugins/configs/dashboard.rs`):

| key | item         | runs |
| --- | ------------ | ---- |
| `n` | New File     | `:ene \| startinsert` |
| `r` | Recent Files | Seek, recent files |
| `s` | Sessions     | `:SessionManager load_session` |
| `f` | Find File    | Seek, files |
| `g` | Find Text    | Seek, grep |
| `L` | Plugins      | `:Abspm` |
| `q` | Quit         | `:qa` |

## Configuration

From Rust (items run Ex commands or Rust closures):

```rust
use wp_dashboard::{Action, Config, Item, footer};

wp_dashboard::setup(Config {
    header: wp_dashboard::LOGO.iter().map(|l| l.to_string()).collect(), // the logo, one string per line
    items: vec![
        Item::new("\u{f0f6}", "New File", "n", Action::command("ene | startinsert")),
        Item::new("\u{f002}", "Find File", "f", Action::run(|| wp_seek::open(Some(wp_seek::Mode::Files), None, None))),
        Item::new("\u{f426}", "Quit", "q", Action::command("qa")),
    ],
    width: 32,                                     // the menu's width in cells
    footer: std::rc::Rc::new(|| vec![footer::info()]), // lines under the menu, read when it opens
    hide_statusline: true,                         // while it is on screen
    hide_cursor: true,                             // while the cursor is in it (normal mode)
    on_startup: true,                              // show it when Neovim starts with nothing to edit
});
```

`footer::startup(loaded, count, time)` and `footer::info()` are ready-made
footer lines. An item's key is one key (`"n"`, `"<CR>"`, `"<C-d>"`); a key
that can't be one key (`"gg"`) is not bound.

## Highlights

Linked by default:

| group | default link |
| ----- | ------------ |
| `AbstractDashboardHeader` | `Title` |
| `AbstractDashboardIcon` | `Special` |
| `AbstractDashboardDesc` | `Special` |
| `AbstractDashboardKey` | `Number` |
| `AbstractDashboardFooter` | `Title` |
| `AbstractDashboardSpecial` | `Special` |

The dashboard's buffer has the filetype `abstract_dashboard`.
