//! Shared filesystem rules for discovering builds and resolving their owners.

use std::path::{Component, Path, PathBuf};

pub const SEARCH_DEPTH: usize = 3;

/// Folders that hold dependencies or build output rather than the project's own builds: hidden
/// folders (`.build`, `.git`), package checkouts (`node_modules`, `SourcePackages`, `Pods`,
/// `Carthage`) and build products (`target`, `build`, `DerivedData`, …).
pub fn is_skipped_dir(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "node_modules"
                | "target"
                | "build"
                | "dist"
                | "vendor"
                | "out"
                | "bin"
                | "obj"
                | "venv"
                | "SourcePackages"
                | "Pods"
                | "Carthage"
                | "DerivedData"
        )
}

pub fn children(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut dirs: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                return false;
            }
            !is_skipped_dir(&entry.file_name().to_string_lossy())
        })
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

pub fn discover(root: &Path, markers: &[&str]) -> Vec<PathBuf> {
    discover_matching(root, SEARCH_DEPTH, true, |dir| markers.iter().any(|marker| dir.join(marker).is_file()))
}

/// Whether `dir` is a linked Git worktree: its `.git` is a file pointing at a gitdir with a
/// `commondir` (or, when that gitdir is unavailable, at `…/worktrees/<name>`). Java build
/// discovery treats it as a copy of the project. Submodules (`…/modules/<name>`) and regular
/// repositories (a `.git` directory) remain discoverable.
pub fn is_linked_worktree(dir: &Path) -> bool {
    let git = dir.join(".git");
    if !git.is_file() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(&git) else { return false };
    let Some(gitdir) = text.lines().find_map(|line| line.strip_prefix("gitdir:")).map(str::trim) else {
        return false;
    };
    let gitdir = dir.join(gitdir);
    if gitdir.is_dir() {
        return gitdir.join("commondir").is_file();
    }
    gitdir.parent().and_then(Path::file_name).is_some_and(|name| name == "worktrees")
}

pub(crate) fn discover_matching(
    root: &Path,
    max_depth: usize,
    stop_at_match: bool,
    marked: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    discover_matching_cancellable(root, max_depth, stop_at_match, &crate::CancellationToken::new(), marked)
}

pub(crate) fn discover_matching_cancellable(
    root: &Path,
    max_depth: usize,
    stop_at_match: bool,
    cancel: &crate::CancellationToken,
    marked: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    discover_matching_skipping(root, max_depth, stop_at_match, cancel, |_| false, marked)
}

pub(crate) fn discover_matching_skipping(
    root: &Path,
    max_depth: usize,
    stop_at_match: bool,
    cancel: &crate::CancellationToken,
    skip_dir: impl Fn(&Path) -> bool,
    marked: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        if cancel.is_cancelled() {
            break;
        }
        if marked(&dir) {
            found.push(dir.clone());
            if stop_at_match {
                continue;
            }
        }
        // A source folder may itself be a build root (e.g. src/pom.xml), but
        // source trees without their own build marker are never searched.
        let source = dir.join("src");
        if source.is_dir() && !source.is_symlink() && !skip_dir(&source) && marked(&source) {
            found.push(source);
        }
        if depth < max_depth {
            pending.extend(
                children(&dir)
                    .into_iter()
                    .rev()
                    .filter(|child| !child.ends_with("src") && !skip_dir(child))
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    found.sort();
    found.dedup();
    found
}

pub fn resolve(root: &Path, path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in root.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if out.file_name().is_some() => {
                out.pop();
            }
            component => out.push(component),
        }
    }
    out
}

pub fn relative(root: &Path, path: &Path) -> PathBuf {
    let path = resolve(root, path);
    path.strip_prefix(resolve(root, Path::new(""))).unwrap_or(&path).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_has_one_depth_boundary_and_exclusion_policy_for_all_families() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let markers = [
            "package.json",
            "Cargo.toml",
            "go.mod",
            "pom.xml",
            "build.gradle.kts",
            "pyproject.toml",
            "composer.json",
            "Gemfile",
            "CMakeLists.txt",
            "project.godot",
            "deno.json",
            "Makefile",
            "justfile",
        ];
        for marker in markers {
            for dir in [
                "apps/one",
                "services/backend/two",
                "src",
                "a/b/c/src",
                "too/deep/to/find",
                "node_modules/ignored",
                "target/ignored",
                "build/ignored",
                "vendor/ignored",
                ".hidden",
                "src/ignored",
            ] {
                let path = root.join(dir).join(marker);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }
            assert_eq!(
                discover(root, &[marker]),
                ["a/b/c/src", "apps/one", "services/backend/two", "src"].map(|dir| root.join(dir))
            );
        }
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(discover(root, &["Cargo.toml"]), [root]);
    }

    #[cfg(unix)]
    #[test]
    fn discovery_never_follows_directory_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("real")).unwrap();
        std::fs::write(temp.path().join("real/go.mod"), "").unwrap();
        std::os::unix::fs::symlink(temp.path().join("real"), temp.path().join("alias")).unwrap();
        assert_eq!(discover(temp.path(), &["go.mod"]), [temp.path().join("real")]);
    }

    #[test]
    fn paths_keep_component_boundaries_and_external_roots() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        assert_eq!(relative(&root, &root.join("apps/../api")), Path::new("api"));
        assert_eq!(relative(&root, &temp.path().join("workspace-other")), temp.path().join("workspace-other"));
        assert_eq!(resolve(&root, Path::new("./api/../web")), root.join("web"));
    }
}

#[cfg(test)]
mod linked_worktree_tests {
    use super::is_linked_worktree;

    #[test]
    fn tells_linked_worktrees_from_submodules_and_repositories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for dir in ["repo/.git/worktrees/wt", "repo/.git/modules/lib", "repo/wt", "repo/lib", "repo/gone", "plain/.git"]
        {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("repo/.git/worktrees/wt/commondir"), "../..").unwrap();
        std::fs::write(root.join("repo/wt/.git"), "gitdir: ../.git/worktrees/wt\n").unwrap();
        std::fs::write(root.join("repo/lib/.git"), "gitdir: ../.git/modules/lib\n").unwrap();
        std::fs::write(root.join("repo/gone/.git"), "gitdir: /nowhere/.git/worktrees/gone\n").unwrap();
        assert!(is_linked_worktree(&root.join("repo/wt")));
        assert!(is_linked_worktree(&root.join("repo/gone")));
        assert!(!is_linked_worktree(&root.join("repo/lib")));
        assert!(!is_linked_worktree(&root.join("plain")));
        assert!(!is_linked_worktree(&root.join("repo")));
    }
}
