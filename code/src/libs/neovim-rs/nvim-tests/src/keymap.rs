use std::cell::Cell;
use std::rc::Rc;

use wl_nvim::{Buffer, Error, KeymapOpts, Mode, keymap};

use crate::type_keys;

fn counter() -> Rc<Cell<u32>> {
    Rc::new(Cell::new(0))
}

fn opts_desc(d: &str) -> KeymapOpts {
    KeymapOpts { desc: Some(d.into()), ..Default::default() }
}

#[nvim_oxi::test]
fn set_rhs_keys() {
    let b = Buffer::current();
    b.set_lines(.., ["x"]).unwrap();
    keymap::set(Mode::Normal, "zqa", "ihello <Esc>", &KeymapOpts::default()).unwrap();
    type_keys("zqa");
    assert_eq!(b.line(0).unwrap().as_deref(), Some("hello x"));
}

#[nvim_oxi::test]
fn set_fn_callback() {
    let n = counter();
    let n2 = n.clone();
    keymap::set_fn(Mode::Normal, "zqb", &KeymapOpts::default(), move || n2.set(n2.get() + 1)).unwrap();
    type_keys("zqbzqb");
    assert_eq!(n.get(), 2);
}

#[nvim_oxi::test]
fn buffer_local_set_and_fn() {
    let a = Buffer::current();
    let other = Buffer::create(true, false).unwrap();
    let n = counter();
    let n2 = n.clone();
    a.set_keymap_fn(Mode::Normal, "zqc", &KeymapOpts::default(), move || n2.set(n2.get() + 1)).unwrap();
    a.set_keymap(Mode::Normal, "zqd", "ix<Esc>", &KeymapOpts::default()).unwrap();
    type_keys("zqczqd");
    assert_eq!(n.get(), 1);
    assert_eq!(a.line(0).unwrap().as_deref(), Some("x"));
    other.set_current().unwrap();
    type_keys("zqczqd");
    assert_eq!(n.get(), 1);
    assert_eq!(other.line(0).unwrap().as_deref(), Some(""));
}

#[nvim_oxi::test]
fn insert_mode_mapping() {
    keymap::set(Mode::Insert, "jk", "<Esc>", &KeymapOpts::default()).unwrap();
    type_keys("ifoojk");
    assert_eq!(wl_nvim::editor::mode(), "n");
    assert_eq!(Buffer::current().line(0).unwrap().as_deref(), Some("foo"));
}

#[nvim_oxi::test]
fn set_expr_returns_keys() {
    let b = Buffer::current();
    let n = counter();
    let n2 = n.clone();
    keymap::set_expr(Mode::Normal, "zqe", &KeymapOpts::default(), move || {
        n2.set(n2.get() + 1);
        "ia<Esc>".to_string()
    })
    .unwrap();
    type_keys("zqe");
    assert_eq!(n.get(), 1);
    assert_eq!(b.line(0).unwrap().as_deref(), Some("a"));
    let info = keymap::list(Mode::Normal).unwrap();
    assert!(info.iter().any(|m| m.lhs == "zqe" && m.expr));
}

#[nvim_oxi::test]
fn buffer_set_expr() {
    let a = Buffer::current();
    a.set_keymap_expr(Mode::Normal, "zqf", &opts_desc("bufexpr"), || "ib<Esc>".to_string()).unwrap();
    type_keys("zqf");
    assert_eq!(a.line(0).unwrap().as_deref(), Some("b"));
    let maps = a.keymaps(Mode::Normal).unwrap();
    let m = maps.iter().find(|m| m.lhs == "zqf").unwrap();
    assert!(m.expr);
    assert_eq!(m.buffer, Some(a));
    assert_eq!(m.desc.as_deref(), Some("bufexpr"));
}

#[nvim_oxi::test]
fn del_global() {
    keymap::set(Mode::Normal, "zqa", "ix<Esc>", &KeymapOpts::default()).unwrap();
    assert!(keymap::list(Mode::Normal).unwrap().iter().any(|m| m.lhs == "zqa"));
    keymap::del(Mode::Normal, "zqa").unwrap();
    assert!(!keymap::list(Mode::Normal).unwrap().iter().any(|m| m.lhs == "zqa"));
    assert!(keymap::del(Mode::Normal, "zqa").is_err());
}

#[nvim_oxi::test]
fn del_buffer_local() {
    let b = Buffer::current();
    b.set_keymap(Mode::Normal, "zqa", "ix<Esc>", &KeymapOpts::default()).unwrap();
    assert_eq!(b.keymaps(Mode::Normal).unwrap().iter().filter(|m| m.lhs == "zqa").count(), 1);
    b.del_keymap(Mode::Normal, "zqa").unwrap();
    assert!(b.keymaps(Mode::Normal).unwrap().iter().all(|m| m.lhs != "zqa"));
}

#[nvim_oxi::test]
fn list_includes_desc_rhs_and_buffer() {
    let b = Buffer::current();
    keymap::set(
        Mode::Normal,
        "zqa",
        "ix<Esc>",
        &KeymapOpts { silent: true, nowait: true, desc: Some("global".into()), ..Default::default() },
    )
    .unwrap();
    keymap::set_fn(Mode::Normal, "zqb", &opts_desc("callback"), || {}).unwrap();
    b.set_keymap(Mode::Normal, "zqc", "ix<Esc>", &opts_desc("local")).unwrap();

    let global = keymap::list(Mode::Normal).unwrap();
    let m = global.iter().find(|m| m.lhs == "zqa").unwrap();
    assert_eq!(m.rhs.as_deref(), Some("ix<Esc>"));
    assert_eq!(m.desc.as_deref(), Some("global"));
    assert_eq!(m.buffer, None);
    assert!(m.silent && m.nowait && m.noremap && !m.expr);
    assert_eq!(m.mode, "n");
    let cb = global.iter().find(|m| m.lhs == "zqb").unwrap();
    assert_eq!(cb.rhs, None);
    assert_eq!(cb.desc.as_deref(), Some("callback"));
    // Buffer-local maps are not in the global list.
    assert!(global.iter().all(|m| m.lhs != "zqc"));

    let local = b.keymaps(Mode::Normal).unwrap();
    let l = local.iter().find(|m| m.lhs == "zqc").unwrap();
    assert_eq!(l.buffer, Some(b));
    assert_eq!(l.desc.as_deref(), Some("local"));
}

#[nvim_oxi::test]
fn remap_option() {
    let b = Buffer::current();
    keymap::set(Mode::Normal, "zqb", "ix<Esc>", &KeymapOpts::default()).unwrap();
    keymap::set(Mode::Normal, "zqa", "zqb", &KeymapOpts { noremap: false, ..Default::default() }).unwrap();
    type_keys("zqa");
    assert_eq!(b.line(0).unwrap().as_deref(), Some("x"));
}

#[nvim_oxi::test]
fn unique_rejects_duplicates() {
    let u = KeymapOpts { unique: true, ..Default::default() };
    keymap::set(Mode::Normal, "zqa", "a", &u).unwrap();
    assert!(keymap::set(Mode::Normal, "zqa", "b", &u).is_err());
}

#[nvim_oxi::test]
fn mode_from_str() {
    for (s, m) in [
        ("", Mode::NormalVisualOperator),
        ("n", Mode::Normal),
        ("v", Mode::VisualSelect),
        ("x", Mode::Visual),
        ("s", Mode::Select),
        ("o", Mode::OperatorPending),
        ("i", Mode::Insert),
        ("!", Mode::InsertCmdLine),
        ("c", Mode::CmdLine),
        ("t", Mode::Terminal),
        ("l", Mode::Langmap),
    ] {
        assert_eq!(s.parse::<Mode>().unwrap(), m);
        assert_eq!(m.as_str(), s);
    }
    assert!(matches!("q".parse::<Mode>(), Err(Error::Invalid(_))));
}

#[nvim_oxi::test]
fn visual_mode_mapping() {
    let b = Buffer::current();
    b.set_lines(.., ["abc"]).unwrap();
    keymap::set(Mode::Visual, "zqa", "d", &KeymapOpts::default()).unwrap();
    type_keys("vlzqa");
    assert_eq!(b.line(0).unwrap().as_deref(), Some("c"));
}

#[nvim_oxi::test]
fn a_borrowed_key_is_given_back() {
    let b = Buffer::current();
    let (own, borrowed) = (counter(), counter());
    let (own2, borrowed2) = (own.clone(), borrowed.clone());
    b.set_keymap_fn(Mode::Normal, "zqg", &opts_desc("own"), move || own2.set(own2.get() + 1)).unwrap();
    let key = b
        .borrow_key(Mode::Normal, "zqg", &KeymapOpts::default(), move || borrowed2.set(borrowed2.get() + 1))
        .unwrap();
    type_keys("zqg");
    assert_eq!((own.get(), borrowed.get()), (0, 1));
    drop(key);
    type_keys("zqg");
    assert_eq!((own.get(), borrowed.get()), (1, 1));
    assert_eq!(b.keymaps(Mode::Normal).unwrap()[0].desc.as_deref(), Some("own"));

    // One that wasn't the buffer's own leaves nothing behind.
    keymap::set(Mode::Normal, "zqh", "x", &KeymapOpts::default()).unwrap();
    drop(b.borrow_key(Mode::Normal, "zqh", &KeymapOpts::default(), || {}).unwrap());
    assert_eq!(b.keymaps(Mode::Normal).unwrap().len(), 1);
}

#[nvim_oxi::test]
fn a_copy_runs_what_the_keys_do() {
    let b = Buffer::current();
    let n = counter();
    let n2 = n.clone();
    keymap::set(Mode::Normal, "zqa", "ix<Esc>", &KeymapOpts::default()).unwrap();
    b.set_keymap_fn(Mode::Normal, "zqb", &KeymapOpts::default(), move || n2.set(n2.get() + 1)).unwrap();
    assert!(keymap::copy(Mode::Normal, "zqa", "<Plug>(copy)").unwrap());
    wl_nvim::editor::feed("<Plug>(copy)", "x");
    assert_eq!(b.line(0).unwrap().as_deref(), Some("x"));
    assert!(keymap::copy(Mode::Normal, "zqb", "<Plug>(copy)").unwrap());
    wl_nvim::editor::feed("<Plug>(copy)", "x");
    assert_eq!(n.get(), 1);
    assert!(!keymap::copy(Mode::Normal, "zqc", "<Plug>(copy)").unwrap());

    // Its own keys, first in what it maps to, are Neovim's: no loop.
    keymap::set(Mode::Normal, "x", "xix<Esc>", &KeymapOpts { noremap: false, ..Default::default() }).unwrap();
    assert!(keymap::copy(Mode::Normal, "x", "<Plug>(copy)").unwrap());
    wl_nvim::editor::feed("<Plug>(copy)", "x");
    assert_eq!(b.line(0).unwrap().as_deref(), Some("x"));
}

#[nvim_oxi::test]
fn a_listed_mapping_names_its_keys() {
    keymap::set(Mode::Normal, "<M-q><S-w><c-w>|<lt> ", "x", &KeymapOpts::default()).unwrap();
    let maps = keymap::list(Mode::Normal).unwrap();
    assert!(maps.iter().any(|m| m.keys == "<M-q>W<C-W><Bar><lt><Space>"));
}

#[nvim_oxi::test]
fn waiting_for_a_key_leaves_it() {
    use wl_nvim::editor;
    assert!(!editor::wait_for_key(20).unwrap());
    editor::feedkeys("ab", "n", false);
    assert!(editor::wait_for_key(1000).unwrap());
    assert_eq!(editor::getkey().as_deref(), Some("a"));
    assert_eq!(editor::getkey().as_deref(), Some("b"));
    assert!(!editor::wait_for_key(0).unwrap());
}
