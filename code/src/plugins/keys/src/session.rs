//! From a prefix on: the next keys are read here, the popup shows what they
//! can be, and what they come to is run.
//!
//! A mapping is run under another name ([`RUN`]): its own keys start with
//! the prefix, which would lead back here.

use std::cell::Cell;
use std::time::{Duration, Instant};

use wl_nvim::{Buffer, Mode, editor, keymap, option, vimscript};
use wp_ui::Result;

use crate::keys::{look_all, split};
use crate::lists;
use crate::popup::Popup;
use crate::tree::{Entry, Kind, List, Next, name, next, rows};
use crate::triggers::entries;

const RUN: &str = "<Plug>(abstract-keys-run)";

/// What [`show`] shows.
#[derive(Clone, Debug, Default)]
pub struct Show {
    /// The keys pressed already, as in a mapping (`<Leader>l`); none: all.
    pub keys: String,
    /// Only the buffer's own mappings.
    pub local: bool,
}

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// What came of waiting for a key.
enum Pressed {
    Key(String),
    /// The mapping there is already has waited long enough for more.
    Run,
    /// Nobody is there: the popup closes.
    Close,
}

struct Session {
    mode: Mode,
    entries: Vec<Entry>,
    keys: Vec<String>,
    /// The count typed after an operator.
    count: String,
    local: bool,
    /// The popup's title when no key was typed yet.
    title: String,
    delay: Duration,
    popup: Option<Popup>,
    /// The keys it shows what comes after.
    shown: Option<Vec<String>>,
    /// When the last key came.
    since: Instant,
}

/// Show what can follow, at once, and run what is typed.
pub fn show(opts: Show) -> Result<()> {
    let raw: mlua::String = wl_nvim::lua::vim_fn("api.nvim_replace_termcodes")?.call((opts.keys, true, true, true))?;
    let keys: String = wl_nvim::lua::vim_fn("fn.keytrans")?.call(raw)?;
    let mode = if editor::mode().starts_with(['v', 'V', '\u{16}']) { Mode::Visual } else { Mode::Normal };
    let title = if opts.local { "This buffer's keys" } else { "Keys" };
    run(mode, split(&keys), opts.local, title.into(), Duration::ZERO)
}

/// A prefix was pressed.
pub fn start(mode: Mode, keys: Vec<String>) -> Result<()> {
    run(mode, keys, false, "Keys".into(), Duration::from_millis(crate::config().delay_ms))
}

/// An operator waits for what to work on.
pub fn pending() -> Result<()> {
    let replayed = !vimscript::eval::<String>("reg_executing()")?.is_empty() || editor::wait_for_key(0)?;
    if replayed || crate::config().ignore_filetypes.contains(&Buffer::current().filetype()?) {
        return Ok(());
    }
    let operator = split(&vimscript::eval::<String>("keytrans(v:operator)")?);
    let normal = entries(Buffer::current(), Mode::Normal)?;
    let longer = |e: &Entry| {
        matches!(e.kind, Kind::Mapping { .. }) && e.keys.len() > operator.len() && e.keys.starts_with(&operator)
    };
    // The start of a mapping too (`d`, of `ds`): Neovim has waited for the
    // rest already.
    let delay = if normal.iter().any(longer) { 0 } else { crate::config().delay_ms };
    let title = name(&normal, &operator).unwrap_or("Operator").into();
    run(Mode::OperatorPending, Vec::new(), false, title, Duration::from_millis(delay))
}

fn run(mode: Mode, keys: Vec<String>, local: bool, title: String, delay: Duration) -> Result<()> {
    if ACTIVE.replace(true) {
        return Ok(());
    }
    let result = (|| {
        let entries = entries(Buffer::current(), mode)?;
        let popup = None;
        Session {
            mode,
            entries,
            keys,
            count: String::new(),
            local,
            title,
            delay,
            popup,
            shown: None,
            since: Instant::now(),
        }
        .read()
    })();
    ACTIVE.set(false);
    result
}

impl Session {
    fn read(mut self) -> Result<()> {
        loop {
            let or_run = match next(&self.entries, &self.keys) {
                Next::Run(n) => return self.run_mapping(n),
                Next::Type => return self.type_keys(),
                Next::List(list) => {
                    let mut items = lists::entries(list, &self.keys).unwrap_or_default();
                    if items.is_empty() {
                        // Nothing to choose from: Neovim's to say so.
                        return self.type_keys();
                    }
                    self.entries.append(&mut items);
                    self.delay = Duration::ZERO;
                    continue;
                },
                Next::Wait { or_run } => or_run,
            };
            let key = match self.next_key(or_run)? {
                Pressed::Key(key) => key,
                Pressed::Run => {
                    let all = self.keys.len();
                    return self.run_mapping(all);
                },
                Pressed::Close => return self.finish("<Esc>".into()),
            };
            self.since = Instant::now();
            self.keys.push(key);
            if next(&self.entries, &self.keys) == Next::Type && !self.is_known() {
                let key = self.keys.pop().unwrap_or_default();
                if self.control(&key)? {
                    continue;
                }
                return self.finish(key);
            }
        }
    }

    /// Whether the keys are something's, or the start of it.
    fn is_known(&self) -> bool {
        self.entries.iter().any(|e| e.keys.starts_with(&self.keys))
    }

    /// The keys of the popup itself.
    fn control(&mut self, key: &str) -> Result<bool> {
        let digit = key.len() == 1 && key.as_bytes()[0].is_ascii_digit();
        match key {
            "<BS>" if self.keys.pop().is_some() => {},
            "<C-D>" | "<C-U>" if self.popup.as_ref().is_some_and(Popup::can_scroll) => {
                if let Some(popup) = &mut self.popup {
                    popup.scroll(key == "<C-D>")?;
                }
            },
            // `d2w`; a `0` alone is a motion, and known.
            _ if digit && self.mode == Mode::OperatorPending && self.keys.is_empty() => self.count.push_str(key),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The next key, the popup shown meanwhile.
    fn next_key(&mut self, or_run: bool) -> Result<Pressed> {
        let limit = match or_run && option::get::<bool>("timeout")? {
            true => Some(Duration::from_millis(option::get::<u32>("timeoutlen")?.into())),
            false => None,
        };
        let up_to_date = self.shown.as_ref() == Some(&self.keys);
        if !up_to_date && (self.popup.is_some() || !self.wait(self.delay)?) {
            self.show_popup();
        }
        if let Some(limit) = limit
            && !self.wait(limit)?
        {
            return Ok(Pressed::Run);
        }
        let close_after = self.close_after()?;
        let from = Instant::now();
        loop {
            if let Some(limit) = close_after
                && !editor::wait_for_key(limit.saturating_sub(from.elapsed()).as_millis() as u64)?
            {
                return Ok(Pressed::Close);
            }
            // Interrupted: as `<Esc>`.
            let key = editor::getkey().unwrap_or_else(|| "<Esc>".into());
            if key != "<MouseMove>" && !key.is_empty() {
                return Ok(Pressed::Key(key));
            }
        }
    }

    /// How long the popup, if there is one, stays without a key. Always in a
    /// recording: played back, the keys would wait for the next ones.
    fn close_after(&self) -> Result<Option<Duration>> {
        let ms = crate::config().close_after_ms;
        let closes = ms > 0 && self.popup.is_some() && vimscript::eval::<String>("reg_recording()")?.is_empty();
        Ok(closes.then(|| Duration::from_millis(ms)))
    }

    /// Whether a key comes before `limit` has passed since the last.
    fn wait(&self, limit: Duration) -> Result<bool> {
        Ok(editor::wait_for_key(limit.saturating_sub(self.since.elapsed()).as_millis() as u64)?)
    }

    /// Where it can't be shown, the keys still work.
    fn show_popup(&mut self) {
        self.shown = Some(self.keys.clone());
        let rows = rows(&self.entries, &self.keys, self.local);
        let name = match self.keys.is_empty() {
            true => self.title.clone(),
            false => name(&self.entries, &self.keys).unwrap_or_default().into(),
        };
        let title = [look_all(&self.keys), name]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("  ");
        let shown = (|| {
            if self.popup.is_none() {
                self.popup = Some(Popup::new()?);
            }
            match &mut self.popup {
                Some(popup) => popup.show(&title, &rows),
                None => Ok(()),
            }
        })();
        if let Err(e) = shown {
            tracing::debug!("keys: no popup: {e}");
        }
    }

    /// A key that leads nowhere.
    fn finish(mut self, key: String) -> Result<()> {
        self.popup = None;
        let mouse = ["Mouse", "Wheel", "Drag", "Release"].iter().any(|m| key.contains(m));
        if key == "<Esc>" || mouse {
            // The operator is given up too.
            if mouse || self.mode == Mode::OperatorPending {
                editor::feed(&key, "nit");
            }
            return Ok(());
        }
        self.keys.push(key);
        self.type_keys()
    }

    /// As if typed; not when recorded: the keys were, as they were read.
    fn flags(&self, mapped: bool) -> Result<String> {
        let quiet = vimscript::eval::<bool>("reg_recording() != '' || reg_executing() != ''")?;
        Ok(format!("{}i{}", if mapped { "m" } else { "n" }, if quiet { "" } else { "t" }))
    }

    /// The count and the register the first key was typed with: reading it
    /// here has used them up.
    fn before(&self) -> Result<String> {
        if !matches!(self.mode, Mode::Normal | Mode::Visual) {
            return Ok(self.count.clone());
        }
        let count: i64 = editor::vvar("count")?;
        let register: String = editor::vvar("register")?;
        let clipboard: String = option::get("clipboard")?;
        let usual = if clipboard.contains("unnamedplus") {
            "+"
        } else if clipboard.contains("unnamed") {
            "*"
        } else {
            "\""
        };
        let register = if register == usual || register.is_empty() { String::new() } else { format!("\"{register}") };
        Ok(format!("{register}{}", if count > 0 { count.to_string() } else { String::new() }))
    }

    /// Run the mapping of the first `n` keys; the rest are typed after it.
    fn run_mapping(mut self, n: usize) -> Result<()> {
        self.popup = None;
        let (before, mapped, typed) = (self.before()?, self.flags(true)?, self.flags(false)?);
        let rest = self.keys.split_off(n).concat();
        if !keymap::copy(self.mode, &self.keys.concat(), RUN)? {
            // Gone in the meantime.
            return Ok(());
        }
        // Each goes in front of the one before.
        for (keys, flags) in [(rest.as_str(), &mapped), (RUN, &mapped), (before.as_str(), &typed)] {
            if !keys.is_empty() {
                editor::feed(keys, flags);
            }
        }
        Ok(())
    }

    /// Give the keys to Neovim, as its own.
    fn type_keys(mut self) -> Result<()> {
        self.popup = None;
        let item = self.entries.iter().find(|e| e.keys == self.keys && e.kind == Kind::Item);
        let keys = match (item, self.keys.split_last()) {
            (Some(_), Some((key, list))) if is_spelling(&self.entries, list) => {
                lists::spelling_keys(key).unwrap_or_default()
            },
            _ => self.keys.concat(),
        };
        let keys = self.before()? + &keys;
        editor::feed(&keys, &self.flags(false)?);
        Ok(())
    }
}

fn is_spelling(entries: &[Entry], keys: &[String]) -> bool {
    entries.iter().any(|e| e.keys == keys && e.kind == Kind::List(List::Spelling))
}
