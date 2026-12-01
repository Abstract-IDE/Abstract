use std::cell::Cell;
use std::rc::Rc;

use wl_nvim::{Augroup, Autocmd, AutocmdArgs, Buffer, Dict, Value, autocmd, vimscript};

fn count_user(group: &str) -> i64 {
    vimscript::eval::<Vec<Value>>(&format!("nvim_get_autocmds({{'group': '{group}'}})")).unwrap().len() as i64
}

#[nvim_oxi::test]
fn augroup_create_and_clear() {
    let g = Augroup::create("g1", true).unwrap();
    assert_eq!(Augroup::create("g1", false).unwrap(), g);
    Autocmd::new(["User"]).pattern("Foo").group(g).create(|_| {}).unwrap();
    assert_eq!(count_user("g1"), 1);
    // create again without clear keeps it; with clear removes it
    Augroup::create("g1", false).unwrap();
    assert_eq!(count_user("g1"), 1);
    Augroup::create("g1", true).unwrap();
    assert_eq!(count_user("g1"), 0);
    assert_eq!(Augroup::from_id(g.id()), g);
}

#[nvim_oxi::test]
fn callback_args_for_buffer_event() {
    let log = crate::log::<AutocmdArgs>();
    let l = log.clone();
    let g = Augroup::create("g", true).unwrap();
    let id = Autocmd::new(["BufFilePost", "FileType"])
        .pattern("*")
        .group(g)
        .create(move |a| l.borrow_mut().push(a))
        .unwrap();
    let b = Buffer::create(true, false).unwrap();
    b.set_current().unwrap();
    b.set_option("filetype", "lua").unwrap();
    let log = log.borrow();
    let a = log.iter().find(|a| a.event == "FileType").expect("FileType fired");
    assert_eq!(a.id, id);
    assert_eq!(a.buf, b);
    assert_eq!(a.matched, "lua");
    assert_eq!(a.group, Some(g));
}

#[nvim_oxi::test]
fn file_and_match_for_pattern() {
    let log = crate::log::<AutocmdArgs>();
    let l = log.clone();
    Autocmd::new(["BufNew"]).pattern("*.rs").create(move |a| l.borrow_mut().push(a)).unwrap();
    vimscript::command("badd /tmp/neovim_rs_x.rs").unwrap();
    vimscript::command("badd /tmp/neovim_rs_y.txt").unwrap();
    let log = log.borrow();
    assert_eq!(log.len(), 1);
    assert!(log[0].file.ends_with("neovim_rs_x.rs"));
    assert!(log[0].matched.ends_with("neovim_rs_x.rs"));
    assert!(log[0].buf.is_valid());
}

#[nvim_oxi::test]
fn user_event_with_data() {
    let log = crate::log::<AutocmdArgs>();
    let l = log.clone();
    Autocmd::new(["User"]).pattern("Foo").create(move |a| l.borrow_mut().push(a)).unwrap();
    let mut d = Dict::new();
    d.insert("n", 3);
    d.insert("s", "x");
    autocmd::exec(&["User"], Some("Foo"), Some(d)).unwrap();
    autocmd::exec(&["User"], Some("Bar"), None::<Value>).unwrap();
    let log = log.borrow();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].event, "User");
    assert_eq!(log[0].matched, "Foo");
    let data = log[0].data.as_dict().expect("data dict");
    assert_eq!(data.get_as::<i64>("n"), Some(3));
    assert_eq!(data.get_as::<String>("s").as_deref(), Some("x"));
}

#[nvim_oxi::test]
fn no_data_is_nil() {
    let log = crate::log::<AutocmdArgs>();
    let l = log.clone();
    Autocmd::new(["User"]).pattern("Foo").create(move |a| l.borrow_mut().push(a)).unwrap();
    autocmd::exec(&["User"], Some("Foo"), None::<Value>).unwrap();
    assert!(log.borrow()[0].data.is_nil());
}

#[nvim_oxi::test]
fn once_removes_itself() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    Autocmd::new(["User"]).pattern("Once").once().create(move |_| n2.set(n2.get() + 1)).unwrap();
    autocmd::exec(&["User"], Some("Once"), None::<Value>).unwrap();
    autocmd::exec(&["User"], Some("Once"), None::<Value>).unwrap();
    assert_eq!(n.get(), 1);
}

#[nvim_oxi::test]
fn not_once_keeps_firing() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    Autocmd::new(["User"]).pattern("Many").create(move |_| n2.set(n2.get() + 1)).unwrap();
    for _ in 0..3 {
        autocmd::exec(&["User"], Some("Many"), None::<Value>).unwrap();
    }
    assert_eq!(n.get(), 3);
}

#[nvim_oxi::test]
fn buffer_scoped() {
    let a = Buffer::create(true, false).unwrap();
    let b = Buffer::create(true, false).unwrap();
    let log = crate::log::<AutocmdArgs>();
    let l = log.clone();
    Autocmd::new(["BufEnter"]).buffer(a).create(move |x| l.borrow_mut().push(x)).unwrap();
    b.set_current().unwrap();
    assert!(log.borrow().is_empty());
    a.set_current().unwrap();
    assert_eq!(log.borrow().len(), 1);
    assert_eq!(log.borrow()[0].buf, a);
}

#[nvim_oxi::test]
fn delete_by_id() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    let id = Autocmd::new(["User"]).pattern("Del").create(move |_| n2.set(n2.get() + 1)).unwrap();
    autocmd::exec(&["User"], Some("Del"), None::<Value>).unwrap();
    id.delete().unwrap();
    autocmd::exec(&["User"], Some("Del"), None::<Value>).unwrap();
    assert_eq!(n.get(), 1);
    assert!(id.delete().is_err());
}

#[nvim_oxi::test]
fn augroup_delete_removes_autocmds() {
    let n = Rc::new(Cell::new(0));
    let g = Augroup::create("todelete", true).unwrap();
    let n2 = n.clone();
    Autocmd::new(["User"]).pattern("G").group(g).create(move |_| n2.set(n2.get() + 1)).unwrap();
    autocmd::exec(&["User"], Some("G"), None::<Value>).unwrap();
    g.delete().unwrap();
    autocmd::exec(&["User"], Some("G"), None::<Value>).unwrap();
    assert_eq!(n.get(), 1);
}

#[nvim_oxi::test]
fn nested_and_desc() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    Autocmd::new(["User"]).pattern("Inner").create(move |_| n2.set(n2.get() + 1)).unwrap();
    Autocmd::new(["User"])
        .pattern("Outer")
        .nested()
        .desc("fires inner")
        .create(|_| autocmd::exec(&["User"], Some("Inner"), None::<Value>).unwrap())
        .unwrap();
    autocmd::exec(&["User"], Some("Outer"), None::<Value>).unwrap();
    assert_eq!(n.get(), 1);
    let found: Vec<Dict> = vimscript::eval("nvim_get_autocmds({'event': 'User', 'pattern': 'Outer'})").unwrap();
    assert_eq!(found[0].get_as::<String>("desc").as_deref(), Some("fires inner"));
}

#[nvim_oxi::test]
fn multiple_patterns() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    Autocmd::new(["User"]).pattern("P1").pattern("P2").create(move |_| n2.set(n2.get() + 1)).unwrap();
    autocmd::exec(&["User"], Some("P1"), None::<Value>).unwrap();
    autocmd::exec(&["User"], Some("P2"), None::<Value>).unwrap();
    autocmd::exec(&["User"], Some("P3"), None::<Value>).unwrap();
    assert_eq!(n.get(), 2);
}

#[nvim_oxi::test]
fn command_autocmd_runs_an_ex_command() {
    let g = Augroup::create("NrsCmdAu", true).unwrap();
    Autocmd::new(["User"]).pattern("NrsCmdAu").group(g).command("let g:nrs_cmd_au = 42").unwrap();
    wl_nvim::autocmd::exec(&["User"], Some("NrsCmdAu"), None::<wl_nvim::Value>).unwrap();
    assert_eq!(wl_nvim::editor::var::<i64>("nrs_cmd_au").unwrap(), 42);
}
