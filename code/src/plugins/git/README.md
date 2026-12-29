# Git

What changed in a file since it was last staged, beside its lines: go through
the changes, stage them, or throw them away. And who changed what.

```
│ 12  let a = 1;        added, or changed
_ 13  let b = 2;        lines are gone below
```

## Using it

The keys are Abstract's; `:AbstractGit <command>` and `require("git")` have the
same.

| Key                 | Command        | Does                                            |
| ------------------- | -------------- | ----------------------------------------------- |
| `]c`, `[c`          | `next`, `previous` | go to the next change, or the one before (in a diff, Neovim's own) |
| `<Leader>vp`        | `preview`      | show what the change took out and put in        |
| `<Leader>vs`        | `stage`        | stage the change; one that is staged: unstage it |
| `<Leader>vr`        | `reset`        | put the change back to how it is staged         |
| `<Leader>vS`, `vU`  | `stage_file`, `unstage_file` | the whole file                    |
| `<Leader>vR`        | `reset_file`   | the whole file; `u` undoes it                   |
| `ih`                | `select`       | the change, as a text object                    |
| `<Leader>vb`        | `blame`        | the commit that last changed the line           |
| `<Leader>vB`        | `blame_file`   | who changed each line, beside the file          |
| `<Leader>vt`        | `line_blame`   | who changed the line, after it, as the cursor rests |
| `<Leader>vf`        | `diff [rev]`   | the file beside how it is staged, or was at `rev` |
| `<Leader>vl`        | `list`         | every change in the repository, in the quickfix list |
|                     | `show [rev]`   | a commit                                        |
|                     | `toggle`       | all of it on or off                             |

- With lines selected (or a range), `stage` and `reset` take only the changed
  ones among them.
- `<Leader>vp` and `<Leader>vb` again go into the popup; there `q` closes it,
  and `<CR>` on a commit shows all of it. Beside the file too.
- What is staged is what the buffer has, saved or not.
- Fainter signs are what is staged and not committed.
- What is staged, committed or checked out elsewhere (a terminal, lazygit)
  shows here at once.

From Rust there is a function for each, and `wp_git::status(buf)`: the branch,
and how many lines were added, changed and removed. From Lua,
`require("git").status(buf)`. When something in a repository changes, the
`User AbstractGitChanged` event fires, its `.git` as the data.

## Options

`wp_git::setup(Config)`, or from Lua, over the current ones:

```lua
require("git").setup({
  signs = {                 -- one or two cells each; "" for none
    add = "│", change = "│", delete = "_", topdelete = "‾",
    changedelete = "~", untracked = "┆",
  },
  staged_signs = true,
  untracked = false,        -- signs in files git doesn't have
  priority = 6,             -- of the signs
  update_ms = 100,          -- after the last change of the text
  max_lines = 40000,        -- no signs in longer files
  line_blame = false,       -- who changed the cursor's line, after it
  line_blame_delay_ms = 1000,
  line_blame_format = "{author}, {time} - {summary}",   -- and {sha}
})
```

Highlight groups: `AbstractGitAdd`, `Change`, `Delete`, `Untracked`,
`StagedAdd`, `StagedChange`, `StagedDelete`; in the preview `AddedLine`,
`RemovedLine`, `AddedText`, `RemovedText`; `Blame`, `Sha`, `Author`, `Date`
(each after `AbstractGit`).

## Inside

| File          | What                                                         |
| ------------- | ------------------------------------------------------------ |
| `repo.rs`     | what git has of a file, and staging (no Neovim)              |
| `text.rs`     | lines, and the file's format: line ends, encoding (no Neovim) |
| `hunks.rs`    | signs, finding a hunk, taking some of its lines (no Neovim)  |
| `blame.rs`    | reading `git blame` (no Neovim)                              |
| `files.rs`    | the files followed, compared after each change               |
| `watch.rs`    | changes made elsewhere                                       |
| `draw.rs`     | the signs                                                    |
| `actions.rs`  | going, staging, resetting, the preview, the list             |
| `annotate.rs` | blame: after the line, in a popup, beside the file           |
| `view.rs`     | the diff, and commits                                        |
| `popup.rs`    | the popup by the cursor                                      |

Staging writes the file, with the change in it, to the index: no patch is made
that might not apply. When the index changed in the meantime, it is read again
first.
