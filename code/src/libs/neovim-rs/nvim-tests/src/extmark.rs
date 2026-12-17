use std::cell::Cell;
use std::rc::Rc;

use wl_nvim::{Buffer, Chunk, DecorationProvider, Extmark, HlMode, Namespace, Value, VirtTextPos, Window, vimscript};

fn buf_with(lines: &[&str]) -> Buffer {
    let b = Buffer::scratch().unwrap();
    b.set_lines(.., lines.iter().copied()).unwrap();
    b
}

fn details(b: Buffer, ns: Namespace, id: u32) -> Value {
    vimscript::call(
        "luaeval",
        (
            "vim.api.nvim_buf_get_extmark_by_id(_A[1], _A[2], _A[3], {details = true})",
            vec![Value::Int(b.id()), Value::Int(ns.id() as i64), Value::Int(id as i64)],
        ),
    )
    .unwrap()
}

fn detail_dict(v: &Value) -> &wl_nvim::Dict {
    match v {
        Value::Array(a) => a[2].as_dict().expect("details dict"),
        other => panic!("expected array, got {other:?}"),
    }
}

#[nvim_oxi::test]
fn namespace_create_is_idempotent() {
    let a = Namespace::create("neovim_rs_test_ns");
    let b = Namespace::create("neovim_rs_test_ns");
    let c = Namespace::create("neovim_rs_test_other");
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(Namespace::from_id(a.id()), a);
    assert_ne!(Namespace::anonymous(), Namespace::anonymous());
}

#[nvim_oxi::test]
fn set_extmark_and_list() {
    let b = buf_with(&["hello", "world"]);
    let ns = Namespace::create("t");
    let id = b.set_extmark(ns, 1, 2, &Extmark::default()).unwrap();
    let marks = b.extmarks(ns, None, None).unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!((marks[0].id, marks[0].row, marks[0].col), (id, 1, 2));
}

#[nvim_oxi::test]
fn extmark_with_explicit_id_moves() {
    let b = buf_with(&["hello", "world"]);
    let ns = Namespace::create("t");
    let id = b.set_extmark(ns, 0, 0, &Extmark::default()).unwrap();
    let again = b.set_extmark(ns, 1, 3, &Extmark { id: Some(id), ..Default::default() }).unwrap();
    assert_eq!(id, again);
    let marks = b.extmarks(ns, None, None).unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!((marks[0].row, marks[0].col), (1, 3));
}

#[nvim_oxi::test]
fn highlight_sets_range() {
    let b = buf_with(&["hello world"]);
    let ns = Namespace::create("t");
    let id = b.highlight(ns, 0, 6, 11, "Comment").unwrap();
    let d = details(b, ns, id);
    let Value::Array(a) = &d else { panic!() };
    assert_eq!((a[0].as_int(), a[1].as_int()), (Some(0), Some(6)));
    let dict = detail_dict(&d);
    assert_eq!(dict.get_as::<String>("hl_group").as_deref(), Some("Comment"));
    assert_eq!(dict.get_as::<i64>("end_col"), Some(11));
    assert_eq!(dict.get_as::<i64>("end_row"), Some(0));
}

#[nvim_oxi::test]
fn del_extmark() {
    let b = buf_with(&["a", "b"]);
    let ns = Namespace::create("t");
    let one = b.set_extmark(ns, 0, 0, &Extmark::default()).unwrap();
    let two = b.set_extmark(ns, 1, 0, &Extmark::default()).unwrap();
    b.del_extmark(ns, one).unwrap();
    let marks = b.extmarks(ns, None, None).unwrap();
    assert_eq!(marks.iter().map(|m| m.id).collect::<Vec<_>>(), vec![two]);
}

#[nvim_oxi::test]
fn clear_namespace_ranges() {
    let b = buf_with(&["a", "b", "c", "d"]);
    let ns = Namespace::create("t");
    let other = Namespace::create("other");
    for r in 0..4 {
        b.set_extmark(ns, r, 0, &Extmark::default()).unwrap();
    }
    b.set_extmark(other, 0, 0, &Extmark::default()).unwrap();
    b.clear_namespace(ns, 1..3).unwrap();
    let rows: Vec<_> = b.extmarks(ns, None, None).unwrap().iter().map(|m| m.row).collect();
    assert_eq!(rows, vec![0, 3]);
    b.clear_namespace(ns, 3..).unwrap();
    let rows: Vec<_> = b.extmarks(ns, None, None).unwrap().iter().map(|m| m.row).collect();
    assert_eq!(rows, vec![0]);
    b.clear_namespace(ns, ..).unwrap();
    assert!(b.extmarks(ns, None, None).unwrap().is_empty());
    assert_eq!(b.extmarks(other, None, None).unwrap().len(), 1);
}

#[nvim_oxi::test]
fn extmarks_position_range() {
    let b = buf_with(&["aaaa", "bbbb", "cccc"]);
    let ns = Namespace::create("t");
    for (r, c) in [(0, 1), (1, 2), (2, 3)] {
        b.set_extmark(ns, r, c, &Extmark::default()).unwrap();
    }
    let got = |s, e| -> Vec<(usize, usize)> { b.extmarks(ns, s, e).unwrap().iter().map(|m| (m.row, m.col)).collect() };
    assert_eq!(got(None, None), vec![(0, 1), (1, 2), (2, 3)]);
    assert_eq!(got(Some((1, 0)), None), vec![(1, 2), (2, 3)]);
    assert_eq!(got(None, Some((1, 2))), vec![(0, 1), (1, 2)]);
    assert_eq!(got(Some((1, 0)), Some((1, 3))), vec![(1, 2)]);
}

#[nvim_oxi::test]
fn virt_text_overlay_details() {
    let b = buf_with(&["abcdef"]);
    let ns = Namespace::create("t");
    let mark = Extmark {
        virt_text: vec![Chunk::new("XY", Some("Error")), Chunk::from("Z")],
        virt_text_pos: VirtTextPos::Overlay,
        hl_mode: Some(HlMode::Combine),
        priority: Some(150),
        ..Default::default()
    };
    let id = b.set_extmark(ns, 0, 1, &mark).unwrap();
    let d = details(b, ns, id);
    let dict = detail_dict(&d);
    assert_eq!(dict.get_as::<String>("virt_text_pos").as_deref(), Some("overlay"));
    assert_eq!(dict.get_as::<String>("hl_mode").as_deref(), Some("combine"));
    assert_eq!(dict.get_as::<i64>("priority"), Some(150));
    let Some(Value::Array(vt)) = dict.get("virt_text") else { panic!("virt_text missing: {dict:?}") };
    assert_eq!(vt.len(), 2);
    let Value::Array(first) = &vt[0] else { panic!() };
    assert_eq!(first[0].as_str(), Some("XY"));
    assert_eq!(first[1].as_str(), Some("Error"));
}

#[nvim_oxi::test]
fn other_decorations_details() {
    let b = buf_with(&["abcdef", "second"]);
    let ns = Namespace::create("t");
    let id = b
        .set_extmark(
            ns,
            0,
            0,
            &Extmark {
                end_row: Some(0),
                end_col: Some(3),
                hl_group: Some("Search".into()),
                hl_eol: true,
                line_hl_group: Some("CursorLine".into()),
                sign_text: Some("ab".into()),
                sign_hl_group: Some("Todo".into()),
                conceal: Some(Some('*')),
                virt_lines: vec![vec![Chunk::from("vl")]],
                virt_lines_above: true,
                ..Default::default()
            },
        )
        .unwrap();
    let d = details(b, ns, id);
    let dict = detail_dict(&d);
    assert_eq!(dict.get_as::<String>("hl_group").as_deref(), Some("Search"));
    assert_eq!(dict.get_as::<bool>("hl_eol"), Some(true));
    assert_eq!(dict.get_as::<String>("line_hl_group").as_deref(), Some("CursorLine"));
    assert_eq!(dict.get_as::<String>("sign_text").as_deref().map(str::trim), Some("ab"));
    assert_eq!(dict.get_as::<String>("sign_hl_group").as_deref(), Some("Todo"));
    assert_eq!(dict.get_as::<String>("conceal").as_deref(), Some("*"));
    assert_eq!(dict.get_as::<bool>("virt_lines_above"), Some(true));
    assert!(dict.get("virt_lines").is_some());
}

#[nvim_oxi::test]
fn extmark_out_of_range_errors() {
    let b = buf_with(&["a"]);
    let ns = Namespace::create("t");
    assert!(b.set_extmark(ns, 5, 0, &Extmark::default()).is_err());
}

#[nvim_oxi::test]
fn provider_calls_on_win_and_on_range() {
    let b = buf_with(&["aaa", "bbb", "ccc"]);
    Window::current().set_buffer(b).unwrap();
    let ns = Namespace::create("prov");
    let wins = crate::log::<wl_nvim::DrawWin>();
    let ranges = crate::log::<wl_nvim::DrawRange>();
    let (w2, r2) = (wins.clone(), ranges.clone());
    DecorationProvider::new()
        .on_win(move |w| {
            w2.borrow_mut().push(w);
            true
        })
        .on_range(move |r| r2.borrow_mut().push(r))
        .attach(ns)
        .unwrap();
    vimscript::command("redraw!").unwrap();
    let cur = Window::current();
    let wins = wins.borrow();
    let ours = wins.iter().find(|w| w.win == cur).expect("on_win for current window");
    assert_eq!(ours.buf, b);
    assert_eq!(ours.toprow, 0);
    assert!(ours.botrow >= 2);
    for r in 0..3 {
        assert!(ranges.borrow().iter().any(|d| d.win == cur && d.buf == b && d.rows().contains(&r) && d.contains(r, 0)), "row {r}");
    }
}

#[nvim_oxi::test]
fn provider_on_win_false_skips_lines() {
    let b = buf_with(&["aaa", "bbb"]);
    Window::current().set_buffer(b).unwrap();
    let ns = Namespace::create("prov");
    let (wc, lc) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (w2, l2) = (wc.clone(), lc.clone());
    DecorationProvider::new()
        .on_win(move |_| {
            w2.set(w2.get() + 1);
            false
        })
        .on_range(move |_| l2.set(l2.get() + 1))
        .attach(ns)
        .unwrap();
    vimscript::command("redraw!").unwrap();
    assert!(wc.get() > 0);
    assert_eq!(lc.get(), 0);
}

#[nvim_oxi::test]
fn provider_on_start_and_on_end() {
    let b = buf_with(&["aaa"]);
    Window::current().set_buffer(b).unwrap();
    let ns = Namespace::create("prov");
    let (s, e) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (s2, e2) = (s.clone(), e.clone());
    DecorationProvider::new()
        .on_start(move |_| {
            s2.set(s2.get() + 1);
            true
        })
        .on_end(move |_| e2.set(e2.get() + 1))
        .attach(ns)
        .unwrap();
    vimscript::command("redraw!").unwrap();
    assert!(s.get() > 0);
    assert!(e.get() > 0);
}

#[nvim_oxi::test]
fn provider_ephemeral_overlay_on_screen() {
    let b = buf_with(&["aaaa", "bbbb"]);
    Window::current().set_buffer(b).unwrap();
    let ns = Namespace::create("prov");
    DecorationProvider::new()
        .on_range(move |r| {
            let (b, row) = (r.buf, 1);
            if r.contains(row, 1) {
                b.set_extmark(
                    ns,
                    row,
                    1,
                    &Extmark {
                        virt_text: vec![Chunk::from("XY")],
                        virt_text_pos: VirtTextPos::Overlay,
                        ephemeral: true,
                        ..Default::default()
                    },
                )
                .unwrap();
            }
        })
        .attach(ns)
        .unwrap();
    vimscript::command("redraw!").unwrap();
    let screen = |r: i64, c: i64| -> String { vimscript::call("screenstring", (r, c)).unwrap() };
    assert_eq!([screen(2, 1), screen(2, 2), screen(2, 3), screen(2, 4)], ["b", "X", "Y", "b"]);
    assert_eq!(screen(1, 2), "a");
    assert!(b.extmarks(ns, None, None).unwrap().is_empty());
}

#[nvim_oxi::test]
fn virt_text_at_a_window_column_and_lenient_marks() {
    let b = buf_with(&["        x", "ab"]);
    b.set_current().unwrap();
    vimscript::command("setlocal nonumber norelativenumber signcolumn=no foldcolumn=0").unwrap();
    let ns = Namespace::create("nrs_win_col");
    let mark = Extmark {
        virt_text: vec![Chunk::new("|", None::<String>)],
        virt_text_pos: VirtTextPos::Overlay,
        virt_text_win_col: Some(4),
        ..Default::default()
    };
    b.set_extmark(ns, 0, 0, &mark).unwrap();
    // Past the end of the line: placed (clamped) instead of an error.
    let past = Extmark { hl_group: Some("Visual".into()), end_col: Some(99), lenient: true, ..Default::default() };
    assert!(b.set_extmark(ns, 1, 50, &past).is_ok());
    assert!(b.set_extmark(ns, 1, 50, &Extmark { lenient: false, ..past }).is_err(), "strict by default");
    vimscript::command("redraw!").unwrap();
    let pos: wl_nvim::Dict = vimscript::call("screenpos", (Window::current().id(), 1, 1)).unwrap();
    let (r, c) = (pos.get_as::<i64>("row").unwrap(), pos.get_as::<i64>("col").unwrap());
    let at = |col: i64| -> String { vimscript::call("screenstring", (r, c + col)).unwrap() };
    assert_eq!([at(3), at(4), at(5)], [" ", "|", " "]);
}
