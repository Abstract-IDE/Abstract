use wl_nvim::{TabPage, Window, vimscript};

#[nvim_oxi::test]
fn current_list_count() {
    assert_eq!(TabPage::count(), 1);
    assert_eq!(TabPage::list(), vec![TabPage::current()]);
    assert!(TabPage::current().is_valid());
    assert_eq!(TabPage::current().number().unwrap(), 1);
}

#[nvim_oxi::test]
fn tabnew_adds_a_tab() {
    let first = TabPage::current();
    vimscript::command("tabnew").unwrap();
    assert_eq!(TabPage::count(), 2);
    let second = TabPage::current();
    assert_ne!(first, second);
    assert_eq!(first.number().unwrap(), 1);
    assert_eq!(second.number().unwrap(), 2);
    assert_eq!(TabPage::list(), vec![first, second]);
}

#[nvim_oxi::test]
fn windows_and_window() {
    let first = TabPage::current();
    let w1 = Window::current();
    assert_eq!(first.windows().unwrap(), vec![w1]);
    assert_eq!(first.window().unwrap(), w1);
    vimscript::command("tabnew").unwrap();
    let second = TabPage::current();
    let w2 = Window::current();
    assert_eq!(second.windows().unwrap(), vec![w2]);
    assert_eq!(w2.tabpage().unwrap(), second);
    assert_eq!(w1.tabpage().unwrap(), first);
    vimscript::command("split").unwrap();
    assert_eq!(second.windows().unwrap().len(), 2);
    assert_eq!(first.windows().unwrap().len(), 1);
}

#[nvim_oxi::test]
fn closing_tab_invalidates() {
    let first = TabPage::current();
    vimscript::command("tabnew").unwrap();
    let second = TabPage::current();
    vimscript::command("tabclose").unwrap();
    assert!(!second.is_valid());
    assert!(first.is_valid());
    assert_eq!(TabPage::count(), 1);
    assert!(second.number().is_err());
}

#[nvim_oxi::test]
fn variables_are_the_tabs_own() {
    let first = TabPage::current();
    first.set_var("wl_name", "one").unwrap();
    vimscript::command("tabnew").unwrap();
    assert_eq!(first.var::<String>("wl_name").unwrap(), "one");
    assert!(TabPage::current().var::<String>("wl_name").is_err());
    first.del_var("wl_name").unwrap();
    assert!(first.var::<String>("wl_name").is_err());
}
