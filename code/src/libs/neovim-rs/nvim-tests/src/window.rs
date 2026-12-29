use wl_nvim::{Border, Buffer, Error, Relative, SplitDir, TabPage, TitlePos, WinConfig, Window, vimscript};

fn float(w: u32, h: u32) -> WinConfig {
    WinConfig {
        relative: Some(Relative::Editor),
        row: Some(2.0),
        col: Some(3.0),
        width: Some(w),
        height: Some(h),
        ..Default::default()
    }
}

fn long_buffer(n: usize) -> Buffer {
    let b = Buffer::scratch().unwrap();
    b.set_lines(.., (1..=n).map(|i| format!("line {i}"))).unwrap();
    b
}

#[nvim_oxi::test]
fn open_float_and_read_config() {
    let b = Buffer::scratch().unwrap();
    let cfg = WinConfig {
        border: Some(Border::Single),
        title: Some(vec!["Hello".into()]),
        title_pos: Some(TitlePos::Center),
        zindex: Some(77),
        minimal: true,
        ..float(30, 5)
    };
    let w = Window::open(b, false, &cfg).unwrap();
    assert!(w.is_valid());
    assert!(w.is_float());
    assert_ne!(Window::current(), w);
    let got = w.config().unwrap();
    assert_eq!(got.relative, Some(Relative::Editor));
    assert_eq!(got.width, Some(30));
    assert_eq!(got.height, Some(5));
    assert_eq!(got.zindex, Some(77));
    assert_eq!(got.title, Some(vec!["Hello".into()]));
    assert_eq!(got.title_pos, Some(TitlePos::Center));
    assert_eq!(got.row, Some(2.0));
    assert_eq!(got.col, Some(3.0));
    assert!(got.minimal);
    assert_eq!(w.buffer().unwrap(), b);
    assert_eq!(w.width().unwrap(), 30);
    assert_eq!(w.height().unwrap(), 5);
}

#[nvim_oxi::test]
fn non_minimal_float_is_not_minimal() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    assert!(!w.config().unwrap().minimal);
}
#[nvim_oxi::test]
fn float_border_reads_back() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &WinConfig { border: Some(Border::Single), ..float(10, 2) }).unwrap();
    assert_eq!(w.config().unwrap().border, Some(Border::Single));
}

#[nvim_oxi::test]
fn open_float_entering() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, true, &float(10, 3)).unwrap();
    assert_eq!(Window::current(), w);
}

#[nvim_oxi::test]
fn footer_and_anchor() {
    let b = Buffer::scratch().unwrap();
    let cfg = WinConfig {
        footer: Some(vec!["foot".into(), ("er", "Comment").into()]),
        footer_pos: Some(TitlePos::Right),
        border: Some(Border::Rounded),
        anchor: Some(wl_nvim::Anchor::SE),
        row: Some(10.0),
        col: Some(20.0),
        ..float(10, 3)
    };
    let w = Window::open(b, false, &cfg).unwrap();
    let got = w.config().unwrap();
    assert_eq!(got.footer, Some(vec!["foot".into(), ("er", "Comment").into()]));
    assert_eq!(got.footer_pos, Some(TitlePos::Right));
    assert_eq!(got.anchor, Some(wl_nvim::Anchor::SE));
}

#[nvim_oxi::test]
fn set_config_changes_size() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(20, 4)).unwrap();
    w.set_config(&WinConfig { width: Some(33), height: Some(6), ..Default::default() }).unwrap();
    assert_eq!(w.width().unwrap(), 33);
    assert_eq!(w.height().unwrap(), 6);
    let got = w.config().unwrap();
    assert_eq!((got.width, got.height), (Some(33), Some(6)));
    // Unset fields keep their value.
    assert_eq!(got.row, Some(2.0));
}

#[nvim_oxi::test]
fn open_split() {
    let first = Window::current();
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, true, &WinConfig { split: Some(SplitDir::Right), ..Default::default() }).unwrap();
    assert!(!w.is_float());
    assert_ne!(w, first);
    assert_eq!(Window::current(), w);
    let (_, c1) = first.position().unwrap();
    let (_, c2) = w.position().unwrap();
    assert!(c2 > c1);
    assert_eq!(w.config().unwrap().split, Some(SplitDir::Right));
}

#[nvim_oxi::test]
fn split_directions_and_win() {
    let first = Window::current();
    let b = Buffer::scratch().unwrap();
    let below =
        Window::open(b, false, &WinConfig { split: Some(SplitDir::Below), win: Some(first), ..Default::default() })
            .unwrap();
    assert!(below.position().unwrap().0 > first.position().unwrap().0);
    let left =
        Window::open(b, false, &WinConfig { split: Some(SplitDir::Left), win: Some(first), ..Default::default() })
            .unwrap();
    assert!(left.position().unwrap().1 < first.position().unwrap().1);
    let above =
        Window::open(b, false, &WinConfig { split: Some(SplitDir::Above), win: Some(first), ..Default::default() })
            .unwrap();
    assert!(above.position().unwrap().0 < first.position().unwrap().0);
}

#[nvim_oxi::test]
fn width_height_set() {
    let first = Window::current();
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, true, &WinConfig { split: Some(SplitDir::Right), ..Default::default() }).unwrap();
    w.set_width(15).unwrap();
    assert_eq!(w.width().unwrap(), 15);
    let h = Window::open(b, true, &WinConfig { split: Some(SplitDir::Below), ..Default::default() }).unwrap();
    h.set_height(4).unwrap();
    assert_eq!(h.height().unwrap(), 4);
    assert!(first.width().unwrap() > 15);
}

#[nvim_oxi::test]
fn cursor_roundtrip() {
    let b = long_buffer(10);
    let w = Window::open(b, true, &float(20, 5)).unwrap();
    assert_eq!(w.cursor().unwrap(), (1, 0));
    w.set_cursor(4, 3).unwrap();
    assert_eq!(w.cursor().unwrap(), (4, 3));
    assert!(w.set_cursor(100, 0).is_err());
}

#[nvim_oxi::test]
fn buffer_and_set_buffer() {
    let a = Buffer::scratch().unwrap();
    let b = Buffer::scratch().unwrap();
    let w = Window::open(a, false, &float(10, 2)).unwrap();
    assert_eq!(w.buffer().unwrap(), a);
    w.set_buffer(b).unwrap();
    assert_eq!(w.buffer().unwrap(), b);
}

#[nvim_oxi::test]
fn focus_current_close() {
    let first = Window::current();
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    assert_eq!(Window::current(), first);
    w.focus().unwrap();
    assert_eq!(Window::current(), w);
    first.focus().unwrap();
    assert!(Window::list().contains(&w));
    w.close(true).unwrap();
    assert!(!w.is_valid());
    assert!(!Window::list().contains(&w));
    assert!(w.close(true).is_err());
}

#[nvim_oxi::test]
fn hide_closes_window_keeps_buffer() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    w.hide().unwrap();
    assert!(!w.is_valid());
    assert!(b.is_valid());
}

#[nvim_oxi::test]
fn options_and_vars() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    w.set_option("number", true).unwrap();
    assert!(w.option::<bool>("number").unwrap());
    w.set_option("signcolumn", "no").unwrap();
    assert_eq!(w.option::<String>("signcolumn").unwrap(), "no");
    w.set_var("mine", "yes").unwrap();
    assert_eq!(w.var::<String>("mine").unwrap(), "yes");
    assert!(w.var::<String>("absent").is_err());
    assert!(matches!(w.option::<i64>("signcolumn"), Err(Error::Type { .. })));
}

#[nvim_oxi::test]
fn call_runs_with_window_current() {
    let first = Window::current();
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    let seen = crate::log::<Window>();
    let s = seen.clone();
    w.call(move || {
        s.borrow_mut().push(Window::current());
        Ok(())
    })
    .unwrap();
    assert_eq!(*seen.borrow(), vec![w]);
    assert_eq!(Window::current(), first);
}

#[nvim_oxi::test]
fn call_propagates_error() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    let r = w.call(|| Err(Error::invalid("boom")));
    match r {
        Err(Error::Invalid(m)) => assert_eq!(m, "boom"),
        other => panic!("expected Invalid(boom), got {other:?}"),
    }
}

#[nvim_oxi::test]
fn call_on_closed_window_is_noop() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    w.close(true).unwrap();
    assert!(w.call(|| Err(Error::invalid("never"))).is_ok());
}

#[nvim_oxi::test]
fn view_scroll_visible() {
    let b = long_buffer(200);
    let w = Window::open(b, true, &float(20, 10)).unwrap();
    assert_eq!(w.visible_lines().unwrap(), (1, 10));
    w.scroll_lines(5).unwrap();
    let (top, bottom) = w.visible_lines().unwrap();
    assert_eq!(top, 6);
    assert_eq!(bottom, 15);
    assert!(w.cursor().unwrap().0 >= 6);
    w.scroll_lines(-3).unwrap();
    assert_eq!(w.visible_lines().unwrap().0, 3);
    w.scroll_lines(-1000).unwrap();
    assert_eq!(w.visible_lines().unwrap().0, 1);
    w.scroll_lines(100000).unwrap();
    assert_eq!(w.visible_lines().unwrap().0, 200);
}

#[nvim_oxi::test]
fn view_line_centres() {
    let b = long_buffer(200);
    let w = Window::open(b, true, &float(20, 11)).unwrap();
    w.view_line(Some(100)).unwrap();
    let (top, bottom) = w.visible_lines().unwrap();
    assert!(top <= 100 && 100 <= bottom);
    assert_eq!(w.cursor().unwrap().0, 100);
    assert!(bottom - top + 1 == 11 && top == 95);
    w.view_line(None).unwrap();
    assert_eq!(w.visible_lines().unwrap().0, 1);
    // clamped
    w.view_line(Some(10_000)).unwrap();
    assert_eq!(w.cursor().unwrap().0, 200);
}

#[nvim_oxi::test]
fn scroll_wheel_moves_view() {
    let b = long_buffer(200);
    let w = Window::open(b, true, &float(20, 10)).unwrap();
    assert!(!w.reset_view().unwrap());
    w.scroll_wheel(10, 0).unwrap();
    assert!(w.visible_lines().unwrap().0 > 1);
    w.scroll_wheel(-10, 0).unwrap();
    assert_eq!(w.visible_lines().unwrap().0, 1);
}
#[nvim_oxi::test]
fn reset_view_goes_back_to_top() {
    let b = long_buffer(200);
    let w = Window::open(b, true, &float(20, 10)).unwrap();
    w.scroll_wheel(10, 0).unwrap();
    assert!(w.reset_view().unwrap());
    assert_eq!(w.visible_lines().unwrap().0, 1);
}

#[nvim_oxi::test]
fn tabpage_of_window() {
    let w = Window::current();
    assert_eq!(w.tabpage().unwrap(), TabPage::current());
}

#[nvim_oxi::test]
fn position_and_screen_pos() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    assert_eq!(w.position().unwrap(), (2, 3));
    assert_eq!(w.screen_pos().unwrap(), (3, 4));
}

#[nvim_oxi::test]
fn cell_of_a_character() {
    let b = Buffer::scratch().unwrap();
    b.set_lines(.., ["one", "héllo", "three"]).unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    assert_eq!(w.cell_of(1, 0).unwrap(), Some((2, 3)));
    // By byte column: past the two-byte `é`.
    assert_eq!(w.cell_of(2, 3).unwrap(), Some((3, 5)));
    // Below the window's last line.
    assert_eq!(w.cell_of(3, 0).unwrap(), None);
}

#[nvim_oxi::test]
fn relative_win_and_cursor() {
    let first = Window::current();
    let b = Buffer::scratch().unwrap();
    let cfg = WinConfig { relative: Some(Relative::Win(first)), ..float(10, 2) };
    let w = Window::open(b, false, &cfg).unwrap();
    assert_eq!(w.config().unwrap().relative, Some(Relative::Win(first)));
    let c = Window::open(b, false, &WinConfig { relative: Some(Relative::Cursor), ..float(10, 2) }).unwrap();
    // Neovim reports a cursor-relative float as window-relative.
    assert!(c.is_float());
}

#[nvim_oxi::test]
fn focusable_hide_and_list() {
    let b = Buffer::scratch().unwrap();
    let w = Window::open(b, false, &WinConfig { focusable: Some(false), ..float(10, 2) }).unwrap();
    assert_eq!(w.config().unwrap().focusable, Some(false));
    vimscript::command("redraw").unwrap();
    assert!(Window::list().contains(&w));
}

#[nvim_oxi::test]
fn invalid_window_errors() {
    let w = Window::from_id(99999);
    assert!(!w.is_valid());
    assert!(!w.is_float());
    assert!(w.width().is_err());
    assert!(w.config().is_err());
}

#[nvim_oxi::test]
fn text_height_counts_wrapped_lines() {
    let b = Buffer::scratch().unwrap();
    b.set_lines(.., ["x".repeat(25), "y".into()]).unwrap();
    let w = Window::open(b, false, &float(10, 2)).unwrap();
    assert_eq!(w.text_height().unwrap(), 4);
    w.set_option("wrap", false).unwrap();
    assert_eq!(w.text_height().unwrap(), 2);
}
