# Notifier

`vim.notify` as toasts in the top-right corner, and a history of every
notification. Built on ab-nui's toast stack, so other plugins' toasts share
the same corner.

## What it looks like

- **The icon and title on the top border**, both in the level's colour
  (`AbstractNotifierError`, `…Warn`, `…Info`, `…Debug`, `…Trace`, linked to
  the diagnostic colours, `Debug` and `Comment`).
- **As wide as its longest line**, at least 40 cells and at most 40% of the
  editor; long lines wrap. At most 60% of the editor tall: what doesn't fit
  is cut, and the bottom border says ` ↓ N lines `.
- **Markdown highlighting**: `code` and **bold** are coloured as such; the
  markup itself stays (nothing of a message is hidden — `[LSP]` keeps its
  brackets, a traceback its `*` and `_`).
- **Errors on top**: the stack is ordered by level, then oldest first — a
  new notification goes below those of its level already showing.
- **Gone 3 seconds after it is shown**, unless the command line is in use:
  then it stays until you leave it. One waiting for room in a full column
  isn't timed out before it shows.

## Using it

| Key          | Mode   | Does                     |
| ------------ | ------ | ------------------------ |
| `<Leader>Ln` | normal | the notification history |

- `:AbstractNotifier history` — the history window (again: closes it)
- `:AbstractNotifier dismiss` — dismiss every notification showing
- `vim.notify(msg, level, opts)` — what plugins call
- `require("notifier").notify(msg, level, opts)` — the same; returns the id
- `require("notifier").hide(id)` — dismiss one; without an id, all
- `require("notifier").history()` — the history window
- `require("notifier").get_history()` — the records: `{ id, level, title,
  icon, msg, added }` (oldest first; `added` in seconds since the epoch)

`msg` is a string or a list of lines; `level` a `vim.log.levels` number or
a name (`"warn"`). `opts` takes what nvim-notify takes, and more:

| Option    | Does                                                           |
| --------- | -------------------------------------------------------------- |
| `title`   | the title on the border                                        |
| `icon`    | instead of the level's icon                                    |
| `timeout` | ms to stay; `0` or `false`: until dismissed; `true`: the default |
| `id`      | show it in place of the notification with this id, if that one is still showing (else a new one, with this id) |
| `replace` | the same as `id` (nvim-notify's name; a record with an `id` works) |
| `keep`    | a function: while it returns `true`, the notification stays    |
| `history` | `false`: left out of the history                               |

What Neovim itself says (`:echo`, errors, a command's output) comes here
through the messages plugin (`src/plugins/messages`).

A notification sent from a fast event (a libuv callback), or while windows
can't be made (a text lock), is shown on the main loop, right after.

## Language servers

What a server is busy with (indexing, checking) has one notification per
server, a line for each task and its name, for as long as it takes: plain text
in the bottom-right corner (`AbstractNotifierPlain`). Tasks that end within
`lsp_progress_delay_ms` aren't shown. Dismissed, it stays away until the
server is done. They aren't kept in the history.

## The history

Every notification, oldest at the top, each as `time icon LEVEL title
message` — later lines of a message lined up under its first. Plain text:
no markdown here (a stray backtick in one message would pair with the next
one's). The cursor
starts on the newest. `q` or `<Esc>` closes it, and so does leaving it.
At most 1000 are kept; a notification shown again with the same id is
updated where it is.

## Options

From Rust, `wp_notifier::setup(Config)`; Abstract uses the defaults.

| Field             | Default          | What                                             |
| ----------------- | ---------------- | ------------------------------------------------ |
| `timeout_ms`      | `3000`           | how long a notification stays                    |
| `min_width`       | `40`             | the least width of the text (cells)              |
| `max_width`       | `0.4`            | the most of the editor's width                   |
| `max_height`      | `0.6`            | the most of the editor's height                  |
| `padding`         | `1`              | cells of space left and right of the text        |
| `level`           | `Level::Trace`   | lower levels are only kept in the history        |
| `icons`           | Nerd Font glyphs | each level's icon                                |
| `keep_in_cmdline` | `true`           | stay past the timeout while the command line is in use |
| `date_format`     | `"%R"`           | the history's times (`strftime`)                 |
| `more_format`     | `" ↓ {} lines "` | the bottom border when lines are cut (`None`: nothing) |
| `markdown`        | `true`           | highlight toasts as markdown (nothing hidden)    |
| `history_size`    | `1000`           | notifications kept                               |
| `lsp_progress`    | `true`           | show what the language servers are busy with     |
| `lsp_progress_delay_ms` | `300`      | what they do in less time isn't shown            |

`wp_notifier::notify(Notification)` shows one from Rust; `hide`,
`hide_all` and `show_history` are the rest.

## Layout of the code

| File          | What                                                       |
| ------------- | ---------------------------------------------------------- |
| `notifier.rs` | showing a notification: its toast, replacing by id, dismissing |
| `history.rs`  | the records, and the history's rows (pure, tested)         |
| `progress.rs` | the language servers' progress                             |
| `view.rs`     | the history window                                         |
| `setup.rs`    | `vim.notify`, `require("notifier")`, `:AbstractNotifier`, highlights |
| `config.rs`   | options                                                    |
| `level.rs`    | levels: from `vim.log.levels` and names, their colours     |
| `lib.rs`      | the modules and re-exports                                 |
