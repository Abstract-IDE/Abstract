//! Running `git`.

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `git -C dir args…`'s output; what it says is wrong when it fails.
///
/// Paths among `args` are taken as they are, not as patterns, and git writes
/// nothing on the side (`git status` would freshen the index).
pub fn run<S: AsRef<OsStr>>(dir: &Path, args: impl IntoIterator<Item = S>) -> Result<Vec<u8>, String> {
    run_with(dir, args, None)
}

/// [`run`], `input` being what it reads.
pub fn run_with<S: AsRef<OsStr>>(
    dir: &Path,
    args: impl IntoIterator<Item = S>,
    input: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let mut child = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git: {e}"))?;
    let stdin = child.stdin.take();
    let out = std::thread::scope(|s| {
        // Beside reading what it answers: either could be waiting for the
        // other. One that needs no more of it closes its end.
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            s.spawn(move || stdin.write_all(input));
        }
        child.wait_with_output()
    })
    .map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.trim().trim_start_matches("fatal: ").trim_start_matches("error: ");
    Err(if said.is_empty() { "git failed".into() } else { said.into() })
}

/// The top directory of the work tree `dir` is in.
pub fn root(dir: &Path) -> Option<PathBuf> {
    let top = run(dir, ["rev-parse", "--show-toplevel"]).ok()?;
    let top = String::from_utf8_lossy(&top).trim_end_matches('\n').to_string();
    (!top.is_empty()).then(|| top.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_answers_or_says_what_is_wrong() {
        let tmp = std::env::temp_dir();
        // More than a pipe holds, both ways.
        let big = vec![b'x'; 1 << 20];
        let id = run_with(&tmp, ["hash-object", "--stdin"], Some(&big)).unwrap();
        assert_eq!(id.len(), 41);
        assert_eq!(run_with(&tmp, ["stripspace"], Some(&big)).unwrap().len(), big.len() + 1);
        assert!(run(&tmp, ["no-such-command"]).unwrap_err().contains("no-such-command"));
    }
}
