//! Install, update, restore, build, clean: jobs handed to the pool, and what
//! their results change (the plugins' state, the lockfile, the triggers).
//!
//! The progress of the current batch is kept here for the `:Abspm` window
//! to show; every result calls `ui::refresh`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::mem::ManuallyDrop;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use wp_ui::nvim::Timer;

use crate::git::{Commit, Target};
use crate::jobs::{self, Job, Msg, Op, Outcome};
use crate::lock::Entry;
use crate::manager::{self, Reason, Status};
use crate::spec::{Build, Source};
use crate::{rtp, scan, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Install,
    Check,
    Apply,
    Restore,
    Build,
}

impl Kind {
    fn verb(self) -> &'static str {
        match self {
            Kind::Install => "installing",
            Kind::Check => "checking for updates",
            Kind::Apply => "updating",
            Kind::Restore => "restoring",
            Kind::Build => "building",
        }
    }
}

/// Where a plugin is in the current batch.
#[derive(Clone, Debug)]
pub enum Progress {
    Queued,
    Running,
    Done(String),
    Failed(String),
    /// A check found new commits; applied with [`apply_updates`].
    Update {
        target: Target,
        log: Vec<Commit>,
    },
}

#[derive(Default)]
struct Batch {
    kind: Option<Kind>,
    /// The plugins in the running (or last) batch.
    ids: Vec<usize>,
    /// The ones done, in the order they finished.
    finished: Vec<usize>,
    progress: HashMap<usize, Progress>,
    rx: Option<Receiver<Msg>>,
    timer: Option<Timer>,
    /// A sync in progress: the steps left, and what the done ones did.
    sync: Option<Sync>,
    /// Eager plugins installed by this batch, loaded once it is done.
    load_after: Vec<usize>,
}

#[derive(Default)]
struct Sync {
    /// Steps left, the next one last.
    next: Vec<Kind>,
    installed: usize,
    updated: usize,
    failed: Vec<String>,
}

thread_local! {
    static BATCH: ManuallyDrop<RefCell<Batch>> = ManuallyDrop::new(RefCell::new(Batch::default()));
}

pub fn progress(id: usize) -> Option<Progress> {
    BATCH.with(|b| b.borrow().progress.get(&id).cloned())
}

pub fn running() -> Option<Kind> {
    BATCH.with(|b| b.borrow().rx.as_ref().and(b.borrow().kind))
}

/// Updates found by the last check, ready to apply.
pub fn pending_updates() -> usize {
    BATCH.with(|b| b.borrow().progress.values().filter(|p| matches!(p, Progress::Update { .. })).count())
}

fn job(id: usize, op: Op) -> Option<Job> {
    manager::with(|s| {
        let p = &s.plugins[id];
        let Source::Git(url) = &p.spec.source else {
            return None;
        };
        let build = match &p.spec.build {
            Some(Build::Shell(cmd)) => Some(cmd.clone()),
            _ => None,
        };
        Some(Job {
            id,
            op,
            dir: p.dir.clone(),
            url: url.clone(),
            version: p.spec.version.clone(),
            // Locked from another source (the spec moved to a fork): not this
            // plugin's commit any more.
            locked: s.lock.get(p.name()).filter(|e| e.source.is_empty() || e.source == *url).cloned(),
            build,
        })
    })
    .flatten()
}

/// The plugins an operation applies to: `names`, or every one it makes
/// sense for.
pub fn targets(kind: Kind, names: &[String]) -> Result<Vec<usize>, String> {
    manager::with(|s| {
        let ids: Vec<usize> = if names.is_empty() {
            (0..s.plugins.len()).collect()
        } else {
            names
                .iter()
                .map(|n| s.index.get(n).copied().ok_or_else(|| format!("no plugin `{n}`")))
                .collect::<Result<_, _>>()?
        };
        Ok(ids
            .into_iter()
            .filter(|&id| {
                let p = &s.plugins[id];
                let git = matches!(p.spec.source, Source::Git(_));
                match kind {
                    // A loaded plugin whose files were deleted counts too.
                    Kind::Install => git && (p.status == Status::Missing || !p.dir.is_dir()),
                    Kind::Check | Kind::Apply => git && p.status != Status::Missing,
                    Kind::Restore => git && p.status != Status::Missing && s.lock.get(p.name()).is_some(),
                    Kind::Build => p.spec.build.is_some() && p.status != Status::Missing,
                }
            })
            .collect())
    })
    .unwrap_or(Ok(Vec::new()))
}

/// At startup: install what is missing and wait for it (with a progress
/// line), so the session starts complete.
pub fn install_blocking(ids: &[usize]) {
    let jobs: Vec<Job> = ids.iter().filter_map(|&id| job(id, Op::Install)).collect();
    if jobs.is_empty() {
        return;
    }
    let total = jobs.len();
    let threads = manager::with(|s| s.cfg.concurrency).unwrap_or(8);
    let rx = jobs::spawn(jobs, threads);
    let started = Instant::now();
    let mut done = 0;
    let mut failed = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    rtp::progress(&format!("[abspm] installing {total} plugins…"));
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Msg::Started(_)) => {},
            Ok(Msg::Done(id, res)) => {
                done += 1;
                let name = name(id);
                match res {
                    Ok(out) => {
                        if let Some(n) = &out.note {
                            notes.push(format!("{name}: {n}"));
                        }
                        record(id, Kind::Install, &out)
                    },
                    Err(e) => failed.push(format!("{name}: {e}")),
                }
                rtp::progress(&format!("[abspm] installed {done}/{total}: {name}"));
            },
            Err(RecvTimeoutError::Timeout) => {},
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if !notes.is_empty() {
        manager::notify_error(&format!("[abspm] {}", notes.join("\n")));
    }
    save_lock();
    if failed.is_empty() {
        rtp::progress(&format!("[abspm] installed {total} plugins in {:.1}s", started.elapsed().as_secs_f32()));
    } else {
        manager::notify_error(&format!(
            "[abspm] {} of {total} plugins failed to install:\n{}",
            failed.len(),
            failed.join("\n")
        ));
    }
}

/// Run an operation in the background; the window follows its progress.
pub fn start(kind: Kind, ids: Vec<usize>) -> Result<(), String> {
    if let Some(k) = running() {
        return Err(format!("already {}", k.verb()));
    }
    rescan();
    let jobs: Vec<Job> = match kind {
        Kind::Apply => {
            let updates: Vec<(usize, Target)> = BATCH.with(|b| {
                b.borrow()
                    .progress
                    .iter()
                    .filter(|(id, _)| ids.contains(id))
                    .filter_map(|(&id, p)| match p {
                        Progress::Update { target, .. } => Some((id, target.clone())),
                        _ => None,
                    })
                    .collect()
            });
            updates.into_iter().filter_map(|(id, t)| job(id, Op::Checkout(t))).collect()
        },
        Kind::Build => {
            let mut shell = Vec::new();
            for id in &ids {
                match manager::with(|s| s.plugins[*id].spec.build.clone()).flatten() {
                    Some(Build::Shell(_)) => shell.extend(job(*id, Op::Build)),
                    Some(Build::Vim(_)) => run_vim_build(*id),
                    None => {},
                }
            }
            shell
        },
        Kind::Install => ids.iter().filter_map(|&id| job(id, Op::Install)).collect(),
        Kind::Check => ids.iter().filter_map(|&id| job(id, Op::Check)).collect(),
        Kind::Restore => ids.iter().filter_map(|&id| job(id, Op::Restore)).collect(),
    };
    if jobs.is_empty() {
        manager::notify_info(&format!("[abspm] nothing to do ({})", kind.verb()));
        return Ok(());
    }
    let threads = manager::with(|s| s.cfg.concurrency).unwrap_or(8);
    let progress: HashMap<usize, Progress> = jobs.iter().map(|j| (j.id, Progress::Queued)).collect();
    let rx = jobs::spawn(jobs, threads);
    let timer = Timer::interval(40, pump).map_err(|e| e.to_string())?;
    BATCH.with(|b| {
        let mut b = b.borrow_mut();
        // A check replaces what an earlier one found; other batches keep it
        // for the plugins they don't touch.
        if kind == Kind::Check {
            b.progress.clear();
        }
        b.ids = progress.keys().copied().collect();
        b.finished.clear();
        b.progress.extend(progress);
        b.kind = Some(kind);
        b.rx = Some(rx);
        b.timer = Some(timer);
    });
    ui::refresh();
    Ok(())
}

/// Apply the updates the last check found: for `only` these plugins, or all.
pub fn apply_updates(only: Option<&[usize]>) -> Result<(), String> {
    let ids: Vec<usize> = BATCH.with(|b| {
        b.borrow()
            .progress
            .iter()
            .filter(|(id, p)| matches!(p, Progress::Update { .. }) && only.is_none_or(|o| o.contains(id)))
            .map(|(&id, _)| id)
            .collect()
    });
    if ids.is_empty() {
        return Err(match only {
            Some(_) => "no update found for this plugin; check it first (u)".into(),
            None => "no updates to apply; check first (U)".into(),
        });
    }
    start(Kind::Apply, ids)
}

/// The running batch, for a progress bar.
pub struct BatchInfo {
    pub kind: Kind,
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    /// Being worked on now.
    pub running: Vec<usize>,
    /// The latest results, newest first.
    pub recent: Vec<(usize, Progress)>,
}

pub fn batch() -> Option<BatchInfo> {
    BATCH.with(|b| {
        let b = b.borrow();
        b.rx.as_ref()?;
        let recent = b.finished.iter().rev().filter_map(|id| b.progress.get(id).map(|p| (*id, p.clone()))).collect();
        let mut info = BatchInfo { kind: b.kind?, done: 0, total: b.ids.len(), failed: 0, running: Vec::new(), recent };
        for id in &b.ids {
            match b.progress.get(id) {
                Some(Progress::Running) => info.running.push(*id),
                Some(Progress::Queued) | None => {},
                Some(Progress::Failed(_)) => {
                    info.done += 1;
                    info.failed += 1;
                },
                Some(_) => info.done += 1,
            }
        }
        Some(info)
    })
}

/// Delete a plugin's files. It stays declared: the next startup installs it
/// again unless it is removed from (or disabled in) the plugin table. A
/// loaded plugin's code stays in this session until a restart.
pub fn uninstall(id: usize) -> Result<String, String> {
    if running().is_some() {
        return Err("wait for the running operation to finish".into());
    }
    let (name, dir, git, status) = manager::with(|s| {
        let p = &s.plugins[id];
        (p.spec.name.clone(), p.dir.clone(), matches!(p.spec.source, Source::Git(_)), p.status)
    })
    .ok_or("not set up")?;
    if !git {
        return Err(format!("`{name}` is a local directory; abspm doesn't delete it"));
    }
    if status == Status::Missing {
        return Err(format!("`{name}` is not installed"));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("deleting {}: {e}", dir.display()))?;
    // A loaded one stays loaded (its code is in memory; `I` puts the files
    // back without running it again).
    if status != Status::Loaded {
        manager::with(|s| s.plugins[id].status = Status::Missing);
    }
    BATCH.with(|b| b.borrow_mut().progress.remove(&id));
    Ok(if status == Status::Loaded {
        format!("uninstalled {name}; its code stays loaded until you restart")
    } else {
        format!("uninstalled {name}")
    })
}

/// Read what the pool has finished (from the batch's timer).
fn pump() {
    let mut results = Vec::new();
    let mut finished = false;
    let kind = BATCH.with(|b| {
        let b = b.borrow_mut();
        let rx = b.rx.as_ref()?;
        loop {
            match rx.try_recv() {
                Ok(m) => results.push(m),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                },
            }
        }
        b.kind
    });
    let Some(kind) = kind else {
        return;
    };
    for msg in results {
        let (id, p) = match msg {
            Msg::Started(id) => (id, Progress::Running),
            Msg::Done(id, Err(e)) => (id, Progress::Failed(e)),
            Msg::Done(id, Ok(out)) => (id, finish(id, kind, out)),
        };
        BATCH.with(|b| {
            let mut b = b.borrow_mut();
            if !matches!(p, Progress::Running) {
                b.finished.push(id);
            }
            b.progress.insert(id, p);
        });
    }
    if finished {
        // Dropping the timer from inside its own callback is fine: it is
        // stopped and closed on the next loop iteration.
        BATCH.with(|b| {
            let mut b = b.borrow_mut();
            b.rx = None;
            b.timer = None;
        });
        save_lock();
        // Installed eager plugins: now that all are on disk, highest priority first.
        let mut ids = BATCH.with(|b| std::mem::take(&mut b.borrow_mut().load_after));
        ids.sort_by_key(|&id| std::cmp::Reverse(manager::with(|s| s.plugins[id].spec.priority).unwrap_or(0)));
        for id in ids {
            manager::load(id, Reason::Manual);
        }
        if BATCH.with(|b| b.borrow().sync.is_some()) {
            sync_step_done(kind);
        } else {
            summarize(kind);
        }
    }
    ui::refresh();
}

/// Notice plugin directories deleted while Neovim runs: those plugins are
/// missing now (a loaded one keeps its state: its code is in memory, and
/// [`targets`] still offers it for install).
pub fn rescan() {
    manager::with(|s| {
        for p in &mut s.plugins {
            if p.status == Status::Ready && matches!(p.spec.source, Source::Git(_)) && !p.dir.is_dir() {
                p.status = Status::Missing;
            }
        }
    });
}

/// Install what is missing, then bring every plugin to the newest revision
/// its version allows (no review: that is what asking for a sync means), and
/// write the lockfile. `restore` goes the other way: back to the lockfile.
pub fn sync() -> Result<(), String> {
    if let Some(k) = running() {
        return Err(format!("already {}", k.verb()));
    }
    rescan();
    let steps = vec![Kind::Apply, Kind::Check, Kind::Install];
    BATCH.with(|b| b.borrow_mut().sync = Some(Sync { next: steps, ..Default::default() }));
    next_sync_step();
    Ok(())
}

/// Start the next step of the sync that has anything to do; report at the end.
fn next_sync_step() {
    loop {
        let Some(kind) = BATCH.with(|b| b.borrow_mut().sync.as_mut().and_then(|s| s.next.pop())) else {
            finish_sync();
            return;
        };
        let ids: Vec<usize> = match kind {
            Kind::Apply => BATCH.with(|b| {
                b.borrow()
                    .progress
                    .iter()
                    .filter(|(_, p)| matches!(p, Progress::Update { .. }))
                    .map(|(&id, _)| id)
                    .collect()
            }),
            k => targets(k, &[]).unwrap_or_default(),
        };
        if ids.is_empty() {
            continue;
        }
        if let Err(e) = start(kind, ids) {
            BATCH.with(|b| b.borrow_mut().sync = None);
            manager::notify_error(&format!("[abspm] sync: {e}"));
        }
        return;
    }
}

fn sync_step_done(kind: Kind) {
    BATCH.with(|b| {
        let mut b = b.borrow_mut();
        let b = &mut *b;
        let Some(sync) = b.sync.as_mut() else {
            return;
        };
        for id in &b.ids {
            match b.progress.get(id) {
                Some(Progress::Done(_)) if kind == Kind::Install => sync.installed += 1,
                Some(Progress::Done(_)) if kind == Kind::Apply => sync.updated += 1,
                Some(Progress::Failed(e)) => {
                    sync.failed.push(format!("{} ({}): {}", name(*id), kind.verb(), e.lines().next().unwrap_or("")))
                },
                _ => {},
            }
        }
    });
    next_sync_step();
}

fn finish_sync() {
    let Some(sync) = BATCH.with(|b| b.borrow_mut().sync.take()) else {
        return;
    };
    let mut msg = match (sync.installed, sync.updated) {
        (0, 0) => "[abspm] sync: everything installed and up to date".to_string(),
        (i, u) => format!("[abspm] sync: installed {i}, updated {u}"),
    };
    if sync.updated > 0 {
        msg.push_str("; restart Neovim to use the new code of loaded plugins");
    }
    if sync.failed.is_empty() {
        manager::notify_info(&msg);
    } else {
        manager::notify_error(&format!("{msg}\nfailed:\n{}", sync.failed.join("\n")));
    }
    ui::refresh();
}

fn finish(id: usize, kind: Kind, out: Outcome) -> Progress {
    match kind {
        Kind::Check => match (&out.target, out.log.is_empty()) {
            (Some(t), false) => Progress::Update { target: t.clone(), log: out.log },
            (Some(t), true) if out.from.as_deref() != Some(t.commit.as_str()) => {
                // Moved, but not forward (a tag moved back, a branch switch).
                Progress::Update { target: t.clone(), log: Vec::new() }
            },
            _ => Progress::Done("up to date".into()),
        },
        _ => {
            record(id, kind, &out);
            let what = out.target.as_ref().map(label).unwrap_or_default();
            Progress::Done(match kind {
                Kind::Install => match &out.note {
                    Some(n) => format!("installed {what}; {n}"),
                    None => format!("installed {what}"),
                },
                Kind::Apply => format!("updated to {what}"),
                Kind::Restore if out.changed => format!("restored {what}"),
                Kind::Restore => "already at the locked commit".into(),
                Kind::Build => "built".into(),
                Kind::Check => unreachable!(),
            })
        },
    }
}

fn label(t: &Target) -> String {
    let short = crate::spec::short(&t.commit, 8);
    match (&t.tag, &t.branch) {
        (Some(tag), _) => format!("{tag} ({short})"),
        (None, Some(b)) => format!("{b} @ {short}"),
        _ => short.to_string(),
    }
}

/// Record a finished job: the lockfile entry, and a newly installed
/// plugin's state (ready, its triggers armed, loaded if it is eager).
fn record(id: usize, kind: Kind, out: &Outcome) {
    let newly_installed = manager::with(|s| {
        let p = &mut s.plugins[id];
        if let Some(t) = &out.target {
            let source = match &p.spec.source {
                Source::Git(url) => url.clone(),
                Source::Dir(d) => d.clone(),
            };
            let entry = Entry {
                source,
                follows: p.spec.version.follows(),
                branch: t.branch.clone(),
                tag: t.tag.clone(),
                commit: t.commit.clone(),
            };
            let name = p.spec.name.clone();
            s.lock.set(&name, entry);
        }
        let p = &mut s.plugins[id];
        if out.changed && matches!(p.spec.build, Some(Build::Vim(_))) {
            // Run when it next loads (now, if it already is: below).
            p.build_pending = true;
            let _ = fs::write(p.dir.join(manager::BUILD_MARKER), "");
        }
        if kind == Kind::Install && p.status == Status::Missing {
            p.status = Status::Ready;
            p.modules = scan::modules(&p.dir);
            return Some((p.lazy, s.started));
        }
        None
    })
    .flatten();
    let loaded_with_build =
        manager::with(|s| s.plugins[id].status == Status::Loaded && s.plugins[id].build_pending).unwrap_or(false);
    if loaded_with_build {
        run_vim_build(id);
    }
    let Some((lazy, started)) = newly_installed else {
        return;
    };
    if !started {
        // Startup arms triggers and loads eager plugins itself.
        return;
    }
    crate::startup::arm(&[id]);
    if !lazy {
        // After the whole batch: its dependencies may still be installing.
        BATCH.with(|b| b.borrow_mut().load_after.push(id));
    }
}

fn run_vim_build(id: usize) {
    let loaded = manager::with(|s| {
        s.plugins[id].build_pending = true;
        s.plugins[id].status == Status::Loaded
    })
    .unwrap_or(false);
    if loaded {
        if let Some(Some(Build::Vim(cmd))) = manager::with(|s| s.plugins[id].spec.build.clone())
            && let Err(e) = wl_nvim::vimscript::command(cmd.trim_start_matches(':'))
        {
            manager::notify_error(&format!("[abspm] build {}: {e}", name(id)));
        }
        manager::with(|s| {
            s.plugins[id].build_pending = false;
            let _ = fs::remove_file(s.plugins[id].dir.join(manager::BUILD_MARKER));
        });
    } else {
        // Loading it runs the pending build.
        manager::load(id, Reason::Manual);
    }
}

fn summarize(kind: Kind) {
    let (ok, failed, updates) = BATCH.with(|b| {
        let b = b.borrow();
        let mine = || b.ids.iter().filter_map(|id| b.progress.get(id).map(|p| (*id, p)));
        let failed: Vec<String> = mine()
            .filter_map(|(id, p)| match p {
                Progress::Failed(e) => Some(format!("{}: {}", name(id), e.lines().next().unwrap_or(""))),
                _ => None,
            })
            .collect();
        let ok = mine().filter(|(_, p)| matches!(p, Progress::Done(_))).count();
        let updates = mine().filter(|(_, p)| matches!(p, Progress::Update { .. })).count();
        (ok, failed, updates)
    });
    let msg = match kind {
        Kind::Check if updates > 0 => {
            format!("[abspm] {updates} plugins have updates: review them in :Abspm, apply with `a`")
        },
        Kind::Check => "[abspm] everything is up to date".to_string(),
        Kind::Apply => format!("[abspm] updated {ok} plugins; restart Neovim to use the new code of loaded ones"),
        _ => format!("[abspm] {} done: {ok}", kind.verb()),
    };
    if failed.is_empty() {
        manager::notify_info(&msg);
    } else {
        manager::notify_error(&format!("{msg}\nfailed:\n{}", failed.join("\n")));
    }
}

pub fn save_lock() {
    let res = manager::with(|s| {
        // Pins of plugins declared but left out here (disabled, `cond` false
        // on this machine) stay; with a spec file unreadable, nothing goes.
        if s.specs_complete {
            let known: std::collections::HashSet<&str> = s
                .declared
                .iter()
                .map(String::as_str)
                .chain(s.plugins.iter().map(|p| p.spec.name.as_str()))
                .collect();
            s.lock.retain(|n| known.contains(n));
        }
        for p in &s.plugins {
            if let Source::Git(url) = &p.spec.source {
                s.lock.complete(&p.spec.name, url, &p.spec.version.follows());
            }
        }
        s.lock.save().map_err(|e| format!("[abspm] writing {}: {e}", s.lock.path().display()))
    });
    if let Some(Err(e)) = res {
        manager::notify_error(&e);
    }
}

fn name(id: usize) -> String {
    manager::with(|s| s.plugins[id].spec.name.clone()).unwrap_or_default()
}

/// Directories under the install root that no declared plugin owns (not
/// the `.name.partial` clones of an install in progress).
pub fn strays() -> Vec<std::path::PathBuf> {
    let Some((root, owned)) = manager::with(|s| {
        let owned: std::collections::HashSet<_> = s.plugins.iter().map(|p| p.dir.clone()).collect();
        (s.cfg.root.clone(), owned)
    }) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !owned.contains(p))
        .filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(".partial")))
        .collect();
    out.sort();
    out
}

/// Delete the stray directories (after the user confirmed).
pub fn clean(dirs: &[std::path::PathBuf]) -> Vec<String> {
    if let Some(k) = running() {
        return vec![format!("not while {}", k.verb())];
    }
    let errors: Vec<String> = dirs
        .iter()
        .filter_map(|d| fs::remove_dir_all(d).err().map(|e| format!("{}: {e}", d.display())))
        .collect();
    save_lock();
    errors
}
