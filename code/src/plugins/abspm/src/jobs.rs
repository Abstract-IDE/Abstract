//! Work on plugin directories (git, shell builds), done by a small pool of
//! threads. Neovim's thread only hands jobs out and reads results back
//! from a channel: by polling with a timer (`:Abspm`), or by waiting with a
//! progress message (installing what is missing at startup).

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::git::{self, Commit, Target};
use crate::lock::Entry;
use crate::spec::Version;

#[derive(Clone, Debug)]
pub enum Op {
    /// Clone, then check out the locked commit (or the resolved version).
    Install,
    /// Fetch and find where the version points now; nothing changes on disk.
    Check,
    /// Check out this commit (an update the user accepted).
    Checkout(Target),
    /// Back to the locked commit (fetching it if needed).
    Restore,
    /// Run the shell build.
    Build,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: usize,
    pub op: Op,
    pub dir: PathBuf,
    pub url: String,
    pub version: Version,
    pub locked: Option<Entry>,
    /// A shell build, run after the code changed.
    pub build: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// The commit before.
    pub from: Option<String>,
    /// Where it is (or, for a check, would be) now.
    pub target: Option<Target>,
    /// For a check: the commits between `from` and `target`.
    pub log: Vec<Commit>,
    /// Whether the checked-out code changed.
    pub changed: bool,
    /// Something the user should know (the locked commit was gone, …).
    pub note: Option<String>,
}

pub enum Msg {
    Started(usize),
    Done(usize, Result<Outcome, String>),
}

/// Run `jobs` on up to `threads` threads; results arrive on the receiver
/// (it disconnects once every job is done).
pub fn spawn(jobs: Vec<Job>, threads: usize) -> Receiver<Msg> {
    let (tx, rx) = mpsc::channel();
    let n = threads.clamp(1, jobs.len().max(1));
    let queue = Arc::new(Mutex::new(VecDeque::from(jobs)));
    let mut started = 0;
    for _ in 0..n {
        let queue = Arc::clone(&queue);
        let tx = tx.clone();
        thread::Builder::new()
            .name("abspm-job".into())
            .spawn(move || {
                loop {
                    let Some(job) = queue.lock().ok().and_then(|mut q| q.pop_front()) else {
                        break;
                    };
                    let _ = tx.send(Msg::Started(job.id));
                    let res = run(&job);
                    if tx.send(Msg::Done(job.id, res)).is_err() {
                        break;
                    }
                }
            })
            .is_ok()
            .then(|| started += 1);
    }
    // Not one worker: every job fails, rather than vanishing.
    if started == 0 {
        let jobs: Vec<Job> = queue.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        for job in jobs {
            let _ = tx.send(Msg::Done(job.id, Err("could not start a worker thread".into())));
        }
    }
    rx
}

fn run(job: &Job) -> Result<Outcome, String> {
    match &job.op {
        Op::Install => install(job),
        Op::Check => check(job),
        Op::Checkout(target) => switch(job, target.clone()),
        Op::Restore => {
            let entry = job.locked.as_ref().ok_or("not in the lockfile")?;
            if !git::has_commit(&job.dir, &entry.commit) {
                git::fetch(&job.dir)?;
            }
            let target = Target { commit: entry.commit.clone(), branch: entry.branch.clone(), tag: entry.tag.clone() };
            switch(job, target)
        },
        Op::Build => {
            shell_build(job)?;
            Ok(Outcome { changed: true, ..Default::default() })
        },
    }
}

fn install(job: &Job) -> Result<Outcome, String> {
    if !git::available() {
        return Err("no `git` executable".into());
    }
    // Clone next to the final place and move it in when complete: an
    // interrupted install never leaves a half-cloned plugin behind.
    let partial = partial_dir(&job.dir);
    let _ = fs::remove_dir_all(&partial);
    if let Some(parent) = job.dir.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    git::clone(&job.url, &partial)?;
    let mut note = None;
    let target = match &job.locked {
        // The lockfile wins: the same code as everywhere else.
        Some(e) if git::has_commit(&partial, &e.commit) => {
            Target { commit: e.commit.clone(), branch: e.branch.clone(), tag: e.tag.clone() }
        },
        Some(e) => {
            let t = git::resolve(&partial, job.version.clone())?;
            note = Some(format!(
                "the locked commit {} is gone from the remote; installed {} instead",
                crate::spec::short(&e.commit, 12),
                crate::spec::short(&t.commit, 12)
            ));
            t
        },
        None => git::resolve(&partial, job.version.clone())?,
    };
    git::checkout(&partial, &target.commit)?;
    fs::rename(&partial, &job.dir).map_err(|e| format!("moving the clone in place: {e}"))?;
    if job.build.is_some()
        && let Err(e) = shell_build(job)
    {
        // The code is in place: it stays, and the failed build is told.
        note = Some(build_failed(note, &e));
    }
    Ok(Outcome { from: None, target: Some(target), log: Vec::new(), changed: true, note })
}

fn partial_dir(dir: &Path) -> PathBuf {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dir.with_file_name(format!(".{name}.partial"))
}

fn check(job: &Job) -> Result<Outcome, String> {
    let from = git::rev(&job.dir, "HEAD")?;
    git::fetch(&job.dir)?;
    let target = git::resolve(&job.dir, job.version.clone())?;
    let log = if target.commit == from { Vec::new() } else { git::log(&job.dir, &from, &target.commit, 100)? };
    Ok(Outcome { from: Some(from), target: Some(target), log, changed: false, note: None })
}

fn switch(job: &Job, target: Target) -> Result<Outcome, String> {
    let mut note = None;
    let from = git::rev(&job.dir, "HEAD").ok();
    let changed = from.as_deref() != Some(target.commit.as_str());
    if changed {
        git::checkout(&job.dir, &target.commit)?;
        if job.build.is_some()
            && let Err(e) = shell_build(job)
        {
            // The code is in place: it stays, and the failed build is told.
            note = Some(build_failed(note, &e));
        }
    }
    Ok(Outcome { from, target: Some(target), log: Vec::new(), changed, note })
}

fn build_failed(note: Option<String>, e: &str) -> String {
    match note {
        Some(n) => format!("{n}; {e}"),
        None => e.to_string(),
    }
}

fn shell_build(job: &Job) -> Result<(), String> {
    let Some(cmd) = job.build.as_deref() else {
        return Ok(());
    };
    let out = Command::new("sh")
        .args(["-c", cmd])
        .current_dir(&job.dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("build `{cmd}`: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&out.stderr).into_owned();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&out.stdout).into_owned();
    }
    let tail: Vec<&str> = text.lines().rev().take(6).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(format!("build `{cmd}` failed ({}):\n{}", out.status, tail.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_build_reports_its_output() {
        let t = tempfile::tempdir().unwrap();
        let job = Job {
            id: 0,
            op: Op::Build,
            dir: t.path().to_path_buf(),
            url: String::new(),
            version: Version::Default,
            locked: None,
            build: Some("echo nope >&2; exit 3".into()),
        };
        let rx = spawn(vec![job], 2);
        let mut done = None;
        for msg in rx {
            if let Msg::Done(id, res) = msg {
                done = Some((id, res));
            }
        }
        let (id, res) = done.unwrap();
        assert_eq!(id, 0);
        let err = res.unwrap_err();
        assert!(err.contains("nope") && err.contains("exit"), "{err}");
    }

    #[test]
    fn partial_dirs_are_hidden_siblings() {
        assert_eq!(partial_dir(Path::new("/p/blink.cmp")), Path::new("/p/.blink.cmp.partial"));
    }
}
