# abspm — Abstract's plugin manager

Plugins are declared in Lua spec files, lazy.nvim's format, each one
self-contained:

```lua
local spec = {
    "saghen/blink.cmp",
    version = "1.*",
    lazy = { event = { "InsertEnter", "CmdlineEnter" } },
    dependencies = {
        "xzbdmw/colorful-menu.nvim",                          -- a name or "owner/repo"
        { "L3MON4D3/LuaSnip", build = "make", opts = {} },    -- a full spec, configured right here
    },
}
spec.opts = { … }
return spec
```

abspm reads the declaration (the file's first table) straight from the
source at startup, without running Lua; the file runs only when its plugin
(or a nested dependency configured in it) loads. Declaration fields are
written out (strings, numbers, booleans, tables of them); `keys` (mappings
with Lua right-hand sides) and `cond` (a function) may be code and are
evaluated on their own at startup.

### Laziness: `lazy`

A plugin loads at startup unless it is lazy, and everything about laziness
is in one field:

```lua
lazy = true,                    -- lazy: loads when required, or with what depends on it
lazy = {                        -- lazy, and also loads on any of these:
    event = "InsertEnter",      -- or a list; also `events`. "BufEnter *.md", "User X",
                                -- "VeryLazy" (after startup), "LazyFile" (a file read/created/written)
    ft = { "lua", "rust" },     -- a buffer gets that filetype
    cmd = "Foo",                -- :Foo runs or is completed (then runs as typed); also `cmds`
    keys = { "gc" },            -- pressed (then replayed); or a which-key style list with rhs/modes/desc
    file = "*.rs",              -- a matching file is opened/created; also `files`
    lsp = "rust_analyzer",      -- that language server attaches
    root = "Cargo.toml",        -- the cwd/current file is in a project with it; also `roots`
    enable = false,             -- optional: load at startup after all, triggers kept
},
```

Triggers outside `lazy` are an error. In Rust: `.lazy(true)` or
`.lazy(Lazy::new().event(&["InsertEnter"]).ft(&["lua"]))`.

### Dependencies

As in lazy.nvim: `dependencies` lists names, `"owner/repo"`, or full specs
(with their own `lazy`, `build`, `opts`, `config`, `dependencies`, …). They
load before the plugin; one only named or nested here loads with it unless it
says otherwise. A nested spec's `opts`/`config` run when it loads. In Rust:
`.deps(&["name"])`, or `.dependency(plugin("owner/repo").lazy(true))`.

Fields: `[1]` (source), `url`, `dir`, `name`, `branch`, `tag`, `commit`,
`version`, `lazy`, `priority`, `enabled`, `cond`, `dependencies`, `build`
(`":Cmd"` or shell), `main`; then `init`, `opts`, `config` (run on load).

Plugins can also be declared — and configured — in Rust, alone or next to
the Lua files: one type per plugin, implementing `PluginConfig`:

```rust
pub struct MiniIcons;

impl PluginConfig for MiniIcons {
    fn spec() -> Spec {
        plugin("nvim-mini/mini.icons").lazy(true)
    }

    // Optional: configure it in Rust once it has loaded.
    fn setup(plugin: Loaded<'_>) -> Result<(), String> {
        Ok(())
    }
}
```

Abstract lists its plugins with the editor's `registry!` macro (Lua paths are
read at build time, so a wrong path is a compile error):

```rust
registry! {
    "configs/blink.lua",
    "configs/markview.lua" { MAPPING_SET: MAPPING.set_map_str(Key::Markview) },
    configs::MiniIcons,
}
```

which builds a `Registry` (`.lua(chunk)`, `.load(MiniIcons)`, `.spec(plugin(…))`).

Sources: `owner/repo` (GitHub), `gitlab:group/repo`, `codeberg:owner/repo`,
`sourcehut:~user/repo`, `bitbucket:owner/repo`, or any git URL
(`https://…`, `ssh://…`, `git@host:…`, `file://…`) — in Rust and in Lua specs.

## Startup

1. Resolve the graph (names, dependencies, laziness, priority order). Pure Rust.
2. Reset 'runtimepath'/'packpath' to the minimum; turn off Neovim's own plugin
   loading (abspm sources scripts itself, in order).
3. `stat` each plugin directory; clone what is missing, in parallel, and wait.
   When everything is installed, no git process runs.
4. Arm lazy plugins: one autocommand per event (the event is re-fired for the
   autocommands a plugin defines while loading, with the same buffer and data),
   one stub per command and key (re-run / replayed after loading), and a
   last-resort `require` hook for their Lua modules (exact module file only).
5. Load eager plugins, highest priority first; then `after/plugin`.
6. `User VeryLazy` once Neovim has entered.

## Revisions (from Neovim 0.12's `vim.pack`)

Partial clones (`--filter=blob:none`), detached checkouts of the resolved
revision (default branch, branch, tag, commit, or the newest release in a
semver range). Updates are fetched and shown first, and applied only when
you say so.

## Lockfile: `abspm.lock`

TOML in Cargo.lock's spirit, one block per plugin, sorted, one field per line:

```toml
version = 1

[[plugin]]
name = "blink.cmp"
source = "https://github.com/saghen/blink.cmp.git"
follows = "1.*"
branch = "main"
commit = "78336bc89ee5365633bcf754d93df01678b5c08f"
```

Installs check out `commit`. `source` and `follows` record what the spec
said when it was locked: a spec moved to a fork is not given the old
commit, and one following another version is flagged in `:Abspm`. A
lazy.nvim `plugin-lock.json` beside it is imported once.

## `:Abspm`

The window lists every plugin (state, what loaded it, version, load time);
the bottom panel shows a running operation's progress and the selected
plugin's details (state, followed version, locked and checked-out commit,
dependencies, triggers, errors, pending update commits).

Lowercase keys act on the selected plugin, uppercase on all:

| plugin | all | does                                                   |
| ------ | --- | ------------------------------------------------------ |
| `u`    | `U` | fetch and list new commits (nothing changes yet)       |
| `a`    | `A` | apply the updates found                                |
| `i`    | `I` | install                                                |
| `r`    | `R` | back to the lockfile's commit                          |
| `b`    | `B` | rerun the build                                        |
| `x`    |     | uninstall (asks; it comes back unless removed from the registry) |
|        | `S` | sync: install missing, update everything to the newest allowed revision, write the lockfile (no review) |
|        | `X` | delete directories no plugin owns (asks)               |
| `l`    |     | load now                                               |
| `gx`   |     | open the repository                                    |
| `J`/`K`, `<C-d>`/`<C-u>` | | scroll the details                      |
| `s`, `q` |   | sort by load time, close                               |

Commands: `:Abspm [install|update|restore|build|load|uninstall] [plugins…]`,
`:Abspm sync`, `:Abspm clean`, `:Abspm profile`.

A deleted plugin directory is reinstalled at the next startup (at its locked
commit). Deleted while Neovim runs, it shows as missing in `:Abspm`; `I` or
`S` installs it again. `:Abspm!` skips the confirmation
(uninstall, clean).

From Lua: `require("abspm")` has `load(name)`, `loaded(name)`, `plugins()`
and `stats()`. `User AbspmLoad` fires (data `{ name }`) after each load.
