use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wl_nvim::lua::{self, Level, Timer};
use wl_nvim::vimscript;

use crate::{log, wait_until};

#[nvim_oxi::test]
fn lua_evaluates() {
    let n: i64 = lua::lua().load("return 1 + 2").eval().unwrap();
    assert_eq!(n, 3);
    let s: String = lua::lua().load("return vim.fn.toupper('x')").eval().unwrap();
    assert_eq!(s, "X");
}

#[nvim_oxi::test]
fn vim_table_and_vim_fn() {
    assert!(lua::vim().is_ok());
    let has: i64 = lua::vim_fn("fn.has").unwrap().call("nvim").unwrap();
    assert_eq!(has, 1);
    // Cached lookups give a working function again.
    let has: i64 = lua::vim_fn("fn.has").unwrap().call("nvim").unwrap();
    assert_eq!(has, 1);
    assert!(lua::vim_fn("no.such.fn").is_err());
}

#[nvim_oxi::test]
fn schedule_runs_later() {
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    lua::schedule(move || r.set(true)).unwrap();
    assert!(!ran.get(), "schedule must not run inline");
    let r = ran.clone();
    assert!(wait_until(1000, move || r.get()));
    assert!(ran.get());
}

#[nvim_oxi::test]
fn defer_runs_after_delay() {
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    lua::defer(30, move || r.set(true)).unwrap();
    assert!(!ran.get());
    let r = ran.clone();
    assert!(wait_until(2000, move || r.get()));
}

#[nvim_oxi::test]
fn timer_once_fires_once() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    let t = Timer::once(10, move || n2.set(n2.get() + 1)).unwrap();
    assert!(t.is_active());
    let n2 = n.clone();
    assert!(wait_until(1000, move || n2.get() >= 1));
    // give it time to (wrongly) fire again
    wait_until(100, || false);
    assert_eq!(n.get(), 1);
    assert!(!t.is_active());
}

#[nvim_oxi::test]
fn timer_interval_repeats_until_stopped() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    let t = Timer::interval(10, move || n2.set(n2.get() + 1)).unwrap();
    let n2 = n.clone();
    assert!(wait_until(2000, move || n2.get() >= 3));
    assert!(t.is_active());
    t.stop().unwrap();
    assert!(!t.is_active());
    let seen = n.get();
    wait_until(80, || false);
    assert_eq!(n.get(), seen);
}

#[nvim_oxi::test]
fn timer_close_and_drop_stop_it() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    let t = Timer::interval(10, move || n2.set(n2.get() + 1)).unwrap();
    t.close().unwrap();
    assert!(!t.is_active());
    t.close().unwrap();
    t.stop().unwrap();
    wait_until(80, || false);
    assert_eq!(n.get(), 0);

    let n3 = Rc::new(Cell::new(0));
    let n4 = n3.clone();
    drop(Timer::interval(10, move || n4.set(n4.get() + 1)).unwrap());
    wait_until(80, || false);
    assert_eq!(n3.get(), 0);
}

#[nvim_oxi::test]
fn timer_start_with_delay_and_repeat() {
    let n = Rc::new(Cell::new(0));
    let n2 = n.clone();
    let t = Timer::start(10, 10, move || n2.set(n2.get() + 1)).unwrap();
    let n2 = n.clone();
    assert!(wait_until(2000, move || n2.get() >= 2));
    t.close().unwrap();
}

#[nvim_oxi::test]
fn notify_calls_replaced_vim_notify() {
    lua::lua()
        .load("_G.captured = {}; vim.notify = function(msg, level) table.insert(_G.captured, {msg, level}) end")
        .exec()
        .unwrap();
    lua::notify("hello", Level::Warn).unwrap();
    lua::notify("bye", Level::Error).unwrap();
    let n: i64 = lua::lua().load("return #_G.captured").eval().unwrap();
    assert_eq!(n, 2);
    let (msg, level): (String, i64) = lua::lua().load("return _G.captured[1][1], _G.captured[1][2]").eval().unwrap();
    assert_eq!((msg.as_str(), level), ("hello", 3));
    let level: i64 = lua::lua().load("return _G.captured[2][2]").eval().unwrap();
    assert_eq!(level, 4);
}

#[nvim_oxi::test]
fn level_values() {
    assert_eq!(Level::Trace as i64, 0);
    assert_eq!(Level::Info as i64, 2);
    assert_eq!(Level::Off as i64, 5);
    assert_eq!(Level::default(), Level::Info);
    let l: i64 = lua::lua().load("return vim.log.levels.WARN").eval().unwrap();
    assert_eq!(l, Level::Warn as i64);
}

#[nvim_oxi::test]
fn schedule_order_is_preserved() {
    let log = Rc::new(RefCell::new(Vec::new()));
    for i in 0..3 {
        let l = log.clone();
        lua::schedule(move || l.borrow_mut().push(i)).unwrap();
    }
    let l = log.clone();
    assert!(wait_until(1000, move || l.borrow().len() == 3));
    assert_eq!(*log.borrow(), vec![0, 1, 2]);
}

#[nvim_oxi::test]
fn lua_error_is_error() {
    let r: Result<i64, _> = lua::lua().load("error('x')").eval();
    assert!(r.is_err());
    assert!(vimscript::command("lua error('boom')").is_err());
}

#[nvim_oxi::test]
fn background_answers_on_the_main_loop() {
    let main = std::thread::current().id();
    let got = log::<(bool, i32)>();
    let g = got.clone();
    lua::background(
        move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            (std::thread::current().id() != main, 7)
        },
        move |(elsewhere, n)| {
            assert_eq!(std::thread::current().id(), main);
            g.borrow_mut().push((elsewhere, n));
        },
    )
    .unwrap();
    assert!(got.borrow().is_empty());
    let g = got.clone();
    assert!(wait_until(2000, move || !g.borrow().is_empty()));
    wait_until(50, || false);
    assert_eq!(*got.borrow(), [(true, 7)]);
}

#[nvim_oxi::test]
fn fs_watch_tells_until_dropped() {
    let dir = std::env::temp_dir().join(format!("neovim-rs-watch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let got = log::<Option<String>>();
    let g = got.clone();
    let watch = lua::FsWatch::start(&dir, move |name| g.borrow_mut().push(name.map(String::from))).unwrap();
    std::fs::write(dir.join("a"), "x").unwrap();
    let g = got.clone();
    assert!(wait_until(2000, move || g.borrow().contains(&Some("a".into()))));
    drop(watch);
    got.borrow_mut().clear();
    std::fs::write(dir.join("b"), "x").unwrap();
    wait_until(100, || false);
    assert!(got.borrow().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(lua::FsWatch::start(&dir, |_| {}).is_err());
}
