//! Options: [`Config`], given to [`crate::setup`].

use std::fmt;
use std::rc::Rc;

use wp_ui::Result;
use wp_ui::text::Line;

use crate::footer;

/// What an [`Item`] does when chosen.
#[derive(Clone)]
pub enum Action {
    /// An Ex command (`":ene | startinsert"`; the leading `:` is optional).
    Command(String),
    /// Rust code; an error is shown as a notification.
    Run(Rc<dyn Fn() -> Result<()>>),
}

impl Action {
    pub fn command(cmd: impl Into<String>) -> Self {
        Self::Command(cmd.into())
    }

    pub fn run(f: impl Fn() -> Result<()> + 'static) -> Self {
        Self::Run(Rc::new(f))
    }
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command(cmd) => f.debug_tuple("Command").field(cmd).finish(),
            Self::Run(_) => f.write_str("Run(..)"),
        }
    }
}

/// One line of the menu: `icon desc ........ key`.
#[derive(Clone, Debug)]
pub struct Item {
    pub icon: String,
    pub desc: String,
    /// Pressed on the dashboard, runs the item (a buffer-local mapping).
    pub key: String,
    pub action: Action,
}

impl Item {
    pub fn new(icon: &str, desc: &str, key: &str, action: Action) -> Self {
        Self { icon: icon.into(), desc: desc.into(), key: key.into(), action }
    }
}

/// The lines under the menu, built each time the dashboard is drawn.
pub type Footer = Rc<dyn Fn() -> Vec<Line>>;

#[derive(Clone)]
pub struct Config {
    /// The logo, one string per line; drawn centred as a block.
    pub header: Vec<String>,
    pub items: Vec<Item>,
    /// Width of the menu, in cells (narrowed to fit the window).
    pub width: u16,
    pub footer: Footer,
    /// Hide the status line while the dashboard is on screen.
    pub hide_statusline: bool,
    /// Hide the cursor while it is in the dashboard (normal mode; the
    /// selection shows where you are). It shows again on the command line
    /// and when you leave.
    pub hide_cursor: bool,
    /// Show the dashboard when Neovim starts without files to edit.
    pub on_startup: bool,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("header", &self.header)
            .field("items", &self.items)
            .field("width", &self.width)
            .field("hide_statusline", &self.hide_statusline)
            .field("hide_cursor", &self.hide_cursor)
            .field("on_startup", &self.on_startup)
            .finish_non_exhaustive()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            header: LOGO.iter().map(|l| l.to_string()).collect(),
            items: vec![
                Item::new("\u{f0f6}", "New File", "n", Action::command("ene | startinsert")),
                Item::new("\u{f426}", "Quit", "q", Action::command("qa")),
            ],
            width: 32,
            footer: Rc::new(|| vec![footer::info()]),
            hide_statusline: true,
            hide_cursor: true,
            on_startup: true,
        }
    }
}

/// Abstract's "A" (Nerd Font powerline slopes for the diagonals).
pub const LOGO: [&str; 6] = [
    "┃█████\u{e0b8}       ",
    "┃██ \u{e0be}██\u{e0b8}      ",
    "┃██  \u{e0be}██\u{e0b8}     ",
    "┃██ ████████  ",
    "┃██    \u{e0be}██\u{e0b8}   ",
    "┃██     \u{e0be}██\u{e0b8}  ",
];
