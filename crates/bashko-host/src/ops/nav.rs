use super::blocking;
use crate::Host;
use crate::Project;
use ide_command::command;
use ide_core::{IdeResult, IpcPath};
use ide_index::{ExtensionCount, FileMatch, SymbolFilter, SymbolMatch};
use ide_workspace::file_refs;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;

/// The project root and its resource roots (served at `/`), for file references.
fn reference_roots(project: &Project) -> (PathBuf, Vec<PathBuf>) {
    let resources = project.roots().resource_dirs().iter().map(|d| project.root.join(d)).collect();
    (project.root.clone(), resources)
}

/// The folders a web server answers `/` with: the one Eclipse's deployment assembly or a
/// `WEB-INF/web.xml` marks.
fn web_content_roots(project: &Project) -> Vec<PathBuf> {
    let web = ide_workspace::roots::eclipse::web_root(&project.root);
    web.map(|web| project.root.join(web)).into_iter().collect()
}

#[command(trust = always)]
pub fn index_set_paused(host: &Host, window: &str, id: ide_core::TaskId, paused: bool) -> IdeResult<()> {
    host.project(window)?.index.set_scan_paused(id, paused);
    Ok(())
}

#[command(trust = always)]
pub fn index_file_extensions(host: &Host, window: &str) -> IdeResult<Vec<ExtensionCount>> {
    // Most common first.
    Ok(host.project(window)?.index.file_extensions())
}

#[command(trust = always)]
pub async fn find_files(host: &Host, window: &str, query: String, limit: u32) -> IdeResult<Vec<FileMatch>> {
    let project = host.project(window)?;
    blocking(move || Ok(project.index.find_files(&query, limit as usize))).await
}

/// The files of a custom scope (`file:src//*.ts`), for the Project view's scope panes.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScopeFiles {
    pub paths: Vec<IpcPath>,
    /// More files than `limit` matched; `paths` holds the first ones.
    pub truncated: bool,
}

#[command(trust = always)]
pub async fn scope_files(host: &Host, window: &str, pattern: String, limit: u32) -> IdeResult<ScopeFiles> {
    let project = host.project(window)?;
    blocking(move || {
        let mask = ide_search::FileMask::new(&[], &project.search_excludes())?;
        let scope = ide_search::SearchScope::Pattern { pattern };
        let mut files =
            ide_search::scope_files(&project.root, &scope, &mask, None, &ide_core::CancellationToken::new())?;
        files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        let truncated = files.len() > limit as usize;
        files.truncate(limit as usize);
        Ok(ScopeFiles { paths: files.into_iter().map(|f| f.path.into()).collect(), truncated })
    })
    .await
}

/// Folders holding indexed files, for `@` references.
#[command(trust = always)]
pub async fn find_dirs(host: &Host, window: &str, query: String, limit: u32) -> IdeResult<Vec<FileMatch>> {
    let project = host.project(window)?;
    blocking(move || Ok(project.index.find_dirs(&query, limit as usize))).await
}

#[command(trust = always)]
pub async fn find_symbols(
    host: &Host,
    window: &str,
    query: String,
    filter: SymbolFilter,
    limit: u32,
) -> IdeResult<Vec<SymbolMatch>> {
    let project = host.project(window)?;
    blocking(move || Ok(project.index.find_symbols(&query, filter, limit as usize))).await
}

#[command(trust = always)]
pub fn mark_recent(host: &Host, window: &str, path: PathBuf) -> IdeResult<()> {
    host.project(window)?.index.mark_recent(&path);
    Ok(())
}

#[command(trust = always)]
pub fn remove_recent(host: &Host, window: &str, path: PathBuf) -> IdeResult<()> {
    host.project(window)?.index.remove_recent(&path);
    Ok(())
}

/// Recently opened files, most recent first (⌘E).
#[command(trust = always)]
pub fn recent_files(host: &Host, window: &str) -> IdeResult<Vec<ide_core::IpcPath>> {
    Ok(host.project(window)?.index.recent_files().into_iter().map(Into::into).collect())
}

/// Index definitions named `name` within the roots `from` may navigate into (its own root
/// plus its configured dependencies).
#[command(trust = always)]
pub async fn nav_index_definitions(
    host: &Host,
    window: &str,
    name: String,
    from: IpcPath,
) -> IdeResult<Vec<SymbolMatch>> {
    // The cross-root answer when the language server cannot resolve an import into an attached
    // dependency project. `from`'s own root is left out: the server sees it, so a name it could
    // not resolve there is not answered by every declaration that happens to share it (any `save`
    // for `repo.save()`).
    let project = host.project(window)?;
    blocking(move || {
        let roots = crate::project::navigation_roots(&project, &from);
        let Some((_own, roots)) = roots.split_first() else { return Ok(Vec::new()) };
        if roots.is_empty() {
            return Ok(Vec::new());
        }
        // Filter inside the index: a cap applied before the root filter can fill with
        // own-root matches and evict the dependency roots entirely.
        Ok(project.index.symbols_named_within(&name, None, roots, 500))
    })
    .await
}

/// The existing file or directory a path written in `from` names (`href`, `url()`, a string literal).
#[command(trust = always)]
pub async fn fs_resolve_reference(
    host: &Host,
    window: &str,
    from: IpcPath,
    value: String,
) -> IdeResult<Option<IpcPath>> {
    let project = host.project(window).ok();
    blocking(move || {
        // A `/`-rooted path is what the server serves: in a web project that is the web content
        // folder, before the project root and the resource folders (#8975: a JSP
        // `<jsp:include page="/jsp/a.jsp"/>` names a file under `WebRoot/`).
        if value.starts_with('/')
            && let Some(project) = project.as_deref()
            && let Some(path) =
                web_content_roots(project).iter().find_map(|web| file_refs::resolve_served(&value, web, &from))
        {
            return Ok(Some(path.into()));
        }
        let (root, resources) = project.as_deref().map(reference_roots).unzip();
        let resources = resources.unwrap_or_default();
        Ok(file_refs::resolve(&value, &from, root.as_deref(), &resources).map(Into::into))
    })
    .await
}

ide_command::domain!(
    nav:
    find_dirs,
    find_files,
    find_symbols,
    fs_resolve_reference,
    index_file_extensions,
    index_set_paused,
    mark_recent,
    nav_index_definitions,
    recent_files,
    remove_recent,
    scope_files
);
