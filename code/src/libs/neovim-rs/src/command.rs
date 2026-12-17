//! User commands (`:Name ...`).

use nvim_oxi::api::{
    self,
    opts::{CreateCommandOpts, GetCommandsOpts},
    types::{CommandAddr, CommandArgs as OxiArgs, CommandComplete, CommandNArgs, CommandRange},
};

use crate::backend::{self, CbError, Obj};
use crate::error::{Error, Result};
use crate::value::{IntoArgs, Value};
use crate::{Buffer, vimscript};

/// How many arguments a command takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Nargs {
    /// None (`-nargs=0`).
    #[default]
    Zero,
    One,
    /// Zero or one (`?`).
    Optional,
    /// One or more (`+`).
    Some,
    /// Any number (`*`).
    Any,
}

impl Nargs {
    pub fn as_str(self) -> &'static str {
        match self {
            Nargs::Zero => "0",
            Nargs::One => "1",
            Nargs::Optional => "?",
            Nargs::Some => "+",
            Nargs::Any => "*",
        }
    }

    fn to_backend(self) -> CommandNArgs {
        match self {
            Nargs::Zero => CommandNArgs::Zero,
            Nargs::One => CommandNArgs::One,
            Nargs::Optional => CommandNArgs::ZeroOrOne,
            Nargs::Some => CommandNArgs::OneOrMore,
            Nargs::Any => CommandNArgs::Any,
        }
    }
}

impl std::str::FromStr for Nargs {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "0" => Nargs::Zero,
            "1" => Nargs::One,
            "?" => Nargs::Optional,
            "+" => Nargs::Some,
            "*" => Nargs::Any,
            other => return Err(Error::invalid(format!("invalid nargs \"{other}\""))),
        })
    }
}

type Completer = Box<dyn Fn(&str, &str, usize) -> Vec<String>>;

/// How a command's arguments complete.
pub enum Complete {
    /// A built-in kind, as `-complete=` names it (`"file"`, `"buffer"`,
    /// ...), or `custom,Func` / `customlist,Func` (`v:lua.` names work).
    Spec(String),
    /// These words: the ones starting with what is typed.
    Words(Vec<String>),
    /// A Rust function of (what is typed, the command line, the cursor
    /// position) returning the matches.
    Fn(Completer),
}

/// What a command's range or count counts (`-addr=`): lines unless said
/// otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Addr {
    Lines,
    Arguments,
    Buffers,
    LoadedBuffers,
    Windows,
    Tabs,
    Quickfix,
    /// Anything: numbers are not checked against the buffer's lines.
    Other,
}

impl Addr {
    fn to_backend(self) -> CommandAddr {
        match self {
            Addr::Lines => CommandAddr::Lines,
            Addr::Arguments => CommandAddr::Arguments,
            Addr::Buffers => CommandAddr::Buffers,
            Addr::LoadedBuffers => CommandAddr::LoadedBuffers,
            Addr::Windows => CommandAddr::Windows,
            Addr::Tabs => CommandAddr::Tabs,
            Addr::Quickfix => CommandAddr::Quickfix,
            Addr::Other => CommandAddr::Other,
        }
    }
}

/// What a command's callback is told.
#[derive(Clone, Debug, Default)]
pub struct CommandArgs {
    /// The arguments as typed.
    pub args: String,
    /// The arguments split on whitespace.
    pub fargs: Vec<String>,
    pub bang: bool,
    /// The range's first and last line (1-based).
    pub line1: usize,
    pub line2: usize,
    /// How many range items were given (0, 1 or 2).
    pub range: u8,
    pub count: Option<u32>,
    pub register: Option<String>,
    /// Command modifiers (`:vertical`, `:silent`, ...) as typed.
    pub mods: String,
}

impl CommandArgs {
    fn from_backend(a: OxiArgs) -> Self {
        Self {
            args: a.args.unwrap_or_default(),
            fargs: a.fargs,
            bang: a.bang,
            line1: a.line1,
            line2: a.line2,
            range: a.range,
            count: a.count,
            register: a.register,
            mods: a.mods.unwrap_or_default(),
        }
    }
}

/// A user command to create: `Command::new("Name").nargs(Nargs::Any)
/// .desc("...").create(|args| ...)`.
#[must_use = "create() it"]
pub struct Command<'a> {
    name: &'a str,
    nargs: Option<Nargs>,
    desc: Option<&'a str>,
    bang: bool,
    range: bool,
    addr: Option<Addr>,
    bar: bool,
    complete: Option<Complete>,
    buffer: Option<Buffer>,
}

impl<'a> Command<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            nargs: None,
            desc: None,
            bang: false,
            range: false,
            addr: None,
            bar: false,
            complete: None,
            buffer: None,
        }
    }

    /// Default: none, or any when it [`complete`](Self::complete)s.
    pub fn nargs(mut self, nargs: Nargs) -> Self {
        self.nargs = Some(nargs);
        self
    }

    pub fn desc(mut self, desc: &'a str) -> Self {
        self.desc = Some(desc);
        self
    }

    /// Accept `!`.
    pub fn bang(mut self) -> Self {
        self.bang = true;
        self
    }

    /// Accept a range (default: the current line).
    pub fn range(mut self) -> Self {
        self.range = true;
        self
    }

    /// Can be followed by `|` and another command.
    /// What its range counts (`-addr=`).
    pub fn addr(mut self, addr: Addr) -> Self {
        self.addr = Some(addr);
        self
    }

    pub fn bar(mut self) -> Self {
        self.bar = true;
        self
    }

    pub fn complete(mut self, complete: Complete) -> Self {
        self.complete = Some(complete);
        self
    }

    /// Make it local to this buffer.
    pub fn buffer(mut self, buf: Buffer) -> Self {
        self.buffer = Some(buf);
        self
    }

    /// Create it (replacing one of the same name), running `callback`.
    pub fn create(self, mut callback: impl FnMut(CommandArgs) + 'static) -> Result<()> {
        let mut o = CreateCommandOpts::builder();
        // Neovim rejects completion for a command that takes no arguments.
        let nargs = self.nargs.or(self.complete.is_some().then_some(Nargs::Any));
        if let Some(n) = nargs {
            o.nargs(n.to_backend());
        }
        if let Some(d) = self.desc {
            o.desc(d);
        }
        if self.bang {
            o.bang(true);
        }
        if self.range {
            o.range(CommandRange::CurrentLine);
        }
        if let Some(a) = self.addr {
            o.addr(a.to_backend());
        }
        if self.bar {
            o.bar(true);
        }
        if let Some(c) = self.complete {
            o.complete(to_backend_complete(c)?);
        }
        let run = nvim_oxi::Function::from_fn_mut(move |args: OxiArgs| {
            callback(CommandArgs::from_backend(args));
            Ok::<_, CbError>(())
        });
        match self.buffer {
            Some(b) => backend::buf(b).create_user_command(self.name, run, &o.build())?,
            None => api::create_user_command(self.name, run, &o.build())?,
        }
        Ok(())
    }
}

/// Delete the user command `name`.
pub fn del(name: &str) -> Result<()> {
    Ok(api::del_user_command(name)?)
}

/// A user command, as listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: String,
    /// What it runs, or (for a Lua/Rust callback) its description.
    pub definition: String,
    /// Its `-nargs` spec (`"0"`, `"1"`, `"_"`, `"?"`, `"+"`, `"*"`).
    pub nargs: String,
    pub bang: bool,
}

/// The user commands (not the built-in ones).
pub fn list() -> Result<Vec<CommandInfo>> {
    let opts = GetCommandsOpts::builder().builtin(false).build();
    Ok(api::get_commands(&opts)?
        .map(|c| CommandInfo {
            name: c.name,
            // Since 0.13 a callback's description has its own key.
            definition: c.definition.filter(|d| !d.is_empty()).or(c.desc).unwrap_or_default(),
            nargs: match c.nargs {
                CommandNArgs::Zero => "0",
                CommandNArgs::One => "1",
                CommandNArgs::OneWithSpaces => "_",
                CommandNArgs::ZeroOrOne => "?",
                CommandNArgs::OneOrMore => "+",
                _ => "*",
            }
            .to_string(),
            bang: c.bang,
        })
        .collect())
}

// -----------------------------------------------------------------------------
// Completion
// -----------------------------------------------------------------------------

fn to_backend_complete(c: Complete) -> Result<CommandComplete> {
    let list = |f: Completer| {
        CommandComplete::CustomList(nvim_oxi::Function::from_fn(move |(lead, line, pos): (String, String, usize)| {
            Ok::<_, CbError>(f(&lead, &line, pos))
        }))
    };
    Ok(match c {
        Complete::Fn(f) => list(f),
        Complete::Words(words) => {
            list(Box::new(move |lead, _, _| words.iter().filter(|w| w.starts_with(lead)).cloned().collect()))
        },
        Complete::Spec(spec) => match spec.split_once(',') {
            // `customlist,F` returns the matches; `custom,F` every candidate
            // as one newline-separated string, which Neovim then filters.
            Some((kind @ ("custom" | "customlist"), func)) => {
                let (is_list, func) = (kind == "customlist", func.to_string());
                list(Box::new(move |lead, line, pos| {
                    let out = call_completer(&func, (lead, line, pos as i64)).unwrap_or_default();
                    if is_list {
                        out.into().unwrap_or_default()
                    } else {
                        let all: String = out.into().unwrap_or_default();
                        all.lines().filter(|w| w.starts_with(lead)).map(str::to_string).collect()
                    }
                }))
            },
            _ => builtin_complete(&spec)?,
        },
    })
}

/// Call a completion function: a `v:lua.` name is a Lua expression, anything
/// else a vimscript function.
fn call_completer(func: &str, args: impl IntoArgs) -> Result<Value> {
    match func.strip_prefix("v:lua.") {
        Some(expr) => {
            vimscript::call("luaeval", (format!("{expr}(_A[1], _A[2], _A[3])"), Value::Array(args.into_args())))
        },
        None => {
            let out: Obj = api::call_function(func, backend::to_array(args.into_args()))?;
            Ok(backend::from_object(out.0))
        },
    }
}

fn builtin_complete(spec: &str) -> Result<CommandComplete> {
    use CommandComplete as C;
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
