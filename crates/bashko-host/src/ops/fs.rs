use super::Channel;
use crate::{Host, Project};
use ide_command::command;
use ide_core::{IdeError, IdeResult, IpcBytes, RequestId};
use ide_vfs::FileEntry;
use ide_workspace::DeletionUndo;
use std::path::{Path, PathBuf};

#[command(trust = always)]
pub async fn fs_entry_kind(host: &Host, path: PathBuf) -> IdeResult<ide_vfs::EntryKind> {
    host.blocking(move || {
        let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
            // A parent folder was replaced by a file.
            std::io::ErrorKind::NotADirectory => IdeError::invalid(e.to_string()),
            _ => e.into(),
        })?;
        Ok(if meta.is_dir() { ide_vfs::EntryKind::Dir } else { ide_vfs::EntryKind::File })
    })
    .await
}

/// The folder of the Java package `name` in the first of `roots` (folders or `<archive>!`) that has
/// it, preferring one that also has the longer package `within`.
#[command(trust = always)]
pub async fn fs_find_package_dir(
    host: &Host,
    roots: Vec<PathBuf>,
    name: String,
    within: Option<String>,
) -> IdeResult<Option<ide_core::IpcPath>> {
    host.blocking(move || Ok(ide_vfs::find_package_dir(&roots, &name, within.as_deref()).map(Into::into))).await
}

#[command(trust = always)]
pub async fn fs_compare_directories(
    host: &Host,
    window: &str,
    left: PathBuf,
    right: PathBuf,
    mode: ide_vfs::DirectoryCompareMode,
    request: RequestId,
    on_progress: Channel<ide_vfs::DirectoryCompareProgress>,
) -> IdeResult<Vec<ide_vfs::DirectoryCompareEntry>> {
    // LightEdit (`openidea diff dirA dirB` without a project) compares without project excludes.
    let (root, excludes) = match window_project(host, window)? {
        Some(project) => (Some(project.root.clone()), project.exclude_globs()),
        None => (None, Vec::new()),
    };
    let cancel = host.begin_request(request);
    let result = host
        .blocking(move || {
            let last = std::cell::Cell::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
            ide_vfs::compare_directories(&left, &right, mode, root.as_deref(), &excludes, &cancel, |p| {
                // Bound IPC traffic even when hashing multi-gigabyte files.
                if last.get().elapsed() >= std::time::Duration::from_millis(80) || p.total == Some(p.compared) {
                    let _ = on_progress.send(p);
                    last.set(std::time::Instant::now());
                }
            })
        })
        .await;
    host.end_request(request);
    result
}

fn comparison_entry_path(path: &Path) -> IdeResult<()> {
    if path.as_os_str().is_empty() || path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(IdeError::invalid("expected a relative comparison entry path"));
    }
    Ok(())
}

/// The window's project, or `None` when it has none (LightEdit). Other failures are returned.
fn window_project(host: &Host, window: &str) -> IdeResult<Option<std::sync::Arc<Project>>> {
    match host.project(window) {
        Ok(project) => Ok(Some(project)),
        Err(e) if e.kind == ide_core::error::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn copy_entry(
    project: Option<&Project>,
    source_root: &Path,
    destination_root: &Path,
    path: &Path,
    overwrite: bool,
) -> IdeResult<()> {
    let from = source_root.join(path);
    let to = destination_root.join(path);
    let Some(project) = project else {
        return ide_vfs::copy_merge(&from, &to, overwrite, None, &[], (source_root, destination_root));
    };
    if overwrite {
        project.history.record_deletion(&to, DELETE_SNAPSHOT_LIMIT);
    }
    project.with_disk_sync(|| {
        ide_vfs::copy_merge(
            &from,
            &to,
            overwrite,
            Some(&project.root),
            &project.exclude_globs(),
            (source_root, destination_root),
        )
    })
}

/// Runs Compare Directories' synchronisation operations in order. A failed operation is
/// reported and the rest still run; cancellation stops before the next one.
#[command(trust = always)]
pub async fn fs_synchronize_directories(
    host: &Host,
    window: &str,
    left: PathBuf,
    right: PathBuf,
    operations: Vec<ide_vfs::DirectorySyncOperation>,
    request: RequestId,
    on_progress: Channel<ide_vfs::DirectorySyncProgress>,
) -> IdeResult<Vec<ide_vfs::DirectorySyncFailure>> {
    for op in &operations {
        comparison_entry_path(Path::new(&op.path))?;
    }
    if [&left, &right].iter().any(|root| ide_vfs::is_archive_comparison_root(root)) {
        return Err(IdeError::invalid("Archives are read-only and cannot be synchronized"));
    }
    // Without a project (LightEdit) copies skip Local History; deletions still go to the Trash.
    let project = window_project(host, window)?;
    let cancel = host.begin_request(request);
    let result = host
        .blocking(move || {
            use ide_vfs::DirectorySyncAction::*;
            let total = operations.len() as u32;
            let mut failures = Vec::new();
            for (done, op) in operations.into_iter().enumerate() {
                if cancel.is_cancelled() {
                    return Err(IdeError::cancelled());
                }
                let _ = on_progress.send(ide_vfs::DirectorySyncProgress {
                    done: done as u32,
                    total,
                    path: op.path.clone(),
                });
                let path = Path::new(&op.path);
                let result = match op.action {
                    CopyToLeft => copy_entry(project.as_deref(), &right, &left, path, op.overwrite),
                    CopyToRight => copy_entry(project.as_deref(), &left, &right, path, op.overwrite),
                    DeleteLeft => delete_recorded(project.as_deref(), &left.join(path), false, false).map(|_| ()),
                    DeleteRight => delete_recorded(project.as_deref(), &right.join(path), false, false).map(|_| ()),
                };
                if let Err(e) = result {
                    failures.push(ide_vfs::DirectorySyncFailure {
                        path: op.path,
                        action: op.action,
                        message: e.message,
                    });
                }
            }
            let _ = on_progress.send(ide_vfs::DirectorySyncProgress { done: total, total, path: String::new() });
            Ok(failures)
        })
        .await;
    host.end_request(request);
    result
}

/// Files of a deleted folder snapshotted in Local History.
const DELETE_SNAPSHOT_LIMIT: usize = 2000;

/// Exclusion root and repo-anchored exclude globs for `path`, shared by [`fs_read_dir`]
/// and recursive walkers so both apply the exact same exclusion rules.
fn dir_excludes_for(p: &Project, path: &Path) -> (PathBuf, Vec<String>) {
    // An attached project's folders follow its own exclusions.
    let root = p.root_of(path);
    let globs = p.exclude_globs_in(&root);
    // `read_dir` matches relative to the enclosing repository: re-anchor
    // root patterns (`/build`) when the project is a repo subfolder. The
    // watcher already found the project folder's repository; on a network
    // share each `.git` probe up the tree is a round trip.
    let repo = if root == p.root && p.watcher.root() == p.root {
        p.watcher.repo_root().map(Path::to_path_buf)
    } else {
        root.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
    };
    let excludes =
        match repo.as_deref().and_then(|r| root.strip_prefix(r).ok()).filter(|rel| !rel.as_os_str().is_empty()) {
            Some(rel) => {
                let rel = rel.to_string_lossy().replace('\\', "/");
                globs.into_iter().map(|g| if g.starts_with('/') { format!("/{rel}{g}") } else { g }).collect()
            }
            None => globs,
        };
    (root, excludes)
}

#[command(trust = always)]
pub async fn fs_read_dir(host: &Host, window: &str, path: PathBuf) -> IdeResult<Vec<FileEntry>> {
    // Runs on the blocking pool: on a network share (`\\wsl.localhost`) every stat is slow.
    let project = host.project(window);
    host.blocking(move || {
        let Ok(p) = project else { return ide_vfs::read_dir(&path, &[]) };
        let (root, excludes) = dir_excludes_for(&p, &path);
        if root != p.root {
            // An external member is outside the primary watcher but still has its own exclusion root.
            return ide_vfs::read_dir_in(&path, &root, &excludes);
        }
        p.watcher.read_dir(&path, &excludes)
    })
    .await
}

/// Reload from Disk: what changed at or below `paths` without the file watcher hearing of it
/// (events the OS dropped) is reported as the watcher would, so the index and the language
/// servers catch up, as IDEA's Synchronize refreshes its VFS for every listener.
#[command(trust = always)]
pub async fn fs_refresh(host: &Host, window: &str, paths: Vec<PathBuf>) -> IdeResult<()> {
    let project = host.project(window)?;
    host.blocking(move || {
        let changes = project.index.disk_changes(&paths);
        if !changes.is_empty() {
            tracing::info!(
                created = changes.created.len(),
                modified = changes.modified.len(),
                removed = changes.removed.len(),
                "reload from disk found changes the file watcher missed"
            );
            project.report_disk_changes(&changes);
        }
        Ok(())
    })
    .await
}

/// Creates an empty file; inside a project, honours the EditorConfig
/// `charset` (writes the BOM for `utf-8-bom` / UTF-16).
#[command(trust = always)]
pub async fn fs_create_file(host: &Host, window: &str, path: PathBuf) -> IdeResult<()> {
    let project = host.project(window).ok();
    host.blocking(move || match project {
        Some(p) => {
            let defaults = p.documents.file_defaults();
            if defaults.editorconfig {
                ide_workspace::editorconfig::create_file(p.documents.editorconfig(), &path)?;
            } else {
                ide_vfs::create_file(&path)?;
            }
            // No EditorConfig charset: File Encodings › "Create UTF-8 files with BOM".
            let empty = std::fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(false);
            let bom = defaults.new_file_bytes();
            if empty && !bom.is_empty() {
                std::fs::write(&path, bom)?;
            }
            Ok(())
        }
        None => ide_vfs::create_file(&path),
    })
    .await
}

#[command(trust = always)]
pub async fn fs_create_file_bytes(host: &Host, path: PathBuf, data: IpcBytes) -> IdeResult<()> {
    host.blocking(move || ide_vfs::create_file_bytes(&path, &data)).await
}

#[command(trust = always)]
pub fn fs_create_dir(path: PathBuf) -> IdeResult<()> {
    ide_vfs::create_dir(&path)
}

/// Toggle Read-only Attribute: sets the writable bit (and the open document's
/// state). Returns whether the file is read-only now.
#[command(trust = always)]
pub async fn fs_set_writable(host: &Host, window: &str, path: PathBuf, writable: bool) -> IdeResult<bool> {
    let project = host.project(window).ok();
    host.blocking(move || match project {
        Some(p) => p.documents.set_writable(&path, writable),
        None => ide_vfs::set_writable(&path, writable).map(|()| !writable),
    })
    .await
}

/// Moves an item to the Trash; `permanently` skips it. Without a Trash the item stays and the error
/// carries `ErrorData::TrashUnavailable`. Moving to the trash can take a while (large trees): kept
/// off the main thread.
#[command(trust = always)]
pub async fn fs_delete(host: &Host, window: &str, path: PathBuf, permanently: Option<bool>) -> IdeResult<()> {
    delete_with_history(host, window, path, false, permanently == Some(true)).await.map(|_| ())
}

/// Deletes in selection order. Each attempted path returns null on success or its own error.
/// Cancellation leaves the unattempted suffix out of the reply.
#[command(trust = always)]
pub async fn fs_delete_many(
    host: &Host,
    window: &str,
    paths: Vec<PathBuf>,
    permanently: bool,
    request: RequestId,
) -> IdeResult<Vec<Option<IdeError>>> {
    let project = host.project(window).ok();
    let cancel = host.begin_request(request);
    let result = host
        .blocking(move || {
            let roots = project.as_ref().map(|p| p.repos());
            let mut by_repo = std::collections::BTreeMap::<PathBuf, Vec<PathBuf>>::new();
            let mut results = Vec::with_capacity(paths.len());
            for path in paths {
                if cancel.is_cancelled() {
                    break;
                }
                let deleted = match delete_item(project.as_deref(), &path, false, permanently) {
                    Ok((_, deleted)) => deleted,
                    Err(error) => {
                        results.push(Some(error));
                        continue;
                    }
                };
                results.push(None);
                let Some(repos) = &roots else { continue };
                if let Some(repo) = repos.for_path(&path) {
                    by_repo.entry(repo.root().to_owned()).or_default().extend(deleted);
                }
            }
            // Even after cancellation, remove completed additions from the index. One Git diff per root.
            if let Some(project) = project {
                for (root, deleted) in by_repo {
                    let _ = project.with_repo_at(Some(&root), |repo| repo.files_deleted(&deleted));
                }
            }
            Ok(results)
        })
        .await;
    host.end_request(request);
    result
}

/// Moves an item to the Trash (`permanently`: deletes it) and returns the snapshot for Project
/// View Undo.
#[command(trust = always)]
pub async fn fs_delete_with_undo(
    host: &Host,
    window: &str,
    path: PathBuf,
    permanently: Option<bool>,
) -> IdeResult<DeletionUndo> {
    delete_with_history(host, window, path, true, permanently == Some(true)).await
}

/// Whether this computer has a Trash for [`fs_delete`].
#[command(trust = always)]
pub fn fs_has_trash() -> bool {
    ide_vfs::has_trash()
}

async fn delete_with_history(
    host: &Host,
    window: &str,
    path: PathBuf,
    undoable: bool,
    permanently: bool,
) -> IdeResult<DeletionUndo> {
    let project = if undoable { Some(host.project(window)?) } else { host.project(window).ok() };
    host.blocking(move || delete_recorded(project.as_deref(), &path, undoable, permanently)).await
}

fn delete_recorded(
    project: Option<&Project>,
    path: &Path,
    undoable: bool,
    permanently: bool,
) -> IdeResult<DeletionUndo> {
    let (undo, paths) = delete_item(project, path, undoable, permanently)?;
    if let Some(p) = project {
        let _ = p.with_repo_of(path, |r| r.files_deleted(&paths));
    }
    Ok(undo)
}

fn delete_item(
    project: Option<&Project>,
    path: &Path,
    undoable: bool,
    permanently: bool,
) -> IdeResult<(DeletionUndo, Vec<PathBuf>)> {
    let paths = ide_workspace::file_ops::deletion_paths(path)?;
    let mut undo = DeletionUndo::default();
    if let Some(p) = project {
        if undoable {
            undo = p.history.capture_deletion_undo(&paths, DELETE_SNAPSHOT_LIMIT);
        } else {
            for pth in &paths {
                p.history.record_deletion(pth, DELETE_SNAPSHOT_LIMIT);
            }
        }
    }
    if permanently {
        ide_workspace::file_ops::delete_permanently(path)?;
    } else {
        ide_workspace::file_ops::delete(path)?;
    }
    Ok((undo, paths))
}

#[command(trust = always)]
pub async fn fs_undo_delete(host: &Host, window: &str, undo: DeletionUndo) -> IdeResult<Vec<ide_core::IpcPath>> {
    let project = host.project(window)?;
    host.blocking(move || Ok(project.history.restore_deletion_undo(undo))).await
}

#[command(trust = always)]
pub async fn fs_copy(host: &Host, from: PathBuf, to: PathBuf) -> IdeResult<()> {
    host.blocking(move || ide_workspace::file_ops::copy(&from, &to)).await
}

/// Whether both paths reach the same file, however they are spelled; fails when either is missing.
#[command(trust = always)]
pub async fn fs_same_file(host: &Host, a: PathBuf, b: PathBuf) -> IdeResult<bool> {
    host.blocking(move || ide_vfs::same_file(&a, &b)).await
}

#[command(trust = always)]
pub async fn fs_rename(host: &Host, window: &str, from: PathBuf, to: PathBuf) -> IdeResult<()> {
    let project = host.project(window).ok();
    host.blocking(move || {
        ide_workspace::file_ops::rename(&from, &to)?;
        if let Some(p) = project {
            super::refactor::record_moves(&p, &[(from, to)], None);
        }
        Ok(())
    })
    .await
}

/// Reads a text file without opening it as a document (previews, quick
/// definition). Prefers the unsaved buffer when the file is open.
#[command(trust = always)]
pub async fn fs_read_text(host: &Host, window: &str, path: PathBuf) -> IdeResult<String> {
    let project = host.project(window).ok();
    host.blocking(move || match project {
        Some(p) => p.text_of(&path),
        None => Ok(ide_vfs::load_text(&path)?.text),
    })
    .await
}

/// Reads many text files in one call, as `fs_read_text` does each (usage lists show a line from
/// each of hundreds of files): `None` for one that can't be read.
#[command(trust = always)]
pub async fn fs_read_texts(host: &Host, window: &str, paths: Vec<PathBuf>) -> IdeResult<Vec<Option<String>>> {
    let project = host.project(window).ok();
    host.blocking(move || {
        let read = |path: &PathBuf| match &project {
            Some(p) => p.text_of(path).ok(),
            None => ide_vfs::load_text(path).ok().map(|t| t.text),
        };
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        let chunk = paths.len().div_ceil(workers).max(1);
        Ok(std::thread::scope(|scope| {
            let parts: Vec<_> = paths
                .chunks(chunk)
                .map(|part| (part.len(), scope.spawn(move || part.iter().map(read).collect::<Vec<_>>())))
                .collect();
            parts.into_iter().flat_map(|(len, h)| h.join().unwrap_or_else(|_| vec![None; len])).collect()
        }))
    })
    .await
}

/// The file `window` may hand to the OS's default application: `path` itself, resolved, when it is a
/// file inside the window's project (its folder or a content root). The window must be trusted and
/// open locally; a remote window's files live on its own machine and are not launched here.
pub fn system_open_target(host: &Host, window: &str, path: PathBuf) -> IdeResult<PathBuf> {
    host.require_trust(window)?;
    let project = host.project(window)?;
    let real =
        ide_core::canonicalize(&path).map_err(|_| IdeError::not_found(format!("{}: no such file", path.display())))?;
    if !real.is_file() {
        return Err(IdeError::invalid(format!("{}: not a file", path.display())));
    }
    let roots: Vec<PathBuf> = std::iter::once(project.root.clone())
        .chain(project.content_roots())
        .filter_map(|root| ide_core::canonicalize(root).ok())
        .collect();
    if !inside_any_root(&real, &roots) {
        return Err(IdeError::invalid(format!("{}: outside the project", path.display())));
    }
    Ok(real)
}

/// Whether `path` lies inside one of `roots`, comparing whole path components (`/a/bc` is not inside `/a/b`).
pub(crate) fn inside_any_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

#[cfg(test)]
mod tests {
    use super::{copy_entry, inside_any_root, window_project};
    use crate::{Host, HostConfig};
    use ide_core::error::ErrorKind;
    use std::path::{Path, PathBuf};

    #[test]
    fn system_open_is_limited_to_paths_inside_a_project_root() {
        let roots = vec![PathBuf::from("/work/app"), PathBuf::from("/work/shared")];
        assert!(inside_any_root(Path::new("/work/app/docs/spec.pdf"), &roots));
        assert!(inside_any_root(Path::new("/work/shared/a.docx"), &roots));
        assert!(inside_any_root(Path::new("/work/app"), &roots));
        assert!(!inside_any_root(Path::new("/work/app2/spec.pdf"), &roots));
        assert!(!inside_any_root(Path::new("/home/me/.ssh/id_rsa"), &roots));
        assert!(!inside_any_root(Path::new("/work/spec.pdf"), &[]));
    }

    #[tokio::test]
    async fn an_entry_below_a_file_is_reported_as_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Host::new(HostConfig::for_test(tmp.path()));
        let file = tmp.path().join("config");
        std::fs::write(&file, "").unwrap();
        let below = super::fs_entry_kind(&host, file.join("values")).await.unwrap_err();
        // Windows says `NotFound`.
        assert!(matches!(below.kind, ErrorKind::InvalidInput | ErrorKind::NotFound));
    }

    #[tokio::test]
    async fn directory_sync_works_without_a_project_only_when_there_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let base = ide_core::canonicalize(tmp.path()).unwrap();
        let (root, left, right) = (base.join("project"), base.join("left"), base.join("right"));
        for dir in [&root, &left, &right] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let host = Host::new(HostConfig { local_data_dir: base.join("local"), ..HostConfig::for_test(&base) });
        host.open_project("main", &root).unwrap();
        assert!(window_project(&host, "main").unwrap().is_some());
        // A LightEdit window has no project: comparison and synchronisation run without one.
        assert!(window_project(&host, "light-edit").unwrap().is_none());

        std::fs::write(left.join("a.txt"), "new").unwrap();
        std::fs::write(right.join("a.txt"), "old").unwrap();
        copy_entry(None, &left, &right, Path::new("a.txt"), true).unwrap();
        assert_eq!(std::fs::read_to_string(right.join("a.txt")).unwrap(), "new");
        // Without overwrite an existing destination is refused, with or without a project.
        std::fs::write(right.join("a.txt"), "kept").unwrap();
        assert!(copy_entry(None, &left, &right, Path::new("a.txt"), false).is_err());
        assert_eq!(std::fs::read_to_string(right.join("a.txt")).unwrap(), "kept");
    }
}

ide_command::domain!(
    fs:
    fs_compare_directories,
    fs_copy,
    fs_create_dir,
    fs_create_file,
    fs_create_file_bytes,
    fs_delete,
    fs_delete_many,
    fs_delete_with_undo,
    fs_entry_kind,
    fs_find_package_dir,
    fs_has_trash,
    fs_read_dir,
    fs_read_text,
    fs_read_texts,
    fs_refresh,
    fs_rename,
    fs_same_file,
    fs_set_writable,
    fs_synchronize_directories,
    fs_undo_delete,
);
