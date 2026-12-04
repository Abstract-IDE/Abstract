//! Abstract's plugins.
//!
//! Most are declared in their own Lua spec file in `configs/` (lazy.nvim's
//! format: `"owner/repo"`, `lazy`, `event`, `ft`, `cmd`, `keys`,
//! `dependencies`, …, then `opts`/`config`). abspm reads each declaration
//! from the file at startup without running it; the file runs only when its
//! plugin loads. The `--[[@rs $VAR ]]` markers in a file are filled from the
//! arguments given here.
//!
//! The rest are declared in Rust, in `configs/*.rs`: each a type
//! implementing `PluginConfig` (its spec, and its setup when it is configured
//! in Rust). Each `.lua` path is read when building: a wrong one is a
//! compile error (and rust-analyzer flags it as you type).
//!
//! Every plugin loads at startup unless it is marked lazy; a lazy one loads
//! on its triggers, with whatever depends on it, or when its Lua is
//! `require`d.

use wp_abspm::Registry;

use super::configs;
use crate::core::keymaps::{Key, MAPPING};
use crate::utils::constants;
use crate::{lua_section, registry};

pub fn plugins() -> Registry {
    // which-key lists snacks' keys once both are up (see init.rs).
    MAPPING.signal(Key::Snacks);

    registry! {
        // ── Startup: the look, and what must be there from the first screen ──
        "configs/abstract-cs.lua",
        "configs/snack.lua" {
            MAPPING_BUFDELETE: MAPPING.set_map_str(Key::SnacksBufdelete),
            MAPPING_PICKER: MAPPING.set_map_str(Key::SnacksPicker),
        },
        "configs/treesitter.lua" { NVIM_TS_HOME: &constants::NVIM_TREESITTER_HOME },
        "configs/blink.lua",
        "configs/colorful-menu.lua",
        "configs/bqf.lua",
        "configs/flutter-tools.lua",
        "configs/markview.lua" { MAPPING_SET: MAPPING.set_map_str(Key::Markview) },
        "configs/neo-tree.lua" { MAPPING_SET: MAPPING.set_map_str(Key::NeoTree) },
        "configs/rustaceanvim.lua",
        "configs/mini_comment.lua" {
            HOOK_SETUP: lua_section!("configs/ts-context-commentstring.lua", "setup"),
        },
        "configs/mdkite.lua",
        "configs/neotest.lua",
        // ── Debugging ──
        "configs/dap.lua" { MAPPING_SET: MAPPING.set_map_str(Key::Dap) },
        // ── Editing ──
        "configs/autopairs.lua",
        "configs/surround.lua",
        "configs/hop.lua" { MAPPING: MAPPING.get_map(Key::Hop) },
        "configs/luasnip.lua",
        "configs/ts-autotag.lua",
        "configs/colorizer.lua",
        "configs/abstract-cursor.lua",
        // ── Files, buffers, tabs ──
        "configs/oil.lua" { MAPPING: MAPPING.get_map(Key::Oil) },
        "configs/dropbar-nvim.lua",
        "configs/tabby.lua",
        "configs/grapple.lua",
        "configs/session-manager.lua" { MAPPING_SET: MAPPING.set_map_str(Key::SessionManager) },
        "configs/csvview.lua",
        // ── Git ──
        "configs/gitsigns.lua",
        "configs/gitgraph.lua" { MAPPING_SET: MAPPING.set_map_str(Key::GitGraph) },
        // ── LSP and tools ──
        "configs/mason.lua" {
            LSP_SETUP: lua_section!("../core/lsp.lua", "setup", &[("LSP_MAPPING", MAPPING.get_map(Key::LspConfig))]),
            LSPCONFIG_SETUP: lua_section!("configs/mason-lspconfig.lua", "setup"),
            MASON_NULL_LS_SETUP: lua_section!("configs/mason-null-ls.lua", "setup"),
            NONE_LS_SETUP: lua_section!("configs/none-ls.lua", "setup"),
            NVIM_DAP_SETUP: lua_section!("configs/mason-nvim-dap.lua", "setup"),
        },
        "configs/lazydev-nvim.lua",
        "configs/fidget.lua",
        "configs/tiny-code-action.lua",
        "configs/goto-preview.lua" { MAPPING_SET: MAPPING.set_map_str(Key::GotoPreview) },
        "configs/renamer.lua",
        "configs/trouble.lua" { MAPPING_SET: MAPPING.set_map_str(Key::Trouble) },
        "configs/hovercraft.lua" { MAPPING: MAPPING.get_map(Key::Hovercraft) },
        // ── Languages ──
        "configs/typescript-tools.lua",
        "configs/java.lua",
        "configs/dart-vim-plugin.lua",
        "configs/typst-preview.lua",
        "configs/helpview.lua",
        "configs/kulala.lua" { MAPPING_SET: MAPPING.set_map_str(Key::Kulala) },
        "configs/vim-dadbod.lua",
        "configs/vim-dadbod-ui.lua",
        // ── Interface ──
        "configs/which-key.lua" { MAPPING: MAPPING.get_map(Key::WhichKey) },
        "configs/noice.lua",
        "configs/code-runner.lua" { MAPPING_SET: MAPPING.set_map_str(Key::CodeRunner) },
        // ── Libraries, declared in Rust (configs/*.rs): loaded by whatever requires them ──
        configs::Plenary,
        configs::Nui,
        configs::Nio,
        configs::MiniIcons,
        configs::WebDevicons,
        configs::SchemaStore,
    }
}
