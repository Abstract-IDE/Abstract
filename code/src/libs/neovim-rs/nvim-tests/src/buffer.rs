use wl_nvim::{Buffer, Error, Value};

use crate::v;

fn buf_with(lines: &[&str]) -> Buffer {
    let b = Buffer::scratch().unwrap();
    b.set_lines(.., lines.iter().copied()).unwrap();
    b
}

#[nvim_oxi::test]
fn create_scratch_valid_delete() {
    let b = Buffer::scratch().unwrap();
    assert!(b.is_valid());
    assert_eq!(b.option::<String>("buftype").unwrap(), "nofile");
    let listed = Buffer::create(true, false).unwrap();
    assert!(Buffer::list().contains(&listed));
    b.delete(true).unwrap();
    assert!(!b.is_valid());
    assert!(b.delete(true).is_err());
}

#[nvim_oxi::test]
fn listed_flag() {
    let listed = Buffer::create(true, false).unwrap();
    let unlisted = Buffer::create(false, true).unwrap();
    assert!(listed.option::<bool>("buflisted").unwrap());
    assert!(!unlisted.option::<bool>("buflisted").unwrap());
}

#[nvim_oxi::test]
fn lines_ranges() {
    let b = buf_with(&["a", "b", "c", "d"]);
    assert_eq!(b.line_count().unwrap(), 4);
    assert_eq!(b.lines(..).unwrap(), v(&["a", "b", "c", "d"]));
    assert_eq!(b.lines(1..3).unwrap(), v(&["b", "c"]));
    assert_eq!(b.lines(2..).unwrap(), v(&["c", "d"]));
    assert_eq!(b.lines(..=1).unwrap(), v(&["a", "b"]));
    assert_eq!(b.lines(2..100).unwrap(), v(&["c", "d"]));
    assert!(b.lines(10..20).unwrap().is_empty());
    #[allow(clippy::reversed_empty_ranges)]
    let backwards = 3..2;
    assert!(b.lines(backwards).unwrap().is_empty());
}

#[nvim_oxi::test]
fn line_single() {
    let b = buf_with(&["a", "b"]);
    assert_eq!(b.line(0).unwrap().as_deref(), Some("a"));
    assert_eq!(b.line(1).unwrap().as_deref(), Some("b"));
    assert_eq!(b.line(2).unwrap(), None);
}

#[nvim_oxi::test]
fn set_lines_variants() {
    let b = buf_with(&["a", "b", "c"]);
    b.set_lines(1..2, ["B", "B2"]).unwrap();
    assert_eq!(b.lines(..).unwrap(), v(&["a", "B", "B2", "c"]));
    // insert before line 1
    b.set_lines(1..1, ["ins"]).unwrap();
    assert_eq!(b.lines(..).unwrap(), v(&["a", "ins", "B", "B2", "c"]));
    // append
    let n = b.line_count().unwrap();
    b.set_lines(n.., ["end"]).unwrap();
    assert_eq!(b.lines(..).unwrap().last().unwrap(), "end");
    assert_eq!(b.line_count().unwrap(), 6);
    // replace all
    b.set_lines(.., ["x", "y"]).unwrap();
    assert_eq!(b.lines(..).unwrap(), v(&["x", "y"]));
    // delete
    b.set_lines(0..1, Vec::<&str>::new()).unwrap();
    assert_eq!(b.lines(..).unwrap(), v(&["y"]));
}

#[nvim_oxi::test]
fn set_lines_accepts_strings() {
    let b = Buffer::scratch().unwrap();
    b.set_lines(.., vec![String::from("one"), String::from("two")]).unwrap();
    assert_eq!(b.lines(..).unwrap(), v(&["one", "two"]));
}

#[nvim_oxi::test]
fn set_text_ranges() {
    let b = buf_with(&["hello world", "second"]);
    b.set_text((0, 6), (0, 11), ["there"]).unwrap();
    assert_eq!(b.lines(..).unwrap(), v(&["hello there", "second"]));
    b.set_text((0, 5), (1, 3), ["", "X"]).unwrap();
    assert_eq!(b.lines(..).unwrap(), v(&["hello", "Xond"]));
    // pure insert
    b.set_text((0, 0), (0, 0), [">> "]).unwrap();
    assert_eq!(b.line(0).unwrap().unwrap(), ">> hello");
}

#[nvim_oxi::test]
fn name_and_set_name() {
    let b = Buffer::scratch().unwrap();
    assert_eq!(b.name().unwrap(), "");
    b.set_name("/tmp/neovim-rs-test-name.txt").unwrap();
    assert_eq!(b.name().unwrap(), "/tmp/neovim-rs-test-name.txt");
}

#[nvim_oxi::test]
fn options() {
    let b = Buffer::scratch().unwrap();
    b.set_option("filetype", "lua").unwrap();
    assert_eq!(b.option::<String>("filetype").unwrap(), "lua");
    b.set_option("modifiable", false).unwrap();
    assert!(!b.option::<bool>("modifiable").unwrap());
    b.set_option("tabstop", 3).unwrap();
    assert_eq!(b.option::<i64>("tabstop").unwrap(), 3);
    assert!(b.option::<String>("no_such_option_xyz").is_err());
}

#[nvim_oxi::test]
fn variables() {
    let b = Buffer::scratch().unwrap();
    b.set_var("answer", 42).unwrap();
    assert_eq!(b.var::<i64>("answer").unwrap(), 42);
    b.set_var("name", "text").unwrap();
    assert_eq!(b.var::<String>("name").unwrap(), "text");
    b.set_var("list", vec![1, 2, 3]).unwrap();
    assert_eq!(b.var::<Vec<i64>>("list").unwrap(), vec![1, 2, 3]);
    b.del_var("answer").unwrap();
    assert!(b.var::<i64>("answer").is_err());
    assert!(b.del_var("answer").is_err());
}

#[nvim_oxi::test]
fn changedtick_increases() {
    let b = buf_with(&["a"]);
    let t0 = b.changedtick().unwrap();
    b.set_lines(.., ["b"]).unwrap();
    let t1 = b.changedtick().unwrap();
    assert!(t1 > t0);
    b.set_text((0, 0), (0, 1), ["c"]).unwrap();
    assert!(b.changedtick().unwrap() > t1);
}

#[nvim_oxi::test]
fn current_and_set_current() {
    let first = Buffer::current();
    let b = Buffer::create(true, false).unwrap();
    assert_ne!(first, b);
    b.set_current().unwrap();
    assert_eq!(Buffer::current(), b);
    first.set_current().unwrap();
    assert_eq!(Buffer::current(), first);
}

#[nvim_oxi::test]
fn list_contains_buffers() {
    let a = Buffer::create(true, false).unwrap();
    let b = Buffer::scratch().unwrap();
    let list = Buffer::list();
    assert!(list.contains(&a) && list.contains(&b) && list.contains(&Buffer::current()));
    a.delete(true).unwrap();
    assert!(!Buffer::list().contains(&a));
}

#[nvim_oxi::test]
fn invalid_buffer_errors() {
    let b = Buffer::from_id(99999);
    assert!(!b.is_valid());
    assert!(matches!(b.line_count(), Err(Error::Api(_))));
    assert!(matches!(b.changedtick(), Err(Error::Api(_))));
    assert!(b.mark('"').is_err());
    assert!(b.set_lines(.., ["x"]).is_err());
}

/// An unloaded buffer still answers. (While Neovim quits, its changedtick
/// is -1: an error from `changedtick`, never a panic. Only `getout()` does
/// that, so it can't be shown here.)
#[nvim_oxi::test]
fn unloaded_buffer_answers() {
    let b = Buffer::create(true, false).unwrap();
    b.set_lines(.., ["a"]).unwrap();
    assert!(b.changedtick().is_ok());
    wl_nvim::vimscript::command(&format!("bunload! {}", b.id())).unwrap();
    assert!(b.is_valid() && !b.is_loaded());
    assert!(b.changedtick().is_ok());
    assert_eq!(b.line_count().unwrap(), 0);
    assert!(!wl_nvim::editor::exiting());
}

#[nvim_oxi::test]
fn handles_round_trip_through_value() {
    let b = Buffer::scratch().unwrap();
    assert_eq!(Buffer::from_id(b.id()), b);
    let val = wl_nvim::IntoValue::into_value(b);
    assert_eq!(val, Value::Int(b.id()));
}

#[nvim_oxi::test]
fn is_loaded() {
    let b = Buffer::scratch().unwrap();
    assert!(b.is_loaded());
}

#[nvim_oxi::test]
fn marks() {
    let b = buf_with(&["one", "two", "three"]);
    b.set_current().unwrap();
    assert_eq!(b.mark('a').unwrap(), (0, 0));
    wl_nvim::Window::current().set_cursor(2, 1).unwrap();
    wl_nvim::vimscript::command("normal! ma").unwrap();
    assert_eq!(b.mark('a').unwrap(), (2, 1));
    assert!(b.mark('?').is_err());
}

#[nvim_oxi::test]
fn call_runs_with_the_buffer_current() {
    let b = buf_with(&["one"]);
    let before = Buffer::current();
    assert_ne!(before, b);
    let seen = std::rc::Rc::new(std::cell::Cell::new(0i64));
    let s2 = seen.clone();
    b.call(move || {
        s2.set(Buffer::current().id());
        Ok(())
    })
    .unwrap();
    assert_eq!(seen.get(), b.id());
    assert_eq!(Buffer::current(), before, "the current buffer is put back");
    // An error from the closure comes back.
    assert!(b.call(|| Err(Error::invalid("boom"))).is_err());
}

#[nvim_oxi::test]
fn bytes_that_are_not_utf8() {
    let b = Buffer::scratch().unwrap();
    b.set_line_bytes(.., [&b"a\xff"[..], b"nul\0", b"c"]).unwrap();
    assert_eq!(b.bytes(..).unwrap(), b"a\xff\nnul\0\nc\n");
    assert_eq!(b.bytes(1..2).unwrap(), b"nul\0\n");
    assert_eq!(b.bytes(3..9).unwrap(), b"");
    b.set_line_bytes(1..2, [b"\xfe"]).unwrap();
    assert_eq!(b.bytes(..).unwrap(), b"a\xff\n\xfe\nc\n");
}
