use std::panic;

use wl_utils::panic::panic_test;
use wp_autogood::{self};
use wp_root::{self};
use wp_seek::{self};
use wp_statusline::{self};
use wp_terminal::{self};
use wp_whitespace::{self};
use wp_window::{self};

use crate::{
    core::{
        configs::Config,
        keymaps,
        plugin_keymaps, //
    },
    plugins,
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

fn plugins_init() -> wl_nvim::Result<()> {
    setup_err_hook();
    Config::init()?;
    // Where plugins' shared SQLite database lives; it is opened on first use.
    wl_db::init(NVIM_DATA_HOME.as_str());
    // ab-nui (our UI library) needs the host's Lua before any plugin builds UI with it.
    wp_ui::init(&wl_nvim::lua::lua());
    if let Err(e) = wp_ui::theme::setup() {
        tracing::warn!("ab-nui theme setup failed: {e}");
    }
    // ab-nui provides vim.ui.input, Seek vim.ui.select (below).
    if let Err(e) = wp_ui::vim_ui::register_input() {
        tracing::warn!("ab-nui vim.ui registration failed: {e}");
    }
    // vim.notify, before anything has something to say.
    plugins::configs::notifier::setup();
    plugins_setup()?;
    runtime::spawn(async {
        let _ = async_setup().await;
    });

    Ok(())
}

fn plugins_setup() -> wl_nvim::Result<()> {
    wp_autogood::Init::new().keymaps().autocmds();
    // Big files skip what makes them slow; set before anything is opened.
    plugins::configs::bigfile::setup();
    plugins::manager::setup()?;

    plugin_keymaps::notifier_keys()?;
    keymaps::MAPPING.signal(keymaps::Key::AbstractNotifier);
    // Deletes buffers, keeping their windows.
    wp_bufdelete::setup();
    plugin_keymaps::bufdelete_keys()?;
    keymaps::MAPPING.signal(keymaps::Key::AbstractBufdelete);
    // Detects each buffer's indentation; draws the indent guides.
    plugins::configs::indent::setup();
    // Keeps the cwd at the current file's project root.
    wp_root::setup(Default::default());
    // How much of the editor shows through behind the terminal (percent).
    let backdrop = Some(wp_ui::widget::Backdrop { blend: 25 });
    wp_terminal::setup(wp_terminal::Config { backdrop, ..Default::default() });
    plugin_keymaps::terminal_keys()?;
    keymaps::MAPPING.signal(keymaps::Key::AbstractTerminal);
    wp_window::setup();
    plugin_keymaps::window_keys()?;
    // The file explorer (also in place of netrw).
    plugins::configs::explorer::setup();
    plugin_keymaps::explorer_keys()?;
    // Databases and message brokers (`:DB`, `:Conduit`).
    plugins::configs::conduit::setup();
    plugin_keymaps::conduit_keys()?;
    wp_whitespace::setup(Default::default());
    // Seek's prompt doesn't take the status line over.
    wp_statusline::setup(wp_statusline::Config {
        ignored_floats: vec![wp_statusline::WindowKind::Filetype(wp_seek::FILETYPE.into())],
        ..Default::default()
    });
    // Abstract previews images and videos in Seek.
    // How much of the editor shows through behind Seek (percent).
    let backdrop = wp_ui::widget::Backdrop { blend: 25 };
    wp_seek::setup(wp_seek::Config { preview_media: true, backdrop, ..Default::default() });
    // vim.ui.select: Seek's picker, narrowed as you type.
    if let Err(e) = wp_seek::register_ui_select() {
        tracing::warn!("Seek vim.ui.select registration failed: {e}");
    }
    plugin_keymaps::seek_keys()?;
    keymaps::MAPPING.signal(keymaps::Key::AbstractSeek);
    // The start screen (shown at UIEnter when there is nothing to edit).
    plugins::configs::dashboard::setup();

    // Registration for testing our panic handler
    panic_test()?;
    // NOTE: this must be called after the plugin manager's setup, as mapping depends on external plugin key-maps
    // setup which-key for builtin keymaps (keymaps that don't depends on 3rd parties plugins)
    keymaps::MAPPING.register_all()?;

    Ok(())
}

async fn async_setup() -> anyhow::Result<String> {
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    Ok("Hello from async setup!".into())
}
