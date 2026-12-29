//! Watching the repositories: what is staged, committed or checked out
//! elsewhere shows here.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wl_nvim::autocmd;
use wl_nvim::lua::{FsWatch, Timer};

use crate::files;

/// The `User` event for others: a repository changed. The data is its `.git`.
const CHANGED: &str = "AbstractGitChanged";
/// Git changes several files at a time.
const REST_MS: u64 = 100;

struct Watch {
    _watch: FsWatch,
    timer: Rc<RefCell<Option<Timer>>>,
}

thread_local! {
    static WATCHES: RefCell<HashMap<PathBuf, Watch>> = RefCell::default();
}

/// Watch the repository with this `.git`, if it isn't yet.
pub fn start(git_dir: &Path) {
    if WATCHES.with(|w| w.borrow().contains_key(git_dir)) {
        return;
    }
    let timer: Rc<RefCell<Option<Timer>>> = Rc::default();
    let (slot, dir) = (timer.clone(), git_dir.to_path_buf());
    let watch = FsWatch::start(git_dir, move |name| {
        // A lock is taken before anything changes.
        if name.is_some_and(|n| n.ends_with(".lock")) {
            return;
        }
        let dir = dir.clone();
        *slot.borrow_mut() = Timer::once(REST_MS, move || changed(&dir)).ok();
    });
    match watch {
        Ok(watch) => {
            WATCHES.with(|w| w.borrow_mut().insert(git_dir.into(), Watch { _watch: watch, timer }));
        },
        Err(e) => tracing::debug!("git: {} is not watched: {e}", git_dir.display()),
    }
}

/// Stop watching all of them.
pub fn stop() {
    let all = WATCHES.with(|w| std::mem::take(&mut *w.borrow_mut()));
    for watch in all.values() {
        watch.timer.borrow_mut().take();
    }
}

/// Something in the repository changed: read again what is shown of it.
pub fn changed(git_dir: &Path) {
    files::of(git_dir).into_iter().for_each(files::load);
    let _ = autocmd::exec(&["User"], Some(CHANGED), Some(git_dir.to_string_lossy().into_owned()));
}
