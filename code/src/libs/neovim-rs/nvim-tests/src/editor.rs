use wl_nvim::{Dict, editor};

#[nvim_oxi::test]
fn mode_is_normal() {
    assert_eq!(editor::mode(), "n");
    assert!(!editor::is_blocking());
}

#[nvim_oxi::test]
fn var_round_trip_nested() {
    let mut inner = Dict::new();
    inner.insert("list", vec![1, 2, 3]);
    inner.insert("name", "x");
    let mut outer = Dict::new();
    outer.insert("inner", inner.clone());
    outer.insert("flag", true);
    outer.insert("ratio", 1.5);
    editor::set_var("nested", outer.clone()).unwrap();
    let got: Dict = editor::var("nested").unwrap();
    assert_eq!(got.get_as::<bool>("flag"), Some(true));
    assert_eq!(got.get_as::<f64>("ratio"), Some(1.5));
    let i: Dict = got.get_as("inner").unwrap();
    assert_eq!(i.get_as::<Vec<i64>>("list"), Some(vec![1, 2, 3]));
    assert_eq!(i.get_as::<String>("name").as_deref(), Some("x"));
}

#[nvim_oxi::test]
fn var_scalars_and_del() {
    editor::set_var("n", 5).unwrap();
    editor::set_var("s", "str").unwrap();
    assert_eq!(editor::var::<i64>("n").unwrap(), 5);
    assert_eq!(editor::var::<String>("s").unwrap(), "str");
    editor::del_var("n").unwrap();
    assert!(editor::var::<i64>("n").is_err());
    assert!(editor::del_var("n").is_err());
}

#[nvim_oxi::test]
fn vvar_reads() {
    assert_eq!(editor::vvar::<i64>("count1").unwrap(), 1);
    assert_eq!(editor::vvar::<i64>("count").unwrap(), 0);
    assert!(editor::vvar::<String>("progpath").is_ok());
    assert!(editor::vvar::<i64>("nonexistent_vvar").is_err());
}

#[nvim_oxi::test]
fn set_vvar_writes() {
    editor::set_vvar("errmsg", "custom").unwrap();
    assert_eq!(editor::vvar::<String>("errmsg").unwrap(), "custom");
}

#[nvim_oxi::test]
fn strwidth() {
    assert_eq!(editor::strwidth("hello").unwrap(), 5);
    assert_eq!(editor::strwidth("日本").unwrap(), 4);
    assert_eq!(editor::strwidth("a日").unwrap(), 3);
    assert_eq!(editor::strwidth("é").unwrap(), 1);
}

#[nvim_oxi::test]
fn strwidth_empty() {
    assert_eq!(editor::strwidth("").unwrap(), 0);
}

#[nvim_oxi::test]
fn feed_special_keys() {
    editor::feed("iac<Left>b<lt><Esc>", "nx");
    assert_eq!(wl_nvim::Buffer::current().line(0).unwrap().as_deref(), Some("ab<c"));
}

#[nvim_oxi::test]
fn getkey_reads_special_keys() {
    editor::feed("a<lt><Left>é", "n");
    let keys: Vec<_> = (0..4).map(|_| editor::getkey().unwrap()).collect();
    assert_eq!(keys, ["a", "<lt>", "<Left>", "é"]);
}

#[nvim_oxi::test]
fn replace_termcodes() {
    assert_eq!(editor::replace_termcodes("<CR>"), "\r");
    assert_eq!(editor::replace_termcodes("<Esc>"), "\x1b");
    assert_eq!(editor::replace_termcodes("<C-a>"), "\x01");
    assert_eq!(editor::replace_termcodes("abc"), "abc");
    assert_eq!(editor::replace_termcodes("<Tab>x"), "\tx");
}

#[nvim_oxi::test]
fn feedkeys_executes() {
    wl_nvim::Buffer::current().set_lines(.., ["abc"]).unwrap();
    editor::feedkeys("x", "x", false);
    assert_eq!(wl_nvim::Buffer::current().line(0).unwrap().as_deref(), Some("bc"));
}

#[nvim_oxi::test]
fn input_returns_bytes_queued() {
    assert_eq!(editor::input("ab").unwrap(), 2);
    // Pending typeahead is consumed by the next feed in "x" mode.
    editor::feedkeys("", "x", false);
}

#[nvim_oxi::test]
fn echo_and_err_writeln_do_not_error() {
    editor::echo([("hello", None), (" world", Some("Comment"))], true).unwrap();
    editor::echo([], false).unwrap();
    let out = wl_nvim::vimscript::exec_output("messages").unwrap();
    assert!(out.contains("hello world"), "{out}");
    editor::err_writeln("an error line");
}

#[nvim_oxi::test]
fn runtime_paths_non_empty() {
    let p = editor::runtime_paths().unwrap();
    assert!(!p.is_empty());
    assert!(p.iter().all(|d| d.is_absolute()));
}

#[nvim_oxi::test]
fn set_current_dir() {
    editor::set_current_dir("/tmp").unwrap();
    let cwd: String = wl_nvim::vimscript::call("getcwd", ()).unwrap();
    assert_eq!(std::fs::canonicalize(cwd).unwrap(), std::fs::canonicalize("/tmp").unwrap());
    assert!(editor::set_current_dir("/definitely/not/a/dir/xyz").is_err());
}

/// `ui_send` reaches Neovim's C API (no UI here to receive it); empty data
/// is fine too.
#[nvim_oxi::test]
fn ui_send_goes_through() {
    editor::ui_send("\x1b]0;neovim-rs-ui-send\x07").unwrap();
    editor::ui_send("").unwrap();
}
