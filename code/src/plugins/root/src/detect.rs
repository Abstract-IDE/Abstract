//! Finding a file's project root. Pure Rust: no Neovim, so it is tested on
//! real directory trees.
//!
//! Climbing from the file's directory, every directory is sorted by the
//! markers it holds, nearest first for each kind:
//!
//! | kind      | markers                                                        |
//! | --------- | -------------------------------------------------------------- |
//! | explicit  | `.__nvim__.lua`, `.root`, `.project-root` (+ yours)            |
//! | vcs       | `.git` (a directory, or a file: submodule, worktree), `.hg`, `.jj`, `.svn`, … |
//! | workspace | monorepo roots: `pnpm-workspace.yaml`, `turbo.json`, `nx.json`, `go.work`, Bazel, Gradle settings, …, and by content: `Cargo.toml` with `[workspace]`, `package.json` with `"workspaces"`, … |
//! | package   | one project: `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml`, … |
//!
//! The climb stops at the nearest repository (markers above it belong to
//! something else) and never reaches `$HOME` or `/`: neither is a project.
//! Which of the four becomes the root is the [`Scope`]'s call.
//!
//! What a directory holds is cached and checked against its mtime (and the
//! mtimes of the manifests whose content decided it), so finding a root
//! again costs a few `stat`s.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What a root was found by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A marker put there to say "the root is here".
    Explicit,
    /// A monorepo / workspace root.
    Workspace,
    /// A repository's top.
    Vcs,
    /// A single project (one crate, one package).
    Package,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Explicit => "explicit",
            Kind::Workspace => "workspace",
            Kind::Vcs => "vcs",
            Kind::Package => "package",
        }
    }
}

/// Which root wins. An explicit marker always does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The repository; else the workspace; else the package. The repository
    /// is the project: a workspace inside it (a Cargo workspace in `code/`,
    /// next to the repo's flake and docs) is part of it, not the root.
    Repo,
    /// The monorepo / workspace the file belongs to; else the repository;
    /// else the package. For repositories too big to be one project.
    Workspace,
    /// The nearest package; else the workspace; else the repository.
    Package,
}

impl Scope {
    pub fn parse(s: &str) -> Option<Scope> {
        match s {
            "workspace" => Some(Scope::Workspace),
            "repo" => Some(Scope::Repo),
            "package" => Some(Scope::Package),
            _ => None,
        }
    }

    fn order(self) -> [Kind; 4] {
        match self {
            Scope::Workspace => [Kind::Explicit, Kind::Workspace, Kind::Vcs, Kind::Package],
            Scope::Repo => [Kind::Explicit, Kind::Vcs, Kind::Workspace, Kind::Package],
            Scope::Package => [Kind::Explicit, Kind::Package, Kind::Workspace, Kind::Vcs],
        }
    }
}

/// A directory, and the marker that made it a candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    pub marker: String,
}

/// Every candidate root for a file: the nearest of each kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detection {
    pub explicit: Option<Found>,
    pub workspace: Option<Found>,
    pub vcs: Option<Found>,
    pub package: Option<Found>,
}

impl Detection {
    pub fn get(&self, kind: Kind) -> Option<&Found> {
        match kind {
            Kind::Explicit => self.explicit.as_ref(),
            Kind::Workspace => self.workspace.as_ref(),
            Kind::Vcs => self.vcs.as_ref(),
            Kind::Package => self.package.as_ref(),
        }
    }

    /// The root `scope` picks, and what found it.
    pub fn pick(&self, scope: Scope) -> Option<(Kind, &Found)> {
        scope.order().into_iter().find_map(|k| self.get(k).map(|f| (k, f)))
    }
}

// -----------------------------------------------------------------------------
// Markers
// -----------------------------------------------------------------------------

const EXPLICIT: &[&str] = &[".__nvim__.lua", ".root", ".project-root"];

const VCS: &[&str] = &[".git", ".hg", ".jj", ".svn", ".bzr", "_darcs", ".pijul", ".fslckout"];

/// Files (or directories) that only a workspace root has.
const WORKSPACE: &[&str] = &[
    "pnpm-workspace.yaml",
    "lerna.json",
    "nx.json",
    "turbo.json",
    "rush.json",
    ".moon",
    "go.work",
    "settings.gradle",
    "settings.gradle.kts",
    "WORKSPACE",
    "WORKSPACE.bazel",
    "MODULE.bazel",
    "pants.toml",
    ".buckconfig",
    "melos.yaml",
];

/// Workspace-root file extensions.
const WORKSPACE_EXT: &[&str] = &["sln", "slnx"];

/// Manifests that make a workspace root by what they say; they are package
/// markers otherwise.
const WORKSPACE_BY_CONTENT: &[&str] =
    &["Cargo.toml", "package.json", "deno.json", "deno.jsonc", "pyproject.toml", "pom.xml"];

/// One project. Files that every subdirectory of some projects has
/// (`CMakeLists.txt`, `Makefile`, `meson.build`, `tsconfig.json`) are left
/// out: the nearest one is rarely the project.
const PACKAGE: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "deno.json",
    "deno.jsonc",
    "go.mod",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "Pipfile",
    "requirements.txt",
    "Gemfile",
    "composer.json",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "gradlew",
    "build.sbt",
    "build.sc",
    "mix.exs",
    "rebar.config",
    "pubspec.yaml",
    "stack.yaml",
    "dune-project",
    "build.zig",
    "Package.swift",
    "project.clj",
    "deps.edn",
    "build.boot",
    "shard.yml",
    "Project.toml",
    "elm.json",
    "gleam.toml",
    "flake.nix",
    "default.nix",
    "SConstruct",
    "compile_commands.json",
];

/// Package file extensions.
const PACKAGE_EXT: &[&str] = &["csproj", "fsproj", "vbproj", "cabal", "nimble", "rockspec"];

/// What counts as a marker: the built-in ones plus the user's.
#[derive(Clone, Debug)]
pub struct Markers {
    explicit: Vec<String>,
    workspace: Vec<String>,
    package: Vec<String>,
}

impl Default for Markers {
    fn default() -> Self {
        Self::new(&[], &[], &[])
    }
}

impl Markers {
    /// The built-in markers, with these added (explicit ones checked first).
    pub fn new(explicit: &[String], workspace: &[String], package: &[String]) -> Self {
        let join = |extra: &[String], builtin: &[&str]| {
            let mut v: Vec<String> = extra.to_vec();
            v.extend(builtin.iter().map(|s| s.to_string()).filter(|s| !extra.contains(s)));
            v
        };
        Self {
            explicit: join(explicit, EXPLICIT),
            workspace: join(workspace, WORKSPACE),
            package: join(package, PACKAGE),
        }
    }
}

/// The markers one directory holds (the first of each kind, in list order).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DirMarkers {
    explicit: Option<String>,
    vcs: Option<String>,
    workspace: Option<String>,
    package: Option<String>,
}

/// A scanned directory, valid while its mtime and those of `checked` stay.
struct Cached {
    mtime: Option<SystemTime>,
    /// Manifests read to decide the kind, with their mtimes then.
    checked: Vec<(PathBuf, Option<SystemTime>)>,
    markers: DirMarkers,
}

fn mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn has_ext(name: &str, exts: &[&str]) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && exts.contains(&ext))
}

/// Whether the manifest at `path` (named `name`) declares a workspace.
fn declares_workspace(path: &Path, name: &str) -> bool {
    let Ok(text) = fs::read_to_string(path) else { return false };
    let has_table = |prefix: &str| text.lines().any(|l| l.trim_start().starts_with(prefix));
    match name {
        // `[workspace]`, `[workspace.package]`, `[workspace.dependencies]`…
        "Cargo.toml" => has_table("[workspace"),
        // npm / yarn / bun workspaces.
        "package.json" => serde_json::from_str::<serde_json::Value>(&text).is_ok_and(|v| v.get("workspaces").is_some()),
        // JSONC allows comments: look for the key itself.
        "deno.json" | "deno.jsonc" => text.contains("\"workspace\""),
        "pyproject.toml" => has_table("[tool.uv.workspace]") || has_table("[tool.hatch.workspace]"),
        "pom.xml" => text.contains("<modules>"),
        _ => false,
    }
}

// -----------------------------------------------------------------------------
// The detector
// -----------------------------------------------------------------------------

pub struct Detector {
    markers: Markers,
    /// Never a root, and the climb stops below it.
    home: Option<PathBuf>,
    cache: HashMap<PathBuf, Cached>,
}

impl Detector {
    pub fn new(markers: Markers, home: Option<PathBuf>) -> Self {
        Self { markers, home, cache: HashMap::new() }
    }

    /// Every candidate root for something in `dir` (a file's directory).
    pub fn detect(&mut self, dir: &Path) -> Detection {
        let mut d = Detection::default();
        for dir in dir.ancestors() {
            // `/` and `$HOME` are never projects; above `$HOME` is someone else's.
            if dir.parent().is_none() || self.home.as_deref() == Some(dir) {
                break;
            }
            let m = self.markers_of(dir);
            let found =
                |marker: &Option<String>| marker.as_ref().map(|m| Found { dir: dir.to_path_buf(), marker: m.clone() });
            if d.explicit.is_none() {
                d.explicit = found(&m.explicit);
            }
            if d.workspace.is_none() {
                d.workspace = found(&m.workspace);
            }
            if d.package.is_none() {
                d.package = found(&m.package);
            }
            if m.vcs.is_some() {
                // The repository's top: what is above it is not this project.
                d.vcs = found(&m.vcs);
                break;
            }
        }
        d
    }

    /// Forget every scanned directory.
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    fn markers_of(&mut self, dir: &Path) -> DirMarkers {
        let now = mtime(dir);
        if let Some(c) = self.cache.get(dir)
            && c.mtime == now
            && c.checked.iter().all(|(p, t)| mtime(p) == *t)
        {
            return c.markers.clone();
        }
        let (markers, checked) = self.scan(dir);
        self.cache.insert(dir.to_path_buf(), Cached { mtime: now, checked, markers: markers.clone() });
        markers
    }

    fn scan(&self, dir: &Path) -> (DirMarkers, Vec<(PathBuf, Option<SystemTime>)>) {
        let mut m = DirMarkers::default();
        let mut checked = Vec::new();
        let Ok(entries) = fs::read_dir(dir) else { return (m, checked) };
        let names: HashSet<String> = entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
        if names.is_empty() {
            return (m, checked);
        }
        let first = |list: &[String]| list.iter().find(|n| names.contains(n.as_str())).cloned();
        let first_static = |list: &[&str]| list.iter().find(|n| names.contains(**n)).map(|s| s.to_string());
        let by_ext = |exts: &[&str]| {
            let mut hits: Vec<&String> = names.iter().filter(|n| has_ext(n, exts)).collect();
            hits.sort();
            hits.first().map(|s| s.to_string())
        };

        m.explicit = first(&self.markers.explicit);
        m.vcs = first_static(VCS);
        m.workspace = first(&self.markers.workspace).or_else(|| by_ext(WORKSPACE_EXT));
        if m.workspace.is_none() {
            for name in WORKSPACE_BY_CONTENT.iter().filter(|n| names.contains(**n)) {
                let path = dir.join(name);
                checked.push((path.clone(), mtime(&path)));
                if declares_workspace(&path, name) {
                    m.workspace = Some(name.to_string());
                    break;
                }
            }
        }
        m.package = first(&self.markers.package).or_else(|| by_ext(PACKAGE_EXT));
        (m, checked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files under `<tmp>/w`; `<tmp>` is the boundary (like `$HOME`), so
    /// whatever is above the temp directory never counts.
    struct Tree(tempfile::TempDir);

    impl Tree {
        fn new(files: &[(&str, &str)]) -> Self {
            let t = Tree(tempfile::tempdir().unwrap());
            for (path, body) in files {
                t.write(path, body);
            }
            t
        }

        fn write(&self, path: &str, body: &str) {
            let p = self.path(path);
            if path.ends_with('/') {
                fs::create_dir_all(&p).unwrap();
            } else {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, body).unwrap();
            }
        }

        fn path(&self, rel: &str) -> PathBuf {
            let base = self.0.path().join("w");
            if rel.is_empty() { base } else { base.join(rel) }
        }

        fn root(&self, det: &mut Detector, dir: &str, scope: Scope) -> Option<(Kind, String)> {
            let base = self.path("");
            det.detect(&self.path(dir))
                .pick(scope)
                .map(|(k, f)| (k, f.dir.strip_prefix(&base).unwrap().to_string_lossy().into_owned()))
        }
    }

    impl Tree {
        fn detector(&self) -> Detector {
            self.with(Markers::default())
        }

        fn with(&self, markers: Markers) -> Detector {
            Detector::new(markers, Some(self.0.path().to_path_buf()))
        }
    }

    #[test]
    fn a_cargo_workspace_beats_its_member_crate() {
        let t = Tree::new(&[
            (".git/", ""),
            ("code/Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            ("code/crates/a/Cargo.toml", "[package]\nname = \"a\"\n"),
            ("code/crates/a/src/lib.rs", ""),
        ]);
        let mut d = t.detector();
        assert_eq!(t.root(&mut d, "code/crates/a/src", Scope::Workspace), Some((Kind::Workspace, "code".into())));
        assert_eq!(t.root(&mut d, "code/crates/a/src", Scope::Package), Some((Kind::Package, "code/crates/a".into())));
        assert_eq!(t.root(&mut d, "code/crates/a/src", Scope::Repo), Some((Kind::Vcs, "".into())));
    }

    #[test]
    fn js_monorepos_by_file_or_by_package_json() {
        let t = Tree::new(&[
            ("turbo/turbo.json", "{}"),
            ("turbo/package.json", "{}"),
            ("turbo/apps/web/package.json", "{}"),
            ("yarn/package.json", r#"{ "name": "x", "workspaces": ["packages/*"] }"#),
            ("yarn/packages/ui/package.json", r#"{ "name": "ui" }"#),
            ("yarn/packages/ui/src/", ""),
        ]);
        let mut d = t.detector();
        assert_eq!(t.root(&mut d, "turbo/apps/web", Scope::Workspace), Some((Kind::Workspace, "turbo".into())));
        assert_eq!(t.root(&mut d, "yarn/packages/ui/src", Scope::Workspace), Some((Kind::Workspace, "yarn".into())));
    }

    #[test]
    fn a_plain_repo_with_several_projects_roots_at_the_repo() {
        let t = Tree::new(&[(".git/", ""), ("backend/go.mod", ""), ("frontend/package.json", "{}"), ("docs/x/", "")]);
        let mut d = t.detector();
        assert_eq!(t.root(&mut d, "backend", Scope::Workspace), Some((Kind::Vcs, "".into())));
        assert_eq!(t.root(&mut d, "docs/x", Scope::Workspace), Some((Kind::Vcs, "".into())));
        assert_eq!(t.root(&mut d, "backend", Scope::Package), Some((Kind::Package, "backend".into())));
    }

    #[test]
    fn the_climb_stops_at_the_nearest_repository() {
        // A submodule (`.git` file) inside a workspace is its own project.
        let t = Tree::new(&[
            ("Cargo.toml", "[workspace]\n"),
            (".git/", ""),
            ("vendor/lib/.git", "gitdir: ../../.git/modules/lib\n"),
            ("vendor/lib/src/", ""),
        ]);
        let mut d = t.detector();
        let det = d.detect(&t.path("vendor/lib/src"));
        assert_eq!(det.vcs.as_ref().map(|f| f.dir.clone()), Some(t.path("vendor/lib")));
        assert_eq!(det.workspace, None);
        assert_eq!(t.root(&mut d, "vendor/lib/src", Scope::Workspace), Some((Kind::Vcs, "vendor/lib".into())));
    }

    #[test]
    fn a_nested_workspace_is_its_own_root() {
        // Like nvim-oxi inside Abstract: excluded from the outer workspace,
        // with one of its own.
        let t = Tree::new(&[
            ("Cargo.toml", "[workspace]\nexclude = [\"libs/oxi\"]\n"),
            ("libs/oxi/Cargo.toml", "[workspace]\n"),
            ("libs/oxi/crates/api/Cargo.toml", "[package]\n"),
        ]);
        let mut d = t.detector();
        assert_eq!(t.root(&mut d, "libs/oxi/crates/api", Scope::Workspace), Some((Kind::Workspace, "libs/oxi".into())));
    }

    #[test]
    fn an_explicit_marker_always_wins() {
        let t = Tree::new(&[
            (".git/", ""),
            ("proj/.__nvim__.lua", ""),
            ("proj/code/Cargo.toml", "[workspace]\n"),
            ("proj/code/a/Cargo.toml", "[package]\n"),
        ]);
        let mut d = t.detector();
        for scope in [Scope::Workspace, Scope::Repo, Scope::Package] {
            assert_eq!(t.root(&mut d, "proj/code/a", scope), Some((Kind::Explicit, "proj".into())));
        }
    }

    #[test]
    fn home_is_never_a_root_and_ends_the_climb() {
        let t = Tree::new(&[(".git/", ""), ("home/me/.git/", ""), ("home/me/notes/todo/", "")]);
        let mut d = Detector::new(Markers::default(), Some(t.path("home/me")));
        assert_eq!(t.root(&mut d, "home/me/notes/todo", Scope::Workspace), None);
        assert_eq!(t.root(&mut d, "home/me", Scope::Workspace), None);
    }

    #[test]
    fn other_ecosystems() {
        let t = Tree::new(&[
            ("go/go.work", ""),
            ("go/svc/go.mod", ""),
            ("dotnet/App.sln", ""),
            ("dotnet/App/App.csproj", ""),
            ("gradle/settings.gradle.kts", ""),
            ("gradle/app/build.gradle.kts", ""),
            ("maven/pom.xml", "<project><modules><module>core</module></modules></project>"),
            ("maven/core/pom.xml", "<project></project>"),
            ("uv/pyproject.toml", "[project]\n[tool.uv.workspace]\nmembers = [\"pkgs/*\"]\n"),
            ("uv/pkgs/a/pyproject.toml", "[project]\n"),
            ("hs/x.cabal", ""),
        ]);
        let mut d = t.detector();
        let ws = |d: &mut Detector, dir: &str| t.root(d, dir, Scope::Workspace).map(|(_, p)| p);
        assert_eq!(ws(&mut d, "go/svc").as_deref(), Some("go"));
        assert_eq!(ws(&mut d, "dotnet/App").as_deref(), Some("dotnet"));
        assert_eq!(ws(&mut d, "gradle/app").as_deref(), Some("gradle"));
        assert_eq!(ws(&mut d, "maven/core").as_deref(), Some("maven"));
        assert_eq!(ws(&mut d, "uv/pkgs/a").as_deref(), Some("uv"));
        assert_eq!(t.root(&mut d, "hs", Scope::Workspace), Some((Kind::Package, "hs".into())));
    }

    #[test]
    fn user_markers_count() {
        let t = Tree::new(&[("a/.mine", ""), ("a/b/WEIRD.build", ""), ("a/b/c/", "")]);
        let mut d = t.with(Markers::new(&[], &[], &["WEIRD.build".into()]));
        assert_eq!(t.root(&mut d, "a/b/c", Scope::Package), Some((Kind::Package, "a/b".into())));
        let mut d = t.with(Markers::new(&[".mine".into()], &[], &[]));
        assert_eq!(t.root(&mut d, "a/b/c", Scope::Package), Some((Kind::Explicit, "a".into())));
    }

    #[test]
    fn the_cache_notices_new_markers_and_edited_manifests() {
        let t = Tree::new(&[("p/Cargo.toml", "[package]\n"), ("p/a/Cargo.toml", "[package]\n")]);
        let mut d = t.detector();
        assert_eq!(t.root(&mut d, "p/a", Scope::Workspace), Some((Kind::Package, "p/a".into())));

        // The manifest becomes a workspace (the directory's mtime doesn't
        // change; the file's does).
        std::thread::sleep(std::time::Duration::from_millis(20));
        t.write("p/Cargo.toml", "[package]\n[workspace]\nmembers = [\"a\"]\n");
        assert_eq!(t.root(&mut d, "p/a", Scope::Workspace), Some((Kind::Workspace, "p".into())));

        // A new repository appears above.
        std::thread::sleep(std::time::Duration::from_millis(20));
        t.write(".git/", "");
        assert_eq!(t.root(&mut d, "p/a", Scope::Repo), Some((Kind::Vcs, "".into())));
    }
}
