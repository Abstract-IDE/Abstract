# Bufdelete

Deletes buffers without closing the windows that show them, so the layout
stays as it is.

## Using it

| Key          | Mode   | Does                                        |
| ------------ | ------ | ------------------------------------------- |
| `<M-q><M-q>` | normal | delete the current buffer                   |
| `<M-q><S-q>` | normal | delete every listed buffer but the current one |

The keys are Abstract's. The same, and more:

- `:AbstractBufDelete [current | other | all]` — `current` when left out;
  with `!`, unsaved changes are thrown away without asking
- `require("bufdelete").delete({ buf = 0, force = false, wipe = false })` —
  a buffer number alone works too (`delete(7)`); `0` is the current buffer
- `require("bufdelete").other(opts)`, `.all(opts)`

From Rust: `wp_bufdelete::setup()` registers the command and the Lua module;
`wp_bufdelete::delete(Opts)`, `other(Opts)` and `all(Opts)` do the work.

## How it works

- **Each window showing the buffer gets another one first**: its alternate
  buffer (`#`) when that is listed; otherwise the listed buffer used most
  recently; otherwise a new empty buffer. Then the buffer is deleted
  (`:bdelete!`), or wiped (`:bwipeout!`) with `wipe`.
- **Unsaved changes ask first**: `Save changes to "name"?` — Yes writes it
  and deletes, No deletes without saving, Cancel (or `<Esc>`, `<C-c>`) keeps
  it. `force` (`!`) skips the question and discards the changes.
- **`other` and `all`** go through the listed buffers one at a time, each as
  above — a modified one asks, and Cancel keeps just that one. A buffer an
  autocommand removed meanwhile is skipped.

Errors are shown in a notification titled "Bufdelete".

## Layout of the code

| File        | What                                                     |
| ----------- | -------------------------------------------------------- |
| `delete.rs` | `delete`, `other`, `all`: replacing the buffer in its windows, asking, deleting |
| `setup.rs`  | `:AbstractBufDelete`, `require("bufdelete")`             |
| `lib.rs`    | the modules and re-exports                               |
