use std::panic;

use nvim_oxi::{self};

use wl_utils::panic::panic_test;
use wp_autogood::{self};
use wp_indent::{self};
use wp_root::{self};
use wp_seek::{self};
use wp_terminal::{self};
use wp_whitespace::{self};
use wp_window::{self};

use crate::{
    core::{
        configs::Config,
        keymaps, //
    },
    plugins::lazy,
    utils::{
        constants::NVIM_DATA_HOME,
        runtime,
        trace::{self, NotifyLevel, setup_err_hook},
    },
};

#[nvim_oxi::plugin]
fn libabstract() -> nvim_oxi::Result<()> {
    // Initialize tracing first so all subsequent code can use tracing macros
    trace::init();
    tracing::info!("Abstract initializing...");

    // Catch any panics so they show as error messages instead of killing Neovim
    let result = panic::catch_unwind(plugins_init);

    match result {
        Ok(Ok(())) => {
            tracing::info!("Abstract initialized successfully");
            Ok(())
        },
        Ok(Err(e)) => {
            let msg = format!("[Abstract] {e}");
            tracing::error!("{msg}");
            trace::vim_notify(&msg, NotifyLevel::Error);
            Ok(())
        },
        Err(panic_info) => {
            let panic_msg = if let Some(s) = panic_info.downcast_ref::<&str>() {
                s.to_string()
            } else if let Some(s) = panic_info.downcast_ref::<String>() {
                s.clone()
            } else {
                "Unknown panic".to_string()
            };
            let log_path = trace::log_file_path();
            let msg = format!("[Abstract] PANIC: {panic_msg}. Check log at {} for backtrace.", log_path.display());
            tracing::error!("{msg}");
            trace::vim_notify(&msg, NotifyLevel::Error);
            Ok(())
        },
    }
}

fn plugins_init() -> nvim_oxi::Result<()> {
    setup_err_hook();
    Config::init()?;
    // Where plugins' shared SQLite database lives; it is opened on first use.
    wl_db::init(NVIM_DATA_HOME.as_str());
    // ab-nui (our UI library) needs the host's Lua before any plugin builds UI with it.
    wp_ui::init(&nvim_oxi::mlua::lua());
    if let Err(e) = wp_ui::theme::setup() {
        tracing::warn!("ab-nui theme setup failed: {e}");
    }
    // ab-nui provides vim.ui.select / vim.ui.input (snacks' versions are disabled in snack.lua).
    if let Err(e) = wp_ui::vim_ui::register_all() {
        tracing::warn!("ab-nui vim.ui registration failed: {e}");
    }
    plugins_setup()?;
    runtime::spawn(async {
        let _ = async_setup().await;
    });

    Ok(())
}

fn plugins_setup() -> nvim_oxi::Result<()> {
    wp_autogood::Init::new().keymaps().autocmds();
    lazy::PluginManager::new()?;

    wp_indent::setup_indent_autocmds()?;
    // Keeps the cwd at the current file's project root.
    wp_root::setup();
    wp_terminal::setup();
    keymaps::MAPPING.signal(keymaps::Key::AbstractTerminal);
    wp_window::setup();
    keymaps::MAPPING.signal(keymaps::Key::AbstractWindow);
    wp_whitespace::setup();
    // Abstract's defaults for Seek (options the user set win).
    let _ = nvim_oxi::mlua::lua()
        .load(r#"vim.g.abstract_seek_opts = vim.tbl_deep_extend("keep", vim.g.abstract_seek_opts or {}, { preview = { media = true } })"#)
        .exec();
    wp_seek::setup();
    keymaps::MAPPING.signal(keymaps::Key::AbstractSeek);

    // Registration for testing our panic handler
    panic_test()?;
    // NOTE: this must be called after initilizing PluginManager as mapping depends on external plugin key-map
    // setup which-key for builtin keymaps (keymaps that don't depends on 3rd parties plugins)
    keymaps::MAPPING.register_all()?;

    Ok(())
}

async fn async_setup() -> anyhow::Result<String> {
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    Ok("Hello from async setup!".into())
}
