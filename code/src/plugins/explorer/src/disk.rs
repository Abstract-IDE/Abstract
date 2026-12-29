//! Changing files and directories; open buffers and the language servers
//! go along.

use std::collections::HashSet;
use std::io::{Error, ErrorKind, Result as Io};
use std::path::{Path, PathBuf};

use mlua::Table;
use wl_nvim::{Buffer, lua, vimscript};

use crate::plan::{Follow, Op};

/// Whether there is something, a broken link too.
pub fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Nothing is ever written over.
fn free(path: &Path) -> Io<()> {
    if exists(path) {
        return Err(Error::new(ErrorKind::AlreadyExists, format!("{} already exists", path.display())));
    }
    path.parent().map_or(Ok(()), std::fs::create_dir_all)
}

/// Links are copied as links.
fn copy(from: &Path, to: &Path) -> Io<()> {
    let kind = from.symlink_metadata()?;
    if kind.is_symlink() {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
    }
    if !kind.is_dir() {
        return std::fs::copy(from, to).map(|_| ());
    }
    // Read before anything is in the new one.
    let entries = std::fs::read_dir(from)?.collect::<Io<Vec<_>>>()?;
    std::fs::create_dir_all(to)?;
    entries.into_iter().try_for_each(|e| copy(&e.path(), &to.join(e.file_name())))?;
    std::fs::set_permissions(to, kind.permissions())
}

fn remove(path: &Path) -> Io<()> {
    if is_real_dir(path) { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
}

fn one(op: &Op) -> Io<()> {
    match op {
        Op::Create { path, dir: true } => {
            free(path)?;
            std::fs::create_dir_all(path)
        },
        Op::Create { path, dir: false } => {
            free(path)?;
            std::fs::File::create_new(path).map(|_| ())
        },
        Op::Copy { from, to } => {
            if to != from && to.starts_with(from) {
                return Err(Error::new(ErrorKind::InvalidInput, "a directory can't go into itself"));
            }
            free(to)?;
            copy(from, to).inspect_err(|_| {
                // Not half of it.
                let _ = remove(to);
            })
        },
        Op::Move { from, to } => {
            free(to)?;
            match std::fs::rename(from, to) {
                // To another file system.
                Err(e) if e.kind() == ErrorKind::CrossesDevices => {
                    copy(from, to).inspect_err(|_| {
                        let _ = remove(to);
                    })?;
                    remove(from)
                },
                result => result,
            }
        },
        Op::Delete { path } => remove(path),
    }
}

/// Do `steps`, up to the first that fails; those done, and what went wrong.
/// What was moved aside for another then is moved back.
fn run(steps: &[Op]) -> (Vec<Op>, Option<String>) {
    let mut done = Vec::new();
    for step in steps {
        if let Err(e) = one(step) {
            let path = match step {
                Op::Create { path, .. } | Op::Delete { path } => path,
                Op::Copy { from, .. } | Op::Move { from, .. } => from,
            };
            let back: Vec<Op> = steps[done.len()..]
                .iter()
                .filter_map(|op| match op {
                    Op::Move { from: aside, .. } => done.iter().find_map(|d| match d {
                        Op::Move { from, to } if to == aside => Some(Op::Move { from: to.clone(), to: from.clone() }),
                        _ => None,
                    }),
                    _ => None,
                })
                .collect();
            done.extend(back.into_iter().filter(|op| one(op).is_ok()));
            return (done, Some(format!("{}: {e}", path.display())));
        }
        done.push(step.clone());
    }
    (done, None)
}

/// Do `steps` (in an order that works: [`crate::plan::steps`]), for `ops`.
/// Those done, for others to [`Follow`].
pub fn apply(ops: &[Op], steps: &[Op]) -> (Vec<Op>, Option<String>) {
    tell("will", ops);
    let (done, error) = run(steps);
    buffers_follow(&done);
    crate::edit::follow(&done);
    if error.is_none() {
        tell("did", ops);
    }
    (done, error)
}

/// Do one.
pub fn apply_one(op: Op) -> wp_ui::Result<()> {
    let ops = [op];
    match apply(&ops, &ops).1 {
        Some(e) => Err(wp_ui::Error::invalid(e)),
        None => Ok(()),
    }
}

// ---- Buffers ----------------------------------------------------------------

/// The buffers of files that moved get their new names, those of deleted ones
/// go.
fn buffers_follow(done: &[Op]) {
    if !done.iter().any(|op| matches!(op, Op::Move { .. } | Op::Delete { .. })) {
        return;
    }
    let follow = Follow::new(done);
    let before: HashSet<Buffer> = Buffer::list().into_iter().collect();
    let mut moved: Vec<(Buffer, PathBuf)> = Vec::new();
    for buf in &before {
        let Some(name) = buf.name().ok().filter(|n| n.starts_with('/')).map(PathBuf::from) else { continue };
        match follow.of(&name) {
            None => {
                let _ = buf.delete(true);
            },
            Some(to) if to != name => moved.push((*buf, to)),
            Some(_) => {},
        }
    }
    // Two may have swapped their names: none has its old one before any gets
    // its new one.
    let taken: HashSet<PathBuf> = moved.iter().filter_map(|(b, _)| b.name().ok()).map(PathBuf::from).collect();
    if moved.iter().any(|(_, to)| taken.contains(to)) {
        for (buf, _) in &moved {
            let _ = buf.set_name(&format!("/moving-{}", buf.id()));
        }
    }
    for (buf, to) in &moved {
        if buf.set_name(&to.to_string_lossy()).is_ok()
            && buf.is_loaded()
            && !buf.option::<bool>("modified").unwrap_or(true)
        {
            // Neovim takes a renamed buffer for one that was never written.
            let _ = buf.call(|| vimscript::command("silent! edit!"));
        }
    }
    // It keeps a buffer for each name there was.
    let ours: HashSet<Buffer> = moved.iter().map(|(b, _)| *b).collect();
    for buf in Buffer::list().into_iter().filter(|b| !before.contains(b) && !ours.contains(b) && !b.is_loaded()) {
        let _ = buf.delete(true);
    }
}

// ---- Language servers -------------------------------------------------------

/// Tell the language servers what `will` be done, or what they `did`: they
/// change what refers to a file that is renamed.
fn tell(when: &str, ops: &[Op]) {
    let told = || -> mlua::Result<()> {
        let l = lua::lua();
        let list = l.create_table()?;
        for op in ops {
            let (kind, path, to) = match op {
                Op::Create { path, .. } => ("Create", path, None),
                Op::Copy { to, .. } => ("Create", to, None),
                Op::Move { from, to } => ("Rename", from, Some(to)),
                Op::Delete { path } => ("Delete", path, None),
            };
            // The one that is there says whether it is a directory.
            let is_dir = match op {
                Op::Create { dir, .. } => *dir,
                Op::Copy { from, .. } => from.is_dir(),
                _ => path.is_dir() || to.is_some_and(|t| t.is_dir()),
            };
            let item = l.create_table()?;
            item.set("kind", kind)?;
            item.set("path", path.to_string_lossy().as_ref())?;
            item.set("to", to.map(|t| t.to_string_lossy().into_owned()))?;
            item.set("dir", is_dir)?;
            list.push(item)?;
        }
        module()?.get::<mlua::Function>("tell")?.call((when, list))
    };
    if let Err(e) = told() {
        crate::explorer::message(&format!("language server: {e}"), wp_ui::view::Level::Warn);
    }
}

fn module() -> mlua::Result<Table> {
    lua::lua().load(include_str!("disk.lua")).set_name("=explorer/disk").eval()
}

/// Say to the language servers started from now on that they will be told.
pub fn announce() -> wp_ui::Result<()> {
    Ok(module()?.get::<mlua::Function>("announce")?.call(())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_moved_copied_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir(at("d")).unwrap();
        std::fs::write(at("d/x"), "x").unwrap();
        std::fs::write(at("a"), "a").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(".", at("d/loop")).unwrap();
        let steps = [
            Op::Copy { from: at("d"), to: at("e") },
            Op::Move { from: at("a"), to: at("n/a") },
            Op::Create { path: at("f/g"), dir: true },
            Op::Create { path: at("h"), dir: false },
            Op::Delete { path: at("d") },
        ];
        let (done, error) = run(&steps);
        assert_eq!((done.len(), error), (5, None));
        assert_eq!(std::fs::read_to_string(at("e/x")).unwrap(), "x");
        assert_eq!(std::fs::read_link(at("e/loop")).unwrap(), Path::new("."));
        assert_eq!(std::fs::read_to_string(at("n/a")).unwrap(), "a");
        assert!(at("f/g").is_dir() && at("h").is_file() && !exists(&at("d")) && !exists(&at("a")));
    }

    #[test]
    fn nothing_is_written_over_and_what_made_way_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in ["a", "b", "taken"] {
            std::fs::write(at(name), name).unwrap();
        }
        let steps = [
            Op::Move { from: at("a"), to: at("aside") },
            Op::Move { from: at("b"), to: at("taken") },
            Op::Move { from: at("aside"), to: at("b") },
        ];
        let (done, error) = run(&steps);
        assert!(error.unwrap().contains("already exists"));
        assert_eq!(done.len(), 2);
        for name in ["a", "b", "taken"] {
            assert_eq!(std::fs::read_to_string(at(name)).unwrap(), name);
        }
    }

    #[test]
    fn a_link_is_deleted_not_what_it_leads_to() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir(at("d")).unwrap();
        std::fs::write(at("d/x"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(at("d"), at("link")).unwrap();
        run(&[Op::Delete { path: at("link") }]);
        assert!(!exists(&at("link")) && at("d/x").is_file());
    }
}
