//! The guarantees the rendering core makes about *how much* it asks of
//! Neovim: unchanged frames cost nothing, changed frames send only the rows
//! that changed, and one callback causes one repaint.

use std::cell::Cell;
use std::rc::Rc;

use wp_ui::prelude::*;

use crate::support::*;

/// Watch what painting does to `buf`, as Neovim sees it (the library calls
/// its C API directly, so wrapping `vim.api.*` would see nothing): the line
/// ranges rewritten (`nvim_buf_attach`), the changedtick, and the extmarks
/// that exist (new ones have higher ids).
fn watch(buf: Buffer) {
    lua_run(&format!(
        r#"
        _G.line_ranges = {{}}
        vim.api.nvim_buf_attach({b}, false, {{
          on_lines = function(_, _, _, first, last_old)
            table.insert(_G.line_ranges, first .. ":" .. last_old)
          end,
        }})
        "#,
        b = buf.id()
    ));
    reset_watch(buf);
}

/// Forget what was seen so far: the next frame is measured from here.
fn reset_watch(buf: Buffer) {
    lua_run(&format!(
        r#"
        _G.line_ranges = {{}}
        _G.tick = vim.api.nvim_buf_get_changedtick({b})
        _G.max_mark = 0
        for _, m in ipairs(vim.api.nvim_buf_get_extmarks({b}, -1, 0, -1, {{}})) do
          _G.max_mark = math.max(_G.max_mark, m[1])
        end
        "#,
        b = buf.id()
    ));
}

/// Line ranges rewritten since the last reset, as `first:last` (end-exclusive).
fn line_ranges() -> String {
    lua_eval("return table.concat(_G.line_ranges, ' ')")
}

/// Extmarks placed since the last reset.
fn new_marks(buf: Buffer) -> i64 {
    lua_eval(&format!(
        r#"
        local n = 0
        for _, m in ipairs(vim.api.nvim_buf_get_extmarks({b}, -1, 0, -1, {{}})) do
          if m[1] > _G.max_mark then n = n + 1 end
        end
        return n
        "#,
        b = buf.id()
    ))
}

/// Whether the buffer changed at all since the last reset.
fn buffer_changed(buf: Buffer) -> bool {
    lua_eval(&format!("return vim.api.nvim_buf_get_changedtick({}) ~= _G.tick", buf.id()))
}

fn five_lines(third: &str) -> Vec<Line> {
    vec![
        Line::raw("one"),
        Line::from_spans([Span::hl("two", "Title")]),
        Line::raw(third),
        Line::from_spans([Span::raw("fo"), Span::hl("ur", "ErrorMsg")]),
        Line::raw("five"),
    ]
}

#[nvim_oxi::test]
fn an_unchanged_frame_sends_nothing() {
    setup();
    let popup = Popup::new(PopupOptions { size: Size::cells(20, 5), ..Default::default() }).unwrap();
    popup.open().unwrap();
    popup.set_content(&five_lines("three")).unwrap();
    watch(popup.buffer());

    popup.set_content(&five_lines("three")).unwrap();

    assert_eq!(line_ranges(), "");
    assert_eq!(new_marks(popup.buffer()), 0);
    assert!(!buffer_changed(popup.buffer()));
}

#[nvim_oxi::test]
fn a_changed_row_is_the_only_row_sent() {
    setup();
    let popup = Popup::new(PopupOptions { size: Size::cells(20, 5), ..Default::default() }).unwrap();
    popup.open().unwrap();
    popup.set_content(&five_lines("three")).unwrap();
    watch(popup.buffer());

    popup.set_content(&five_lines("THREE")).unwrap();

    assert_eq!(line_ranges(), "2:3", "only row 2 is rewritten");
    assert_eq!(new_marks(popup.buffer()), 0, "row 2 has no highlights to re-apply");
    assert_eq!(lines(popup.buffer()), vec!["one", "two", "THREE", "four", "five"]);
    // The highlights of the untouched rows are still in place.
    assert_eq!(highlights(popup.buffer()), vec![(1, 0, 3, "Title".to_string()), (3, 2, 4, "ErrorMsg".to_string())]);
}

#[nvim_oxi::test]
fn a_highlight_only_change_does_not_resend_text() {
    setup();
    let popup = Popup::new(PopupOptions { size: Size::cells(20, 5), ..Default::default() }).unwrap();
    popup.open().unwrap();
    popup.set_content(&five_lines("three")).unwrap();
    watch(popup.buffer());

    let mut next = five_lines("three");
    next[1] = Line::from_spans([Span::hl("two", "WarningMsg")]);
    popup.set_content(&next).unwrap();

    assert_eq!(line_ranges(), "", "no text is rewritten");
    assert_eq!(new_marks(popup.buffer()), 1);
    assert_eq!(
        highlights(popup.buffer()),
        vec![(1, 0, 3, "WarningMsg".to_string()), (3, 2, 4, "ErrorMsg".to_string())]
    );
}

#[nvim_oxi::test]
fn a_different_row_count_repaints_in_full() {
    setup();
    let popup = Popup::new(PopupOptions { size: Size::cells(20, 5), ..Default::default() }).unwrap();
    popup.open().unwrap();
    popup.set_content(&five_lines("three")).unwrap();

    popup.set_content(&[Line::from_spans([Span::hl("only", "Title")])]).unwrap();
    assert_eq!(lines(popup.buffer()), vec!["only"]);
    assert_eq!(highlights(popup.buffer()), vec![(0, 0, 4, "Title".to_string())]);

    popup.set_content(&five_lines("three")).unwrap();
    assert_eq!(lines(popup.buffer()), vec!["one", "two", "three", "four", "five"]);
}

#[nvim_oxi::test]
fn an_edit_behind_the_renderers_back_is_repaired() {
    setup();
    let popup = Popup::new(PopupOptions { size: Size::cells(20, 5), ..Default::default() }).unwrap();
    popup.open().unwrap();
    popup.set_content(&five_lines("three")).unwrap();

    // Something else rewrites a row the next frame does not change.
    popup.buffer().set_lines(0, 1, ["CLOBBERED"]).unwrap();
    assert_eq!(lines(popup.buffer())[0], "CLOBBERED");

    // The next frame differs from the last one only in row 2, but the
    // renderer notices the buffer is not what it left and repaints it all.
    popup.set_content(&five_lines("THREE")).unwrap();
    assert_eq!(lines(popup.buffer()), vec!["one", "two", "THREE", "four", "five"]);
}

#[nvim_oxi::test]
fn a_locked_buffer_is_still_painted_and_stays_locked() {
    setup();
    let popup = Popup::new(PopupOptions { size: Size::cells(20, 5), ..Default::default() }).unwrap();
    popup.open().unwrap();
    popup.buffer().lock().unwrap();

    popup.set_content(&five_lines("three")).unwrap();
    popup.set_content(&five_lines("THREE")).unwrap();

    assert_eq!(lines(popup.buffer())[2], "THREE");
    assert!(!popup.buffer().get_option::<bool>("modifiable").unwrap());
    assert!(popup.buffer().get_option::<bool>("readonly").unwrap());
}

#[nvim_oxi::test]
fn one_key_press_is_one_repaint_however_many_signals_it_writes() {
    setup();
    let (a, b, c) = (Signal::new(0u32), Signal::new(0u32), Signal::new(0u32));
    let builds = Rc::new(Cell::new(0u32));
    let (ra, rb, rc, nb) = (a.clone(), b.clone(), c.clone(), builds.clone());
    let (_surface, buf) = surf(20, 4, move || {
        nb.set(nb.get() + 1);
        let (wa, wb, wc) = (ra.clone(), rb.clone(), rc.clone());
        col![
            Text::new(format!("{} {} {}", ra.get(), rb.get(), rc.get())),
            Button::new("bump").on_press(move || {
                wa.update(|n| *n += 1);
                wb.update(|n| *n += 10);
                wc.update(|n| *n += 100);
            }),
        ]
    });
    let before = builds.get();

    feed("<CR>");

    assert_eq!(trimmed(buf)[0], "1 10 100");
    assert_eq!(builds.get() - before, 1, "three writes, one rebuild");
}

#[nvim_oxi::test]
fn batch_groups_writes_made_outside_callbacks() {
    setup();
    let (a, b) = (Signal::new(1u32), Signal::new(2u32));
    let builds = Rc::new(Cell::new(0u32));
    let (ra, rb, nb) = (a.clone(), b.clone(), builds.clone());
    let (_surface, buf) = surf(20, 2, move || {
        nb.set(nb.get() + 1);
        Text::new(format!("{} + {}", ra.get(), rb.get()))
    });
    let before = builds.get();

    batch(|| {
        a.set(10);
        b.set(20);
        // Nothing is repainted until the batch ends.
        assert_eq!(trimmed(buf)[0], "1 + 2");
    });

    assert_eq!(trimmed(buf)[0], "10 + 20");
    assert_eq!(builds.get() - before, 1);
}

#[nvim_oxi::test]
fn a_toast_installs_no_key_table() {
    setup();
    notify("hello", NotifyOptions { timeout_ms: None, ..Default::default() }).unwrap();
    let toast = floats().into_iter().next().expect("the toast's window");
    let maps: i64 = lua_eval(&format!("return #vim.api.nvim_buf_get_keymap({}, 'n')", toast.buffer().unwrap().id()));
    assert_eq!(maps, 0);
    dismiss_all();
}

#[nvim_oxi::test]
fn a_stopped_timer_never_fires_again() {
    setup();
    let ticks = Rc::new(Cell::new(0u32));
    let t = ticks.clone();
    let timer = Timer::interval(5, move || t.set(t.get() + 1)).unwrap();
    {
        let ticks = ticks.clone();
        assert!(wait(1000, move || ticks.get() >= 2));
    }
    timer.stop().unwrap();
    let seen = ticks.get();
    wait(60, || false);
    assert_eq!(ticks.get(), seen);
}
