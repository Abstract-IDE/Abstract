use mlua::Table;
use wl_utils::opts::{Opts, set};
use wp_ui::geometry::{Position, Size};
use wp_ui::nvim::{Border, TitlePos};
use wp_ui::widget::PopupOptions;

// -----------------------------------------------------------------------------
// Configuration
// -----------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Config {
    /// Float width as a fraction of the editor.
    pub width: f64,
    /// Float height as a fraction of the editor.
    pub height: f64,
    /// Vertical placement within the free space: 0.0 top, 1.0 bottom.
    pub offset_row: f64,
    /// Horizontal placement within the free space: 0.0 left, 1.0 right.
    pub offset_col: f64,
    pub border: Border,
    pub title: String,
    pub title_pos: TitlePos,
    /// Optional global key (normal, insert and terminal mode) that toggles the float.
    pub toggle_key: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            width: 0.6,
            height: 0.4,
            offset_row: 1.0,
            offset_col: 0.5,
            border: Border::Rounded,
            title: "Terminal".to_string(),
            title_pos: TitlePos::Right,
            toggle_key: None,
        }
    }
}

impl Config {
    /// Apply `require("terminal").setup({ .. })`'s table over this.
    pub fn apply(&mut self, opts: &Table) {
        set(&mut self.width, opts.float("width"));
        set(&mut self.height, opts.float("height"));
        set(&mut self.offset_row, opts.float("offset_row"));
        set(&mut self.offset_col, opts.float("offset_col"));
        set(&mut self.border, opts.string("border").map(|b| parse_border(&b)));
        set(&mut self.title, opts.string("title"));
        set(&mut self.title_pos, opts.string("title_pos").map(|p| parse_title_pos(&p)));
        if let Some(keymap) = opts.table("keymap") {
            // `""` or `false`: no toggle key.
            match keymap.get::<mlua::Value>("toggle") {
                Ok(mlua::Value::Boolean(false)) => self.toggle_key = None,
                _ => set(&mut self.toggle_key, keymap.string("toggle").map(|k| Some(k).filter(|k| !k.is_empty()))),
            }
        }
    }

    /// The popup options every terminal float is created with.
    pub fn popup_options(&self) -> PopupOptions {
        PopupOptions {
            size: Size::ratio(self.width, self.height),
            position: Position::Ratio { row: self.offset_row, col: self.offset_col },
            border: self.border,
            title_pos: self.title_pos,
            ..Default::default()
        }
    }

    /// Border title for terminal `index` (0-based) of `count`.
    pub fn title(&self, index: usize, count: usize) -> String {
        format!(" {} {}/{} ", self.title, index + 1, count)
    }
}

fn parse_border(s: &str) -> Border {
    match s {
        "single" => Border::Single,
        "double" => Border::Double,
        "rounded" => Border::Rounded,
        "solid" => Border::Solid,
        "shadow" => Border::Shadow,
        _ => Border::None,
    }
}

fn parse_title_pos(s: &str) -> TitlePos {
    match s {
        "left" => TitlePos::Left,
        "center" => TitlePos::Center,
        _ => TitlePos::Right,
    }
}
