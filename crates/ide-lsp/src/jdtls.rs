//! jdtls extensions used to run and debug Java: workspace build, runtime
//! classpaths and the project's JDK (`java.project.*`), and the java-debug
//! bundle's debug server (`vscode.java.startDebugSession`).
//!
//! jdtls is started on demand for the module, so a run configuration works
//! without a Java editor open.

use crate::server::{Running, Server};
use crate::{LspManager, Target};
use ide_core::error::ErrorKind;
use ide_core::event::LspRefreshKind;
use ide_core::{CancellationToken, IdeError, IdeResult, LanguageId, Location, Pos};
use lsp_types as lsp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use specta::Type;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const SERVER: &str = "jdtls";

const GENERATED_SOURCES: &str = "openidea.java.generatedSources";
const METHOD_REFERENCE_DEFINITION: &str = "openidea.java.methodReferenceDefinition";

pub mod configuration;
mod generated;
pub(crate) use generated::is_processor_output;
pub(crate) mod reserved_names;
/// First start imports the Maven / Gradle model, which can take minutes.
const READY_TIMEOUT: Duration = Duration::from_secs(240);

/// When a jdtls asked for now must be ready.
pub(crate) fn ready_by() -> tokio::time::Instant {
    tokio::time::Instant::now() + READY_TIMEOUT
}
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

const ACCESS_OPTIONS: [&str; 2] = [
    "org.eclipse.jdt.core.compiler.problem.forbiddenReference",
    "org.eclipse.jdt.core.compiler.problem.discouragedReference",
];

const LEVEL_OPTIONS: [&str; 3] = [
    "org.eclipse.jdt.core.compiler.source",
    "org.eclipse.jdt.core.compiler.compliance",
    "org.eclipse.jdt.core.compiler.codegen.targetPlatform",
];

pub(crate) fn source_paths_removed(
    current: &ide_language::LanguageServerConfig,
    next: &ide_language::LanguageServerConfig,
) -> bool {
    current.name == SERVER
        && crate::handler::all_settings(current).pointer("/java/project/sourcePaths").is_some()
        && crate::handler::all_settings(next).pointer("/java/project/sourcePaths").is_none()
}

pub(crate) fn source_trigger(root: &Path, paths: &[Value]) -> Option<PathBuf> {
    for path in paths.iter().filter_map(Value::as_str) {
        // Runs can start jdtls without an editor. Invisible-project import still
        // needs a Java trigger file; discovery is bounded and runs off async workers.
        let found = ignore::WalkBuilder::new(root.join(path))
            .standard_filters(false)
            .max_depth(Some(32))
            .build()
            .take(4000)
            .filter_map(Result::ok)
            .find(|e| {
                e.file_type().is_some_and(|t| t.is_file()) && e.path().extension().is_some_and(|ext| ext == "java")
            });
        if let Some(entry) = found {
            return Some(entry.into_path());
        }
    }
    None
}

fn compiler_defaults(cfg: &ide_language::LanguageServerConfig) -> Value {
    // updateSettings persists project options. Only use it when jdtls redirects
    // generated metadata into its workspace, and never touch an existing .settings.
    let metadata = cfg.args.iter().rev().find_map(|a| {
        a.strip_prefix("--jvm-arg=").unwrap_or(a).strip_prefix("-Djava.import.generatesMetadataFilesAtProjectRoot=")
    });
    if metadata != Some("false") {
        return json!({});
    }
    let settings = crate::handler::all_settings(cfg);
    let Some(url) = settings
        .pointer("/java/settings/url")
        .or_else(|| settings.pointer("/settings/java/settings/url"))
        .and_then(Value::as_str)
    else {
        return json!({});
    };
    let path = crate::uri::uri_to_path(url).unwrap_or_else(|| PathBuf::from(url));
    let Ok(prefs) = std::fs::read_to_string(path) else { return json!({}) };
    let mut options = serde_json::Map::new();
    for line in prefs.lines() {
        if let Some((key, value)) = line.split_once('=') {
            let (k, v) = (key.trim(), value.trim());
            if (ACCESS_OPTIONS.contains(&k) && ["error", "warning", "info", "ignore"].contains(&v))
                || (LEVEL_OPTIONS.contains(&k) && ["1.8", "11", "17", "21", "25"].contains(&v))
            {
                options.insert(k.into(), json!(v));
            }
        }
    }
    Value::Object(options)
}

fn cache_owned_maven_settings(root: &Path) -> bool {
    root.join("pom.xml").is_file() && matches!(root.join(".settings").try_exists(), Ok(false))
}

/// What it takes to start a JVM for a module: classpath entries in order and
/// the JDK jdtls compiles the project against.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct JavaClasspath {
    pub project_root: Option<ide_core::IpcPath>,
    pub class_paths: Vec<String>,
    pub module_paths: Vec<String>,
}

/// Cancel local waits without interrupting a shared server's startup or import.
pub(crate) async fn cancellable_wait<T>(
    cancel: &CancellationToken,
    wait: impl std::future::Future<Output = T>,
) -> IdeResult<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(IdeError::cancelled()),
        result = wait => Ok(result),
    }
}

impl LspManager {
    /// m2e generates a project-specific forbidden-reference error, overriding
    /// workspace defaults. Apply those defaults only to cache-owned metadata.
    async fn java_configure_compiler(&self, server: &Server, run: &Running) -> IdeResult<bool> {
        let options = compiler_defaults(&server.effective_config());
        if options.as_object().is_none_or(|o| o.is_empty()) {
            return Ok(false);
        }
        let command = |name: &str, arguments: Value| {
            let params = json!({"command": name, "arguments": arguments});
            let peer = run.peer.clone();
            async move {
                tokio::time::timeout(
                    COMMAND_TIMEOUT,
                    peer.request::<_, Value>("workspace/executeCommand", params, None),
                )
                .await
                .unwrap_or(Err(ide_jsonrpc::RpcError::Timeout))
                .map_err(|e| crate::rpc_err(SERVER, "workspace/executeCommand", e))
            }
        };
        let projects = command("java.project.getAll", json!([])).await?;
        let mut changed = false;
        for uri in projects.as_array().into_iter().flatten().filter_map(Value::as_str) {
            let Some(root) = crate::uri::uri_to_path(uri) else { continue };
            // An existing .settings is owned by the project, even if it currently
            // contains preferences for another Eclipse plugin.
            if !cache_owned_maven_settings(&root) {
                continue;
            }
            let keys: Vec<_> = options.as_object().unwrap().keys().collect();
            let current = command("java.project.getSettings", json!([uri, keys])).await?;
            if options.as_object().unwrap().iter().all(|(k, v)| current.get(k) == Some(v)) {
                continue;
            }
            command("java.project.updateSettings", json!([uri, options])).await?;
            changed = true;
        }
        Ok(changed)
    }

    pub(crate) fn java_import_ready(self: &Arc<Self>, server: Arc<Server>, generation: u64) {
        // Files opened before this import never rebind to the imported project on the
        // server side; reopen them so their changes and diagnostics flow again.
        self.rebind_java_documents(&server, generation);
        let mgr = self.clone();
        self.runtime.spawn(async move {
            let Some(run) = server.running_gen(generation) else { return };
            mgr.sync_generated_sources(&server, &run).await;
            let compiler_changed = match mgr.java_configure_compiler(&server, &run).await {
                Ok(changed) => changed,
                Err(e) => {
                    tracing::warn!("jdtls: cannot apply compiler defaults: {e}");
                    false
                }
            };
            // Closed files that received diagnostics before import/compiler/generated-sources
            // settled would otherwise keep stale errors until opened.
            if compiler_changed || mgr.has_closed_java_diagnostics(&server) {
                mgr.refresh_java_diagnostics(&server, &run, generation, true).await;
            }
            // The extension only queues bounded, low-priority work; this request
            // never waits for the configuration index itself to be built.
            const WARMUP: &str = "openidea.java.configuration.warmup";
            if server.running_gen(generation).is_some()
                && run.caps.read().commands().iter().any(|command| command == WARMUP)
            {
                let preferred: Vec<_> = mgr
                    .docs
                    .lock()
                    .values()
                    .filter(|doc| matches!(doc.language.as_str(), "yaml" | "properties"))
                    .map(|doc| doc.uri.to_string())
                    .collect();
                let result = tokio::time::timeout(
                    Duration::from_secs(5),
                    run.peer.request::<_, Value>(
                        "workspace/executeCommand",
                        json!({"command": WARMUP, "arguments": ["start", preferred]}),
                        None,
                    ),
                )
                .await;
                if !matches!(result, Ok(Ok(_))) {
                    tracing::debug!("jdtls: configuration warmup unavailable; retaining on-demand navigation");
                }
            }
        });
    }

    fn has_closed_java_diagnostics(&self, server: &Server) -> bool {
        let open: HashSet<PathBuf> = self.docs.lock().values().map(|d| d.path.clone()).collect();
        server
            .diagnostics_snapshot()
            .into_iter()
            .any(|(path, _)| path.extension().is_some_and(|e| e == "java") && !open.contains(&path))
    }
}

fn closed_java_refresh_uris(server: &Server, seen: &HashSet<String>) -> Vec<String> {
    let mut files: Vec<(bool, PathBuf)> = Vec::new();
    for (path, items) in server.diagnostics_by_path() {
        if !path.is_absolute() || !path.extension().is_some_and(|e| e == "java") {
            continue;
        }
        let uri = crate::uri::path_to_uri_string(&path);
        if seen.contains(&uri) {
            continue;
        }
        let has_error = items.iter().any(|d| {
            !matches!(
                d.severity,
                Some(
                    lsp::DiagnosticSeverity::WARNING
                        | lsp::DiagnosticSeverity::INFORMATION
                        | lsp::DiagnosticSeverity::HINT
                )
            )
        });
        files.push((has_error, path));
    }
    // Files with errors first: a newer refresh replaces this one, so the tail may not be reached.
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    files.into_iter().map(|(_, path)| crate::uri::path_to_uri_string(&path)).collect()
}

impl LspManager {
    async fn refresh_java_diagnostics(&self, server: &Server, run: &Running, generation: u64, include_closed: bool) {
        let cancel = server.replace_java_diagnostics_refresh();
        let mut uris: Vec<String> = {
            let docs = self.docs.lock();
            docs.values()
                .filter(|d| {
                    d.language.as_str() == "java"
                        && d.path.is_absolute()
                        && d.servers.iter().any(|a| a.server.id == server.id)
                })
                .map(|d| crate::uri::path_to_uri_string(&d.path))
                .collect()
        };
        if include_closed {
            let mut seen: HashSet<String> = uris.iter().cloned().collect();
            for uri in closed_java_refresh_uris(server, &seen) {
                if seen.insert(uri.clone()) {
                    uris.push(uri);
                }
            }
        }
        for uri in uris {
            if cancel.is_cancelled() || server.running_gen(generation).is_none() {
                return;
            }
            let params = json!({ "command": "java.project.refreshDiagnostics", "arguments": [uri, "thisFile", false] });
            let request = run.peer.request::<_, Value>("workspace/executeCommand", params, None);
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                result = tokio::time::timeout(COMMAND_TIMEOUT, request) => {
                    if let Ok(Err(e)) | Err(e) = result.map_err(|_| ide_jsonrpc::RpcError::Timeout) {
                        tracing::debug!("jdtls: java.project.refreshDiagnostics {uri}: {e}");
                    }
                }
            }
        }
    }

    /// jdtls reports `ProjectStatus` when an import or project update ends (a POM
    /// change, a Maven sync, other Maven profiles), but does not check open documents
    /// again against the new classpath: their errors would stay until the next edit.
    /// Open editors may have cached empty tokens or inheritance results during the import.
    /// Attach generated Maven sources before refreshing either, so both see the new classpath.
    pub(crate) fn java_projects_updated(self: &Arc<Self>, server: Arc<Server>, generation: u64) {
        self.forget_document_symbols(None);
        let mgr = self.clone();
        self.runtime.spawn(async move {
            let Some(run) = server.running_gen(generation) else { return };
            mgr.refresh_java_libraries(&server);
            mgr.sync_generated_sources(&server, &run).await;
            for kind in [LspRefreshKind::SemanticTokens, LspRefreshKind::Inheritance] {
                mgr.sink().emit(ide_core::IdeEvent::LspRefresh { server: server.id, kind });
            }
            mgr.refresh_java_diagnostics(&server, &run, generation, true).await;
        });
    }

    async fn sync_generated_sources(&self, server: &Arc<Server>, run: &Running) {
        if !run.caps.read().commands().iter().any(|command| command == GENERATED_SOURCES) {
            return;
        }
        let root = server.root.clone();
        let scan = tokio::task::spawn_blocking(move || generated::scan(&root))
            .await
            .unwrap_or(generated::GeneratedScan { maven: false, roots: Vec::new() });
        if !scan.maven {
            return;
        }
        let arguments: Vec<Value> = scan
            .roots
            .into_iter()
            .map(|root| json!({ "path": root.path.to_string_lossy(), "test": root.test }))
            .collect();
        let params = json!({ "command": GENERATED_SOURCES, "arguments": arguments });
        let request = run.peer.request::<_, Value>("workspace/executeCommand", params, None);
        if let Ok(Err(e)) | Err(e) =
            tokio::time::timeout(COMMAND_TIMEOUT, request).await.map_err(|_| ide_jsonrpc::RpcError::Timeout)
        {
            tracing::debug!("jdtls: {GENERATED_SOURCES}: {e}");
        }
    }

    /// The declaration of a Java method named by `Type::method` / `expr::method` at `pos`.
    /// JDT's selection-based definition can return the functional interface method when the
    /// referenced method is inherited; the extension resolves the AST binding instead.
    pub(crate) async fn java_method_reference_definition(
        &self,
        snap: &crate::DocSnap,
        pos: Pos,
        targets: &[Target],
    ) -> IdeResult<Vec<Location>> {
        let value = if snap.uri.as_str().starts_with("jdt:") {
            let Some(target) = targets.iter().find(|t| t.server.name == SERVER) else { return Ok(Vec::new()) };
            self.call(
                target,
                "workspace/executeCommand",
                json!({ "command": METHOD_REFERENCE_DEFINITION, "arguments": [snap.uri, pos.line, pos.col] }),
                None,
                COMMAND_TIMEOUT,
            )
            .await?
        } else {
            let uri = crate::path_to_uri_string(&snap.path);
            self.jdtls_command(
                &snap.path,
                METHOD_REFERENCE_DEFINITION,
                vec![json!(uri), json!(pos.line), json!(pos.col)],
            )
            .await?
        };
        let locations: Vec<lsp::Location> = serde_json::from_value(value).unwrap_or_default();
        let conv = self.conv(crate::text::Encoding::Utf16);
        Ok(locations.iter().filter_map(|location| conv.location(location)).collect())
    }

    /// The jdtls instance serving `path` (a module directory or source file),
    /// started if needed and waited for.
    async fn jdtls(&self, path: &Path, cancel: &CancellationToken) -> IdeResult<(Arc<Server>, Running)> {
        let java = LanguageId::new("java");
        let pick = || self.servers_for(&java, path).into_iter().find(|s| s.name == SERVER);
        self.ready_jdtls(pick, ready_by(), cancel)
            .await?
            .ok_or_else(|| IdeError::unavailable("no Java language server (jdtls) is configured"))
    }

    /// Starts the jdtls `pick` returns and waits until it is ready by `deadline`, following a
    /// restart or a successor `pick` returns instead. `None` when `pick` returns none.
    async fn ready_jdtls(
        &self,
        pick: impl Fn() -> Option<Arc<Server>>,
        deadline: tokio::time::Instant,
        cancel: &CancellationToken,
    ) -> IdeResult<Option<(Arc<Server>, Running)>> {
        loop {
            if cancel.is_cancelled() {
                return Err(IdeError::cancelled());
            }
            let Some(server) = pick() else { return Ok(None) };
            self.ensure_started(&server);
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if let Some(run) = cancellable_wait(cancel, server.wait_ready(remaining)).await? {
                return Ok(Some((server, run)));
            }
            let status = server.status();
            if !matches!(
                status,
                ide_core::event::ServerStatus::Missing
                    | ide_core::event::ServerStatus::Misconfigured
                    | ide_core::event::ServerStatus::Crashed
            ) && tokio::time::Instant::now() < deadline
                && let Ok(_restart) =
                    cancellable_wait(cancel, tokio::time::timeout_at(deadline, self.reconfigure_lock.lock())).await?
            {
                // A restart publishes Down while reaping its old JVM. Its successor may
                // also have a new identity after changing the shared workspace.
                if let Some(current) = pick()
                    && current.root.is_dir()
                    && (current.id != server.id || current.is_starting() || current.running().is_some())
                {
                    continue;
                }
            }
            let status = server.status();
            return Err(IdeError::unavailable(match status {
                ide_core::event::ServerStatus::Missing => {
                    "jdtls is not installed (Settings › Languages & Frameworks › Language Servers)".to_owned()
                }
                ide_core::event::ServerStatus::Misconfigured | ide_core::event::ServerStatus::Crashed => {
                    server.status_message().unwrap_or_else(|| "jdtls cannot start".to_owned())
                }
                _ => format!("jdtls is not ready ({status:?})"),
            }));
        }
    }

    async fn jdtls_request(
        &self,
        path: &Path,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> IdeResult<Value> {
        let started = Instant::now();
        let (server, run) = self.jdtls(path, cancel).await?;
        let ready_ms = started.elapsed().as_millis();
        Self::jdtls_instance_request(&server, &run, method, params, timeout, cancel, ready_ms).await
    }

    async fn jdtls_instance_request(
        server: &Server,
        run: &Running,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: &CancellationToken,
        ready_ms: u128,
    ) -> IdeResult<Value> {
        let started = Instant::now();
        let phase = params.get("command").and_then(Value::as_str).unwrap_or(method).to_owned();
        let fut = run.peer.request::<Value, Value>(method, params, Some(cancel.clone()));
        let result = match tokio::time::timeout(timeout, fut).await {
            Ok(r) => r.map_err(|e| crate::rpc_err(&server.name, method, e)),
            Err(_) => Err(IdeError::new(
                ErrorKind::Protocol,
                format!(
                    "{SERVER}: {method} timed out after {} s; retry, or check that jdtls is not stuck",
                    timeout.as_secs()
                ),
            )),
        };
        tracing::info!(
            phase,
            ready_ms,
            request_ms = started.elapsed().as_millis(),
            success = result.is_ok(),
            "Java launch request"
        );
        result
    }

    /// `workspace/executeCommand` on the jdtls serving `path`.
    pub(crate) async fn jdtls_command(&self, path: &Path, command: &str, arguments: Vec<Value>) -> IdeResult<Value> {
        self.jdtls_command_cancellable(path, command, arguments, &CancellationToken::new()).await
    }

    /// Cancellable delegate commands for project-owned background services.
    pub(crate) async fn jdtls_command_cancellable(
        &self,
        path: &Path,
        command: &str,
        arguments: Vec<Value>,
        cancel: &CancellationToken,
    ) -> IdeResult<Value> {
        self.jdtls_request(
            path,
            "workspace/executeCommand",
            json!({ "command": command, "arguments": arguments }),
            COMMAND_TIMEOUT,
            cancel,
        )
        .await
    }

    /// The running jdtls instances of modules below a project root that has no build file and no
    /// jdtls of its own running: there the root's route would start another jdtls, which imports
    /// the modules again. Empty elsewhere, where the root's route is the one to take.
    fn running_module_jdtls(&self) -> Vec<Arc<Server>> {
        let jdtls: Vec<Arc<Server>> = self.servers.lock().iter().filter(|s| s.name == SERVER).cloned().collect();
        let root_live = jdtls.iter().any(|s| s.root == self.project_root && (s.running().is_some() || s.is_starting()));
        let root_marked = jdtls.iter().any(|s| {
            crate::launch::marked_root(&self.project_root, &self.project_root, &s.config.root_markers).is_some()
        });
        if root_live || root_marked {
            return Vec::new();
        }
        jdtls.into_iter().filter(|s| s.root.starts_with(&self.project_root) && s.running().is_some()).collect()
    }

    /// Picks a single instance and generation for a class operation with several requests.
    pub(crate) async fn jdt_class_target(
        &self,
        uri: &str,
        provider: Option<Arc<Server>>,
        cancel: &CancellationToken,
    ) -> IdeResult<Target> {
        let ready_by = ready_by();
        let root = || self.jdtls_server(&self.project_root);
        let tried = parking_lot::Mutex::new(None);
        let pick = || {
            // Down while the root's jdtls runs or starts: that one answers, as on `main`, rather
            // than this one being started again too.
            let server = provider.clone().or_else(|| self.jdt_text_server(uri)).filter(|s| {
                s.name == SERVER
                    && !s.cannot_start()
                    && self.servers.lock().iter().any(|registered| registered.id == s.id)
                    && (s.running().is_some()
                        || root().is_none_or(|r| r.id == s.id || (r.running().is_none() && !r.is_starting())))
            });
            tried.lock().clone_from(&server);
            server
        };
        let ready = match self.ready_jdtls(pick, ready_by, cancel).await {
            // Removed while it was awaited (e.g. a shared JDT LS workspace switch), it cannot
            // start, or not ready in time: the root's route, within what is left of that time.
            // Not when that route is this very instance, which would only be awaited again.
            Err(_)
                if !cancel.is_cancelled()
                    && tried.lock().as_ref().is_none_or(|s| root().is_none_or(|r| r.id != s.id)) =>
            {
                None
            }
            ready => ready?,
        };
        let (server, run) = match ready {
            Some(ready) => ready,
            None => self
                .ready_jdtls(root, ready_by, cancel)
                .await?
                .ok_or_else(|| IdeError::unavailable("no Java language server (jdtls) is configured"))?,
        };
        Ok(Target::new(server, run))
    }

    fn jdtls_server(&self, path: &Path) -> Option<Arc<Server>> {
        self.servers_for(&LanguageId::new("java"), path).into_iter().find(|s| s.name == SERVER)
    }

    /// jdtls' document for class file `entry` of archive `jar`, from its Java model. With
    /// `any_archive`, the one class of that name the model has when it knows `jar` by another path.
    pub(crate) async fn archive_class(&self, jar: PathBuf, entry: String, any_archive: bool) -> IdeResult<String> {
        let cancel = CancellationToken::new();
        let entry =
            entry.strip_prefix("META-INF/versions/").and_then(|s| s.split_once('/').map(|(_, s)| s)).unwrap_or(&entry);
        let class = entry.strip_suffix(".class");
        // A module's jdtls already knows its dependencies: ask the running ones for this very jar
        // first. Another jar's class of that name may be the wrong version: only the root decides.
        let modules = self.running_module_jdtls();
        if !modules.is_empty()
            && let Some(class) = class
            && let Ok(uri) = self.pick_archive_class(Some(modules), &jar, class, false, cancel.clone()).await
        {
            return Ok(uri);
        }
        self.jdtls(&self.project_root, &cancel).await?;
        let class = class.ok_or_else(|| IdeError::not_found("expected a class file"))?;
        self.pick_archive_class(None, &jar, class, any_archive, cancel).await
    }

    /// Asks `servers`, or every server.
    async fn pick_archive_class(
        &self,
        servers: Option<Vec<Arc<Server>>>,
        jar: &Path,
        class: &str,
        any_archive: bool,
        cancel: CancellationToken,
    ) -> IdeResult<String> {
        let outer = class.split('$').next().unwrap_or(class);
        let (package, name) = outer.rsplit_once('/').unwrap_or(("", outer));
        let query = outer.replace('/', ".");
        let servers = servers.unwrap_or_else(|| self.servers.lock().clone());
        let symbols = self.workspace_symbols_of(servers, &query, cancel).await?;
        let package = package.replace('/', ".");
        let name = name.to_owned();
        let outer = outer.to_owned();
        let jar = jar.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let uris = symbols.into_iter().filter_map(|s| s.location.uri);
            crate::virtual_doc::pick_class(uris, &jar, &package, &name, any_archive)
                .ok_or_else(|| IdeError::not_found(format!("jdtls could not resolve {} in {}", outer, jar.display())))
        })
        .await
        .map_err(|e| IdeError::internal(e.to_string()))?
    }
}

/// m2e couldn't compute a build plan because a build plugin (or one of its dependencies) doesn't
/// resolve, e.g. a default version a company mirror lacks: "Plugin g:a:v or one of its dependencies
/// could not be resolved", without the repository details that follow.
fn unresolved_build_plugin(message: &str) -> Option<&str> {
    let (_, message) = message.split_once("Could not calculate build plan:")?;
    const UNRESOLVED: &str = "could not be resolved";
    let reason = match message.find(UNRESOLVED) {
        Some(end) => &message[..end + UNRESOLVED.len()],
        None => message.lines().next().unwrap_or(message),
    };
    Some(reason.trim().trim_end_matches(':'))
}

const BUILD_PLAN_FIX: &str =
    "make it available in your Maven repository or mirror, or set a version the repository has in pom.xml.";

/// The error m2e puts on a `pom.xml` whose build plan can't be computed, as (plugin, notification
/// body). A plugin the Java configuration needs (`maven-compiler-plugin`) leaves the module without
/// it, so navigation finds nothing, with only this marker to tell.
pub(crate) fn build_plan_failure(
    path: &Path,
    root: &Path,
    diagnostics: &[lsp_types::Diagnostic],
) -> Option<(String, String)> {
    if path.file_name()? != "pom.xml" {
        return None;
    }
    let reason = diagnostics
        .iter()
        .filter(|d| d.severity == Some(lsp_types::DiagnosticSeverity::ERROR))
        .find_map(|d| unresolved_build_plugin(&d.message))?;
    let body = format!(
        "{}: {reason}. Java navigation and completion may not work in this module until Maven resolves it: {BUILD_PLAN_FIX}",
        path.strip_prefix(root).unwrap_or(path).display(),
    );
    Some((reason.to_owned(), body))
}

/// The same failure when m2e only logs it: an unresolved plugin of the build itself (such as
/// `maven-resources-plugin`) fails the import's last step and every build, but marks no file.
pub(crate) fn logged_build_plan_failure(message: &str) -> Option<(String, String)> {
    let reason = unresolved_build_plugin(message.lines().take(2).collect::<Vec<_>>().join("\n").as_str())?.to_owned();
    let body = format!(
        "{reason}. Maven can't build this project in the IDE, and Java navigation and completion may be incomplete until it resolves: {BUILD_PLAN_FIX}"
    );
    Some((reason, body))
}

/// How long a failed Gradle sync waits for jdtls' incompatible-JDK message (sent a few ms later).
const GRADLE_JDK_MESSAGE_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Buildship's log when a Gradle sync fails ("Synchronize project app failed due to an error
/// connecting to the Gradle build.", then the stack trace), as (project, notification body).
/// jdtls logs it below error level, so without this the import fails silently: every Java file
/// shows unresolved types and nothing says why. The deepest `Caused by` is the build's own error.
pub(crate) fn gradle_sync_failure(message: &str) -> Option<(String, String)> {
    let first = message.lines().next()?;
    let (_, rest) = first.split_once("Synchronize project ")?;
    let (project, _) = rest.split_once(" failed due to ")?;
    let cause = message
        .lines()
        .rev()
        .find_map(|l| l.trim_start().strip_prefix("Caused by: "))
        .or_else(|| message.lines().nth(1))
        .map(|l| match l.split_once(": ") {
            // `org.gradle.Some.Exception: what happened` → what happened
            Some((class, text)) if class.contains('.') && !class.contains(char::is_whitespace) => text,
            _ => l,
        })
        .map(str::trim)
        .filter(|c| !c.is_empty() && !c.starts_with("at "));
    const MAX: usize = 500;
    let cause = cause.map(|c| match c.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}…", &c[..end]),
        None => c.to_owned(),
    });
    let body = match cause {
        Some(cause) => format!(
            "Gradle could not sync {project}. Java code insight may not work until the build syncs. Fix the build, then reload the Gradle project. Cause: {cause}"
        ),
        None => format!(
            "Gradle could not sync {project}. Java code insight may not work until the build syncs. Fix the build, then reload the Gradle project."
        ),
    };
    Some((project.to_owned(), body))
}

impl LspManager {
    /// A failed Gradle sync of `project` (see [`gradle_sync_failure`]), shown once. jdtls follows
    /// a sync that failed on an incompatible JDK with "Can't use Java … to import Gradle project
    /// …", which has its own notification with the fix; wait for it so that one is the only one.
    pub(crate) fn report_gradle_sync_failure(&self, (project, body): (String, String)) {
        let Some(me) = self.me.upgrade() else { return };
        self.runtime.spawn(async move {
            tokio::time::sleep(GRADLE_JDK_MESSAGE_WAIT).await;
            if me.shown_message_containing(SERVER, &format!(" to import Gradle project {project}")) {
                return;
            }
            if me.first_message(SERVER, &body) {
                me.sink().emit(ide_core::IdeEvent::Notify {
                    level: ide_core::event::NotifyLevel::Error,
                    title: "Gradle project sync failed".into(),
                    body: Some(body),
                });
            }
        });
    }

    /// JDT LS aborted its import with `message`: when reserved Windows device names
    /// below `root` are the cause, say which (once). The walk runs off the RPC thread.
    pub(crate) fn report_import_failure(&self, root: PathBuf, message: String) {
        let Some(me) = self.me.upgrade() else { return };
        self.runtime.spawn_blocking(move || {
            let Some(body) = reserved_names::import_failure_hint(&root, &message, cfg!(windows)) else { return };
            if me.first_message(SERVER, &body) {
                me.sink().emit(ide_core::IdeEvent::Notify {
                    level: ide_core::event::NotifyLevel::Error,
                    title: "Java project import failed".into(),
                    body: Some(body),
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unresolvable_build_plugin_is_explained() {
        let diagnostic = |severity, message: &str| lsp_types::Diagnostic {
            severity: Some(severity),
            message: message.into(),
            ..Default::default()
        };
        let error = diagnostic(
            lsp_types::DiagnosticSeverity::ERROR,
            "CoreException: Could not calculate build plan: Plugin org.apache.maven.plugins:maven-compiler-plugin:3.13.0 or one of its dependencies could not be resolved: Failure to find org.apache.maven.plugins:maven-compiler-plugin:jar:3.13.0 in https://nexus.corp/repository/public",
        );
        let info = diagnostic(
            lsp_types::DiagnosticSeverity::INFORMATION,
            "Plugin execution not covered by lifecycle configuration",
        );
        let (root, pom) = (Path::new("/w"), Path::new("/w/app/pom.xml"));
        let (plugin, body) = build_plan_failure(pom, root, &[info.clone(), error.clone()]).unwrap();
        assert_eq!(
            plugin,
            "Plugin org.apache.maven.plugins:maven-compiler-plugin:3.13.0 or one of its dependencies could not be resolved"
        );
        assert!(body.starts_with(&format!("app/pom.xml: {plugin}. Java navigation")), "{body}");
        assert!(!body.contains("nexus.corp"));
        assert_eq!(build_plan_failure(pom, root, &[info]), None);
        assert_eq!(build_plan_failure(Path::new("/w/app/src/Main.java"), root, &[error]), None);
    }

    #[test]
    fn a_build_plan_failure_only_logged_is_explained() {
        // m2e's log when `maven-resources-plugin` is missing: no marker on pom.xml.
        let log = "Nov 11, 2026, 9:29:04 PM Failed to configure some Maven project(s)\n\
            org.eclipse.core.runtime.CoreException: Could not calculate build plan: Plugin org.apache.maven.plugins:maven-resources-plugin:3.4.0 or one of its dependencies could not be resolved:\n\
            \tThe following artifacts could not be resolved: org.apache.maven.plugins:maven-resources-plugin:pom:3.4.0 (absent): Could not transfer artifact from/to central (https://nexus.corp/repository/public)\n\
            \tat org.eclipse.m2e.core.internal.project.registry.MavenProjectFacade.lambda$5(MavenProjectFacade.java:550)\n\
            Caused by: org.apache.maven.plugin.PluginResolutionException: Could not calculate build plan: elsewhere";
        let (plugin, body) = logged_build_plan_failure(log).unwrap();
        assert_eq!(
            plugin,
            "Plugin org.apache.maven.plugins:maven-resources-plugin:3.4.0 or one of its dependencies could not be resolved"
        );
        assert!(body.starts_with(&format!("{plugin}. Maven can't build this project")), "{body}");
        assert!(!body.contains("nexus.corp"));
        // Only the message itself counts, not a cause deep in a stack trace.
        assert_eq!(
            logged_build_plan_failure(
                "Errors occurred during the build.\n\tat x\n\tat y\nCaused by: Could not calculate build plan: z"
            ),
            None
        );
    }

    #[test]
    fn a_failed_gradle_sync_is_explained_with_its_root_cause() {
        let log = "Nov 25, 2026, 2:00:14 PM Synchronize project repro failed due to an error connecting to the Gradle build.\n\
            org.gradle.tooling.BuildActionFailureException: The supplied phased action failed with an exception.\n\
            \tat org.gradle.tooling.internal.consumer.connection.PhasedActionAwareConsumerConnection.doRun(PhasedActionAwareConsumerConnection.java:58)\n\
            Caused by: org.gradle.api.plugins.InvalidPluginException: An exception occurred applying plugin request [id: 'war']\n\
            \tat x\n\
            Caused by: java.lang.IllegalArgumentException: Unable to determine constructor argument #2: missing parameter of type IdeArtifactRegistry, or no service of type IdeArtifactRegistry.\n\
            \tat org.gradle.groovy.scripts.DefaultScript.apply(DefaultScript.java:133)\n\
            \t... 12 more";
        let (project, body) = gradle_sync_failure(log).unwrap();
        assert_eq!(project, "repro");
        assert_eq!(
            body,
            "Gradle could not sync repro. Java code insight may not work until the build syncs. Fix the build, then reload the Gradle project. \
            Cause: Unable to determine constructor argument #2: missing parameter of type IdeArtifactRegistry, or no service of type IdeArtifactRegistry."
        );

        // Without a `Caused by`, the logged exception's own message.
        let (_, body) = gradle_sync_failure(
            "Synchronize project app failed due to an error in the referenced Gradle build.\n\
            org.gradle.tooling.BuildException: Could not run build action.\n\tat y",
        )
        .unwrap();
        assert!(body.ends_with(" Cause: Could not run build action."), "{body}");

        // A cause that is a plain sentence keeps its colons.
        let (_, body) = gradle_sync_failure(
            "Synchronize project app failed due to an error connecting to the Gradle build.\nx\nCaused by: Build failed: see above",
        )
        .unwrap();
        assert!(body.ends_with(" Cause: Build failed: see above"), "{body}");

        assert_eq!(gradle_sync_failure("Synchronizing projects\nCaused by: x.Y: z"), None);
        assert_eq!(gradle_sync_failure("Failed to configure some Maven project(s)"), None);
    }

    #[test]
    fn run_without_an_editor_discovers_a_trigger_inside_its_source_roots() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/demo/engine")).unwrap();
        let file = dir.path().join("src/demo/engine/Main.java");
        std::fs::write(&file, "package demo.engine; public class Main {}").unwrap();
        assert_eq!(source_trigger(dir.path(), &[json!("generated"), json!("src")]), Some(file));
        assert_eq!(source_trigger(dir.path(), &[json!("tests")]), None);
    }

    #[tokio::test]
    async fn cancellation_ends_a_pending_wait() {
        let cancel = CancellationToken::new();
        let waiting = cancellable_wait(&cancel, std::future::pending::<()>());
        let cancelling = async {
            tokio::task::yield_now().await;
            cancel.cancel();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(1), async { tokio::join!(waiting, cancelling) })
            .await
            .expect("cancelled wait must finish");
        assert_eq!(result.unwrap_err().kind, ErrorKind::Cancelled);
    }

    #[test]
    fn compiler_defaults_require_redirected_metadata_and_respect_server_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("compiler defaults 测试.prefs");
        std::fs::write(&file, format!("{}=warning\n{}=ignore\nother=error\n", ACCESS_OPTIONS[0], ACCESS_OPTIONS[1]))
            .unwrap();
        let mut cfg: ide_language::LanguageServerConfig = toml::from_str("name = 'jdtls'\ncommand = 'jdtls'").unwrap();
        let with_url = |cfg: &mut ide_language::LanguageServerConfig, url: String| {
            cfg.initialization_options =
                Some(toml::Value::try_from(json!({"settings": {"java": {"settings": {"url": url}}}})).unwrap());
        };
        with_url(&mut cfg, crate::uri::path_to_uri_string(&file));
        assert_eq!(compiler_defaults(&cfg), json!({}));
        for prefix in ["", "--jvm-arg="] {
            cfg.args = vec![format!("{prefix}-Djava.import.generatesMetadataFilesAtProjectRoot=false")];
            assert_eq!(compiler_defaults(&cfg), json!({ACCESS_OPTIONS[0]: "warning", ACCESS_OPTIONS[1]: "ignore"}));
        }
        with_url(&mut cfg, file.to_string_lossy().into_owned());
        assert_eq!(
            compiler_defaults(&cfg),
            json!({ACCESS_OPTIONS[0]: "warning", ACCESS_OPTIONS[1]: "ignore"}),
            "a path"
        );
        cfg.args.push("--jvm-arg=-Djava.import.generatesMetadataFilesAtProjectRoot=true".into());
        assert_eq!(compiler_defaults(&cfg), json!({}), "the final JVM property wins");
        cfg.args.pop();
        cfg.settings = Some(json!({"java": {"settings": {"url": "https://example.invalid/custom.prefs"}}}));
        assert_eq!(compiler_defaults(&cfg), json!({}), "explicit server settings win");
    }

    #[test]
    fn project_settings_are_never_updated_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(!cache_owned_maven_settings(root));
        std::fs::write(root.join("pom.xml"), "<project/>").unwrap();
        assert!(cache_owned_maven_settings(root));
        let lsp_uri = crate::uri::path_to_uri_string(root);
        let java_uri = lsp_uri.replacen("file://", "file:", 1);
        for uri in [lsp_uri, java_uri] {
            assert_eq!(crate::uri::uri_to_path(&uri).as_deref(), Some(root));
            assert!(cache_owned_maven_settings(&crate::uri::uri_to_path(&uri).unwrap()));
        }
        std::fs::create_dir(root.join(".settings")).unwrap();
        assert!(!cache_owned_maven_settings(root), "even unrelated Eclipse settings belong to the project");
        let prefs = root.join(".settings/org.eclipse.jdt.core.prefs");
        std::fs::write(&prefs, format!("{}=error\n", ACCESS_OPTIONS[0])).unwrap();
        assert!(!cache_owned_maven_settings(root));
        assert_eq!(std::fs::read_to_string(prefs).unwrap(), format!("{}=error\n", ACCESS_OPTIONS[0]));
    }

    struct RefreshHold {
        entered: std::sync::atomic::AtomicBool,
        open: std::sync::atomic::AtomicBool,
    }

    impl RefreshHold {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                entered: std::sync::atomic::AtomicBool::new(false),
                open: std::sync::atomic::AtomicBool::new(false),
            })
        }

        fn hold(&self) {
            self.entered.store(true, std::sync::atomic::Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(30);
            while !self.open.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        fn entered(&self) -> bool {
            self.entered.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn open(&self) {
            self.open.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    struct RefreshRecorder {
        uris: std::sync::Mutex<Vec<String>>,
        hold_first: Option<Arc<RefreshHold>>,
        held: std::sync::atomic::AtomicBool,
    }

    impl ide_jsonrpc::Handler for RefreshRecorder {
        fn on_notification(&self, _: &str, _: Value) {}

        fn on_request(&self, method: &str, params: Value) -> Result<Value, (i64, String)> {
            if method == "workspace/executeCommand" && params["command"] == "java.project.refreshDiagnostics" {
                if let Some(uri) = params["arguments"][0].as_str() {
                    self.uris.lock().unwrap().push(uri.to_owned());
                }
                if let Some(hold) = &self.hold_first
                    && !self.held.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    hold.hold();
                }
            }
            Ok(Value::Null)
        }
    }

    struct RefreshHarness {
        _dir: tempfile::TempDir,
        mgr: Arc<crate::LspManager>,
        server: Arc<Server>,
        generation: u64,
        run: Running,
        recorder: Arc<RefreshRecorder>,
        _server_peer: ide_jsonrpc::Peer,
    }

    fn start_refresh_harness(hold_first: Option<Arc<RefreshHold>>) -> RefreshHarness {
        let dir = tempfile::tempdir().unwrap();
        let mgr = crate::LspManager::new(
            dir.path().to_owned(),
            Arc::new(ide_language::LanguageRegistry::load(None).unwrap()),
            Arc::new(|_: ide_core::IdeEvent| {}),
        );
        let cfg: ide_language::LanguageServerConfig = toml::from_str("name = \"jdtls\"\ncommand = \"jdtls\"").unwrap();
        let server = Arc::new(Server::new(cfg, dir.path().to_owned(), LanguageId::new("java")));
        let recorder = Arc::new(RefreshRecorder {
            uris: std::sync::Mutex::new(Vec::new()),
            hold_first,
            held: std::sync::atomic::AtomicBool::new(false),
        });
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        let (sr, sw) = tokio::io::split(server_io);
        let server_peer = ide_jsonrpc::Peer::connect(sr, sw, recorder.clone());
        let (cr, cw) = tokio::io::split(client_io);
        let client = ide_jsonrpc::Peer::connect(cr, cw, Arc::new(ide_jsonrpc::NoopHandler));
        let generation = server.begin_start().unwrap();
        let run = Running {
            generation,
            peer: client,
            caps: Arc::new(parking_lot::RwLock::new(crate::caps::ServerCaps::parse(json!({})))),
            watchers: Default::default(),
            documents: Default::default(),
        };
        assert!(server.mark_ready(generation, run.clone()));
        RefreshHarness { _dir: dir, mgr, server, generation, run, recorder, _server_peer: server_peer }
    }

    fn closed_java_error(path: PathBuf) -> (PathBuf, lsp::Diagnostic) {
        (
            path,
            lsp::Diagnostic {
                severity: Some(lsp::DiagnosticSeverity::ERROR),
                message: "stale".into(),
                ..Default::default()
            },
        )
    }

    async fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(Instant::now() < deadline, "condition not reached in time");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn closed_java_refresh_stops_when_the_generation_is_retired() {
        let hold = RefreshHold::new();
        let h = start_refresh_harness(Some(hold.clone()));
        for i in 0..3 {
            let (path, diag) = closed_java_error(h._dir.path().join(format!("Closed{i}.java")));
            h.server.set_diagnostics(path, vec![diag]);
        }
        let refresh = {
            let mgr = h.mgr.clone();
            let server = h.server.clone();
            let run = h.run.clone();
            let generation = h.generation;
            tokio::spawn(async move { mgr.refresh_java_diagnostics(&server, &run, generation, true).await })
        };
        wait_until(|| hold.entered()).await;
        let sink: ide_core::SharedSink = Arc::new(|_: ide_core::IdeEvent| {});
        h.server.on_closed(h.generation, &sink, None);
        hold.open();
        refresh.await.unwrap();
        assert_eq!(
            h.recorder.uris.lock().unwrap().len(),
            1,
            "a retired generation must not refresh the remaining closed files"
        );
    }

    #[tokio::test]
    async fn closed_java_refresh_takes_files_with_errors_first() {
        let h = start_refresh_harness(None);
        let (warned, mut warning) = closed_java_error(h._dir.path().join("A.java"));
        warning.severity = Some(lsp::DiagnosticSeverity::WARNING);
        h.server.set_diagnostics(warned.clone(), vec![warning]);
        for name in ["B.java", "C.java"] {
            let (path, diag) = closed_java_error(h._dir.path().join(name));
            h.server.set_diagnostics(path, vec![diag]);
        }
        h.mgr.refresh_java_diagnostics(&h.server, &h.run, h.generation, true).await;
        let refreshed = h.recorder.uris.lock().unwrap().clone();
        assert_eq!(refreshed.len(), 3, "{refreshed:?}");
        assert_eq!(refreshed[2], crate::uri::path_to_uri_string(&warned), "{refreshed:?}");
    }
}
