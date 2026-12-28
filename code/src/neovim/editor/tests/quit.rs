//! Quitting Neovim with Abstract loaded must not panic, prompt or hang.
//!
//! The regression: on `:q` Neovim unloads every buffer (each one's
//! changedtick reads -1), then stops the language servers. LspDetach (and
//! DiagnosticChanged) made the status line redraw at that moment; with a
//! search highlighted it asked the unloaded buffer for its changedtick,
//! nvim-oxi panicked, and the panic report stopped the exit at a "Press
//! ENTER" prompt.
//!
//! This starts a real headless Neovim with the whole editor (the debug
//! `libabstract` Cargo builds for this test), opens a file, highlights a
//! search, and on the way out renders the status line and fires LspDetach
//! and DiagnosticChanged. It checks Neovim exits in time and cleanly, with
//! no panic and no crash file.
//!
//! Run it with `cargo test -p abstract --test quit`.
//!
//! Abstract's data (the crash file, its database, its log) goes to a
//! temporary directory. Plugins and parsers come from the installed ones
//! (`$XDG_DATA_HOME/nvim/data/{plugins,treesitter}`, or
//! `ABSTRACT_TEST_PLUGINS` / `ABSTRACT_TEST_TREESITTER`), so nothing is
//! downloaded: without the plugins installed the test is skipped.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs, thread};

/// Startup of the whole editor included.
const TIMEOUT: Duration = Duration::from_secs(60);

/// `$XDG_DATA_HOME/nvim/data` (where Abstract keeps plugins and parsers).
fn installed_data() -> PathBuf {
    let share = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").expect("HOME is set")).join(".local/share"));
    share.join("nvim/data")
}

/// `target/<profile>`, where `libabstract` is built.
fn library_dir() -> PathBuf {
    // The test binary is `target/<profile>/deps/quit-<hash>`.
    let exe = env::current_exe().expect("test binary path");
    exe.parent().and_then(Path::parent).expect("target/<profile>").to_path_buf()
}

/// Build `libabstract`: Cargo doesn't for an integration test of a cdylib,
/// so without this the test would load whatever build is lying around.
fn build_library() {
    let release = library_dir().ends_with("release");
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--quiet", "-p", "abstract"]).current_dir(env!("CARGO_MANIFEST_DIR"));
    if release {
        cargo.arg("--release");
    }
    let status = cargo.status().expect("cargo runs");
    assert!(status.success(), "building libabstract failed");
}

fn lua_string(s: &Path) -> String {
    format!("[==[{}]==]", s.display())
}

/// The init file: Abstract with its data in `data`, then the scenario.
fn init_lua(data: &Path, plugins: &Path, treesitter: &Path, marker: &Path) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let ext = if cfg!(target_os = "macos") { "dylib" } else { "so" };
    format!(
        r#"
vim.g.ABSTRACT_DATA = {data}
vim.g.ABSTRACT_ROOT = {root}
vim.g.ABSTRACT_PM_INSTALL_HOME = {plugins}
vim.g.ABSTRACT_TREESITTER_HOME = {treesitter}
package.cpath = package.cpath .. ";" .. {lib} .. "/?.{ext}"
require("libabstract")
-- Not into the sessions of whoever runs this.
require("session").setup({{ autosave = false }})

local function scenario()
  -- A highlighted search, so the status line counts matches (it reads the
  -- buffer's changedtick for that).
  vim.fn.setreg("/", "fn")
  vim.o.hlsearch = true
  vim.fn.search("fn")
  vim.v.hlsearch = 1

  vim.api.nvim_create_autocmd("VimLeavePre", {{ callback = function()
    local buf = vim.api.nvim_get_current_buf()
    local tick = vim.api.nvim_buf_get_changedtick(buf)
    vim.v.hlsearch = 1
    vim.g.statusline_winid = vim.api.nvim_get_current_win()
    -- What drawing the status line does (headless Neovim never draws it).
    local ok, line = pcall(require("statusline").render)
    -- What language servers do while Neovim stops them; their handlers
    -- schedule a redraw, which runs in the wait below.
    vim.api.nvim_exec_autocmds("LspDetach", {{ buf = buf, data = {{ client_id = 0 }}, modeline = false }})
    vim.api.nvim_exec_autocmds("DiagnosticChanged", {{ buf = buf, data = {{ diagnostics = {{}} }}, modeline = false }})
    vim.wait(300, function() return false end)
    local ok2, line2 = pcall(require("statusline").render)
    vim.fn.writefile({{
      "exiting=" .. tostring(vim.v.exiting),
      "changedtick=" .. tostring(tick),
      "hlsearch=" .. tostring(vim.v.hlsearch),
      "render=" .. tostring(ok) .. " " .. tostring(line),
      "render_after=" .. tostring(ok2) .. " " .. tostring(line2),
    }}, {marker})
  end }})

  vim.cmd("quit")
end

vim.api.nvim_create_autocmd("VimEnter", {{ once = true, callback = function()
  vim.defer_fn(scenario, 500)
end }})
"#,
        data = lua_string(data),
        root = lua_string(&root),
        plugins = lua_string(plugins),
        treesitter = lua_string(treesitter),
        lib = lua_string(&library_dir()),
        marker = lua_string(marker),
    )
}

#[test]
fn quit_with_a_search_and_language_servers_detaching() {
    let installed = installed_data();
    let plugins = env::var_os("ABSTRACT_TEST_PLUGINS").map(PathBuf::from).unwrap_or_else(|| installed.join("plugins"));
    let treesitter = env::var_os("ABSTRACT_TEST_TREESITTER")
        .map(PathBuf::from)
        .unwrap_or_else(|| installed.join("treesitter"));
    // abspm would clone missing plugins; this test must not download.
    if !plugins.join("which-key.nvim").is_dir() {
        eprintln!("skipped: no plugins in {} (set ABSTRACT_TEST_PLUGINS)", plugins.display());
        return;
    }
    build_library();

    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let tmp = env::temp_dir().join(format!("abstract-quit-{}-{nanos}", std::process::id()));
    let data = tmp.join("abstract");
    fs::create_dir_all(&data).unwrap();
    let file = tmp.join("notes.txt");
    fs::write(&file, "fn one\nfn two\nnothing here\nfn three\n").unwrap();
    let marker = tmp.join("marker.txt");
    let init = tmp.join("init.lua");
    fs::write(&init, init_lua(&data, &plugins, &treesitter, &marker)).unwrap();

    let started = Instant::now();
    let mut child = Command::new("nvim")
        .args(["--headless", "-i", "NONE", "-n", "-u"])
        .arg(&init)
        .arg(&file)
        .current_dir(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("nvim on PATH");
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(50));
    };
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let crash_file = data.join("data/abstract-crash.log");
    let crash = fs::read_to_string(&crash_file).ok();
    let marker = fs::read_to_string(&marker).unwrap_or_default();
    let report = format!(
        "after {:.1?}\nmarker:\n{marker}\nstdout:\n{stdout}\nstderr:\n{stderr}\ncrash file:\n{}",
        started.elapsed(),
        crash.as_deref().unwrap_or("(none)")
    );
    let _ = fs::remove_dir_all(&tmp);
    eprintln!("{report}");

    let status = status.unwrap_or_else(|| panic!("Neovim did not exit within {TIMEOUT:?}: {report}"));
    // The scenario ran, on the way out.
    assert!(marker.contains("exiting=0"), "the VimLeavePre scenario did not run: {report}");
    assert!(marker.contains("hlsearch=1"), "{report}");
    assert!(crash.is_none(), "a panic wrote the crash file: {report}");
    let lower = stderr.to_lowercase();
    for bad in ["panic", "press enter", "e5108", "error executing", "stack traceback"] {
        assert!(!lower.contains(bad), "{bad:?} on stderr: {report}");
    }
    assert!(status.success(), "Neovim exited with {status}: {report}");
}
