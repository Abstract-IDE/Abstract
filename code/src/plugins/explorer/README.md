# Explorer

Abstract's file explorer: a sidebar with a tree of the files below a root,
of the open buffers, or of what git reports as changed. It opens in place
of netrw for directories.

It is built on ab-nui: the sidebar is an ab-nui `Popup` in a split, drawn
with ab-nui's renderer; prompts and confirmations are ab-nui's `Input` and
`Menu`; the preview is an ab-nui `CodeView`. The filter uses Seek's fuzzy
matcher.

## What it shows

```
 󰉓 Files  󰈙 Buffers  󰊢 Git            <- source selector (winbar)
  …/neovim/Abstract
 │  code
 │ │  src
 │ │ │  main.rs              󰄱
 │ │ └  new.rs                  <- git status, right-aligned
 │ └  Cargo.toml
 └  README.md               <- modified buffer
```

- **Sources** (`<` / `>`, or a click on a tab at the top; the current one
  highlighted):
  - **filesystem** — the files below the root; directories open and close.
  - **buffers** — the listed buffers, by directory; with
    `buffers_tree = false`, a flat list of the files instead (two with the
    same name show their directories beside them, dimmed). Unloaded ones too,
    with `show_unloaded`.
  - **git_status** — the files git reports as changed, from the repository's
    root, each with its lines added and removed since HEAD (`+9 -1`, an
    untracked file's lines all added; `git_stats`) before its status.
- **The root** is the first row (`show_root`), shortened from the left to fit.
  It follows Neovim's working directory (`follow_cwd`; in Abstract,
  abstract-root keeps that at the project root). `<BS>` moves it up a level,
  `.` to the directory under the cursor.
- **Indent guides** down the levels, folder icons (open, closed, empty),
  file icons (ab-nui's).
- **Marks** on the right: the modified mark of a changed buffer, the worst
  diagnostic of a file (and of a directory, for what is below it), and git
  status: the kind of change, then staged / unstaged. Names are drawn in their
  git status's colour (`git_color_names`), so a change shows even with an
  empty symbol. A directory shows the most important change below it.
- **The header**: the sources and the filter bar sit in their own small
  window above the tree, so they stay put while the tree scrolls (up and
  down, and sideways for long paths) — at most `scroll_past` (percent of the
  window) past the last row or the widest one.
- **The selection** is the explorer's own highlight, not the cursor line: keys
  and clicks in the tree move it; scrolling only moves the view. That holds for
  the wheel over the tree whichever window has the cursor, and for entering the
  tree after scrolling it (the cursor goes where the view is, the selection
  stays). Keys move on from the cursor, which sits on the selection while that
  is in view. The wheel over the tree scrolls it in one move, never past its
  limits (so it never jumps back), whichever window has the cursor and in
  any mode; Shift with the wheel scrolls a page. Over the header the wheel
  does nothing. A scroll keeps its window until the wheel pauses
  (`scroll_latch_ms`): a touchpad's glide started on the tree goes on
  scrolling the tree when the pointer moves to the file, and the other way
  round. `<CR>` and a double click open the selected row.
- **Marks** on the right (modified, diagnostics, git) are right-aligned
  virtual text: they stay at the window's edge however the tree is
  scrolled, with a blank column after them (`marks_padding`) so icons drawn
  wider than their cell aren't cut.
- **Back to the project**: `<BS>` goes up as far as you like; `gp`
  (`project_root`, or `:AbstractExplorer project`) brings the root back to
  the project of the file you are in (else of the root) and opens the tree
  to that file. The project is what `project` finds.
- **The filter bar** is a box in the header (`filter_bar`): a click on it or
  `/` starts filtering, typed inside it; the tree shows the
  matching files as you type, their matched characters highlighted, and
  `<Esc>` then `<Esc>` (or `q`) brings the tree back. Moving with keys skips the
  bar. The filter searches the root when the root is in a project, else the
  project of the file you are in (`project`; in Abstract, abstract-root
  finds it), so a wide root (`~`) isn't walked whole; the bar names the
  project it searched.
- **Hidden files** — dot files, git-ignored files and `hide_by_name` — stay out
  until `H` shows them (dimmed). `never_show` stays out regardless.
- **Following the current file**: as you move between files, the tree opens
  to the file and selects it (`follow_current_file`), scrolling only when
  its row is out of view; coming back to the file already selected leaves
  the tree as you scrolled it. Opening the explorer does the same.
- **Names before indent** (`fit_names`): when a file is revealed or opened,
  or a directory opened or closed,
  the tree scrolls sideways so the names in view end before their marks, as
  far as the file's own icon stays in view. Deep in the tree, the names
  show instead of the indent; for a file near the root it goes back to the
  left edge.
- **netrw's replacement** (`hijack_netrw`): `nvim .`, `nvim dir`, `:edit dir/`
  open the explorer at that directory, and the directory's buffer goes. netrw
  is turned off (`g:loaded_netrw`) and its directory autocommands removed.
- **Last window** (`close_if_last_window`): when the explorer is all that is
  left in the tab, Neovim quits (or the tab closes).
- **The review** (`gd`, `:AbstractExplorer review`; in Abstract
  `<Leader>vd`): a tab for going through what changed.
  The explorer comes along on the git source, with no header over it and
  its keys in a line fixed at its bottom (`? help  <CR> diff  q close`);
  beside it, the selected file as it was at HEAD (left) and as it is now
  (right), in diff mode, the cursor on the first change. Each pane's title
  is the file's path, cut from the left when narrow so its name stays
  (`…/src/picker.rs`), and what the pane shows (`HEAD`, `working tree`),
  fitted again when windows are resized. `<CR>` / a click on a file shows
  its diff instead of opening it; `q` closes the review, and the explorer
  goes back to how it was (its source, open or closed). The HEAD side is a
  read-only buffer (`picker.rs @ HEAD` in a tab line); the tab is named
  `Review` (the tab variable `abstract_tab_name`, `wp_explorer::TAB_NAME_VAR`,
  for a tab line to show). Opening it again goes back to the open one.
- **Tabs**: there is one explorer, and it goes where you open it. Opening or
  toggling it in a tab it isn't shown in moves it there (toggling closes it
  only in the tab it is in). When its tab closes (`:tabclose`), it opens
  again in the tab you land in.

## A directory as text

`-` (in Abstract), `:AbstractExplorer edit [dir]`, or `e` in the tree opens a
directory as a buffer (`dir:///path/`) with a name on each line. Edit it like
any text; `:w` does to the files what was changed:

| in the text                                  | the file is |
| -------------------------------------------- | ----------- |
| its name is changed                          | renamed (moved, for `other/name` or `../name`) |
| its line is deleted                          | deleted |
| its line is deleted, and put in another directory | moved |
| its line is yanked, and put somewhere else, with another name in the same directory | copied |
| a new line                                   | created; a directory with `/` at the end; `a/b/c.rs` makes `a/b` too |

- Each line has a hidden mark that says which file it is, so sorting,
  `:s`, macros and undo work, and names can be swapped (`a` to `b` and `b` to
  `a`). Names that aren't on the disk yet are coloured as added or changed.
- `:w` saves all changed directories at once. It checks everything first (two
  files with one name, one that exists, a directory into itself…), then lists
  what it will do and asks: `y` / `n`, or `<Tab>` and `<CR>`. *No* is chosen at
  first when something would be deleted. Deleted files are gone, there is no
  trash.
- Nothing is ever written over. When a step fails it stops there and says so.
- After `:w`, `u` brings the text from before back; another `:w` then takes
  renames and moves back.
- Open buffers follow their files, here and in the tree.
- Language servers are asked before files are created, renamed or deleted, and
  told after, here and in the tree: those that can, change the imports. The
  files they change are left unsaved.

| key | does |
| --- | ---- |
| `<CR>` | open the file or directory |
| `<C-s>` `<C-h>` `<C-t>` | open in a vertical split / split / tab |
| `<C-p>` | preview, follows the cursor |
| `-` / `_` | the directory it is in / the working directory |
| `` ` `` / `~` | make it the working directory / the tab's |
| `gs` | sort by name, newest or largest |
| `g.` | show / hide hidden files |
| `gx` | open with the system's program |
| `<C-l>` | read it again |
| `<C-c>` | back to the file |
| `g?` | the keys |

## Keeping current

It reads the tree again after you write a file, when buffers come and go,
when Neovim gets the focus back, after a shell command, and after its own
file operations; `R` refreshes by hand. Git status is per repository: each
directory is looked up for the repository it is in, so a root above or
holding several repositories shows all of their changes. `git status` runs
on a thread per repository; its answer is drawn when it comes.

## Using it

- `:AbstractExplorer` or `:AbstractExplorer toggle` — open / close
- `:AbstractExplorer open [dir]` — open (at `dir`)
- `:AbstractExplorer close`, `focus`, `reveal` (the current file), `project`
  (the root back to the current file's project), `refresh`
- `:AbstractExplorer edit [dir]` — edit a directory as text (without one, that
  of the current file)
- `:AbstractExplorer review` — review what changed (see above)
- `:AbstractExplorer filesystem | buffers | git_status` — open on a source

```lua
local explorer = require("explorer")
explorer.toggle()
explorer.open("~/code")      -- or explorer.open() where it was
explorer.close()
explorer.reveal()            -- the current file
explorer.refresh()
explorer.show("git_status")  -- a source
explorer.review()            -- review what changed
explorer.edit("~/code")      -- a directory as text, or explorer.edit(): the current file's
```

In Abstract, `;f` toggles it, `-` edits the current file's directory as text and
`<Leader>vd` opens the review (normal mode).

### Keys in the explorer

| key(s)                     | action (name in `keys`)  | does |
| -------------------------- | ------------------------ | ---- |
| `<CR>` `o` `<2-LeftMouse>` | `open`                   | open the file / open or close the directory |
| `S` `s` `t`                | `open_split` `open_vsplit` `open_tab` | open in a split / vertical split / tab |
| —                          | `expand`                 | open the directory (or go into it), open the file (unbound by default) |
| —                          | `collapse`               | close the directory, or go to its parent (unbound by default) |
| `<Space>`                  | `toggle_node`            | open or close the directory |
| `z` / `Z`                  | `close_all_nodes` / `expand_all_nodes` | close everything / open everything below |
| `P`                        | `toggle_preview`         | preview the file under the cursor (follows the cursor) |
| `a` / `A`                  | `add` / `add_directory`  | add a file (end the name with `/` for a directory) / a directory |
| `e`                        | `edit`                   | edit the directory as text (see above) |
| `d`                        | `delete`                 | delete (asks first) |
| `r`                        | `rename`                 | rename (open buffers follow) |
| `c` / `m`                  | `copy` / `move`          | copy / move to a path (relative to the root, or absolute) |
| `y` / `x` / `p`            | `copy_to_clipboard` / `cut_to_clipboard` / `paste_from_clipboard` | the explorer's clipboard: mark items, paste them into the directory under the cursor (`name copy` when taken) |
| `Y`                        | `yank_path`              | yank the name, relative or absolute path (to `"` and `+`) |
| `H`                        | `toggle_hidden`          | show / hide hidden files |
| `/`                        | `filter`                 | fuzzy filter: the files below the root that match, as you type (`<Esc>` to normal mode, `<Esc>`/`q` there restores the tree) |
| `<C-x>`                    | `clear_filter`           | clear the filter |
| `R`                        | `refresh`                | read everything again |
| `<BS>` / `.`               | `navigate_up` / `set_root` | root: the parent directory / this directory |
| `gp`                       | `project_root`           | root: the project of the file you are in, opened to that file |
| `i`                        | `show_info`              | type, size, modification time |
| `[g` / `]g`                | `prev_git_change` / `next_git_change` | the previous / next changed file |
| `<` / `>`                  | `prev_source` / `next_source` | switch source |
| `gd`                       | `review`                 | review what changed: a tab with each file's diff against HEAD |
| `?`                        | `help`                   | list the keys |
| `q`                        | `close`                  | close the explorer (in the review: the review) |

Everything else is Neovim's: `j`/`k`, counts, `gg`/`G`, searching with `?`/`/`
when you rebind those, `<C-w>` window commands, `:`. The cursor line is the
selection.

The filter matches with Seek's fuzzy syntax: letters in order, smart case,
`'exact`, `^start`, `end$`, `!not`.

Prompts and menus (add, rename, copy, move, delete, yank) open next to the row
they are about; `<Tab>`/`<S-Tab>` go through a menu's options, as `j`/`k` do.

The prompts (filter, add, rename, copy, move) are edited the Vim way. They
open in insert mode. `<Esc>` goes to normal mode, where motions, `d`, `c`,
`x`, visual mode and `i`/`a` work as in a buffer. The filter follows every
edit, in either mode. `<CR>` submits in either mode, and `<Esc>` or `q` in
normal mode cancels.

## Configuration

```lua
require("explorer").setup({
    side = "left",                    -- "left" | "right"
    width = 30,
    default_source = "filesystem",    -- "filesystem" | "buffers" | "git_status"
    sources = { "filesystem", "buffers", "git_status" }, -- what `<` / `>` cycle through
    source_selector = true,           -- the sources' names at the top
    source_labels = { filesystem = "󰉓 Files", buffers = "󰈙 Buffers", git_status = "󰊢 Git" },
    show_root = true,                 -- the root as the first row
    filter_bar = true,                -- the filter bar as the window's first line
    filter_placeholder = "  Filter…", -- what it shows without a filter
    filter_margin = 0,                -- columns free on each side of the filter box (0: full width)
    follow_current_file = true,       -- the tree opens to the current file
    fit_names = true,                 -- on reveal/open, scroll sideways so the names in view show
    follow_cwd = true,                -- the root follows Neovim's working directory
    hijack_netrw = true,              -- directories open in the explorer (netrw off)
    close_on_open = false,            -- close the explorer when a file opens from it
    close_if_last_window = true,      -- quit when it is the last window
    show_hidden = false,              -- show hidden files from the start
    never_show = { ".git", ".DS_Store" }, -- hidden however show_hidden is set
    hide_by_name = {},                -- hidden until shown (besides dot / git-ignored files)
    dirs_first = true,
    show_unloaded = true,             -- the buffers source lists unloaded buffers too
    buffers_tree = true,              -- the buffers source as a tree (false: a flat list of files)
    filter_limit = 300,               -- most matches the filter shows
    scroll_past = 10,                 -- how far the tree scrolls past its content (percent of the window)
    scroll_latch_ms = 200,            -- a scroll keeps its window until the wheel pauses this long (0: off)
    marks_padding = 1,                -- blank columns after the marks, for icons wider than their cell
    indent = { size = 2, padding = 1, markers = true, marker = "│", last_marker = "└" },
    icons = {
        folder_closed = "", folder_open = "", folder_empty = "󰜌",
        default_file = "*",           -- a file without an icon
        file_icons = true,            -- each file type's own icon
    },
    modified_symbol = "",
    git = true,                       -- git status (marks, the git_status source)
    git_color_names = true,           -- names in their git status's colour
    git_stats = true,                 -- the git source: lines added / removed since HEAD (`+9 -1`)
    -- How each group looks: the text colour of the first group in `from`
    -- that has one, else `fg`; bold / italic / underline added; never a
    -- background.
    -- Defaults: the table under Highlights. Give only what should change,
    -- e.g.:
    highlights = {
        git_added = { from = { "GitSignsAdd", "Added" }, fg = "#5faf5f" },
        git_untracked = { fg = "#ff8700", italic = true },
        root = { bold = true, italic = true },
        -- also: directory, directory_icon, file, file_icon, symlink, hidden,
        -- indent, modified, matched, filter_border, source, source_active, git_modified,
        -- git_deleted, git_renamed, git_ignored, git_conflict, git_staged,
        -- git_unstaged, diagnostic_error / _warn / _info / _hint
    },
    git_symbols = {
        added = "✚", modified = "", deleted = "✖", renamed = "󰁕",
        untracked = "", ignored = "", unstaged = "󰄱", staged = "", conflict = "",
    },
    diagnostics = true,
    diagnostic_symbols = { error = " ", warn = " ", info = " ", hint = "󰌵 " },
    -- Each action takes a key or a list of keys; `false` unbinds it.
    keys = {
        open = { "<CR>", "o", "<2-LeftMouse>" }, open_split = "S", open_vsplit = "s", open_tab = "t",
        expand = false, collapse = false, toggle_node = "<Space>",
        close_all_nodes = "z", expand_all_nodes = "Z", toggle_preview = "P",
        add = "a", add_directory = "A", edit = "e", delete = "d", rename = "r", copy = "c", move = "m",
        copy_to_clipboard = "y", cut_to_clipboard = "x", paste_from_clipboard = "p", yank_path = "Y",
        toggle_hidden = "H", filter = "/", clear_filter = "<C-x>", refresh = "R",
        navigate_up = "<BS>", set_root = ".", project_root = "gp", show_info = "i",
        prev_git_change = "[g", next_git_change = "]g",
        prev_source = "<", next_source = ">", help = "?", close = "q",
    },
})
```

`setup()` applies the table over the current options: fields you give
replace, the rest stay. From Rust, `wp_explorer::setup(Config)` takes the
whole config (Abstract's is in `src/neovim/editor/src/plugins/configs/explorer.rs`: git
changes there take the status line's git colours).
Keys and the window's side and width apply the next time the explorer's
window is made.

From Rust, `project: Some(Project::new(wp_root::root_of))` (what Abstract
sets) gives the filter its projects; without it the filter searches the
root.

## Highlights

Each group is set from its `highlights` style (above), and again after a
colorscheme change:

| style (`highlights.…`) | default: from … else |
| ---------------------- | -------------------- |
| `git_added`, `git_staged` | `GitGutterAdd`, `GitSignsAdd`, `Added`; `#5faf5f` |
| `git_modified`, `git_renamed` | `GitGutterChange`, `GitSignsChange`, `Changed`; `#d7af5f` |
| `git_deleted` | `GitGutterDelete`, `GitSignsDelete`, `Removed`; `#ff5900` |
| `git_conflict`, `git_unstaged` | `#ff8700`, bold italic |
| `git_untracked` | `#ff8700`, italic |
| `git_ignored`, `hidden` | `#626262` |
| `indent` | `#505050` |
| `modified` | `#d7d787` |
| `root` | bold italic |
| `directory`, `directory_icon` | `Directory` (icon: `#73cef4`) |
| `source` | `#777777` |
| `source_active` | `Directory`; bold |
| `matched` | `AbNuiMatch` (Seek's match colour), `Special`; bold |
| `filter_border` | `FloatBorder`; `#444444` |
| `diagnostic_*` | `DiagnosticSign*`, `Diagnostic*` |

The selected row is `AbstractExplorerSelected` (linked to `CursorLine`). The
groups the styles set: `AbstractExplorer{Root,Directory,DirectoryIcon,File,FileIcon,Symlink,Hidden,Indent,Modified,Match,FilterBorder,Source,SourceActive}`,
`AbstractExplorerGit{Added,Modified,Deleted,Renamed,Untracked,Ignored,Conflict,Staged,Unstaged}`,
`AbstractExplorerDiagnostic{Error,Warn,Info,Hint}`.

The tree's buffer has the filetype `abstract_explorer`, the header's `abstract_explorer_header`, a
directory's as text `abstract_directory`.
