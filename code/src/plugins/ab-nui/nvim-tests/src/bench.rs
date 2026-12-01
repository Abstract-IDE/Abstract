//! Micro-benchmarks, off unless `AB_NUI_BENCH_OUT` names a file to append the
//! results to:
//!
//! ```sh
//! AB_NUI_BENCH_OUT=/tmp/ab-nui-bench.txt cargo test -p ab-nui-tests --release bench
//! ```
//!
//! They measure wall time. (ab-nui calls Neovim's C API directly, so there is
//! no `vim.api.*` call to count; `rendering.rs` checks how much is repainted.)

use std::time::Instant;

use wp_ui::prelude::*;

use crate::support::*;

fn out_path() -> Option<String> {
    std::env::var("AB_NUI_BENCH_OUT").ok().filter(|p| !p.is_empty())
}

fn report(name: &str, iterations: u32, elapsed: std::time::Duration) {
    let Some(path) = out_path() else { return };
    let mut line = format!(
        "{name}: {iterations} iterations in {:.2} ms ({:.1} us each);",
        elapsed.as_secs_f64() * 1e3,
        elapsed.as_secs_f64() * 1e6 / iterations as f64
    );
    line.push('\n');
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).expect("open bench output");
    file.write_all(line.as_bytes()).expect("write bench output");
}

/// Move a list selection down a 60x30 surface, one key at a time.
#[nvim_oxi::test]
fn bench_list_navigation() {
    if out_path().is_none() {
        return;
    }
    setup();
    let state = ListState::new();
    let st = state.clone();
    let surface = Surface::float(PopupOptions { size: Size::cells(60, 30), ..Default::default() })
        .unwrap()
        .show(move || {
            let items: Vec<String> = (0..500).map(|i| format!("item number {i}")).collect();
            col![
                Text::new("A list of things").fg("Title"),
                Divider::new(),
                Expanded::new(List::new(items, &st)),
                KeyHints::new(vec![("j/k", "move"), ("Esc", "hide")]),
            ]
        })
        .unwrap();

    let iterations = 400;
    let start = Instant::now();
    for _ in 0..iterations {
        feed("j");
    }
    let elapsed = start.elapsed();
    assert_eq!(state.selected.get_untracked(), iterations as usize);
    report("list_navigation", iterations, elapsed);
    surface.close();
}

/// Repaint a surface where three pieces of state change per key press.
#[nvim_oxi::test]
fn bench_three_signals_per_key() {
    if out_path().is_none() {
        return;
    }
    setup();
    let (a, b, c) = (Signal::new(0u32), Signal::new(0u32), Signal::new(0u32));
    let builds = Signal::new(0u32);
    let (ra, rb, rc, nb) = (a.clone(), b.clone(), c.clone(), builds.clone());
    let surface = Surface::float(PopupOptions { size: Size::cells(40, 10), ..Default::default() })
        .unwrap()
        .show(move || {
            nb.set_silent(nb.get_untracked() + 1);
            let (wa, wb, wc) = (ra.clone(), rb.clone(), rc.clone());
            col![
                Text::new(format!("a = {}", ra.get())),
                Text::new(format!("b = {}", rb.get())),
                Text::new(format!("c = {}", rc.get())),
                Button::new("bump").on_press(move || {
                    wa.update(|n| *n += 1);
                    wb.update(|n| *n += 2);
                    wc.update(|n| *n += 3);
                }),
            ]
        })
        .unwrap();

    let iterations = 400;
    let before = builds.get_untracked();
    let start = Instant::now();
    for _ in 0..iterations {
        feed("<CR>");
    }
    let elapsed = start.elapsed();
    assert_eq!(c.get_untracked(), 3 * iterations);
    report("three_signals_per_key", iterations, elapsed);
    if let Some(path) = out_path() {
        use std::io::Write as _;
        let rebuilds = (builds.get_untracked() - before) as f64 / iterations as f64;
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(file, "three_signals_per_key: {rebuilds:.1} tree rebuilds per key press").unwrap();
    }
    surface.close();
}

/// Create, show and free surfaces (dominated by installing the key table).
#[nvim_oxi::test]
fn bench_surface_open_close() {
    if out_path().is_none() {
        return;
    }
    setup();
    let iterations = 100;
    let start = Instant::now();
    for i in 0..iterations {
        let surface = Surface::float(PopupOptions { size: Size::cells(30, 5), ..Default::default() })
            .unwrap()
            .show(move || col![Text::new(format!("surface {i}")), Button::new("ok")])
            .unwrap();
        surface.close();
    }
    report("surface_open_close", iterations, start.elapsed());
}

/// Show and dismiss toasts (non-focusable surfaces).
#[nvim_oxi::test]
fn bench_notify() {
    if out_path().is_none() {
        return;
    }
    setup();
    let iterations = 100;
    let start = Instant::now();
    for i in 0..iterations {
        let handle =
            notify(format!("toast number {i}"), NotifyOptions { timeout_ms: None, ..Default::default() }).unwrap();
        handle.dismiss();
    }
    report("notify", iterations, start.elapsed());
}
