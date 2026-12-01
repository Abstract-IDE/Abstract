//! Keymaps, autocommands and user commands that call back into Rust.
//!
//! They are created through Neovim's C API (nvim-oxi); the callbacks are
//! `Fn() + 'static` — capture `Rc`/`Signal`s for any mutable state.
//!
//! Every callback registered here runs inside a [`batch`], so a handler that
//! writes several signals triggers one repaint rather than one per write.

use std::rc::Rc;

use mlua::Function;
use nvim_oxi::api::{
    self,
    opts::{CreateAugroupOpts, CreateAutocmdOpts, CreateCommandOpts, SetKeymapOpts},
    types::{AutocmdCallbackArgs, CommandArgs as OxiCommandArgs, CommandComplete, CommandNArgs, CommandRange, Mode},
};

use nvim_oxi::conversion::FromObject;

use crate::error::{Error, Result};
use crate::lua;
use crate::nvim::buffer::Buffer;
use crate::nvim::oxi;
use crate::reactive::batch;

/// A mode letter as `vim.keymap.set` takes it.
fn mode(m: &str) -> Result<Mode> {
    Ok(match m {
        "n" => Mode::Normal,
        "i" => Mode::Insert,
        "v" => Mode::VisualSelect,
        "x" => Mode::Visual,
        "s" => Mode::Select,
        "o" => Mode::OperatorPending,
        "c" => Mode::CmdLine,
        "t" => Mode::Terminal,
        "l" => Mode::Langmap,
        "!" => Mode::InsertCmdLine,
        "" => Mode::NormalVisualOperator,
        other => return Err(Error::invalid(format!("unknown mode \"{other}\""))),
    })
}

fn ok<T>(v: T) -> std::result::Result<T, nvim_oxi::Error> {
    Ok(v)
}

/// Options for a buffer-local keymap. (There is no `noremap`: the right-hand
/// side is a Rust callback, which is never remapped.)
#[derive(Clone, Copy, Debug)]
pub struct KeymapOpts {
    pub silent: bool,
    pub nowait: bool,
}

impl Default for KeymapOpts {
    fn default() -> Self {
        Self { silent: true, nowait: true }
    }
}

/// Bind `lhs` in `mode` for `buf` to a Rust callback.
pub fn buf_keymap(buf: Buffer, m: &str, lhs: &str, opts: KeymapOpts, callback: impl Fn() + 'static) -> Result<()> {
    let o = SetKeymapOpts::builder()
        .noremap(true)
        .silent(opts.silent)
        .nowait(opts.nowait)
        .callback(move |()| {
            batch(&callback);
            ok(())
        })
        .build();
    oxi::buf(buf.id()).set_keymap(mode(m)?, lhs, "", &o)?;
    Ok(())
}

/// Bind `lhs` in `mode` for `buf` to a callback that may *decline* the key:
/// it returns `true` when it handled the key, `false` to let the key do what
/// it normally does (e.g. a `<BS>` that only sometimes means something else).
///
/// The callback runs while Neovim evaluates the mapping, under its text lock:
/// it must not change text or windows — schedule such work
/// ([`schedule`](crate::nvim::schedule)) and just decide.
///
/// Set through Lua (`vim.keymap.set`): an expr mapping's callback returns the
/// keys to type, and nvim-oxi's keymap callbacks can't return a value.
pub fn buf_keymap_or(
    buf: Buffer,
    mode: &str,
    lhs: &str,
    opts: KeymapOpts,
    callback: impl Fn() -> bool + 'static,
) -> Result<()> {
    let l = lua::lua()?;
    let key = lhs.to_string();
    // Effects the callback sets off wait for the next tick: they may redraw,
    // which the text lock forbids.
    let func: Function = l.create_function(move |_, ()| {
        let took = crate::reactive::held_until_next_tick(&callback);
        Ok(if took { String::new() } else { key.clone() })
    })?;

    let o = l.create_table()?;
    o.set("buffer", buf.id())?;
    o.set("silent", opts.silent)?;
    o.set("nowait", opts.nowait)?;
    o.set("expr", true)?;
    o.set("replace_keycodes", true)?;

    lua::vim_fn("keymap.set")?.call::<()>((mode, lhs, func, o))?;
    Ok(())
}

/// Bind many keys of `buf` (in `mode`) to a single Rust dispatcher: pressing
/// `lhs` calls `dispatch(code)` with the code paired with it.
///
/// This is what a [`Surface`](crate::view::Surface) uses for its key table:
/// one Rust dispatcher for the whole set.
pub fn buf_keymap_table(
    buf: Buffer,
    m: &str,
    keys: impl IntoIterator<Item = (String, i64)>,
    dispatch: impl Fn(i64) + 'static,
) -> Result<()> {
    let m = mode(m)?;
    let mut b = oxi::buf(buf.id());
    let dispatch: Rc<dyn Fn(i64)> = Rc::new(dispatch);
    for (lhs, code) in keys {
        let dispatch = dispatch.clone();
        let o = SetKeymapOpts::builder()
            .noremap(true)
            .silent(true)
            .nowait(true)
            .callback(move |()| {
                batch(|| dispatch(code));
                ok(())
            })
            .build();
        b.set_keymap(m, &lhs, "", &o)?;
    }
    Ok(())
}

/// Create an autocommand group, clearing any previous definition with the same
/// name. Returns the group id.
pub fn augroup(name: &str) -> Result<i64> {
    Ok(api::create_augroup(name, &CreateAugroupOpts::builder().clear(true).build())? as i64)
}

/// Create a per-instance autocommand group (`"{prefix}_{n}"` with a
/// process-unique counter), so concurrent widgets never clear each other's
/// autocmds. Returns the group id.
pub fn unique_augroup(prefix: &str) -> Result<i64> {
    thread_local! {
        static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    let n = NEXT.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    });
    augroup(&format!("{prefix}_{n}"))
}

/// Delete an autocommand group (and all its autocmds) by id.
pub fn del_augroup(id: i64) -> Result<()> {
    Ok(api::del_augroup_by_id(id as u32)?)
}

/// What Neovim passed to an autocommand callback.
#[derive(Clone, Debug, Default)]
pub struct AutocmdArgs {
    /// The fired event name (e.g. `"VimResized"`).
    pub event: String,
    /// The buffer, when the event carries one.
    pub buf: Option<i64>,
    /// Expanded `<afile>`.
    pub file: String,
    /// The pattern the event matched.
    pub matched: String,
}

impl AutocmdArgs {
    fn parse(args: AutocmdCallbackArgs) -> Self {
        Self {
            event: args.event,
            buf: Some(args.buffer.handle() as i64),
            file: args.file.to_string_lossy().into_owned(),
            matched: args.r#match,
        }
    }
}

/// What an autocommand is attached to.
enum Target<'a> {
    Buffer(Buffer),
    Pattern(&'a str),
}

/// The one place autocommands are created. `callback` gets the event's args;
/// what it returns is ignored (`true` would delete the autocommand).
fn create_autocmd(
    events: &[&str],
    target: Target,
    group: Option<i64>,
    once: bool,
    callback: impl Fn(AutocmdArgs) + 'static,
) -> Result<i64> {
    let mut o = CreateAutocmdOpts::builder();
    match target {
        Target::Buffer(buf) => o.buffer(oxi::buf(buf.id())),
        Target::Pattern(pattern) => o.patterns([pattern]),
    };
    if once {
        o.once(true);
    }
    if let Some(g) = group {
        o.group(g as u32);
    }
    o.callback(move |args: AutocmdCallbackArgs| {
        callback(AutocmdArgs::parse(args));
        ok(false)
    });
    Ok(api::create_autocmd(events.iter().copied(), &o.build())? as i64)
}

/// Register a buffer-local autocommand calling a Rust callback. Returns the
/// autocmd id.
pub fn buf_autocmd(events: &[&str], buf: Buffer, group: Option<i64>, callback: impl Fn() + 'static) -> Result<i64> {
    create_autocmd(events, Target::Buffer(buf), group, false, move |_| batch(&callback))
}

/// Register a global (non-buffer) autocommand calling a Rust callback with the
/// event's args. Returns the autocmd id.
///
/// `pattern = None` matches everything (`"*"`).
pub fn autocmd(
    events: &[&str],
    pattern: Option<&str>,
    group: Option<i64>,
    callback: impl Fn(&AutocmdArgs) + 'static,
) -> Result<i64> {
    create_autocmd(events, Target::Pattern(pattern.unwrap_or("*")), group, false, move |args| batch(|| callback(&args)))
}

/// Like [`autocmd`], but the autocommand removes itself after firing once.
pub fn autocmd_once(
    events: &[&str],
    pattern: Option<&str>,
    group: Option<i64>,
    callback: impl Fn(&AutocmdArgs) + 'static,
) -> Result<i64> {
    create_autocmd(events, Target::Pattern(pattern.unwrap_or("*")), group, true, move |args| batch(|| callback(&args)))
}

/// Delete one autocommand by id.
pub fn del_autocmd(id: i64) -> Result<()> {
    Ok(api::del_autocmd(id as u32)?)
}

/// Remove a keymap set with [`buf_keymap`] (or any `vim.keymap.set` map).
pub fn del_keymap(buf: Option<Buffer>, m: &str, lhs: &str) -> Result<()> {
    match buf {
        Some(b) => oxi::buf(b.id()).del_keymap(mode(m)?, lhs)?,
        None => api::del_keymap(mode(m)?, lhs)?,
    }
    Ok(())
}

/// Options for a user command created with [`user_command`].
#[derive(Clone, Debug, Default)]
pub struct CommandOpts {
    /// `nargs` spec: `"0"`, `"1"`, `"*"`, `"?"`, or `"+"`. Unset means no
    /// arguments, or `"*"` when `complete` is set (Neovim rejects completion
    /// for a command that takes none).
    pub nargs: Option<&'static str>,
    pub desc: Option<String>,
    pub bang: bool,
    pub range: bool,
    /// Completion spec (e.g. `"file"`, `"buffer"`).
    pub complete: Option<String>,
    /// Complete from this fixed list of words instead (used when `complete`
    /// is unset): the ones starting with what has been typed.
    pub choices: Vec<String>,
}

/// What Neovim passed to a user command callback.
#[derive(Clone, Debug, Default)]
pub struct CommandArgs {
    /// The raw argument string.
    pub args: String,
    /// The split argument list.
    pub fargs: Vec<String>,
    pub bang: bool,
    pub line1: i64,
    pub line2: i64,
}

/// Call the completion function `func` (from a `custom,` / `customlist,`
/// spec) with Neovim's three completion arguments. A `v:lua.` name is a Lua
/// expression; anything else is a vimscript function.
fn call_completer(func: &str, lead: &str, line: &str, pos: usize) -> nvim_oxi::Result<nvim_oxi::Object> {
    use nvim_oxi::{Array, Object};
    let args = Array::from_iter([Object::from(lead), Object::from(line), Object::from(pos as i64)]);
    Ok(match func.strip_prefix("v:lua.") {
        Some(expr) => api::call_function(
            "luaeval",
            Array::from_iter([Object::from(format!("{expr}(_A[1], _A[2], _A[3])")), Object::from(args)]),
        )?,
        None => api::call_function(func, args)?,
    })
}

/// A completion spec (`"file"`, `"buffer"`, `"customlist,Func"`, ...) as
/// nvim-oxi takes it.
fn complete_spec(spec: &str) -> Result<CommandComplete> {
    use CommandComplete as C;
    // `customlist,F` returns the matches; `custom,F` returns every candidate
    // as one newline-separated string, which Neovim then filters.
    if let Some((kind @ ("custom" | "customlist"), func)) = spec.split_once(',') {
        let (list, func) = (kind == "customlist", func.to_string());
        let complete = nvim_oxi::Function::from_fn(move |(lead, line, pos): (String, String, usize)| {
            let out = call_completer(&func, &lead, &line, pos)?;
            let words: Vec<String> = if list {
                Vec::<String>::from_object(out).unwrap_or_default()
            } else {
                String::from_object(out)
                    .unwrap_or_default()
                    .lines()
                    .filter(|w| w.starts_with(&lead))
                    .map(str::to_string)
                    .collect()
            };
            ok(words)
        });
        return Ok(C::CustomList(complete));
    }
    Ok(match spec {
        "arglist" => C::Arglist,
        "augroup" => C::Augroup,
        "buffer" => C::Buffer,
        "behave" => C::Behave,
        "color" => C::Color,
        "command" => C::Command,
        "compiler" => C::Compiler,
        "cscope" => C::Cscope,
        "dir" => C::Dir,
        "environment" => C::Environment,
        "event" => C::Event,
        "expression" => C::Expression,
        "file" => C::File,
        "file_in_path" => C::FileInPath,
        "filetype" => C::Filetype,
        "function" => C::Function,
        "help" => C::Help,
        "highlight" => C::Highlight,
        "history" => C::History,
        "locale" => C::Locale,
        "lua" => C::Lua,
        "mapclear" => C::Mapclear,
        "mapping" => C::Mapping,
        "menu" => C::Menu,
        "messages" => C::Messages,
        "option" => C::Option,
        "packadd" => C::Packadd,
        "shellcmd" => C::Shellcmd,
        "sign" => C::Sign,
        "syntax" => C::Syntax,
        "syntime" => C::Syntime,
        "tag" => C::Tag,
        "tag_listfiles" => C::TagListfiles,
        "user" => C::User,
        "var" => C::Var,
        other => return Err(Error::invalid(format!("unsupported completion \"{other}\""))),
    })
}

fn nargs_spec(spec: &str) -> Result<CommandNArgs> {
    Ok(match spec {
        "0" => CommandNArgs::Zero,
        "1" => CommandNArgs::One,
        "?" => CommandNArgs::ZeroOrOne,
        "+" => CommandNArgs::OneOrMore,
        "*" => CommandNArgs::Any,
        other => return Err(Error::invalid(format!("invalid nargs \"{other}\""))),
    })
}

/// Create a user command (`:Name ...`) backed by a Rust callback.
pub fn user_command(name: &str, opts: &CommandOpts, callback: impl Fn(CommandArgs) + 'static) -> Result<()> {
    let mut o = CreateCommandOpts::builder();
    let completes = opts.complete.is_some() || !opts.choices.is_empty();
    if let Some(nargs) = opts.nargs.or(completes.then_some("*")) {
        o.nargs(nargs_spec(nargs)?);
    }
    if let Some(desc) = &opts.desc {
        o.desc(desc.as_str());
    }
    if opts.bang {
        o.bang(true);
    }
    if opts.range {
        o.range(CommandRange::CurrentLine);
    }
    if let Some(complete) = &opts.complete {
        o.complete(complete_spec(complete)?);
    } else if !opts.choices.is_empty() {
        let choices = opts.choices.clone();
        let list = nvim_oxi::Function::from_fn(move |(lead, _line, _pos): (String, String, usize)| {
            ok(choices.iter().filter(|c| c.starts_with(&lead)).cloned().collect::<Vec<_>>())
        });
        o.complete(CommandComplete::CustomList(list));
    }

    let run = nvim_oxi::Function::from_fn(move |args: OxiCommandArgs| {
        let parsed = CommandArgs {
            args: args.args.unwrap_or_default(),
            fargs: args.fargs,
            bang: args.bang,
            line1: args.line1 as i64,
            line2: args.line2 as i64,
        };
        batch(|| callback(parsed));
        ok(())
    });
    api::create_user_command(name, run, &o.build())?;
    Ok(())
}

/// Delete a user command by name.
pub fn del_user_command(name: &str) -> Result<()> {
    Ok(api::del_user_command(name)?)
}
