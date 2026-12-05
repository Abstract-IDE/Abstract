//! The explorer's unit tests run outside Neovim, and its rendering measures
//! text with ab-nui, which reaches for Lua. Inside Neovim, Lua is Neovim's
//! (mlua is built in module mode, through nvim-oxi, and links no Lua of its
//! own); a test binary has no Neovim to provide it, so link LuaJIT into the
//! test binaries (found with pkg-config).
//!
//! `rustc-link-arg` reaches only binaries built from this package (its tests
//! and examples). The library itself is an rlib, linked into the plugin by
//! the host, where Neovim provides Lua.
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let Ok(out) = Command::new("pkg-config").args(["--libs", "luajit"]).output() else { return };
    if !out.status.success() {
        return;
    }
    for flag in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        println!("cargo:rustc-link-arg={flag}");
    }
}
