//! Asking the user: a choice (`vim.ui.select`, Seek's picker in Abstract)
//! and a yes or no (a small modal float of our own).

use std::cell::RefCell;

use std::rc::Rc;

use wp_ui::prelude::*;
use wp_ui::text::{display_width, wrap_line};
use wp_ui::theme::groups;

/// Ask to pick one of `items`; `then` gets its index (not called when the
/// choice is cancelled).
pub fn select(prompt: &str, items: &[String], then: impl FnOnce(usize) + 'static) -> Result<()> {
    let lua = wp_ui::lua::lua()?;
    let list = lua.create_table()?;
    for item in items {
        list.push(item.as_str())?;
    }
    let opts = lua.create_table()?;
    opts.set("prompt", prompt)?;
    let then = RefCell::new(Some(then));
    let on_choice = lua.create_function(move |_, (_item, idx): (mlua::Value, Option<usize>)| {
        if let (Some(i), Some(f)) = (idx, then.borrow_mut().take()) {
            f(i - 1);
        }
        Ok(())
    })?;
    let select: mlua::Function = lua.load("return vim.ui.select").eval()?;
    select.call::<()>((list, opts, on_choice))?;
    Ok(())
}

/// Ask to confirm `what`; `then` runs on yes.
pub fn confirm(what: &str, then: impl FnOnce() + 'static) -> Result<()> {
    confirm_with(what, "Yes", "No", then)
}

thread_local! {
    // The open question (one at a time).
    static CONFIRM: std::mem::ManuallyDrop<RefCell<Option<Surface>>> =
        const { std::mem::ManuallyDrop::new(RefCell::new(None)) };
}

/// Ask `question` in a small modal float above everything (the manager, a
/// form), answered by its buttons — `no` focused, so `<CR>` doesn't do the
/// risky thing by accident — or `y` / `n`; `<Esc>` is no. `then` runs on
/// yes.
pub fn confirm_with(question: &str, yes: &str, no: &str, then: impl FnOnce() + 'static) -> Result<()> {
    CONFIRM.with(|c| {
        if let Some(old) = c.borrow_mut().take() {
            old.close();
        }
    });
    let cols = wl_nvim::vimscript::eval::<i64>("&columns").unwrap_or(80).max(30) as u16;
    let width = (display_width(question) + 4).clamp(36, cols.saturating_sub(10).max(36));
    let lines = wrap_line(&Line::raw(question), width.saturating_sub(2), Wrap::Word).len() as u32;
    let surface = Surface::float(PopupOptions {
        title: Some(" Confirm ".into()),
        size: Size::cells(width as u32, lines + 2),
        // Above the manager and its forms.
        zindex: 90,
        ..Default::default()
    })?
    .modal(true)
    // The second button: "no".
    .initial_focus(1);
    let close: Rc<dyn Fn()> = Rc::new(surface.closer());
    let then = Rc::new(RefCell::new(Some(then)));
    let accept: Rc<dyn Fn()> = {
        let (close, then) = (close.clone(), then.clone());
        Rc::new(move || {
            close();
            if let Some(f) = then.borrow_mut().take() {
                f();
            }
        })
    };
    let (question, yes, no) = (question.to_owned(), format!(" {yes} "), format!(" {no} "));
    let surface = surface.show({
        let (accept, close) = (accept.clone(), close.clone());
        move || {
            col![
                Text::new(format!(" {question}")).wrap(Wrap::Word),
                Text::new(""),
                row![
                    Text::new(" "),
                    Button::new(yes.clone()).fg(groups::WARN).on_press({
                        let accept = accept.clone();
                        move || accept()
                    }),
                    Text::new("  "),
                    Button::new(no.clone()).on_press({
                        let close = close.clone();
                        move || close()
                    }),
                ],
            ]
        }
    })?;
    surface.on_key("y", move || accept())?;
    surface.on_key("n", move || close())?;
    CONFIRM.with(|c| *c.borrow_mut() = Some(surface));
    Ok(())
}
