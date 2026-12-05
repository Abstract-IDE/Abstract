//! The `Widget` trait and the layout/interaction plumbing every widget shares.
//!
//! Everything in the view layer is a [`Widget`]: text, layout, spacing,
//! buttons, lists — all the same trait, all composable. Widgets are laid out
//! with a two-phase pass ([`Widget::measure`] then [`Widget::paint`]) and
//! register their interactions during paint via the [`Cx`] context.

use std::rc::Rc;

use crate::view::canvas::Canvas;

/// A measured size in cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub w: u16,
    pub h: u16,
}

impl Size {
    pub fn new(w: u16, h: u16) -> Self {
        Self { w, h }
    }
}

/// Bounds a widget must lay out within: `measure` results should satisfy
/// `min <= size <= max` (enforce with [`Constraints::clamp`]).
#[derive(Clone, Copy, Debug)]
pub struct Constraints {
    pub min_w: u16,
    pub min_h: u16,
    pub max_w: u16,
    pub max_h: u16,
}

impl Constraints {
    /// A practically-infinite bound, used by scrolling viewports to measure
    /// their child's full extent. (Not `u16::MAX` so arithmetic can't overflow.)
    pub const UNBOUNDED: u16 = u16::MAX / 2;

    /// No minimum, the given maximum.
    pub fn loose(max_w: u16, max_h: u16) -> Self {
        Self { min_w: 0, min_h: 0, max_w, max_h }
    }

    /// Exactly the given size.
    pub fn tight(s: Size) -> Self {
        Self { min_w: s.w, min_h: s.h, max_w: s.w, max_h: s.h }
    }

    /// Clamp a size into these bounds.
    pub fn clamp(&self, s: Size) -> Size {
        Size::new(s.w.clamp(self.min_w, self.max_w), s.h.clamp(self.min_h, self.max_h))
    }
}

/// A placed rectangle in canvas cells.
#[derive(Clone, Copy, Debug, Default)]
pub struct Area {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Area {
    /// Shrink on every side by the given insets.
    pub fn shrink(self, left: u16, top: u16, right: u16, bottom: u16) -> Area {
        Area {
            x: self.x.saturating_add(left),
            y: self.y.saturating_add(top),
            w: self.w.saturating_sub(left + right),
            h: self.h.saturating_sub(top + bottom),
        }
    }

    pub fn constraints(self) -> Constraints {
        Constraints::loose(self.w, self.h)
    }

    pub fn contains(self, x: u16, y: u16) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// A key event routed to the focused widget.
///
/// Input coverage note: keys arrive through buffer-local normal-mode maps, so
/// the reachable set is printable ASCII (33–126), the named keys below, and
/// `<C-a>`..`<C-z>`. Arbitrary unicode input is not routable this way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// Ctrl-modified letter, lowercase (e.g. `Ctrl('w')` for `<C-w>`). Never
    /// `Ctrl('h')`: `<C-h>` arrives as [`Key::Backspace`].
    Ctrl(char),
    Enter,
    Backspace,
    Delete,
    Tab,
    BackTab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Esc,
}

/// The named (non-character) keys and the Neovim notation that produces them.
const NAMED_KEYS: &[(&str, Key)] = &[
    ("<CR>", Key::Enter),
    ("<BS>", Key::Backspace),
    ("<Del>", Key::Delete),
    ("<Tab>", Key::Tab),
    ("<S-Tab>", Key::BackTab),
    ("<Left>", Key::Left),
    ("<Right>", Key::Right),
    ("<Up>", Key::Up),
    ("<Down>", Key::Down),
    ("<Home>", Key::Home),
    ("<End>", Key::End),
    ("<PageUp>", Key::PageUp),
    ("<PageDown>", Key::PageDown),
    ("<Esc>", Key::Esc),
];

/// Offsets that keep the three kinds of key apart in the integer encoding
/// used to carry a key through a Lua keymap (chars are below `0x110000`).
const CTRL_BASE: i64 = 0x20_0000;
const NAMED_BASE: i64 = 0x40_0000;

impl Key {
    /// Encode as an integer (the inverse of [`Key::from_code`]).
    pub(crate) fn code(self) -> i64 {
        match self {
            Key::Char(c) => c as i64,
            Key::Ctrl(c) => CTRL_BASE + c as i64,
            named => {
                let index = NAMED_KEYS.iter().position(|(_, k)| *k == named).expect("every named key is listed");
                NAMED_BASE + index as i64
            },
        }
    }

    /// The key a keymap lhs names: one character (`"n"`), or a key in
    /// Neovim's notation that a surface captures (`"<CR>"`, `"<C-d>"`,
    /// `"<Space>"`). `None` for anything else (a sequence, `<leader>…`).
    pub fn parse(lhs: &str) -> Option<Key> {
        let mut chars = lhs.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return Some(Key::Char(c));
        }
        Key::bindings()
            .into_iter()
            .find(|(l, _)| l.eq_ignore_ascii_case(lhs))
            .and_then(|(_, code)| Key::from_code(code))
    }

    /// Decode an integer produced by [`Key::code`].
    pub(crate) fn from_code(code: i64) -> Option<Key> {
        if code >= NAMED_BASE {
            NAMED_KEYS.get((code - NAMED_BASE) as usize).map(|(_, k)| *k)
        } else if code >= CTRL_BASE {
            char::from_u32((code - CTRL_BASE) as u32).map(Key::Ctrl)
        } else {
            char::from_u32(code as u32).map(Key::Char)
        }
    }

    /// Every key a surface captures, as `(keymap lhs, code)`: the named keys,
    /// `<Space>`, printable ASCII, and `<C-a>`..`<C-z>` (minus `<C-c>`, which
    /// stays Neovim's interrupt).
    ///
    /// `<C-h>` is delivered as [`Key::Backspace`], not `Ctrl('h')`: many
    /// terminals send `^H` for the Backspace key. (`<C-i>`, `<C-m>` and `<C-[>`
    /// are the same keys as `<Tab>`, `<CR>` and `<Esc>` to Neovim, so they
    /// already arrive as those.)
    pub(crate) fn bindings() -> Vec<(String, i64)> {
        let mut keys: Vec<(String, i64)> = NAMED_KEYS.iter().map(|(lhs, key)| (lhs.to_string(), key.code())).collect();
        keys.push(("<Space>".into(), Key::Char(' ').code()));
        for ch in '!'..='~' {
            let lhs = match ch {
                '<' => "<lt>".to_string(),
                // A bare `|` or `\` is not a valid keymap lhs.
                '|' => "<Bar>".to_string(),
                '\\' => "<Bslash>".to_string(),
                _ => ch.to_string(),
            };
            keys.push((lhs, Key::Char(ch).code()));
        }
        for ch in ('a'..='z').filter(|&c| c != 'c') {
            let key = if ch == 'h' { Key::Backspace } else { Key::Ctrl(ch) };
            keys.push((format!("<C-{ch}>"), key.code()));
        }
        keys
    }
}

/// Main-axis (along the layout direction) distribution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MainAxis {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// Cross-axis (perpendicular) alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrossAxis {
    #[default]
    Start,
    Center,
    End,
    Stretch,
}

/// 2D alignment for [`crate::view::Align`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alignment {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Alignment {
    /// Offset to place a `child` of size `(cw, ch)` inside `(w, h)`.
    pub fn offset(self, w: u16, h: u16, cw: u16, ch: u16) -> (u16, u16) {
        let dx = w.saturating_sub(cw);
        let dy = h.saturating_sub(ch);
        let (fx, fy): (f32, f32) = match self {
            Alignment::TopLeft => (0.0, 0.0),
            Alignment::Top => (0.5, 0.0),
            Alignment::TopRight => (1.0, 0.0),
            Alignment::Left => (0.0, 0.5),
            Alignment::Center => (0.5, 0.5),
            Alignment::Right => (1.0, 0.5),
            Alignment::BottomLeft => (0.0, 1.0),
            Alignment::Bottom => (0.5, 1.0),
            Alignment::BottomRight => (1.0, 1.0),
        };
        ((dx as f32 * fx) as u16, (dy as f32 * fy) as u16)
    }
}

/// A registered interactive region: where it is and how it handles keys.
pub struct Focusable {
    pub area: Area,
    /// Optional stable identity (see [`crate::view::Keyed`]): when the tree
    /// changes shape between rebuilds, focus follows the key, not the index.
    pub key: Option<Rc<str>>,
    pub handle: Rc<dyn Fn(Key) -> bool>,
}

/// The deferred paint closure an [`Overlay`] runs after the main tree.
type OverlayPaint = Box<dyn FnOnce(&mut Cx, Area, &mut Canvas)>;

/// A deferred paint that runs after the main tree — drawn above everything.
pub struct Overlay {
    paint: OverlayPaint,
}

/// Paint-time context: tracks focus and collects interactions.
///
/// A widget that wants to be interactive calls [`Cx::will_focus`] (to style
/// itself) and [`Cx::register`] (to receive key events when focused). Focus ids
/// are assigned by registration order, which is stable across rebuilds.
pub struct Cx {
    pub focused: usize,
    pub focusables: Vec<Focusable>,
    overlays: Vec<Overlay>,
    embeds: Vec<(crate::view::canvas::ScreenMap, Area, crate::view::embed::EmbeddedWindow)>,
    scrolls: Vec<(crate::view::canvas::ScreenMap, Area, ScrollHandler)>,
    clicks: Vec<(crate::view::canvas::ScreenMap, Area, ClickHandler)>,
    /// Moves the surface's focus to a widget (by its focus id).
    focuser: Option<Rc<dyn Fn(usize)>>,
}

/// Handles a mouse-wheel scroll over a widget: `rows` > 0 scrolls down.
pub type ScrollHandler = Rc<dyn Fn(i32)>;

/// A left click on a widget: where, relative to the area it registered with
/// [`Cx::on_click`], and whether it completes a double click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Click {
    pub row: u16,
    pub col: u16,
    pub double: bool,
}

/// Handles a [`Click`] on a widget.
pub type ClickHandler = Rc<dyn Fn(Click)>;

impl Cx {
    pub fn new(focused: usize) -> Self {
        Self {
            focused,
            focusables: Vec::new(),
            overlays: Vec::new(),
            embeds: Vec::new(),
            scrolls: Vec::new(),
            clicks: Vec::new(),
            focuser: None,
        }
    }

    /// What moves the focus (the surface's runtime sets it each frame).
    pub(crate) fn set_focuser(&mut self, f: Rc<dyn Fn(usize)>) {
        self.focuser = Some(f);
    }

    /// A function moving the focus to the widget of focus id `id` (what
    /// [`Cx::register`] returned). Does nothing outside a surface.
    pub fn focuser(&self) -> Rc<dyn Fn(usize)> {
        self.focuser.clone().unwrap_or_else(|| Rc::new(|_| {}))
    }

    /// Make `area` (of the canvas `map` came from) a click target of the
    /// focusable widget `id`: a click focuses it, then `handler` runs.
    pub fn clickable(
        &mut self,
        map: crate::view::canvas::ScreenMap,
        area: Area,
        id: usize,
        handler: impl Fn(Click) + 'static,
    ) {
        let focus = self.focuser();
        self.on_click(
            map,
            area,
            Rc::new(move |click| {
                focus(id);
                handler(click);
            }),
        );
    }

    /// Make `area` (of the canvas `map` came from) react to the mouse wheel
    /// and touchpad: `handler(rows)`, rows > 0 for down. When regions nest,
    /// the innermost one under the pointer gets the scroll.
    pub fn on_scroll(&mut self, map: crate::view::canvas::ScreenMap, area: Area, handler: ScrollHandler) {
        self.scrolls.push((map, area, handler));
    }

    /// Make `area` (of the canvas `map` came from) react to left clicks:
    /// `handler(click)`. When regions nest, the innermost one under the
    /// pointer gets the click; a click on no region does what it does in
    /// Neovim.
    pub fn on_click(&mut self, map: crate::view::canvas::ScreenMap, area: Area, handler: ClickHandler) {
        self.clicks.push((map, area, handler));
    }

    /// The frame's click regions on the root canvas (call after painting).
    pub(crate) fn take_clicks(&mut self) -> Vec<(Area, ClickHandler)> {
        std::mem::take(&mut self.clicks)
            .into_iter()
            .filter_map(|(map, area, handler)| map.map(area).map(|a| (a, handler)))
            .collect()
    }

    /// The frame's scroll regions on the root canvas (call after painting).
    pub(crate) fn take_scrolls(&mut self) -> Vec<(Area, ScrollHandler)> {
        std::mem::take(&mut self.scrolls)
            .into_iter()
            .filter_map(|(map, area, handler)| map.map(area).map(|a| (a, handler)))
            .collect()
    }

    /// Lay an embedded window over `area` (of the canvas `map` came from)
    /// once the frame is painted. See [`crate::view::Embed`].
    pub fn embed(&mut self, map: crate::view::canvas::ScreenMap, area: Area, win: crate::view::embed::EmbeddedWindow) {
        self.embeds.push((map, area, win));
    }

    /// The frame's embeds with their areas on the root canvas (embeds
    /// scrolled out of view are left out). Call after the whole frame is
    /// painted: viewports position their content late.
    pub(crate) fn take_embeds(&mut self) -> Vec<(crate::view::embed::EmbeddedWindow, Area)> {
        std::mem::take(&mut self.embeds)
            .into_iter()
            .filter_map(|(map, area, win)| map.map(area).map(|a| (win, a)))
            .collect()
    }

    /// The focus id the next widget to [`Cx::register`] gets.
    pub fn next_focus_id(&self) -> usize {
        self.focusables.len()
    }

    /// Whether the *next* widget to register will be the focused one.
    pub fn will_focus(&self) -> bool {
        self.focusables.len() == self.focused
    }

    /// Register an interactive region; returns its focus id.
    pub fn register(&mut self, area: Area, handle: Rc<dyn Fn(Key) -> bool>) -> usize {
        let id = self.focusables.len();
        self.focusables.push(Focusable { area, key: None, handle });
        id
    }

    /// Register an interactive region with a stable focus key.
    pub fn register_keyed(&mut self, key: &str, area: Area, handle: Rc<dyn Fn(Key) -> bool>) -> usize {
        let id = self.register(area, handle);
        self.focusables[id].key = Some(Rc::from(key));
        id
    }

    /// Defer a paint until after the main tree: it draws above everything
    /// (dropdown lists, tooltips). The closure receives the full canvas area
    /// and may register focusables of its own.
    pub fn overlay(&mut self, paint: impl FnOnce(&mut Cx, Area, &mut Canvas) + 'static) {
        self.overlays.push(Overlay { paint: Box::new(paint) });
    }

    /// Run all deferred overlay paints (the runtime calls this after the main
    /// tree; overlays may enqueue further overlays, which also run).
    pub fn run_overlays(&mut self, area: Area, canvas: &mut Canvas) {
        while !self.overlays.is_empty() {
            let batch = std::mem::take(&mut self.overlays);
            for overlay in batch {
                (overlay.paint)(self, area, canvas);
            }
        }
    }
}

/// The one trait everything in the view layer implements.
pub trait Widget {
    /// Desired size within `c` (no side effects).
    fn measure(&self, c: Constraints) -> Size;

    /// Draw into `area` and register any interactions on `cx`.
    fn paint(&self, cx: &mut Cx, area: Area, canvas: &mut Canvas);

    /// Flex weight along a parent's main axis (0 = fixed size).
    fn flex(&self) -> u16 {
        0
    }
}

/// A boxed widget — the type stored as a child in the tree.
pub type Element = Box<dyn Widget>;

/// A boxed widget is a widget, so a child chosen at runtime can be passed
/// anywhere a widget is expected (`Padding::all(1, if x { a } else { b })`).
impl Widget for Element {
    fn measure(&self, c: Constraints) -> Size {
        (**self).measure(c)
    }

    fn paint(&self, cx: &mut Cx, area: Area, canvas: &mut Canvas) {
        (**self).paint(cx, area, canvas)
    }

    fn flex(&self) -> u16 {
        (**self).flex()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_parse_from_their_lhs() {
        assert_eq!(Key::parse("n"), Some(Key::Char('n')));
        assert_eq!(Key::parse("<CR>"), Some(Key::Enter));
        assert_eq!(Key::parse("<cr>"), Some(Key::Enter));
        assert_eq!(Key::parse("<C-d>"), Some(Key::Ctrl('d')));
        assert_eq!(Key::parse("<Space>"), Some(Key::Char(' ')));
        assert_eq!(Key::parse("gg"), None);
        assert_eq!(Key::parse("<leader>f"), None);
    }

    #[test]
    fn key_codes_round_trip() {
        let keys = [
            Key::Char('a'),
            Key::Char(' '),
            Key::Char('~'),
            Key::Char('日'),
            Key::Ctrl('w'),
            Key::Enter,
            Key::Backspace,
            Key::Delete,
            Key::Tab,
            Key::BackTab,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
            Key::Esc,
        ];
        for key in keys {
            assert_eq!(Key::from_code(key.code()), Some(key), "{key:?}");
        }
    }

    #[test]
    fn bindings_are_unique_and_decodable() {
        let bindings = Key::bindings();
        let mut lhs: Vec<&str> = bindings.iter().map(|(lhs, _)| lhs.as_str()).collect();
        lhs.sort_unstable();
        let before = lhs.len();
        lhs.dedup();
        assert_eq!(lhs.len(), before, "duplicate lhs");
        assert!(bindings.iter().all(|(_, code)| Key::from_code(*code).is_some()));
        // Every printable ASCII char is reachable.
        for ch in ' '..='~' {
            assert!(bindings.iter().any(|(_, code)| *code == Key::Char(ch).code()), "{ch:?}");
        }
        // `<C-h>` is Backspace (terminals send ^H for it).
        assert!(bindings.iter().any(|(lhs, code)| lhs == "<C-h>" && *code == Key::Backspace.code()));
    }
}
