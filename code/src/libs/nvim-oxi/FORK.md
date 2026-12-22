# Local fork of nvim-oxi

This directory is a vendored copy of [noib3/nvim-oxi](https://github.com/noib3/nvim-oxi),
patched so it works with current Neovim releases. The workspace consumes it as a
path dependency (see `[workspace.dependencies]` in `code/Cargo.toml`).

| | |
|---|---|
| Upstream base | `main` @ `7ad27a7d3c8a72c34e7b9914eb77fb0644ff3f65` (2026-05-17, four commits past the `v0.6.0` tag) |
| Verified against | Neovim **0.13.0** and **0.12.7** |
| Feature to enable | `neovim-0-13` (or `neovim-0-12`) |

## Why it exists

nvim-oxi passes `#[repr(C)]` mirrors of Neovim's option structs ("keysets")
straight into Neovim's C functions, and computes each field's presence bit from
the complete set of field names. When Neovim adds, renames or reorders a field,
every binding that uses that struct silently breaks until the mirror is updated.

Neovim 0.12.2 did exactly that to the autocommand API
([nvim-oxi#309](https://github.com/noib3/nvim-oxi/issues/309),
[#306](https://github.com/noib3/nvim-oxi/issues/306)): `create_autocmd` fails with
`Required: 'command' or 'callback'`. Upstream has not shipped a fix.

## Which Neovim versions each feature targets

| Feature | Neovim | Notes |
|---|---|---|
| `neovim-0-11` | 0.11.x | unchanged from upstream, apart from the fixes marked "all versions" below |
| `neovim-0-13` | **0.13.0** | see [Neovim 0.13](#neovim-013); not compatible with 0.12 |
| `neovim-0-12` | **0.12.2 – 0.12.7** | 0.12.0 and 0.12.1 are **not** supported: 0.12.2 changed keyset layouts within the 0.12 series, and one struct definition cannot match both |
| `neovim-nightly` | — | unchanged from upstream; nightly has since moved on, so expect breakage |

The keyset definitions are identical across 0.12.2 … 0.12.7 (checked by diffing
`src/nvim/api/keysets_defs.h` between the tags).

## What was changed

Everything below was found by comparing every options struct and every
`extern "C"` declaration against the Neovim 0.12.6 sources, then confirmed by
the test suite.

### Options structs (`crates/api/src/opts`)

| Struct | Problem | Versions |
|---|---|---|
| `CreateAutocmdOpts`, `ClearAutocmdsOpts`, `ExecAutocmdsOpts`, `GetAutocmdsOpts` | 0.12.2 added a `buf` key next to the deprecated `buffer`. Both fields now exist; the builder's `buffer()` writes `buf`. | 0.12 |
| `GetAutocmdsOpts` | the `id` key was missing; added (`.id(..)`). | all |
| `SetHighlightOpts` | new layout: attributes sorted alphabetically, `blink`/`conceal`/`dim`/`overline`/`update` added, `cterm` is a dictionary, `global_link` renamed `link_global`. | 0.12 |
| `DecorationProviderOpts` | `on_range` was missing; added, with `OnRangeArgs`. Returning `false` skips the window's other ranges. | 0.12 |
| `EchoOpts` | `_truncate` (private) and `source` were missing. | 0.12 |
| `OpenTermOpts` | `force_crlf` was missing; added. | all |
| `CreateCommandOpts` | field was named `register_`; the key is `register`. | all |
| `GetExtmarksOpts` | field was named `ty`; the key is `type` (builder method is still `ty`). | all |
| `SetHighlightOpts` | `ctermfg`/`ctermbg` took a string, which Neovim reads as a colour *name* (`"243"` is rejected); they take a `u8` number. | all |

The last two happened to produce the right bits by luck; the derive macro now
hashes raw identifiers (`r#type`) under their real name so the mirrors can be
written faithfully.

### FFI declarations (`crates/api/src/ffi`)

These had the wrong parameter list on every supported Neovim version, so the
calls passed arguments in the wrong registers:

| Function | Was missing |
|---|---|
| `nvim_get_chan_info` | leading `channel_id`, `arena` |
| `nvim_list_chans`, `nvim_list_tabpages` | `arena` |
| `nvim_load_context` | `err` |
| `nvim_paste` | leading `channel_id` |
| `nvim_put` | `arena` |
| `object_to_hl_id` | returned `Integer`; C returns `int` |

Added: `nvim_ui_send` (0.12) as `api::ui_send()`, which writes raw data to the
TUI's terminal (terminal graphics).

### Types (`crates/api/src/types`)

- `CommandInfos::complete`: on 0.12, a command whose completion is a Lua
  function reports that function instead of a name, which made
  `get_commands()` panic as soon as any such command existed (Neovim ships
  some). It is now `None` in that case.
- `HighlightInfos`: added the attributes Neovim actually returns (`blink`,
  `conceal`, `dim`, `overline`, `nocombine`, `underdashed`, `underdotted`,
  `underdouble`, `link`, `ctermfg`, `ctermbg`). The old `underdash`,
  `underdot`, `underlineline` never matched a real key and are deprecated.

### Neovim 0.13

0.13 changed C signatures, so a library built for 0.12 segfaults in it at the
first option it sets (and the other way round). `code/lua/init.lua` refuses to
load the editor in a Neovim it wasn't built for. Behind `neovim-0-13`:

| What | Change in 0.13 |
|---|---|
| `nvim_set_option_value` | takes an `arena`, returns the new value. It gets a temporary arena (`types::with_temp_arena`): with a null one Neovim leaks its scratch strings |
| `nvim_call_function`, `nvim_call_dict_function` | leading `channel_id` |
| `nvim_del_keymap`, `nvim_buf_del_keymap` | take `opts` |
| `nvim_get_hl_id_by_name` | takes `err` |
| `nvim_buf_set_lines`, `nvim_buf_set_text`, `nvim_put` | lines are an `Object` (a string or a list), not an `Array` |
| `nvim_buf_call`, `nvim_win_call` | take the Lua state and leave the results on its stack, where `utils::call_on_lua_stack` pops them. A failing callback is now an `Err` |
| `nvim_win_resize` | new, as `Window::resize`. `set_width`/`set_height` use it: the functions they called are deprecated |
| `AutocmdInfos`, `AutocmdCallbackArgs` | `buffer` renamed `buf`; `win` |
| `ObjectKind` | `Unset` inserted before `Buffer`; `Object::kind` reports it as `Nil` |
| `OptionOpts` | `tab`, `operation`, `dry_run` |
| `SetExtmarkOpts` | `conceal` is an `Object`; `_conceal_continuation` |
| `SetHighlightOpts`, `DecorationProviderOpts` | `font`; `_on_conceal` |
| `OptionScope`, `CommandNArgs`, `CommandInfos` | `tab`; `_`; `desc` |

### Errors and panics never take Neovim down

Upstream turns several unexpected answers from Neovim into panics, and a
panic inside a callback (or a callback's error) aborted Neovim:

- **Lua FFI is `"C-unwind"`** (`crates/luajit/src/ffi.rs`, the callback
  trampoline in `crates/luajit/src/function.rs`, the `#[plugin]` entry point).
  On x86-64 LuaJIT raises errors by unwinding the stack, and an unwind out of
  an `extern "C"` function makes Rust abort, so any Rust callback that
  returned `Err` (a keymap, autocmd, user command, decoration provider; also
  when its arguments failed to decode) killed Neovim. mlua declares the same
  functions `"C-unwind"`.
- **The trampoline catches panics** and raises them as a Lua error
  (`Rust panic: ..`) instead of unwinding into Lua.
- **Getters return errors.** `Buffer::get_changedtick`/`line_count`/
  `get_offset`, `Window::get_height`/`get_width`/`get_number` and
  `TabPage::get_number` `expect`ed a non-negative answer, but an unloaded
  buffer (every buffer while Neovim exits) answers -1 for its changedtick.
- **Decoders return errors.** `get_commands()` (global and per-buffer),
  `Buffer::get_extmarks` and the map form of `get_hl()` `unwrap`ped each
  entry; `echo`, `Buffer::call` and `Window::call` panicked on an
  unexpected object kind.

### The trampoline's result count fills the register

LuaJIT's x64 VM reads a C function's result count from all of RAX
(`lea rcx, [rdx+rax*8]` after the call), while the C ABI defines only the
low 32 bits of an `int` return. GCC and Clang happen to zero the rest; rustc
under LTO (the release profile) returned `1` as `0x7fff_0000_0001`, and
LuaJIT copied the results from 2^32 slots away: a segfault the first time a
Rust callback (an autocmd) ran. The trampoline (`c_fun` in
`crates/luajit/src/function.rs`) returns `isize` and is cast to `CFunction`
(an `int` comes back in the same register). All versions; release builds
only.

### Empty strings are null-terminated

`StringBuilder::with_capacity(0)` (so every empty `String`) allocated its one
byte without writing the null terminator. Neovim read whatever was there:
setting an option to `""` failed at random with `E474`. All versions. Run the
tests with `MALLOC_PERTURB_=165` to make this kind of bug show every time.

### Build

`build.rs` asked Cargo to rerun it when `build` changes, a file that doesn't
exist, so Cargo rebuilt nvim-oxi and every crate above it on each build (a
no-op `cargo build` of the editor took ~90 s). It watches `build.rs` now.
`src/tests/build.rs` has the same kind of path (quoted, so it never exists)
but is left alone: it makes test crates rebuild their library every time,
which is what keeps that library up to date.

### Tests

`tests/src/api/regression.rs` adds one test per fix above; each asserts an
observable effect in Neovim rather than just a successful return.

## Running the tests

From this directory, with the Neovim you want to verify on `$PATH`:

```sh
cargo test -p tests --no-default-features --features neovim-0-13
```

Upstream at the base commit: 92 passed, 9 failed on Neovim 0.12.6.
This fork: 117 passed, 0 failed.

## Removed from the upstream tree

`.github/`, `flake.nix`, `flake.lock`, `.envrc` (CI and dev-shell files that do
nothing here). Everything else is kept as-is so upstream changes can be merged
with a plain diff against the base commit above.

## Dropping the fork

Once upstream releases a version that passes its suite on the Neovim in use,
point `nvim-oxi` in `code/Cargo.toml` back at crates.io, remove
`src/libs/nvim-oxi` and the `exclude` entry, and re-check that `mlua` in
`[workspace.dependencies]` matches the version that release depends on.
