//! What has tags of its own. No Neovim here.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The repository; outside of one, the directory.
    Git,
    /// Each branch of it.
    GitBranch,
    /// The current directory.
    Cwd,
    /// One set of tags everywhere.
    Global,
}

impl Scope {
    pub const ALL: [Scope; 4] = [Scope::Git, Scope::GitBranch, Scope::Cwd, Scope::Global];

    pub fn name(self) -> &'static str {
        match self {
            Scope::Git => "git",
            Scope::GitBranch => "git_branch",
            Scope::Cwd => "cwd",
            Scope::Global => "global",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Scope::Git => "the repository",
            Scope::GitBranch => "the repository, each branch apart",
            Scope::Cwd => "the current directory",
            Scope::Global => "everywhere",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// Whose tags those of `cwd` are.
    pub fn at(self, cwd: &Path) -> Place {
        let place = |root: PathBuf, branch| Place { root: root.to_string_lossy().into_owned(), branch };
        match self {
            Scope::Global => Place { root: String::new(), branch: String::new() },
            Scope::Cwd => place(cwd.into(), String::new()),
            Scope::Git | Scope::GitBranch => match cwd.ancestors().find(|d| d.join(".git").exists()) {
                None => place(cwd.into(), String::new()),
                Some(root) if self == Scope::Git => place(root.into(), String::new()),
                Some(root) => place(root.into(), branch(root).unwrap_or_default()),
            },
        }
    }
}

/// Whose tags: a directory (none: everyone's), and its branch when they are
/// kept apart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Place {
    pub root: String,
    pub branch: String,
}

/// The branch checked out in `root`, or the start of the commit.
fn branch(root: &Path) -> Option<String> {
    let mut git = root.join(".git");
    // A worktree or a submodule: a file that says where it is.
    if git.is_file() {
        let text = std::fs::read_to_string(&git).ok()?;
        git = root.join(text.strip_prefix("gitdir:")?.trim());
    }
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.into(),
        None => head.chars().take(8).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whose_tags() {
        let tmp = std::env::temp_dir().join(format!("abstract-grapple-{}", std::process::id()));
        let (repo, tree) = (tmp.join("repo"), tmp.join("tree"));
        std::fs::create_dir_all(repo.join(".git/worktrees/t")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        std::fs::write(repo.join(".git/worktrees/t/HEAD"), "0123456789abcdef\n").unwrap();
        std::fs::write(tree.join(".git"), "gitdir: ../repo/.git/worktrees/t\n").unwrap();

        let of = |scope: Scope, dir: &Path| {
            let p = scope.at(dir);
            (PathBuf::from(p.root), p.branch)
        };
        let src = repo.join("src");
        assert_eq!(of(Scope::Git, &src), (repo.clone(), "".into()));
        assert_eq!(of(Scope::GitBranch, &src), (repo.clone(), "feat/x".into()));
        assert_eq!(of(Scope::GitBranch, &tree), (tree.clone(), "01234567".into()));
        assert_eq!(of(Scope::Cwd, &src), (src.clone(), "".into()));
        assert_eq!(of(Scope::Global, &src), (PathBuf::new(), "".into()));
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn names() {
        assert!(Scope::ALL.into_iter().all(|s| Scope::parse(s.name()) == Some(s)));
    }
}
