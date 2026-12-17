#[cfg(not(any(
    feature = "neovim-0-11",
    feature = "neovim-0-12",
    feature = "neovim-0-13",
    feature = "neovim-nightly"
)))]
compile_error!(
    "You must enable one of the features: neovim-0-11, neovim-0-12, \
     neovim-0-13, neovim-nightly"
);

fn main() {
    // `build.rs`: upstream names `build`, which doesn't exist, so Cargo saw
    // it as always changed and rebuilt nvim-oxi (and all above it) every time.
    println!("cargo:rerun-if-changed=build.rs");
}
