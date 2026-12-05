//! The dashboard as an ab-nui widget tree: the logo, the menu (a [`List`]
//! with each item's key bound through [`Keyed`]) and the footer, centred in
//! the window.

use std::rc::Rc;

use wp_ui::text::{Line, Span, display_width};
use wp_ui::view::{Center, Column, CrossAxis, Element, ItemCx, Key, Keyed, List, ListState, SizedBox, Text};

use crate::config::{Config, Item};
use crate::hl;

/// Blank rows between the logo and the menu.
const GAP_HEADER: u16 = 1;
/// Blank rows between the menu and the footer.
const GAP_FOOTER: u16 = 4;

/// Build the tree. `run(i)` runs item `i` (its key, or `<CR>` on it).
pub fn tree(config: &Config, footer: &[Line], menu: &ListState, run: Rc<dyn Fn(usize)>) -> Center {
    let mut rows: Vec<Element> = Vec::new();

    if !config.header.is_empty() {
        // One block, so the logo's lines stay aligned with each other.
        let logo = config.header.iter().map(|l| Box::new(Text::new(l.clone()).fg(hl::HEADER)) as Element).collect();
        rows.push(Box::new(Column::new(logo)));
        rows.push(Box::new(SizedBox::h(GAP_HEADER)));
    }

    let width = config.width;
    let list = {
        let run = run.clone();
        List::with_render(config.items.clone(), menu, move |item, cx| item_line(item, cx, width))
            .gutter(false)
            .scrollbar(false)
            .on_select(move |i| run(i))
    };
    let mut keyed = Keyed::new(list);
    for (i, item) in config.items.iter().enumerate() {
        if let Some(key) = Key::parse(&item.key) {
            let run = run.clone();
            keyed = keyed.on_key(key, move || run(i));
        }
    }
    rows.push(Box::new(keyed));

    if !footer.is_empty() {
        rows.push(Box::new(SizedBox::h(GAP_FOOTER)));
        rows.extend(footer.iter().map(|l| Box::new(Text::from_line(l.clone())) as Element));
    }

    Center::new(Column::new(rows).cross(CrossAxis::Center))
}

/// `icon  desc ........ key`, `width` cells wide (narrowed to the row).
fn item_line(item: &Item, cx: &ItemCx, width: u16) -> Line {
    let icon = format!("{}  ", item.icon);
    let width = width.min(cx.width);
    let used = display_width(&icon) + display_width(&item.desc) + display_width(&item.key);
    let fill = width.saturating_sub(used).max(1);
    Line::from_spans([
        Span::hl(icon, hl::ICON),
        Span::hl(item.desc.clone(), hl::DESC),
        Span::raw(" ".repeat(fill as usize)),
        Span::hl(item.key.clone(), hl::KEY),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Action;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.text.as_str()).collect()
    }

    fn cx(width: u16) -> ItemCx {
        ItemCx { index: 0, selected: false, marked: false, focused: true, width }
    }

    #[test]
    fn items_are_padded_to_the_menu_width() {
        let item = Item::new("N", "New File", "n", Action::command("ene"));
        assert_eq!(text(&item_line(&item, &cx(80), 20)), format!("N  New File{}n", " ".repeat(8)));
    }

    #[test]
    fn a_narrow_row_keeps_a_space_before_the_key() {
        let item = Item::new("N", "New File", "n", Action::command("ene"));
        assert_eq!(text(&item_line(&item, &cx(5), 20)), "N  New File n");
    }
}
