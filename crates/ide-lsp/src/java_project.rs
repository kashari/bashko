//! Java project queries and class-file navigation for servers other than jdtls.

use crate::server::{Running, Server};
use crate::{LspManager, Target, uri};
use ide_core::CancellationToken;
use ide_language::LanguageServerConfig;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const ATTACH_SOURCES: &str = "java-analyzer/attachSources";
const REPLACE_LIBRARIES: &str = "java-analyzer/replaceLibraries";
/// Where java-analyzer's configuration carries the Project Structure libraries: it takes them
/// through [`REPLACE_LIBRARIES`], not as settings (which it ignores). Written by
/// `ide_sdk::apply::configure_java_analyzer_libraries`.
const LIBRARIES_SETTING: &str = "/openidea/libraries";
const MODULES_SETTING: &str = "/openidea/modules";

fn java_libraries(cfg: &LanguageServerConfig) -> Option<&Value> {
    cfg.settings.as_ref()?.pointer(LIBRARIES_SETTING)
}

fn library_snapshot_fits(roots: usize, libraries: &Value) -> bool {
    const MAX_LIBRARY_BYTES: usize = 16 * 1024 * 1024;
    serde_json::to_vec(libraries).is_ok_and(|list| list.len().saturating_mul(roots) <= MAX_LIBRARY_BYTES)
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// With a root POM java-analyzer only follows that reactor. Keep the other builds
/// as separate workspace folders on the same server.
pub(crate) fn nested_builds(
    root: &Path,
    linked: &[PathBuf],
    excludes: ide_vfs::ExcludeMatcher,
    cancel: &CancellationToken,
) -> Vec<PathBuf> {
    use ide_core::project_roots::{SEARCH_DEPTH, is_linked_worktree, is_skipped_dir};

    if !root.join("pom.xml").is_file() {
        return Vec::new();
    }
    let mut walker = ignore::WalkBuilder::new(root);
    let base = root.to_owned();
    walker.max_depth(Some(SEARCH_DEPTH + 1)).require_git(false).filter_entry(move |entry| {
        entry.depth() == 0
            || !entry.file_type().is_some_and(|ty| ty.is_dir())
            || (entry.file_name() != "src"
                && !is_skipped_dir(&entry.file_name().to_string_lossy())
                && !entry.path().strip_prefix(&base).is_ok_and(|rel| excludes.is_excluded(rel))
                && !is_linked_worktree(entry.path()))
    });
    let mut modules = HashSet::new();
    let mut builds = Vec::new();
    for entry in walker.build().take(50_000).flatten() {
        if cancel.is_cancelled() {
            return Vec::new();
        }
        if !entry.file_type().is_some_and(|ty| ty.is_file()) {
            continue;
        }
        let Some(dir) = entry.path().parent() else { continue };
        match entry.file_name().to_str() {
            Some("pom.xml") => collect_modules(dir, &mut modules),
            // Respect the host's Gradle discovery and explicit unlinking.
            Some("settings.gradle" | "settings.gradle.kts") if linked.iter().any(|path| path == dir) => {}
            _ => continue,
        }
        if dir != root {
            builds.push(dir.to_owned());
        }
    }
    builds.retain(|dir| !modules.contains(dir));
    builds.sort();
    builds.dedup();
    builds
}

fn collect_modules(dir: &Path, modules: &mut HashSet<PathBuf>) {
    let pom = dir.join("pom.xml");
    if !pom.metadata().is_ok_and(|m| m.len() <= 2 * 1024 * 1024) {
        return;
    }
    let Ok(xml) = std::fs::read_to_string(pom) else { return };
    let Ok(doc) = roxmltree::Document::parse(&xml) else { return };
    for group in doc.descendants().filter(|n| n.has_tag_name("modules") || n.has_tag_name("subprojects")) {
        if !group.parent().is_some_and(|p| p.has_tag_name("project") || p.has_tag_name("profile")) {
            continue;
        }
        for node in group.children().filter(|n| n.has_tag_name("module") || n.has_tag_name("subproject")) {
            if let Some(name) = node.text() {
                let path = ide_core::project_roots::resolve(dir, Path::new(name.trim()));
                modules.insert(if path.ends_with("pom.xml") { path.parent().unwrap().to_owned() } else { path });
            }
        }
    }
}

impl LspManager {
    pub(crate) fn refresh_java_libraries(&self, server: &Server) {
        self.java_classpath_revision.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.sink().emit(ide_core::IdeEvent::LspRefresh {
            server: server.id,
            kind: ide_core::event::LspRefreshKind::JavaClasspath,
        });
    }

    /// Sends a java-analyzer the libraries of its configuration when they differ from `previous`
    /// (`None` for a new instance). The request is a full snapshot, so an empty one withdraws them.
    pub(crate) fn send_java_libraries(&self, server: &Server, run: &Running, previous: Option<&LanguageServerConfig>) {
        if server.name != "java-analyzer" {
            return;
        }
        let config = server.instance_config();
        let libraries = java_libraries(&config);
        if libraries == previous.and_then(java_libraries) {
            return;
        }
        let mut roots = Vec::new();
        if libraries.is_some() {
            roots = self.server_workspace_roots(server);
            let modules = config.settings.as_ref().and_then(|s| s.pointer(MODULES_SETTING));
            roots.extend(
                modules.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from),
            );
            roots.sort();
            roots.dedup();
        }
        let peer = run.peer.clone();
        // The server answers after import. Build the snapshot off the reconfiguration path.
        self.runtime.spawn(async move {
            #[derive(serde::Serialize)]
            struct Project<'a> {
                uri: String,
                libraries: &'a Value,
            }
            #[derive(serde::Serialize)]
            struct Snapshot<'a> {
                projects: Vec<Project<'a>>,
            }
            let libraries = java_libraries(&config).unwrap_or(&Value::Null);
            // Each module needs the entire list. Bound the product before JSON-RPC expands it.
            if !library_snapshot_fits(roots.len(), libraries) {
                tracing::warn!("java-analyzer: Project Structure libraries exceed the snapshot size limit");
                return;
            }
            let projects = roots.iter().map(|root| Project { uri: uri::path_to_uri_string(root), libraries }).collect();
            if let Err(e) = peer.request::<_, Value>(REPLACE_LIBRARIES, Snapshot { projects }, None).await {
                tracing::warn!("java-analyzer: Project Structure libraries were not applied: {e}");
            }
        });
    }

    /// Re-attaches remembered custom source archives before a java-analyzer instance is announced
    /// ready, and notifies the replay hook when any stubs may have been rewritten on disk.
    pub(crate) async fn replay_java_source_attachments(&self, server: &Arc<Server>, run: &Running) {
        if run.caps.read().raw["experimental"][ATTACH_SOURCES] != true {
            return;
        }
        let entries: Vec<(PathBuf, PathBuf)> =
            self.attached_java_sources.lock().iter().map(|(jar, src)| (jar.clone(), src.clone())).collect();
        if entries.is_empty() {
            return;
        }
        let target = Target::new(server.clone(), run.clone());
        let mut replayed = false;
        for (archive, sources) in entries {
            if !tokio::fs::metadata(&sources).await.is_ok_and(|m| m.is_file()) {
                continue;
            }
            let params = json!({
                "archive": uri::path_to_uri_string(&archive),
                "sources": uri::path_to_uri_string(&sources),
            });
            match self.call::<_, AttachSourcesResult>(&target, ATTACH_SOURCES, params, None, REQUEST_TIMEOUT).await {
                Ok(result) => replayed |= result.attached,
                Err(e) => tracing::debug!(server = target.server.name, "{ATTACH_SOURCES} replay: {e}"),
            }
        }
        let hook = replayed.then(|| self.java_sources_replayed_hook.read().clone()).flatten();
        if let Some(hook) = hook {
            let _ = tokio::task::spawn_blocking(move || hook()).await;
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachSourcesResult {
    attached: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn class_file_uri_uses_forward_slashes_on_windows() {
        assert_eq!(
            resolved_class_file_path(
                "file:///C:/Users/u/AppData/Local/java-analyzer/sources/stubs/abc/module-info.java"
            )
            .unwrap(),
            "C:/Users/u/AppData/Local/java-analyzer/sources/stubs/abc/module-info.java"
        );
    }

    #[test]
    fn library_budget_accounts_for_every_module() {
        let libraries = json!([{ "path": "a".repeat(1024), "test": false }]);
        assert!(library_snapshot_fits(1_000, &libraries));
        assert!(!library_snapshot_fits(20_000, &libraries));
    }
}
