# Seek

A search hub for Abstract, built on ab-nui (`wp_ui`): project files, file
contents, open buffers, the lines of the current buffer, recent files,
commands, keymaps, help tags, projects and the references to a symbol — in
one window, one mode at a time.

Searching runs on background threads (ripgrep's `.gitignore`-aware directory
walker, fzf-style scoring in parallel), so typing stays responsive in large
projects. The preview is a real buffer, so it gets treesitter (or regex)
syntax highlighting.

## Opening

| Key           | Opens                                   |
| ------------- | --------------------------------------- |
| `<M-f>`       | files in the project (cwd)              |
| `<M-F>`       | files in the current file's directory   |
| `<M-b>`       | buffers                                 |
| `<M-g>g` / `<M-g><M-g>` | grep                          |
| `<M-g>w` / `<M-g><M-w>` | grep the selection / word under the cursor |
| `<M-g>l`      | lines of the current buffer             |
| `<M-g>r`      | recent files                            |
| `<M-g>c`      | commands                                |
| `<M-g>m`      | keymaps                                 |
| `<M-g>h`      | help tags                               |
| `<Leader>mp`  | projects                                |
| `<Leader>lr`  | references to the symbol under the cursor (LSP) |

Or `:AbstractSeek [files|grep|buffers|lines|recent|commands|keymaps|help|projects|references] [query]`,
or from Lua:

```lua
require("seek").open({ mode = "grep", query = "TODO", cwd = "~/src/project" })
require("seek").toggle({ mode = "files" })   -- open if closed, close if open
require("seek").grep_word()
require("seek").close()
```

Opening Seek **while it is open**:

- the same mode again (e.g. `<M-f>` twice — the keys work from the prompt's
  insert mode too): closes it, or with `on_reopen = "keep"` leaves it open;
- another mode or a query (e.g. `<M-g>g` while browsing files): switches the
  open window to it;
- another directory: starts afresh there.

`:AbstractSeekToggle [mode] [query]` / `toggle()` always open-or-close,
whatever `on_reopen` says.

## The window

```text
╭─────────────────────────────────────────────────────────────────────────────╮
│ ❯ query                          │ 12/200/1475             󰢱 src/engine.rs  │  prompt │ counts · preview's file
├──────────────────────────────────┬──────────────────────────────────────────┤
│▌ src/engine.rs                   ┃  1 //! The search engine…                │  results · preview
│  src/fuzzy.rs                    │  2 …                                     │  (scrollbar on the divider)
╰──────────────────────────────────┴──────────────────────────────────────────╯
```

- The count before the preview's file name is **selected / loaded /
  total**: results load a page at a time (`page_size`) as you move towards
  the end of what is loaded; `G` loads up to the last one. With the preview
  hidden, it is at the end of the prompt.
- The empty prompt's placeholder names the mode ("Search files…").
- Seek is **modal**: the editor behind is faded (`layout.backdrop`: how much
  of it shows through) and doesn't react to clicks or scrolling, and the
  cursor stays in the prompt. Its own background is the editor's, so there is
  no band of another colour around its border.
- **Mouse**: the wheel / touchpad scrolls the list (the selection stays put;
  moving it brings the list back to it) and the preview; a click selects a
  result, a double click opens it. A scroll keeps going to what it started on
  until it pauses (`layout.scroll_latch_ms`), so a touchpad's momentum doesn't
  scroll whatever the pointer passes over. Scrolling near the end of what is
  loaded loads more.
- Long paths lose characters on the left (`…/src/nvim/buffer.rs`) so the file
  name stays visible; on the selected row the matched characters, the file
  icon and the directory keep their colours.
- `<C-h>` includes hidden (dot) and git-ignored files in files and grep, or
  leaves them out again; `hidden` shows next to the counts while they are in.
- The prompt's buffer has the filetype `seek` (`wp_seek::FILETYPE`): other
  plugins can tell it apart (Abstract's status line keeps describing the
  window Seek was opened from).

## In the window

The prompt is a real one-line buffer: it opens in insert mode and supports
everything Vim does to text (`<Esc>` to normal mode, `dw`, `ciw`, `0`, `$`,
`u`…). Your own mappings apply in it too. The results and preview never take
the cursor; the touchpad/wheel scrolls the preview.

Insert **and** normal mode:

| Key                                | Does                                   |
| ---------------------------------- | -------------------------------------- |
| `<Tab>` `<Down>` `<C-j>` `<C-n>`   | next result                            |
| `<S-Tab>` `<Up>` `<C-k>`           | previous result                        |
| `<CR>`                             | open                                   |
| `<C-s>` / `<C-v>` / `<C-t>`        | open in a split / vsplit / tab         |
| `<C-q>`                            | send all results to the quickfix list  |
| `<C-d>` / `<C-u>`                  | scroll the preview                     |
| `<C-p>`                            | toggle the preview                     |
| `<C-h>`                            | include / leave out hidden files (files, grep) |
| `<C-z>`                            | maximize the preview                   |
| `<C-f>` `<C-g>` `<C-b>` `<C-l>`    | switch to files / grep / buffers / lines |
| `<C-c>`                            | close                                  |

Normal mode only:

| Key            | Does                    |
| -------------- | ----------------------- |
| `j` / `k`      | next / previous result  |
| `gg` / `G`     | first / last result     |
| `<Esc>` `q`    | close                   |

So `<Esc>` twice closes from insert mode, `<C-c>` closes at once.

Typing a **prefix** as the first character switches mode: `>` grep, `#`
buffers, `/` lines, `:` commands; **Backspace on the empty prompt goes back** to the default
mode (files). The prompt shows the mode's icon, and its placeholder shows the
way in (`> grep · # buffers · / lines · : commands`) or back (`⌫ files`). The query is kept
when switching.

Grep and line results open at the exact line and column; buffers switch to
the buffer.

The list modes are read when first shown, then searched like files:

| Mode       | Lists                                              | Preview                                        | `<CR>` |
| ---------- | -------------------------------------------------- | ---------------------------------------------- | ------ |
| `recent`   | files used before, anywhere: Seek's frecency, then `v:oldfiles` | the file                          | opens it (also split / vsplit / tab) |
| `commands` | user commands (with what they run), then built-ins | where it was defined, or its `:help`           | runs it; one that takes arguments waits in the cmdline |
| `keymaps`  | every mode's mappings, the buffer's own first      | where it was defined, or `:verbose map`        | types its keys (normal mode; visual ones reselect first) |
| `help`     | every `doc/tags` on the runtimepath                | the help file, at the tag                      | `:help` (split / vsplit / tab) |
| `projects` | the roots (by abstract-root) of the files used, most used first | the root's entries                 | `:tcd` there and search its files (`<C-t>`: in a new tab) |

Neovim is read through neovim-rs (its C API) wherever it has the call;
keymaps come through Lua, which keeps their descriptions.

**References** asks the language servers attached to the buffer for the
references to the symbol under the cursor (`textDocument/references`, the
declaration included) and lists them like grep matches — `path:line:col`,
then the line — searched like the other lists once the servers answer. The
reference under the cursor itself is left out (only that one: others on the
same line stay). One reference left: Seek closes and jumps to it. None (or
no server that finds references, or a server error): it closes and says so.
An answer arriving after that Seek window was closed, or switched away from
references, is dropped.

A result in the file already in the window (a reference, a grep match) is
jumped to without `:edit` — so unsaved changes don't get in the way — and
`<C-o>` goes back.

**Lines** searches the current buffer when it holds a file (or a help page).
From a special buffer — a dashboard, a terminal, a file tree — it searches
the file buffer you used last instead (starting on the line you were on);
results show lines without their indentation.

## Query syntax (files, buffers, lines)

Words separated by spaces must all match.

| Term     | Matches                |
| -------- | ---------------------- |
| `abc`    | fuzzy: a…b…c in order  |
| `'abc`   | exact substring        |
| `^abc`   | starts with            |
| `abc$`   | ends with              |
| `!abc`   | does not contain       |

Smart case: a term with an uppercase letter is case-sensitive. Grep is a
literal, smart-case search by default (set `grep.regex = true` for regular
expressions).

## What Seek remembers

Seek keeps what it learns in Abstract's SQLite database
(`stdpath("data")/data/abstract.db`), so results get better the more you use
it:

- **Frecency.** Every file you enter in Neovim (from Seek or not) counts as a
  visit; a visit's weight halves every two weeks. Files you use often and
  recently rank higher, and an empty Files query lists them first. The bonus
  is capped, so it settles close calls but never buries a clearly better
  match.
- **Learned picks.** Opening a file for a query remembers that pair (per
  project): the same query — or the start of it, while you type — puts that
  file first next time.
- **Instant file list.** Each project's file list is cached; the next open
  shows it at once while a fresh walk runs, then swaps in the fresh list.
- **Query history.** Queries that led somewhere (opened a result or filled the
  quickfix list) are kept per mode: `<C-Up>` / `<C-Down>` walk back and
  forward through them, and `<C-Down>` past the newest gives back what you
  typed.

Visits and picks unused for 120 days are forgotten; history keeps 200 queries
per mode and the cache 30 projects. If the database can't be opened, Seek
works as before, without any of this.

## Previews of any size

The preview never reads a whole file. It loads the lines in view plus five
more, then a page more whenever scrolling (the wheel, `<C-d>`, a grep match
further down) nears the end of what is loaded. A 1 GiB log previews in the
time a small file does.

- Lines longer than 1000 bytes are cut (`…`), and one load reads at most
  4 MiB: a minified file that is one endless line stops there, with a note.
- Holding a key through the results previews only where it stops
  (`debounce_ms`); a single move previews at once.
- Media decodes only once the selection rests on it for 50 ms; big files
  (8 MiB+) wait `media_delay_ms` (3 s). Media passed over is never loaded,
  and moving on stops a decode in progress (`ffmpeg`, ImageMagick… are
  killed).
- Decoded pictures stay in memory for 30 seconds after they were last shown
  (128 MiB at most): going back to one shows it at once, with no wait.
- Images over `media_thumbnail_above` are never decoded whole: they show a
  thumbnail — a file manager's (`~/.cache/thumbnails`, if still fresh), else
  one made by `vipsthumbnail` or ImageMagick (which decode JPEGs at a
  fraction of their size), else the one a camera put in the EXIF data.
- Videos and PDFs have no size limit (`ffmpeg` reads one frame, `pdftoppm`
  one page) and use a file manager's cached thumbnail when there is one.
- An open buffer previews its current text, loaded the same way.

## Configuration

Every option is optional:

```lua
require("seek").setup({
    layout = {
        width = 0.8,                 -- of the editor
        height = 0.8,
        preview_ratio = 0.5,         -- width share of the preview (0.5: half and half)
        min_width_for_preview = 100, -- hide the preview in narrower editors
        preview = true,              -- show it initially
        backdrop = 45,               -- how much of the editor shows through behind (0–100)
        scroll_latch_ms = 200,       -- a scroll stays on the list / preview it started on until it pauses this long (0: off)
    },
    modes = { "files", "grep", "buffers", "lines" }, -- enabled, in this order
    default_mode = "files",
    prefixes = { grep = ">", buffers = "#", lines = "/" }, -- "" disables one
    page_size = 200,                 -- results loaded at a time; more load as you scroll
    files = {
        hidden = false,              -- include dotfiles
        follow = false,              -- follow symlinks
        gitignore = true,            -- honour .gitignore / .ignore / git excludes
        exclude = {},                -- extra globs, e.g. { "*.lock", "target/" }
        cache = true,                -- show the last walk's file list at once
    },
    ranking = {
        frecency = true,             -- rank files you use often and recently
        learn = true,                -- rank files picked before for the query
    },
    history = true,                  -- remember queries (<C-Up>/<C-Down>)
    grep = {
        regex = false,
        hidden = false, follow = false, gitignore = true, exclude = {},
        max_results = 10000,
        max_filesize = 1048576,      -- bytes; bigger files are skipped
        debounce_ms = 80,
    },
    preview = {
        max_lines = 100000,          -- the most lines one preview loads (a screenful at a time)
        debounce_ms = 40,            -- moving faster than this (a held key): preview where it stops
        line_numbers = false,
        -- Images (png, jpg, gif, webp, bmp, tiff, ico), video frames (with
        -- ffmpeg) and PDF pages (with pdftoppm or mutool) shown as pictures, in
        -- kitty / Ghostty (not tmux) with termguicolors. Abstract turns it on.
        media = false,
        media_delay_ms = 3000,       -- media of 8 MiB or more waits this long on the selection (smaller: 50 ms)
        media_thumbnail_above = 33554432, -- bigger images show a thumbnail, not decoded (32 MiB)
    },
    start_insert = true,             -- open the prompt in insert mode
    backspace_to_default = true,     -- <BS> on an empty prompt: back to default_mode
    on_reopen = "toggle",            -- opening it again while open: "toggle" (close) | "keep"
    -- Each action takes a key or a list of keys; `false` unbinds it.
    -- Actions: next prev first last open split vsplit tab quickfix close
    -- preview_down preview_up toggle_preview toggle_hidden maximize history_prev history_next
    -- files grep buffers lines
    keys = {                         -- insert and normal mode
        next = { "<Tab>", "<Down>", "<C-j>", "<C-n>" },
        prev = { "<S-Tab>", "<Up>", "<C-k>" },
        open = "<CR>", split = "<C-s>", vsplit = "<C-v>", tab = "<C-t>",
        quickfix = "<C-q>", close = "<C-c>",
        preview_down = "<C-d>", preview_up = "<C-u>",
        toggle_preview = "<C-p>", toggle_hidden = "<C-h>", maximize = "<C-z>",
        history_prev = "<C-Up>", history_next = "<C-Down>",
        files = "<C-f>", grep = "<C-g>", buffers = "<C-b>", lines = "<C-l>",
    },
    normal_keys = {                  -- normal mode only
        next = "j", prev = "k", first = "gg", last = "G", close = { "<Esc>", "q" },
    },
})
```

`setup()` applies the table over the current options: fields you give
replace, the rest stay. From Rust, `wp_seek::setup(Config)` takes the
whole config (Abstract passes its own there; `require("seek").setup{}`
adds yours on top).

Keys are buffer-local mappings on the prompt, so any `lhs` works (`<M-x>`,
`<leader>…` in normal mode). In most terminals `<C-m>`/`<C-i>`/`<C-[>` are the
same keys as `<CR>`/`<Tab>`/`<Esc>`.

## Highlights

All link to standard groups by default (`default = true`, so yours win):
`SeekMode` (Title), `SeekDir` (Comment), `SeekLnum`
(LineNr), `SeekCount` (Comment's colours, not italic), `SeekModified` (WarningMsg). The preview's
line and matches use ab-nui's `AbNuiCodeLine` (CursorLine) and
`AbNuiCodeMatch` (Search); matched characters in the results are
`AbNuiMatch` (Special) — on the selected row, the bar's complementary
colour; the dimmed background is
`AbNuiBackdrop`.

## The picker (`vim.ui.select`)

Seek also has a filterable list for other code to use: `wp_seek::Picker`, a
prompt over a list that narrows as you type, with Seek's fuzzy matching (the
query syntax above), the best matches first and the matched characters
highlighted. `<Down>`/`<C-n>`/`<C-j>`/`<Tab>` and `<Up>`/`<C-p>`/`<C-k>`/`<S-Tab>`
move, `<CR>` chooses, `<Esc>`/`<C-c>` cancel; a click selects, a double click
chooses.

`wp_seek::register_ui_select()` installs it as `vim.ui.select` (Abstract does,
so session pickers, code actions and the like can be filtered). A caller that
gives a `preview_item` (`:h vim.ui.select()`) gets its buffer shown below the
list, for the item selected; `<C-d>`/`<C-u>` scroll it. From Rust, that is
`Picker::preview`.

```rust
use wp_seek::{Picker, PickerOptions};
use wp_ui::widget::MenuItem;

Picker::new(vec![MenuItem::new("first", 1), MenuItem::new("second", 2)], PickerOptions::default())
    .open(|choice| { /* Some(value), or None when cancelled */ })?;
```

The matcher itself is public: `wp_seek::fuzzy::Pattern::parse(query)` with
`score(text, &mut Scratch)` and `positions(text)`; `wp_seek::rank(labels, query)`
orders labels best first.

## Layout of the code

| File          | What                                                         |
| ------------- | ------------------------------------------------------------ |
| `lib.rs`      | `:AbstractSeek`, `require("seek")`, setup                    |
| `session.rs`  | one open window: state, searches, widget tree, actions       |
| `engine.rs`   | background threads: matcher, ranking, file walker, grep      |
| `store.rs`    | what Seek remembers, in SQLite: visits, picks, history, file lists |
| `fuzzy.rs`    | fzf-style matcher and query syntax (public: `wp_seek::fuzzy`) |
| `picker.rs`   | `Picker`: a list narrowed by typing, on ab-nui's widgets     |
| `ui_select.rs`| `vim.ui.select` as a `Picker`                                |
| `sources.rs`  | the list modes: what each lists, previews and does           |
| `lsp.rs`      | the references mode: asking the language servers             |
| `preview.rs`  | what a result shows (file, buffer, line), into a `CodeView`  |
| `actions.rs`  | opening results, quickfix                                    |
| `config.rs`   | options                                                      |
| `nvim.rs`     | what Seek asks Neovim (buffers, filetype, jumps, quickfix)   |

All of the UI — the modal window, frame, prompt, list, preview, icons — comes
from ab-nui (`Surface`, `Frame`, `BufferInput`, `List`, `CodeView`, `icons`).
