//! The tags, the scopes, and everywhere there are tags, in a list.

use std::cell::RefCell;
use std::path::Path;

use wl_utils::paths;
use wp_ui::Result;
use wp_ui::geometry::{Position, Size};
use wp_ui::icons;
use wp_ui::text::display_width;
use wp_ui::widget::{Menu, MenuItem, MenuOptions, Popup};

use crate::files::{self, say};
use crate::scope::{Place, Scope};
use crate::setup::{config, report};
use crate::store;
use crate::tags::Tag;

/// The widest a directory is shown.
const WIDEST: usize = 60;

thread_local! {
    /// The list open.
    static OPEN: RefCell<Option<Popup>> = const { RefCell::new(None) };
}

/// Close the list, if one is open.
fn close() -> bool {
    match OPEN.take().filter(Popup::is_open) {
        Some(popup) => {
            popup.close();
            true
        },
        None => false,
    }
}

/// List the tags. `<CR>` or a number opens one, `<C-s>`, `<C-v>` and `<C-t>`
/// in a split, a vertical one or a tab; `dd` or `x` removes it, `J` and `K`
/// move it.
pub fn tags() -> Result<()> {
    tags_of(files::here()?, None)
}

/// List the tags, or close the list.
pub fn toggle_tags() -> Result<()> {
    if close() { Ok(()) } else { tags() }
}

/// List the scopes, or close the list.
pub fn toggle_scopes() -> Result<()> {
    if close() { Ok(()) } else { scopes() }
}

fn menu<T: Clone + 'static>(title: &str, items: Vec<MenuItem<T>>) -> Result<Menu<T>> {
    let options = MenuOptions {
        title: Some(format!(" {title} ")),
        size: Size::fit_content(90, 20),
        position: Position::Center,
        ..Default::default()
    };
    Menu::new(items, options)
}

fn show<T: Clone + 'static>(menu: Menu<T>, then: impl Fn(T) -> Result<()> + 'static) -> Result<()> {
    close();
    OPEN.set(Some(menu.popup().clone()));
    menu.open(move |chosen| {
        if let Some(chosen) = chosen {
            report(then(chosen));
        }
    })
}

/// The tags of `place`, the cursor on `at` (or on the current file).
fn tags_of(place: Place, at: Option<usize>) -> Result<()> {
    let tags = store::load(&place).map_err(files::failed)?;
    if tags.is_empty() {
        close();
        return say(&format!("No tags in {}", name(&place)));
    }
    let current = wl_nvim::Buffer::current().name().unwrap_or_default();
    let selected = at.or_else(|| crate::tags::position(&tags, &current)).unwrap_or(0).min(tags.len() - 1);
    let items = labels(&tags, &place.root, config().icons).into_iter().zip(tags.clone());
    let mut menu = menu(&format!("Tags: {}", name(&place)), items.map(|(l, t)| MenuItem::new(l, t)).collect())?;
    menu.selected().set(selected);

    for (key, how) in [("<C-s>", "split"), ("<C-v>", "vsplit"), ("<C-t>", "tabedit")] {
        menu = menu.on_item(key, move |_, tag: Tag| report(files::open(&tag, how)));
    }
    for n in 1..=tags.len().min(9) {
        let tag = tags[n - 1].clone();
        menu = menu.on_item(n.to_string(), move |_, _| report(files::open(&tag, "edit")));
    }
    // These change the tags, and show them again.
    for key in ["dd", "x"] {
        let place = place.clone();
        menu = menu.on_item(key, move |i, tag| {
            let removed = files::update(&place, |tags| tags.retain(|t| t.path != tag.path));
            report(removed.and_then(|()| tags_of(place.clone(), Some(i))));
        });
    }
    for (key, down) in [("J", true), ("K", false)] {
        let place = place.clone();
        menu = menu.on_item(key, move |_, tag| {
            let to = files::update(&place, |tags| shift(tags, &tag.path, down));
            report(to.and_then(|to| tags_of(place.clone(), to)));
        });
    }
    show(menu, |tag| files::open(&tag, "edit"))
}

/// Move the tag of `path` a place down, or up; where it is then.
fn shift(tags: &mut [Tag], path: &str, down: bool) -> Option<usize> {
    let i = crate::tags::position(tags, path)?;
    let to = if down { (i + 1).min(tags.len() - 1) } else { i.saturating_sub(1) };
    tags.swap(i, to);
    Some(to)
}

/// `1  icon name  directory`, lined up.
fn labels(tags: &[Tag], root: &str, icon: bool) -> Vec<String> {
    let file = |t: &Tag| t.path.rsplit('/').next().unwrap_or_default().to_string();
    let widest = tags.iter().map(|t| display_width(&file(t))).max().unwrap_or(0) as usize;
    let label = |(i, t): (usize, &Tag)| {
        let name = file(t);
        let dir = Path::new(&t.path).parent().unwrap_or(Path::new(""));
        let dir = if root.is_empty() { dir } else { dir.strip_prefix(root).unwrap_or(dir) };
        let icon =
            if icon { icons::file(&t.path).map(|(i, _)| format!("{i} ")).unwrap_or_default() } else { "".into() };
        let pad = " ".repeat(widest - display_width(&name) as usize);
        format!("{}  {icon}{name}{pad}  {}", i + 1, dir.display()).trim_end().to_string()
    };
    tags.iter().enumerate().map(label).collect()
}

fn name(place: &Place) -> String {
    if place.root.is_empty() {
        return "everywhere".into();
    }
    let dir = paths::display(Path::new(&place.root), &std::env::var("HOME").unwrap_or_default(), WIDEST);
    if place.branch.is_empty() { dir } else { format!("{dir} ({})", place.branch) }
}

/// Choose what has tags of its own, and list them. Until Neovim quits.
pub fn scopes() -> Result<()> {
    let widest = Scope::ALL.iter().map(|s| s.name().len()).max().unwrap_or(0);
    let items = Scope::ALL.map(|s| MenuItem::new(format!("{:widest$}  {}", s.name(), s.describe()), s));
    let menu = menu("Scopes", items.into())?;
    menu.selected().set(Scope::ALL.iter().position(|&s| s == files::scope()).unwrap_or(0));
    show(menu, |scope| {
        files::set_scope(scope);
        tags()
    })
}

/// List everywhere there are tags, and the tags of the one chosen.
pub fn loaded() -> Result<()> {
    let places = store::places().map_err(files::failed)?;
    if places.is_empty() {
        return say("Nothing is tagged yet");
    }
    let items = places
        .into_iter()
        .map(|(p, n)| MenuItem::new(format!("{}  {n} {}", name(&p), if n == 1 { "tag" } else { "tags" }), p));
    show(menu("Tagged", items.collect())?, |place| tags_of(place, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(paths: &[&str]) -> Vec<Tag> {
        paths.iter().map(|p| Tag { path: p.to_string(), cursor: (1, 0) }).collect()
    }

    #[test]
    fn rows() {
        let t = tags(&["/r/src/main.rs", "/r/a.c", "/other/b"]);
        assert_eq!(labels(&t, "/r", false), ["1  main.rs  src", "2  a.c", "3  b        /other"]);
    }

    #[test]
    fn moved() {
        let mut t = tags(&["a", "b"]);
        assert_eq!(shift(&mut t, "a", true), Some(1));
        assert_eq!(shift(&mut t, "a", true), Some(1));
        assert_eq!(shift(&mut t, "a", false), Some(0));
        assert_eq!(t, tags(&["a", "b"]));
    }
}
