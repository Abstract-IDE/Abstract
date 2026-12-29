use std::panic;

use wl_utils::{crash, panic::panic_test};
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
    // A segfault or an abort leaves a report (a file, a summary on the
    // terminal) instead of
    // Neovim vanishing without a word; a panic has its own hook (below).
    let fatal_log = trace::fatal_log_path();
    let pending = crash::pending_report(&fatal_log);
    crash::install(&fatal_log);
    tracing::info!("Abstract initializing...");

    // Catch any panics so they show as error messages instead of killing Neovim
    let result = panic::catch_unwind(plugins_init);
    // The last session died of a signal: say so, now that toasts work.
    // `:AbstractCrashReport` opens the last one in a buffer (scrollable,
    // searchable), whenever there is one.
    let prev = crash::previous_report(&fatal_log);
    let _ = wl_nvim::Command::new("AbstractCrashReport").desc("Open the last crash report").create(move |_| {
        if !prev.exists() {
            trace::vim_notify("[Abstract] No crash report", NotifyLevel::Info);
            return;
        }
        let path = prev.to_string_lossy().replace(' ', "\\ ");
        if let Err(e) = wl_nvim::vimscript::exec(&format!("split {path} | setlocal readonly nomodifiable")) {
            trace::vim_notify(&format!("[Abstract] {e}"), NotifyLevel::Error);
        }
    });
    if let Some((_, summary)) = pending {
        let msg = format!("[Abstract] Neovim crashed last time.\n{summary}\nFull report: :AbstractCrashReport");
        tracing::error!("{msg}");
        trace::vim_notify(&msg, NotifyLevel::Error);
    }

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
    let _stage = crash::stage("init: config");
    Config::init()?;
    // Where plugins' shared SQLite database lives; it is opened on first use.
    wl_db::init(NVIM_DATA_HOME.as_str());
    // ab-nui (our UI library) needs the host's Lua before any plugin builds UI with it.
    let _stage = crash::stage("init: ab-nui");
    wp_ui::init(&wl_nvim::lua::lua());
    if let Err(e) = wp_ui::theme::setup() {
        tracing::warn!("ab-nui theme setup failed: {e}");
    }
    // Its file icons, also for the Lua plugins that ask nvim-web-devicons.
    if let Err(e) = wp_ui::icons::setup().and_then(|()| wp_ui::icons::register_devicons()) {
        tracing::warn!("ab-nui icons setup failed: {e}");
    }
    // ab-nui provides vim.ui.input, Seek vim.ui.select (below).
    if let Err(e) = wp_ui::vim_ui::register_input() {
        tracing::warn!("ab-nui vim.ui registration failed: {e}");
    }
    // vim.notify, before anything has something to say.
    let _stage = crash::stage("init: notifier");
    plugins::configs::notifier::setup();
    // The command line, and what Neovim says as notifications.
    let _stage = crash::stage("init: messages");
    wp_messages::setup(Default::default());
    plugins_setup()?;
    runtime::spawn(async {
        let _ = async_setup().await;
    });

    Ok(())
}

fn plugins_setup() -> wl_nvim::Result<()> {
    let _stage = crash::stage("init: autogood");
    wp_autogood::Init::new().keymaps().autocmds();
    // Closes brackets and quotes; not in Seek's prompt, where they are what
    // is searched for.
    let _stage = crash::stage("init: autopairs");
    wp_autopairs::setup(wp_autopairs::Config {
        ignore_filetypes: vec![wp_seek::FILETYPE.into(), wp_explorer::DIRECTORY_FILETYPE.into()],
        ..Default::default()
    });
    // Big files skip what makes them slow; set before anything is opened.
    let _stage = crash::stage("init: bigfile");
    plugins::configs::bigfile::setup();
    // What nvim-java's windows are made with.
    let _stage = crash::stage("init: java windows");
    if let Err(e) = plugins::configs::java_ui::setup() {
        tracing::warn!("java windows setup failed: {e}");
    }
    // Which keys can come next; before the plugins, whose configs name theirs.
    let _stage = crash::stage("init: keys");
    wp_keys::setup(Default::default());
    plugin_keymaps::keys_keys()?;
    let _stage = crash::stage("init: plugin manager");
    plugins::manager::setup()?;

    let _stage = crash::stage("init: notifier keys");
    plugin_keymaps::notifier_keys()?;
    // Deletes buffers, keeping their windows.
    let _stage = crash::stage("init: bufdelete");
    wp_bufdelete::setup();
    plugin_keymaps::bufdelete_keys()?;
    // Colours in their own colour.
    let _stage = crash::stage("init: colorizer");
    wp_colorizer::setup(Default::default());
    plugin_keymaps::comment_keys()?;
    // What changed in a file since it was last staged, and who changed it.
    let _stage = crash::stage("init: git");
    wp_git::setup(Default::default());
    plugin_keymaps::git_keys()?;
    // Tags on files, a key away.
    let _stage = crash::stage("init: grapple");
    wp_grapple::setup(Default::default());
    plugin_keymaps::grapple_keys()?;
    // Help pages that are easier to read.
    let _stage = crash::stage("init: helpview");
    wp_helpview::setup(Default::default());
    // Jumps to any word on the screen.
    let _stage = crash::stage("init: hop");
    wp_hop::setup(Default::default());
    plugin_keymaps::hop_keys()?;
    // What is known about the word under the cursor.
    let _stage = crash::stage("init: hover");
    wp_hover::setup(Default::default());
    plugin_keymaps::hover_keys()?;
    // Detects each buffer's indentation; draws the indent guides.
    let _stage = crash::stage("init: indent");
    plugins::configs::indent::setup();
    // Definitions and such, in a window over the text.
    let _stage = crash::stage("init: peek");
    wp_peek::setup(Default::default());
    plugin_keymaps::peek_keys()?;
    // Diagnostics, symbols and such in lists; the quickfix window.
    let _stage = crash::stage("init: lists");
    wp_lists::setup(Default::default());
    plugin_keymaps::lists_keys()?;
    // Renames symbols through the language server.
    let _stage = crash::stage("init: renamer");
    wp_renamer::setup(Default::default());
    plugin_keymaps::renamer_keys()?;
    // Keeps the cwd at the current file's project root.
    let _stage = crash::stage("init: root");
    wp_root::setup(Default::default());
    // Which schema a JSON or YAML file has, for the language servers.
    let _stage = crash::stage("init: schemas");
    wp_schemas::setup(Default::default());
    // Saves what is open in a directory on the way out.
    let _stage = crash::stage("init: session");
    wp_session::setup(Default::default());
    plugin_keymaps::session_keys()?;
    // Adds, changes and deletes brackets, quotes and tags around a text.
    let _stage = crash::stage("init: surround");
    wp_surround::setup(Default::default());
    // The tabs and their files; the explorer's windows are no files.
    let _stage = crash::stage("init: tabline");
    wp_tabline::setup(wp_tabline::Config {
        ignore_filetypes: [wp_explorer::FILETYPE, wp_explorer::HEADER_FILETYPE, wp_explorer::FOOTER_FILETYPE]
            .map(String::from)
            .into(),
        name_var: wp_explorer::TAB_NAME_VAR.into(),
        ..Default::default()
    });
    // How much of the editor shows through behind the terminal (percent).
    let _stage = crash::stage("init: terminal");
    let backdrop = Some(wp_ui::widget::Backdrop { blend: 25 });
    wp_terminal::setup(wp_terminal::Config { backdrop, ..Default::default() });
    plugin_keymaps::terminal_keys()?;
    let _stage = crash::stage("init: window");
    wp_window::setup();
    plugin_keymaps::window_keys()?;
    // Each window's file, and the symbols the cursor is in.
    let _stage = crash::stage("init: winbar");
    wp_winbar::setup(Default::default());
    plugin_keymaps::winbar_keys()?;
    // The file explorer (also in place of netrw).
    let _stage = crash::stage("init: explorer");
    plugins::configs::explorer::setup();
    plugin_keymaps::explorer_keys()?;
    // Databases and message brokers (`:DB`, `:Conduit`).
    let _stage = crash::stage("init: conduit");
    plugins::configs::conduit::setup();
    plugin_keymaps::conduit_keys()?;
    let _stage = crash::stage("init: whitespace");
    wp_whitespace::setup(Default::default());
    // Seek's prompt doesn't take the status line over.
    let _stage = crash::stage("init: statusline");
    wp_statusline::setup(wp_statusline::Config {
        ignored_floats: vec![wp_statusline::WindowKind::Filetype(wp_seek::FILETYPE.into())],
        ..Default::default()
    });
    // Abstract previews images and videos in Seek.
    // How much of the editor shows through behind Seek (percent).
    let _stage = crash::stage("init: seek");
    let backdrop = wp_ui::widget::Backdrop { blend: 25 };
    wp_seek::setup(wp_seek::Config { preview_media: true, backdrop, ..Default::default() });
    // vim.ui.select: Seek's picker, narrowed as you type.
    if let Err(e) = wp_seek::register_ui_select() {
        tracing::warn!("Seek vim.ui.select registration failed: {e}");
    }
    // Code actions, previewed there.
    let _stage = crash::stage("init: codeaction");
    wp_codeaction::setup(Default::default());
    plugin_keymaps::codeaction_keys()?;
    let _stage = crash::stage("init: seek keys");
    plugin_keymaps::seek_keys()?;
    // The start screen (shown at UIEnter when there is nothing to edit).
    let _stage = crash::stage("init: dashboard");
    plugins::configs::dashboard::setup();

    // Registration for testing our panic handler
    panic_test()?;
    // The keys of no plugin.
    let _stage = crash::stage("init: keymaps");
    keymaps::MAPPING.set_map(keymaps::Key::Builtin)?;

    Ok(())
}

async fn async_setup() -> anyhow::Result<String> {
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    Ok("Hello from async setup!".into())
}
