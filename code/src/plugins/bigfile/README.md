# Bigfile

Opens big files without the features that make Neovim slow on them.

## What it does

A file is big when it is **bigger than 5 MiB**, or when its lines are
**longer than 1000 bytes on average** (minified code: one huge line is as
slow as a huge file). A big file gets the filetype `bigfile` instead of its
own, so:

- no treesitter, no language server, no filetype plugin attach to it (none
  of them knows `bigfile`);
- its window drops folding (`foldmethod=manual`), the status column and
  conceal (`conceallevel=0`);
- matching parens give up at once (`b:matchparen_timeout` and
  `b:matchparen_insert_timeout` of 1 ms) — in that buffer only, where
  `:NoMatchParen` would turn them off everywhere;
- completion is off (`b:completion = false`, which blink reads);
- `b:minianimate_disable` is set;
- it keeps plain syntax highlighting for its real filetype (`syntax`), which
  is cheap.

A notification titled "Big File" says which file it was.

## How it works

- A `vim.filetype.add` rule matches every file and answers `bigfile` for big
  ones — nothing for the rest, so the other rules decide as before. Only the
  file the buffer holds is measured (`getfsize`), with the buffer's line
  count for the average.
- On `FileType bigfile` (augroup `ABSTRACT_BIGFILE`) the window and buffer
  are set up as above; once the event is over, `syntax` is set to what
  `vim.filetype.match` says the file would be (the rule stays out of that
  question).
- Reloaded (`:edit`, `:checktime`), the file is measured again: still big,
  it stays `bigfile`.

## Using it

There are no commands: once set up, it applies to every file opened.
Abstract calls `wp_bigfile::setup(Config::default())` at startup, before
any file is read.

```rust
use wp_bigfile::Config;

wp_bigfile::setup(Config {
    size: 5 * 1024 * 1024, // bytes
    line_length: 1000,     // average bytes per line
    notify: true,          // say so when a big file is opened
});

assert!(wp_bigfile::is_big(6 << 20, 100, &Config::default()));
```

## Layout of the code

| File        | What                                                     |
| ----------- | -------------------------------------------------------- |
| `detect.rs` | `is_big`: telling a big file (pure, tested)              |
| `setup.rs`  | the filetype rule, and what a big file turns off         |
| `config.rs` | options                                                  |
| `lib.rs`    | the modules and re-exports                               |
