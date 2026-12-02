# Root

Finds the project a file belongs to — a monorepo, a workspace, a repository,
a single package — and keeps Neovim's working directory there, so Seek, the
terminal, `:make` and friends all start from the right place.

It replaces penvim's rooter, which went to the *nearest* directory with any
marker: in a monorepo that is the inner package, not the project.

## How a root is found

Climbing from the file's directory, each directory is sorted by what it holds;
the nearest of each kind is a candidate:

| kind      | markers |
| --------- | ------- |
| explicit  | `.__nvim__.lua`, `.root`, `.project-root` — "the root is here" |
| vcs       | `.git` (directory, or file: submodule / worktree), `.hg`, `.jj`, `.svn`, `.bzr`, `_darcs`, `.pijul`, `.fslckout` |
| workspace | `pnpm-workspace.yaml`, `turbo.json`, `nx.json`, `lerna.json`, `rush.json`, `.moon/`, `go.work`, `settings.gradle(.kts)`, `WORKSPACE(.bazel)`, `MODULE.bazel`, `pants.toml`, `.buckconfig`, `melos.yaml`, `*.sln` — and by content: `Cargo.toml` with `[workspace]`, `package.json` with `"workspaces"`, `deno.json(c)` with `"workspace"`, `pyproject.toml` with `[tool.uv.workspace]` / `[tool.hatch.workspace]`, `pom.xml` with `<modules>` |
| package   | `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml`, `setup.py`, `Gemfile`, `composer.json`, `pom.xml`, `build.gradle(.kts)`, `mix.exs`, `pubspec.yaml`, `build.zig`, `Package.swift`, `flake.nix`, `*.csproj`, `*.cabal`, … |

- The climb **stops at the nearest repository**: markers above it belong to
  something else (a submodule is its own project).
- **`$HOME` and `/` are never roots**, and the climb never goes above `$HOME`
  (a dotfiles repository in `~` doesn't swallow everything).
- Files every subdirectory may have (`CMakeLists.txt`, `Makefile`,
  `meson.build`, `tsconfig.json`) are not markers: the nearest one is rarely
  the project.

Then `scope` picks the root (an explicit marker always wins):

| scope            | order                                   |
| ---------------- | --------------------------------------- |
| `repo` (default) | explicit → vcs → workspace → package    |
| `workspace`      | explicit → workspace → vcs → package    |
| `package`        | explicit → package → workspace → vcs    |

The repository is the project: a workspace inside it is part of it. In
Abstract, every file roots at the repository — `code/` is a Cargo workspace
next to the repo's flake and docs, not the project. Workspaces and packages
decide only where there is no repository (or with another `scope`).

To root part of a big repository on its own, put a `.root` file there, or use
`scope = "workspace"`.

What a directory holds is cached and checked against its mtime and the
mtimes of the manifests whose content decided it: entering a buffer costs a
few `stat`s, and adding `[workspace]` to a `Cargo.toml` is noticed at once.

## Using it

- `:AbstractRoot` — the root for the current file and every candidate
- `:AbstractRoot cd` — go there now (also with `auto_cd = false`)
- `:AbstractRoot refresh` — forget the cache and look again
- `b:project_root` — the buffer's root (for statuslines), or unset

```lua
require("root").get()                            -- the root, or nil
require("root").get({ buf = 12, scope = "repo" })
require("root").info()  -- { root, kind, marker, explicit, workspace, vcs, package }
require("root").cd()
```

From Rust: `wp_root::root_of(path)`, `cd()`, `refresh()` and `info()`.

## Configuration

```lua
require("root").setup({
    auto_cd = true,              -- follow the current file's project
    scope = "repo",              -- "repo" | "workspace" | "package"
    cd = "global",               -- "global" (:cd) | "tab" (:tcd) | "window" (:lcd)
    fallback = "keep",           -- no project: "keep" the cwd | "file_dir"
    markers = {                  -- added to (and checked before) the built-in ones
        explicit = {}, workspace = {}, package = {},
    },
    exclude = {},                -- directories whose files never move the cwd, e.g. { "/nix/store" }
    ignore_filetypes = { "gitcommit", "gitrebase" },
    notify = false,              -- say so when the cwd changes
})
```

`setup()` applies the table over the current options: fields you give
replace, the rest stay. From Rust, `wp_root::setup(Config)` takes the
whole config (Abstract passes its own there; `require("root").setup{}`
adds yours on top).

- **Starting Neovim** roots the session: `nvim` in `code/` (dashboard, no
  file) moves to the repository, like opening a file there would.
- **Entering a buffer** moves the cwd only for files: terminals, help,
  scratch buffers and `scheme://` buffers (fugitive, oil) leave it alone.
- **`:AbstractRoot`, `cd`, `get()` and `info()`** on a buffer that is not a
  file look from the cwd instead.
- The `:cd` fires `DirChanged` as usual.

## Layout of the code

| File        | What                                                  |
| ----------- | ----------------------------------------------------- |
| `detect.rs` | markers, the climb, scopes, the cache (pure Rust, tested on real trees) |
| `lib.rs`    | the autocmd, `:AbstractRoot`, `require("root")`       |
| `config.rs` | options                                               |
