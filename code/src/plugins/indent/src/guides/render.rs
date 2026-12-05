//! Drawing, while Neovim redraws a window: the guides on the lines in view,
//! then the scope's. Runs on every redraw, so it calls Neovim through
//! neovim-rs (the C API); the lines' indents are kept until the buffer
//! changes.

use wl_nvim::{Buffer, Chunk, Dict, DrawWin, Extmark, HlMode, Namespace, VirtTextPos, Window, vimscript};

use super::config::ScopeGuide;
use super::levels::{Clamp, Levels, guide_cols};
use super::scope::Scope;
use super::source::{BufSource, Source, first_nonblank};
use super::state::{self, Active, HL, HL_SCOPE, HL_UNDERLINE, State, WinLevels, with_state};

/// The decoration provider's `on_win`: draws everything for the window and
/// returns `false` (nothing is drawn line by line).
pub fn on_win(w: DrawWin) -> bool {
    let _ = with_state(|s| draw(s, w));
    false
}

/// What a window is drawn with.
struct View {
    buf: Buffer,
    top: usize,
    bottom: usize,
    leftcol: usize,
    /// Guides repeat on the continuation rows of wrapped lines.
    breakindent: bool,
}

fn draw(s: &mut State, w: DrawWin) -> wl_nvim::Result<()> {
    if !s.enabled || !state::allowed(w.buf) {
        return Ok(());
    }
    let (win, buf) = (w.win, w.buf);
    let is_current = Window::current() == win;
    let (sw, ts) = state::shiftwidth(buf);
    let tick = buf.changedtick()?;
    let wrap = win.option::<bool>("wrap").unwrap_or(true);
    let src = BufSource::new(buf);
    let mut view = View {
        buf,
        top: w.toprow + 1,
        bottom: (w.botrow + 1).min(src.line_count()),
        leftcol: if wrap { 0 } else { leftcol(win) },
        breakindent: wrap && win.option::<bool>("breakindent").unwrap_or(false),
    };

    let fresh = |l: &WinLevels| l.buf == buf && l.tick == tick && l.shiftwidth == sw && l.tabstop == ts;
    if !s.levels.get(&win).is_some_and(fresh) {
        let levels = WinLevels { buf, tick, shiftwidth: sw, tabstop: ts, levels: Levels::default() };
        s.levels.insert(win, levels);
    }
    let Some(cache) = s.levels.get_mut(&win) else { return Ok(()) };

    // The scope, unless its first line is in a closed fold.
    let scope = s.scopes.get(&win).filter(|a| a.buf == buf && a.scope.size() > 1).filter(|a| {
        if is_current {
            vimscript::call::<i64>("foldclosed", (a.scope.from as i64,)).unwrap_or(-1) == -1
        } else {
            !a.folded
        }
    });

    let cfg = &s.config;
    let mut offset = 0;
    if cfg.indent.only_scope {
        let Some(a) = scope else { return Ok(()) };
        offset = a.scope.indent;
        view.top = view.top.max(a.scope.from);
        view.bottom = view.bottom.min(a.scope.to);
    }
    let show_indent = cfg.indent.enabled && (!cfg.indent.only_current || is_current);
    let show_scope = cfg.scope.enabled && (!cfg.scope.only_current || is_current);

    let mut clamp = Clamp::default();
    for lnum in view.top..=view.bottom {
        let indent = clamp.apply(cache.levels.indent(&src, lnum, sw), sw);
        if !show_indent || indent == 0 {
            continue;
        }
        for col in guide_cols(indent, sw, view.leftcol, offset) {
            guide(s.ns, &view, lnum, col, &cfg.indent.char, HL, cfg.indent.priority)?;
        }
    }

    if show_scope && let Some(a) = scope {
        draw_scope(s.ns, &cfg.scope, &view, a, &cache.levels, &src)?;
    }
    Ok(())
}

/// The scope's guide on its lines in view (those drawn so far while it
/// grows), and the underline on its first line.
fn draw_scope(
    ns: Namespace,
    cfg: &ScopeGuide,
    view: &View,
    a: &Active,
    levels: &Levels,
    src: &BufSource,
) -> wl_nvim::Result<()> {
    let Scope { from: scope_from, to: scope_to, indent } = a.scope;
    let (mut from, mut to) = (scope_from, scope_to);
    if let Some((a, b)) = a.shown {
        from = from.max(a);
        to = to.min(b);
    }
    from = from.max(view.top);
    to = to.min(view.bottom);

    if cfg.underline
        && scope_from == from
        && let Some(line) = src.line(scope_from)
    {
        let start = first_nonblank(&line);
        if start < line.len() {
            let mark = Extmark {
                end_col: Some(line.len()),
                hl_group: Some(HL_UNDERLINE.into()),
                hl_mode: Some(HlMode::Combine),
                priority: Some(cfg.priority + 1),
                lenient: true,
                ephemeral: true,
                ..Default::default()
            };
            view.buf.set_extmark(ns, scope_from - 1, start, &mark)?;
        }
    }

    let Some(col) = indent.checked_sub(view.leftcol) else { return Ok(()) };
    for lnum in from..=to {
        if levels.known(lnum).is_some_and(|i| i > indent) || levels.is_blank(lnum) {
            guide(ns, view, lnum, col as u32, &cfg.char, HL_SCOPE, cfg.priority)?;
        }
    }
    Ok(())
}

/// One guide on line `lnum` at window column `col`, for this redraw.
fn guide(
    ns: Namespace,
    view: &View,
    lnum: usize,
    col: u32,
    char: &str,
    hl: &str,
    priority: u32,
) -> wl_nvim::Result<()> {
    let mark = Extmark {
        virt_text: vec![Chunk::new(char, Some(hl))],
        virt_text_pos: VirtTextPos::Overlay,
        virt_text_win_col: Some(col),
        virt_text_repeat_linebreak: view.breakindent,
        hl_mode: Some(HlMode::Combine),
        priority: Some(priority),
        lenient: true,
        ephemeral: true,
        ..Default::default()
    };
    view.buf.set_extmark(ns, lnum - 1, 0, &mark)?;
    Ok(())
}

/// The first column shown (scrolled sideways, without `wrap`).
fn leftcol(win: Window) -> usize {
    let info: Vec<Dict> = vimscript::call("getwininfo", (win.id(),)).unwrap_or_default();
    info.first().and_then(|d| d.get_as::<i64>("leftcol")).unwrap_or(0).max(0) as usize
}
