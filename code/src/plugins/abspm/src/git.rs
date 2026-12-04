//! Git, through the `git` executable (like `vim.pack` and lazy.nvim): it
//! does partial clones (`--filter=blob:none`), honours the user's SSH and
//! credential setup, and needs nothing linked in.
//!
//! Every function here blocks: they run on worker threads, never on
//! Neovim's. The one exception is [`head`], which reads `.git` files
//! directly and is cheap enough for the main thread.
//!
//! Repositories are kept on a detached HEAD at the resolved commit; branches
//! are followed through `origin/<branch>`, never checked out locally.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::semver::Range;
use crate::spec::Version;

pub type Result<T> = std::result::Result<T, String>;

fn git(dir: Option<&Path>) -> Command {
    let mut cmd = Command::new("git");
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    // Never stop to ask for a password: there is no terminal to ask in.
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("LC_ALL", "C")
        .args(["-c", "advice.detachedHead=false", "-c", "core.hooksPath=/dev/null"])
        .stdin(Stdio::null());
    cmd
}

/// Run git; its stdout (trimmed) or its stderr as the error.
fn run(dir: Option<&Path>, args: &[&str]) -> Result<String> {
    let out = git(dir).args(args).output().map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        Err(if err.is_empty() { format!("git {} failed ({})", args.join(" "), out.status) } else { err.to_string() })
    }
}

/// Whether a `git` executable runs.
pub fn available() -> bool {
    git(None)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Clone without checking anything out (that is [`checkout`]'s job). Blobs
/// come on demand: only the checked-out revision's files are downloaded.
pub fn clone(url: &str, dir: &Path) -> Result<()> {
    let dest = dir.to_string_lossy();
    let local = url.starts_with("file://") || url.starts_with('/');
    let mut args = vec!["clone", "--quiet", "--no-checkout", "--origin", "origin"];
    if !local {
        args.push("--filter=blob:none");
    }
    args.extend([url, &dest]);
    run(None, &args).map(drop)
}

/// Fetch every branch and tag from `origin` (tags may move: `--force`).
pub fn fetch(dir: &Path) -> Result<()> {
    run(Some(dir), &["fetch", "--quiet", "--tags", "--force", "--prune", "--recurse-submodules=no", "origin"]).map(drop)
}

/// The commit `rev` names, in full.
pub fn rev(dir: &Path, rev: &str) -> Result<String> {
    run(Some(dir), &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")])
        .map_err(|e| if e.is_empty() || e.contains("failed") { format!("no revision `{rev}`") } else { e })
}

/// Whether the repository has this commit (it may need a fetch first).
pub fn has_commit(dir: &Path, sha: &str) -> bool {
    run(Some(dir), &["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_ok()
}

/// The remote's default branch (`origin/HEAD`).
pub fn default_branch(dir: &Path) -> Result<String> {
    let head = || run(Some(dir), &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]);
    let head = match head() {
        Ok(h) => h,
        Err(_) => {
            // Not recorded (an old clone): ask the remote once.
            run(Some(dir), &["remote", "set-head", "origin", "--auto"])?;
            head()?
        },
    };
    Ok(head.strip_prefix("origin/").unwrap_or(&head).to_string())
}

pub fn tags(dir: &Path) -> Result<Vec<String>> {
    Ok(run(Some(dir), &["tag", "--list"])?.lines().map(str::to_string).collect())
}

fn branches(dir: &Path) -> Vec<String> {
    run(Some(dir), &["branch", "--remotes", "--format=%(refname:short)"])
        .map(|s| {
            s.lines()
                .filter_map(|b| b.strip_prefix("origin/"))
                .filter(|b| *b != "HEAD")
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Where a version points now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub commit: String,
    /// The branch followed (for the lockfile).
    pub branch: Option<String>,
    /// The tag picked (for the lockfile).
    pub tag: Option<String>,
}

/// Resolve `version` against what was last fetched.
pub fn resolve(dir: &Path, version: Version) -> Result<Target> {
    let on_branch = |b: String| -> Result<Target> {
        let commit = rev(dir, &format!("origin/{b}"))
            .map_err(|_| format!("no branch `{b}`; branches: {}", branches(dir).join(", ")))?;
        Ok(Target { commit, branch: Some(b), tag: None })
    };
    match version {
        Version::Default => on_branch(default_branch(dir)?),
        Version::Branch(b) => on_branch(b),
        Version::Tag(t) => Ok(Target { commit: rev(dir, &format!("refs/tags/{t}"))?, branch: None, tag: Some(t) }),
        Version::Commit(c) => Ok(Target { commit: rev(dir, &c)?, branch: None, tag: None }),
        Version::Range(r) => {
            let range = Range::parse(&r).ok_or_else(|| format!("`{r}` is not a version range"))?;
            let tags = tags(dir)?;
            let tag = range.best(tags.iter().map(String::as_str)).ok_or_else(|| {
                let mut releases: Vec<_> =
                    tags.iter().filter(|t| crate::semver::SemVer::parse_tag(t).is_some()).collect();
                releases.sort_by_key(|t| crate::semver::SemVer::parse_tag(t));
                let last: Vec<_> = releases.iter().rev().take(8).map(|s| s.as_str()).collect();
                format!(
                    "no release fits `{r}`; latest: {}",
                    if last.is_empty() { "none".into() } else { last.join(", ") }
                )
            })?;
            Ok(Target { commit: rev(dir, &format!("refs/tags/{tag}"))?, branch: None, tag: Some(tag.to_string()) })
        },
    }
}

/// Check out `commit` (detached), and its submodules. Local changes that
/// would be overwritten make it fail rather than be lost.
pub fn checkout(dir: &Path, commit: &str) -> Result<()> {
    run(Some(dir), &["checkout", "--quiet", "--detach", commit])?;
    if dir.join(".gitmodules").is_file() {
        run(Some(dir), &["submodule", "update", "--init", "--recursive", "--quiet"])?;
    }
    Ok(())
}

/// One commit, for the update review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub short: String,
    pub subject: String,
    pub when: String,
}

impl Commit {
    /// A conventional-commit breaking change (`feat!:`, `BREAKING CHANGE`).
    pub fn breaking(&self) -> bool {
        // `type!:` / `type(scope)!:`; a `!` at the end of a plain sentence
        // ("Fix crash!") is not one.
        let bang = self.subject.split_once(':').is_some_and(|(head, _)| head.ends_with('!') && !head.contains(' '));
        bang || self.subject.contains("BREAKING CHANGE")
    }
}

/// The commits `from..to`, newest first (at most `max`).
pub fn log(dir: &Path, from: &str, to: &str, max: usize) -> Result<Vec<Commit>> {
    let range = format!("{from}..{to}");
    let max = format!("--max-count={max}");
    let out = run(Some(dir), &["log", "--no-show-signature", "--pretty=format:%h\x1f%s\x1f%cr", &max, &range])?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\x1f');
            Some(Commit { short: p.next()?.into(), subject: p.next()?.into(), when: p.next().unwrap_or("").into() })
        })
        .collect())
}

/// The checked-out commit, read from `.git` without running git.
pub fn head(dir: &Path) -> Option<String> {
    let git_dir = dir.join(".git");
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(reference) = head.strip_prefix("ref: ") else {
        return Some(head.to_string());
    };
    if let Ok(sha) = fs::read_to_string(git_dir.join(reference)) {
        return Some(sha.trim().to_string());
    }
    // Packed: `<sha> <ref>` lines.
    let packed = fs::read_to_string(git_dir.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| match l.split_once(' ') {
        Some((sha, name)) if name == reference => Some(sha.to_string()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) -> String {
        run(Some(dir), args).unwrap()
    }

    /// A remote with two releases and a newer commit on `main`.
    fn remote() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        sh(d, &["init", "--quiet", "--initial-branch=main"]);
        sh(d, &["config", "user.email", "t@t"]);
        sh(d, &["config", "user.name", "t"]);
        sh(d, &["config", "commit.gpgsign", "false"]);
        sh(d, &["config", "tag.gpgsign", "false"]);
        for (i, tag) in ["v1.0.0", "v1.1.0", ""].iter().enumerate() {
            fs::write(d.join("f.lua"), format!("return {i}")).unwrap();
            sh(d, &["add", "."]);
            sh(d, &["commit", "--quiet", "-m", &format!("feat: change {i}")]);
            if !tag.is_empty() {
                sh(d, &["tag", tag]);
            }
        }
        t
    }

    #[test]
    fn clone_resolve_checkout() {
        if !available() {
            return;
        }
        let remote = remote();
        let url = format!("file://{}", remote.path().display());
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plugin");
        clone(&url, &dir).unwrap();

        let main = resolve(&dir, Version::Default).unwrap();
        assert_eq!(main.branch.as_deref(), Some("main"));
        let release = resolve(&dir, Version::Range("1.*".into())).unwrap();
        assert_eq!(release.tag.as_deref(), Some("v1.1.0"));
        assert!(resolve(&dir, Version::Range("^2".into())).unwrap_err().contains("v1.1.0"));
        assert!(resolve(&dir, Version::Branch("nope".into())).unwrap_err().contains("main"));

        checkout(&dir, &release.commit).unwrap();
        assert_eq!(head(&dir).as_deref(), Some(release.commit.as_str()));
        assert_eq!(fs::read_to_string(dir.join("f.lua")).unwrap(), "return 1");

        let log = log(&dir, &release.commit, &main.commit, 10).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].subject, "feat: change 2");
        assert!(has_commit(&dir, &main.commit));
    }
}
