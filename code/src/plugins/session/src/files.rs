//! The session files: one per directory, named after it. No Neovim here.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A saved session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub file: PathBuf,
    /// The directory it is of.
    pub dir: PathBuf,
}

/// The name of `dir`'s file: `/a/b` is `__a__b`.
pub fn file_name(dir: &str) -> String {
    dir.replace(':', "++").replace(['/', '\\'], "__")
}

/// The directory a file is of: the one its session changes to. Its name is
/// only a guess, since a directory may have `__` in its own.
fn dir_of(name: &str, session: &str, home: &str) -> PathBuf {
    let cd = session.lines().find_map(|l| l.strip_prefix("cd "));
    match cd {
        Some(dir) => {
            let mut path = String::new();
            let mut chars = dir.chars();
            while let Some(c) = chars.next() {
                path.extend(if c == '\\' { chars.next() } else { Some(c) });
            }
            match path.strip_prefix('~') {
                Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}").into(),
                _ => path.into(),
            }
        },
        None => name.replace("__", "/").replace("++", ":").into(),
    }
}

/// The sessions in `sessions`, the last saved first. Those whose directory
/// isn't there (a disk not mounted, a branch without it) are left out.
pub fn list(sessions: &Path, home: &str) -> io::Result<Vec<Saved>> {
    let entries = match std::fs::read_dir(sessions) {
        Ok(entries) => entries,
        // Nothing saved yet.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut found: Vec<(SystemTime, Saved)> = Vec::new();
    for entry in entries.flatten() {
        let file = entry.path();
        let Ok(text) = std::fs::read(&file) else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        let dir = dir_of(&name, &String::from_utf8_lossy(&text), home);
        if dir.is_dir() {
            let saved = entry.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((saved, Saved { file, dir }));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.dir.cmp(&b.1.dir)));
    Ok(found.into_iter().map(|(_, s)| s).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_of_the_directory_it_changes_to() {
        assert_eq!(file_name("/home/a/b"), "__home__a__b");
        assert_eq!(file_name("C:/x"), "C++__x");
        assert_eq!(dir_of("__a____pycache____b", "silent only\ncd ~/a/__py\\ c__\n", "/h"), Path::new("/h/a/__py c__"));
        assert_eq!(dir_of("__a", "cd ~\n", "/h"), Path::new("/h"));
        assert_eq!(dir_of("__a__b", "edit x\n", "/h"), Path::new("/a/b"));
    }

    #[test]
    fn listed_by_when_they_were_saved() {
        let tmp = std::env::temp_dir().join(format!("abstract-session-{}", std::process::id()));
        let sessions = tmp.join("sessions");
        assert_eq!(list(&sessions, "").unwrap(), []);
        std::fs::create_dir_all(&sessions).unwrap();
        let mut now = SystemTime::now();
        for name in ["old", "new", "gone"] {
            let dir = tmp.join(name);
            if name != "gone" {
                std::fs::create_dir_all(&dir).unwrap();
            }
            let file = sessions.join(name);
            std::fs::write(&file, format!("cd {}\n", dir.display())).unwrap();
            now += std::time::Duration::from_secs(5);
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(now).unwrap();
        }
        let dirs: Vec<PathBuf> = list(&sessions, "").unwrap().into_iter().map(|s| s.dir).collect();
        assert_eq!(dirs, [tmp.join("new"), tmp.join("old")]);
        assert!(sessions.join("gone").exists());
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
