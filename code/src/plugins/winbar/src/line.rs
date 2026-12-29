//! What the bar says, and what of it fits. No Neovim here.

use wp_ui::text::{Line, display_width, truncate_line};

pub const NAME: &str = "WinBar";
pub const FILE: &str = "AbstractWinbarFile";
pub const MODIFIED: &str = "AbstractWinbarModified";
pub const SEPARATOR: &str = "AbstractWinbarSeparator";

/// What a click calls; it also tells our bars from others.
pub const CLICK: &str = "v:lua.require'winbar'.click";
const MODIFIED_MARK: &str = "●";
const CUT: &str = "…";
/// The cells of a name at most.
const MAX_NAME: u16 = 40;

/// The file, or a symbol.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub icon: String,
    pub icon_hl: String,
    pub name: String,
    pub name_hl: String,
    pub modified: bool,
}

impl Part {
    fn name(&self) -> String {
        let one_line = self.name.replace(['\n', '\r'], " ");
        truncate_line(&Line::raw(one_line.trim()), MAX_NAME).text()
    }

    fn width(&self) -> usize {
        let icon = if self.icon.is_empty() { 0 } else { display_width(&self.icon) as usize + 1 };
        icon + display_width(&self.name()) as usize + if self.modified { 2 } else { 0 }
    }
}

fn escape(text: &str) -> String {
    text.replace('%', "%%")
}

/// The bar's text (`'winbar'`'s format), and the column each part starts at
/// (`None`: it didn't fit).
pub fn render(parts: &[Part], separator: &str, width: usize) -> (String, Vec<Option<usize>>) {
    let between = display_width(separator) as usize + 2;
    let mut total = 1 + parts.iter().map(Part::width).sum::<usize>() + between * parts.len().saturating_sub(1);
    // The outer symbols go first: the file and the innermost say the most.
    let mut skipped = 0;
    while total > width && skipped + 2 < parts.len() {
        if skipped == 0 {
            total += 1 + between;
        }
        total -= parts[1 + skipped].width() + between;
        skipped += 1;
    }
    let mut out = String::from(" ");
    let mut col = 1;
    let mut starts = vec![None; parts.len()];
    let separate = |out: &mut String, col: &mut usize| {
        out.push_str(&format!(" %#{SEPARATOR}#{}%#{NAME}# ", escape(separator)));
        *col += between;
    };
    for (i, part) in parts.iter().enumerate() {
        if (1..=skipped).contains(&i) {
            if i == 1 {
                separate(&mut out, &mut col);
                out.push_str(CUT);
                col += 1;
            }
            continue;
        }
        if i > 0 {
            separate(&mut out, &mut col);
        }
        starts[i] = Some(col);
        col += part.width();
        out.push_str(&format!("%{i}@{CLICK}@"));
        if !part.icon.is_empty() {
            out.push_str(&format!("%#{}#{}%#{NAME}# ", part.icon_hl, escape(&part.icon)));
        }
        out.push_str(&format!("%#{}#{}", part.name_hl, escape(&part.name())));
        if part.modified {
            out.push_str(&format!(" %#{MODIFIED}#{MODIFIED_MARK}"));
        }
        out.push_str(&format!("%#{NAME}#%X"));
    }
    (out, starts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &str) -> Part {
        Part { icon: "i".into(), icon_hl: "I".into(), name: name.into(), name_hl: "N".into(), modified: false }
    }

    /// As it shows on screen.
    fn shown(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('%') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            rest = match rest.as_bytes()[0] {
                b'%' => {
                    out.push('%');
                    &rest[1..]
                },
                b'#' => &rest[2 + rest[1..].find('#').unwrap()..],
                b'X' => &rest[1..],
                _ => {
                    let from = rest.find('@').unwrap() + 1;
                    &rest[from + rest[from..].find('@').unwrap() + 1..]
                },
            };
        }
        out + rest
    }

    #[test]
    fn it_has_the_file_and_the_symbols() {
        let mut file = part("100%.rs");
        file.modified = true;
        let (text, starts) = render(&[file, part("a"), part("b")], ">", 80);
        assert_eq!(shown(&text), " i 100%.rs ● > i a > i b");
        assert_eq!(starts, [Some(1), Some(15), Some(21)]);
        for (start, name) in starts.iter().zip(["i 100", "i a", "i b"]) {
            let at: String = shown(&text).chars().skip(start.unwrap()).collect();
            assert!(at.starts_with(name), "{at}");
        }
    }

    #[test]
    fn the_outer_symbols_go_first_when_it_is_tight() {
        let parts = [part("file"), part("outer"), part("middle"), part("inner")];
        let full = " i file > i outer > i middle > i inner";
        assert_eq!(shown(&render(&parts, ">", full.len()).0), full);
        let (text, starts) = render(&parts, ">", full.len() - 1);
        assert_eq!(shown(&text), " i file > … > i middle > i inner");
        assert_eq!(starts, [Some(1), None, Some(14), Some(25)]);
        // The file and the innermost always stay.
        assert_eq!(shown(&render(&parts, ">", 5).0), " i file > … > i inner");
        assert_eq!(shown(&render(&parts[..1], ">", 2).0), " i file");
    }

    #[test]
    fn a_name_is_one_short_line() {
        let (text, _) = render(&[part(&format!("a\nb{}", "x".repeat(90)))], ">", 200);
        assert!(shown(&text).starts_with(" i a b") && display_width(&shown(&text)) <= MAX_NAME + 3);
    }
}
