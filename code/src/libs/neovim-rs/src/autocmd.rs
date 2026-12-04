//! Autocommands and their groups.

use nvim_oxi::api::{
    self,
    opts::{CreateAugroupOpts, CreateAutocmdOpts, ExecAutocmdsOpts, GetAutocmdsOpts},
    types::AutocmdCallbackArgs,
};

use crate::backend::{self, CbError};
use crate::error::Result;
use crate::value::Value;
use crate::{Buffer, value::IntoValue};

/// An autocommand group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Augroup(u32);

impl Augroup {
    /// Create (or get) the group `name`; `clear` removes its autocommands.
    pub fn create(name: &str, clear: bool) -> Result<Self> {
        Ok(Augroup(api::create_augroup(name, &CreateAugroupOpts::builder().clear(clear).build())?))
    }

    pub const fn from_id(id: u32) -> Self {
        Augroup(id)
    }

    pub const fn id(self) -> u32 {
        self.0
    }

    /// Delete the group and its autocommands.
    pub fn delete(self) -> Result<()> {
        Ok(api::del_augroup_by_id(self.0)?)
    }
}

/// An autocommand, by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AutocmdId(u32);

impl AutocmdId {
    pub const fn from_id(id: u32) -> Self {
        AutocmdId(id)
    }

    pub const fn id(self) -> u32 {
        self.0
    }

    pub fn delete(self) -> Result<()> {
        Ok(api::del_autocmd(self.0)?)
    }
}

/// What an autocommand's callback is told.
#[derive(Clone, Debug)]
pub struct AutocmdArgs {
    pub id: AutocmdId,
    /// The event that fired (`"BufEnter"`, ...).
    pub event: String,
    pub group: Option<Augroup>,
    /// `<abuf>`.
    pub buf: Buffer,
    /// `<afile>`, expanded.
    pub file: String,
    /// `<amatch>`: what the pattern matched.
    pub matched: String,
    /// `data` passed by `nvim_exec_autocmds` (`User` events).
    pub data: Value,
}

impl AutocmdArgs {
    fn from_backend(a: AutocmdCallbackArgs) -> Self {
        Self {
            id: AutocmdId(a.id),
            event: a.event,
            group: a.group.map(Augroup),
            buf: backend::from_buf(&a.buffer),
            file: a.file.to_string_lossy().into_owned(),
            matched: a.r#match,
            data: backend::from_object(a.data),
        }
    }
}

/// An autocommand to create: `Autocmd::new(["BufEnter"]).pattern("*.rs")
/// .group(g).create(|args| ...)`.
#[must_use = "create() it"]
pub struct Autocmd<'a> {
    events: Vec<&'a str>,
    patterns: Vec<&'a str>,
    buffer: Option<Buffer>,
    group: Option<Augroup>,
    once: bool,
    nested: bool,
    desc: Option<&'a str>,
}

impl<'a> Autocmd<'a> {
    pub fn new(events: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            events: events.into_iter().collect(),
            patterns: Vec::new(),
            buffer: None,
            group: None,
            once: false,
            nested: false,
            desc: None,
        }
    }

    /// Fire for these patterns only (default: every one).
    pub fn pattern(mut self, pattern: &'a str) -> Self {
        self.patterns.push(pattern);
        self
    }

    /// Fire for this buffer only (instead of patterns).
    pub fn buffer(mut self, buf: Buffer) -> Self {
        self.buffer = Some(buf);
        self
    }

    pub fn group(mut self, group: Augroup) -> Self {
        self.group = Some(group);
        self
    }

    /// Delete it after it fires once.
    pub fn once(mut self) -> Self {
        self.once = true;
        self
    }

    /// Let it trigger other autocommands.
    pub fn nested(mut self) -> Self {
        self.nested = true;
        self
    }

    pub fn desc(mut self, desc: &'a str) -> Self {
        self.desc = Some(desc);
        self
    }

    /// Create it, calling `callback` when it fires.
    pub fn create(self, callback: impl Fn(AutocmdArgs) + 'static) -> Result<AutocmdId> {
        let mut o = self.opts();
        // Returning `true` would delete the autocommand: always `false`.
        o.callback(move |args: AutocmdCallbackArgs| {
            callback(AutocmdArgs::from_backend(args));
            Ok::<_, CbError>(false)
        });
        Ok(AutocmdId(api::create_autocmd(self.events.iter().copied(), &o.build())?))
    }

    /// Create it, running the Ex command `cmd` when it fires (a plain
    /// `:autocmd`: no Rust involved when it runs).
    pub fn command(self, cmd: &str) -> Result<AutocmdId> {
        let mut o = self.opts();
        o.command(cmd);
        Ok(AutocmdId(api::create_autocmd(self.events.iter().copied(), &o.build())?))
    }

    fn opts(&self) -> nvim_oxi::api::opts::CreateAutocmdOptsBuilder {
        let mut o = CreateAutocmdOpts::builder();
        match self.buffer {
            Some(b) => {
                o.buffer(backend::buf(b));
            },
            None if !self.patterns.is_empty() => {
                o.patterns(self.patterns.iter().copied());
            },
            None => {},
        }
        if let Some(g) = self.group {
            o.group(g.0);
        }
        if self.once {
            o.once(true);
        }
        if self.nested {
            o.nested(true);
        }
        if let Some(d) = self.desc {
            o.desc(d);
        }
        o
    }
}

/// An autocommand, as listed by [`list`].
#[derive(Clone, Debug)]
pub struct AutocmdInfo {
    pub id: Option<AutocmdId>,
    pub event: String,
    pub group: Option<Augroup>,
    pub pattern: String,
    /// Local to this buffer.
    pub buffer: Option<Buffer>,
}

/// The autocommands defined for `events` (every group, every pattern).
pub fn list<'a>(events: impl IntoIterator<Item = &'a str>) -> Result<Vec<AutocmdInfo>> {
    let opts = GetAutocmdsOpts::builder().events(events).build();
    Ok(api::get_autocmds(&opts)?
        .map(|a| AutocmdInfo {
            id: a.id.map(AutocmdId),
            event: a.event,
            group: a.group.map(Augroup),
            pattern: a.pattern,
            buffer: a.buffer.as_ref().map(backend::from_buf),
        })
        .collect())
}

/// Autocommands to fire now, narrowed down: `Exec::new("FileType")
/// .group(g).buffer(b).data(v).run()`.
#[must_use = "run() it"]
pub struct Exec<'a> {
    event: &'a str,
    group: Option<Augroup>,
    buffer: Option<Buffer>,
    pattern: Option<&'a str>,
    data: Option<Value>,
    modeline: bool,
}

impl<'a> Exec<'a> {
    pub fn new(event: &'a str) -> Self {
        Self { event, group: None, buffer: None, pattern: None, data: None, modeline: true }
    }

    /// Only this group's autocommands.
    pub fn group(mut self, group: Augroup) -> Self {
        self.group = Some(group);
        self
    }

    /// As if the event happened in this buffer.
    pub fn buffer(mut self, buf: Buffer) -> Self {
        self.buffer = Some(buf);
        self
    }

    pub fn pattern(mut self, pattern: &'a str) -> Self {
        self.pattern = Some(pattern);
        self
    }

    /// `data` handed to Lua callbacks (`args.data`).
    pub fn data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// Whether to process modelines afterwards (default: yes).
    pub fn modeline(mut self, modeline: bool) -> Self {
        self.modeline = modeline;
        self
    }

    pub fn run(self) -> Result<()> {
        let mut o = ExecAutocmdsOpts::builder();
        o.modeline(self.modeline);
        if let Some(g) = self.group {
            o.group(g.0);
        }
        // Neovim refuses a buffer and a pattern together.
        match (self.buffer, self.pattern) {
            (Some(b), _) => {
                o.buffer(backend::buf(b));
            },
            (None, Some(p)) => {
                o.patterns(p);
            },
            (None, None) => {},
        }
        if let Some(d) = self.data {
            o.data(backend::to_object(d));
        }
        api::exec_autocmds([self.event], &o.build())?;
        Ok(())
    }
}

/// Fire `events` now (`nvim_exec_autocmds`), e.g. a `User` event with a
/// `pattern` and `data`.
pub fn exec(events: &[&str], pattern: Option<&str>, data: Option<impl IntoValue>) -> Result<()> {
    let mut o = ExecAutocmdsOpts::builder();
    if let Some(p) = pattern {
        o.patterns(p);
    }
    if let Some(d) = data {
        o.data(backend::to_object(d.into_value()));
    }
    api::exec_autocmds(events.iter().copied(), &o.build())?;
    Ok(())
}
