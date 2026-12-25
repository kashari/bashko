//! Go module paths shared by project builds and run detection.
use crate::{CancellationToken, project_roots};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// Without a go.work, a go.mod can be anywhere, including under src/ or another module.
/// Search breadth first so a large subtree cannot consume the budget ahead of its siblings.
pub fn discover_modules(root: &Path, skip_dir: &dyn Fn(&Path) -> bool, cancel: &CancellationToken) -> Vec<PathBuf> {
    discover_with_limits(root, skip_dir, cancel, 4_000, 100_000)
}

fn discover_with_limits(
    root: &Path,
    skip_dir: &dyn Fn(&Path) -> bool,
    cancel: &CancellationToken,
    mut remaining_dirs: usize,
    mut remaining_entries: usize,
) -> Vec<PathBuf> {
    let mut pending = VecDeque::from([root.to_path_buf()]);
    let mut modules = Vec::new();
    while let Some(dir) = pending.pop_front() {
        if cancel.is_cancelled() {
            break;
        }
        if dir.join("go.mod").is_file() {
            modules.push(dir.clone());
        }
        if remaining_dirs == 0 || remaining_entries == 0 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut children = Vec::new();
        for entry in entries.take(remaining_entries) {
            if cancel.is_cancelled() {
                break;
            }
            remaining_entries -= 1;
            let Ok(entry) = entry else { continue };
            if entry.file_type().is_ok_and(|t| t.is_dir())
                && !project_roots::is_skipped_dir(&entry.file_name().to_string_lossy())
            {
                let path = entry.path();
                if !skip_dir(&path) {
                    children.push(path);
                }
            }
        }
        children.sort_unstable();
        children.truncate(remaining_dirs);
        remaining_dirs -= children.len();
        pending.extend(children);
    }
    // An unusually wide directory must not hide modules the normal shallow scan would find.
    if !cancel.is_cancelled() && (remaining_dirs == 0 || remaining_entries == 0) {
        modules.extend(project_roots::discover_matching_skipping(
            root,
            project_roots::SEARCH_DEPTH,
            false,
            cancel,
            skip_dir,
            |dir| dir.join("go.mod").is_file(),
        ));
    }
    modules.sort_unstable();
    modules.dedup();
    modules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_walk_preserves_shallow_modules_and_exclusions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for path in ["", "services/org/api", "a/b/c/src", "excluded/pkg", "vendor/sub", "node_modules/lib"] {
            let dir = root.join(path);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("go.mod"), "module example.com/test\n").unwrap();
        }
        let cancel = CancellationToken::new();
        let skip = |dir: &Path| dir.ends_with("excluded");
        for (dirs, entries) in [(1, 100), (100, 1)] {
            assert_eq!(
                discover_with_limits(root, &skip, &cancel, dirs, entries),
                [root.to_path_buf(), root.join("a/b/c/src"), root.join("services/org/api")]
            );
        }
        cancel.cancel();
        assert!(discover_modules(root, &skip, &cancel).is_empty());
    }
}
