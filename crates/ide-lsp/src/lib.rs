//! Language server manager.
//!
//! Servers start lazily per `(server name, workspace root)` when a document of
//! a matching language opens. Several servers may serve one language (e.g.
//! `vtsls` + `eslint`); results are merged. Every request takes positions in
//! IDE coordinates (UTF-16, 0-based) and returns IDE types from [`types`],
//! never `lsp-types`, so the IPC surface stays stable.

mod caps;
mod convert;
mod doc_selectors;
mod external_project;
mod file_ops;
mod file_watch;
mod handler;
mod java_build_coordinator;
pub(crate) mod java_project;
pub mod jdtls;
mod launch;
mod library_source;
mod loading;
mod pull;
mod scope;
mod server;
mod server_log;
mod snapshot;
mod tcp;
mod text;
mod ts_ancestor_modules;
mod tsserver_bridge;
pub mod types;
mod uri;
mod virtual_doc;
mod watched_hold;
mod xml_catalog;
mod xml_comment;

pub(crate) use external_project::ScriptLibraries;
pub(crate) use java_build_coordinator::JavaBuildCoordinator;
pub use launch::{LaunchError, Launcher, ProcessLauncher};
pub(crate) use scope::CandidateFn;
pub use scope::{CandidateFiles, CandidateQuery};
pub use server_log::set_server_log_dir;
pub use uri::{path_to_uri_string, uri_to_path};

use caps::{ServerCaps, SyncKind};
use convert::{Conv, lsp_range};
use futures::FutureExt;
use futures::future::join_all;
use ide_core::error::ErrorKind;
use ide_core::{
    CancellationToken, DocId, IdeError, IdeResult, LanguageId, Location, OutlineItem, Pos, Range, SharedSink,
};
use ide_jsonrpc::RpcError;
use ide_language::{LanguageRegistry, LanguageServerConfig};
use ide_text::AppliedChange;
use lsp_types as lsp;
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use server::{Conn, Running, Server};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;
use text::{DocText, Encoding};
use types::*;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const LONG_TIMEOUT: Duration = Duration::from_secs(30);

fn did_change_content(
    sync: SyncKind,
    in_sync: bool,
    key: u8,
    events: &HashMap<u8, Vec<Value>>,
    full: &OnceLock<Value>,
    text: &str,
) -> Value {
    if !in_sync || sync == SyncKind::Full {
        full.get_or_init(|| json!([{ "text": text }])).clone()
    } else {
        Value::Array(events.get(&key).cloned().unwrap_or_default())
    }
}

/// How long a server may take to answer `initialize`. Some import the whole
/// build there (kotlin-lsp, jdtls on a large Gradle project) and need minutes
/// on a cold start; the status shows "starting" meanwhile, and a crash still
/// ends the wait at once.
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a request waits for a server that is still initializing.
const START_WAIT: Duration = Duration::from_secs(10);

/// Adjusts a server's configuration (env, initialization options) from user
/// settings before each launch; receives the server's workspace root.
pub(crate) type ConfigFn = dyn Fn(&mut LanguageServerConfig, &Path) + Send + Sync;
pub(crate) type ConfigHook = Arc<ConfigFn>;
/// Prepares dependencies on a blocking worker immediately before launching an installed server.
pub(crate) type PrepareFn = dyn Fn(&LanguageServerConfig, &Path, &CancellationToken) + Send + Sync;
/// The servers a language uses, from its definition's list (user settings
/// disable some and add others).
pub(crate) type ServersFn = dyn Fn(&LanguageId, &[LanguageServerConfig]) -> Vec<LanguageServerConfig> + Send + Sync;
/// Whether language servers may see a file edited without a project.
pub(crate) type FileTrustFn = dyn Fn(&Path) -> bool + Send + Sync;
type JdtRecoveryFn = dyn Fn(DocId, VirtualDocumentContent, &dyn Fn() -> bool) + Send + Sync;

struct Attached {
    server: Arc<Server>,
    /// Instance generation the document was `didOpen`ed on, if any.
    opened_gen: Option<u64>,
}

/// Marks a file as having a revision request in flight, whatever way that
/// request ends (including cancellation). The file, not one document, is what
/// the server and the swap belong to.
struct RevisionBusy<'a> {
    lsp: &'a LspManager,
    path: PathBuf,
}

impl Drop for RevisionBusy<'_> {
    fn drop(&mut self) {
        let mut busy = self.lsp.revision_busy.lock();
        match busy.get_mut(&self.path) {
            Some(n) if *n > 1 => *n -= 1,
            _ => {
                busy.remove(&self.path);
            }
        }
    }
}

/// A document whose text the server currently holds as a Git revision's.
struct SwappedRevision {
    /// The working copy's text, to put back when it is needed again.
    text: Arc<DocText>,
}

/// The versions one file has been sent at. The servers keep a counter of their
/// own: a revision swap moves it on without the editor's documents moving, so
/// `offset` is what the servers are ahead of the editor by.
struct ServedVersions {
    /// The last version the servers have seen for the file.
    last: i32,
    /// The servers' version minus the editor's, kept until the file closes.
    offset: i32,
}

struct DocState {
    path: PathBuf,
    /// `path` with links resolved, to recognise a document under another name.
    canonical: PathBuf,
    uri: lsp::Uri,
    language: LanguageId,
    version: i32,
    text: Arc<DocText>,
    servers: Vec<Attached>,
    /// The `textDocument/documentSymbol` request in flight for the current text, joined by every
    /// caller: the outline, Code Vision, gutter markers and Next Method each ask after an edit.
    symbols: Option<SymbolsRequest>,
    /// The Dart server's closing labels for the current text; dropped on the next change.
    /// The last semantic tokens a server sent with a `resultId`, to ask it for a delta next.
    semantic_tokens: Option<SemanticTokensResult>,
    /// The server instance whose whole-file semantic tokens failed for this document (gopls refuses
    /// files over 100 KB): until it restarts, the editor asks it for the visible ranges instead.
    semantic_by_range: Option<(ide_core::ServerId, u64)>,
}

/// Builds full-text `didChange` notifications for every server that has `d`
/// open. Sending them is deliberately left to the caller, outside the `docs`
/// lock: a slow server pipe must not stall every document operation.
fn full_text_notifications(d: &DocState, text: &str) -> Vec<(Arc<Server>, Running, Value)> {
    let mut out = Vec::new();
    for a in &d.servers {
        let Some(run) = a.server.running() else { continue };
        if a.opened_gen != Some(run.generation) || run.caps.read().sync == SyncKind::None {
            continue;
        }
        out.push((
            a.server.clone(),
            run,
            json!({
                "textDocument": { "uri": d.uri, "version": d.version },
                "contentChanges": [{ "text": text }],
            }),
        ));
    }
    out
}

fn send_full_texts(notifications: Vec<(Arc<Server>, Running, Value)>) {
    for (server, run, params) in notifications {
        if let Err(e) = run.peer.notify("textDocument/didChange", params) {
            tracing::debug!("{}: didChange (revision): {e}", server.name);
        }
    }
}

struct SemanticTokensResult {
    server: ide_core::ServerId,
    generation: u64,
    result_id: String,
    /// The server's relative encoding, which its delta edits index into.
    data: Arc<Vec<i64>>,
}

/// The `data` of a `SemanticTokens` answer.
fn semantic_token_array(v: &Value) -> Option<Vec<i64>> {
    Some(v.get("data")?.as_array()?.iter().map(|n| n.as_i64().unwrap_or(0)).collect())
}

type SymbolsAnswer = IdeResult<Option<Vec<OutlineItem>>>;
type SharedSymbols = futures::future::Shared<futures::future::BoxFuture<'static, SymbolsAnswer>>;

struct SymbolsRequest {
    version: i32,
    /// The instances asked; a restart or another server becoming ready asks again.
    servers: Vec<(ide_core::ServerId, u64)>,
    /// Weak: when every caller gives up, the request is dropped (and cancelled) as before.
    answer: futures::future::WeakShared<futures::future::BoxFuture<'static, SymbolsAnswer>>,
}

impl DocState {
    fn orphaned_jdt(&self, registered: &[Arc<Server>]) -> bool {
        // An ordinary restart retains the provider's identity. An unlisted
        // instance or one that gave up needs a fresh source before reattachment.
        virtual_doc::scheme(self.uri.as_str()) == "jdt"
            && !self.servers.iter().any(|a| registered.iter().any(|s| s.id == a.server.id) && !a.server.cannot_start())
    }

    fn jdt_provider(&self) -> Option<Arc<Server>> {
        self.servers.first().filter(|_| virtual_doc::scheme(self.uri.as_str()) == "jdt").map(|a| a.server.clone())
    }

    /// `language_id`: what the receiving server knows the document's language as.
    fn did_open_params(&self, language_id: &str) -> Value {
        json!({
            "textDocument": {
                "uri": self.uri,
                "languageId": language_id,
                "version": self.version,
                "text": self.text.as_str(),
            }
        })
    }
}

/// A server instance a request can be sent to.
#[derive(Clone)]
struct Target {
    server: Arc<Server>,
    run: Running,
}

impl Target {
    /// A target not tied to one document.
    fn new(server: Arc<Server>, run: Running) -> Self {
        Self { server, run }
    }
    fn enc(&self) -> Encoding {
        self.run.caps.read().encoding
    }
    fn caps(&self) -> parking_lot::RwLockReadGuard<'_, ServerCaps> {
        self.run.caps.read()
    }
}

struct DocSnap {
    version: i32,
    path: PathBuf,
    uri: lsp::Uri,
    language: LanguageId,
    text: Arc<DocText>,
    servers: Vec<Arc<Server>>,
}

impl DocSnap {
    fn ident(&self) -> Value {
        json!({ "uri": self.uri })
    }
    fn position(&self, t: &Target, pos: Pos) -> lsp::Position {
        self.text.ide_to_lsp(t.enc(), pos)
    }
    fn range(&self, t: &Target, r: Range) -> lsp::Range {
        lsp_range(&self.text, t.enc(), r)
    }
    fn pos_params(&self, t: &Target, pos: Pos) -> Value {
        json!({ "textDocument": self.ident(), "position": self.position(t, pos) })
    }
}

/// Receives the folders outside the project that servers want watched.
pub(crate) type WatchRootsFn = dyn Fn(Vec<PathBuf>) + Send + Sync;

pub(crate) type JdtlsSharedFn = dyn Fn() -> bool + Send + Sync;

/// Returns the active UI locale setting (`appearance.locale`, e.g. `"zh"` or `"en"`).
pub(crate) type LocaleFn = dyn Fn() -> String + Send + Sync;

/// Maps OpenIDEA's `appearance.locale` setting to an IETF BCP 47 tag for LSP `initialize.locale`.
/// Matches `LOCALES` in `src/platform/i18n.ts`; explicit BCP 47 tags pass through normalized,
/// while empty / `system` / `auto` fall back to `"en"`.
pub(crate) fn lsp_locale(setting: &str) -> String {
    let trimmed = setting.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("system") || trimmed.eq_ignore_ascii_case("auto") {
        return "en".into();
    }
    let normalized = trimmed.replace('_', "-");
    match normalized.to_ascii_lowercase().as_str() {
        "en" => "en".into(),
        "zh" => "zh-CN".into(),
        "zh-tw" => "zh-TW".into(),
        "ko" => "ko".into(),
        "fr" => "fr".into(),
        "pl" => "pl".into(),
        "pt" => "pt-BR".into(),
        "es" => "es-MX".into(),
        "tr" => "tr-TR".into(),
        "ru" => "ru".into(),
        _ => normalized,
    }
}

#[derive(Default)]
struct JdtlsWorkspace {
    initialized: bool,
    shared: bool,
    roots: Vec<PathBuf>,
    transitioning: bool,
}

/// The linked builds one java-analyzer serves: a single one keeps its own server.
fn shared_builds(linked: &[PathBuf]) -> &[PathBuf] {
    if linked.len() >= 2 { linked } else { &[] }
}

fn is_local_jdtls(config: &LanguageServerConfig) -> bool {
    config.name == "jdtls"
}

/// How long `shutdown` + `exit` may take before the server is killed. jdtls saves its Eclipse
/// workspace on shutdown, which takes seconds for a large multi-module project; killed first, it
/// refreshes and rebuilds the whole workspace on the next start.
fn graceful_stop_budget(config: &LanguageServerConfig) -> Duration {
    Duration::from_secs(if is_local_jdtls(config) { 8 } else { 3 })
}

/// See [`LspManager::hold_watched_files`].
pub struct WatchedFilesHold<'a>(&'a LspManager);

impl Drop for WatchedFilesHold<'_> {
    fn drop(&mut self) {
        self.0.watched_hold.release(self.0);
    }
}

pub struct LspManager {
    me: Weak<LspManager>,
    project_root: PathBuf,
    content_roots: RwLock<Vec<PathBuf>>,
    /// Maven projects linked from outside `project_root`. jdtls scans them as extra
    /// workspace folders; `projectConfigurations` stays unset so the opened root is
    /// still discovered automatically.
    jdtls_import_roots: RwLock<Vec<PathBuf>>,
    /// Folders of Maven or Gradle builds inside `project_root` (canonical). Two or more
    /// independent builds share one java-analyzer at the opened
    /// root, so navigation between them reaches workspace sources, not library copies.
    linked_build_roots: RwLock<Vec<PathBuf>>,
    /// Set but not applied yet ([`Self::apply_linked_build_roots`]).
    next_linked_build_roots: Mutex<Option<Vec<PathBuf>>>,
    java_build_exclusions: RwLock<ide_vfs::ExcludeMatcher>,
    /// Those of [`Self::java_workspace_projects`] with a `pom.xml` at their top, when there are two
    /// or more: they share one java-analyzer at the window's root, which imports each of them as a
    /// workspace folder. Empty otherwise.
    java_workspace_members: RwLock<Vec<PathBuf>>,
    languages: Arc<LanguageRegistry>,
    sink: SharedSink,
    launcher: Arc<dyn Launcher>,
    runtime: tokio::runtime::Handle,
    servers: Mutex<Vec<Arc<Server>>>,
    docs: Mutex<HashMap<DocId, DocState>>,
    /// Documents whose text is currently a Git revision's, so the working copy
    /// can be put back when a request or edit needs it again.
    swapped: Mutex<HashMap<PathBuf, SwappedRevision>>,
    /// The versions the servers hold for a file. Two documents can share one
    /// file (an editor tab and a diff pane) while the server keeps a single
    /// counter: every change we send goes through this one.
    served: Mutex<HashMap<PathBuf, ServedVersions>>,
    /// Files with a revision request in flight: the swap must survive the
    /// request, even when it comes from another document of the same file.
    revision_busy: Mutex<HashMap<PathBuf, usize>>,
    /// The last version a file was sent at with a revision's text: a late report
    /// for it describes the revision, not the working copy.
    revision_versions: Mutex<HashMap<PathBuf, i32>>,
    config_hook: RwLock<Option<ConfigHook>>,
    prepare_hook: RwLock<Option<Arc<PrepareFn>>>,
    servers_hook: RwLock<Option<Arc<ServersFn>>>,
    candidates_hook: RwLock<Option<Arc<CandidateFn>>>,
    excludes_hook: RwLock<Option<Arc<external_project::ExcludesFn>>>,
    /// Script libraries by contributor ([`Self::set_script_libraries`]).
    script_libraries: Mutex<BTreeMap<String, ScriptLibraries>>,
    watch_roots_hook: RwLock<Option<Arc<WatchRootsFn>>>,
    jdtls_shared_hook: RwLock<Option<Arc<JdtlsSharedFn>>>,
    locale_hook: RwLock<Option<Arc<LocaleFn>>>,
    jdtls_workspace: Mutex<JdtlsWorkspace>,
    java_build_coordinator: RwLock<Arc<JavaBuildCoordinator>>,
    reconfigure_lock: tokio::sync::Mutex<()>,
    shutting_down: AtomicBool,
    execution_allowed: AtomicBool,
    /// Set for a window editing loose files; see [`LspManager::set_loose_files`].
    loose_files: RwLock<Option<Arc<FileTrustFn>>>,
    configuration_cache: Arc<Mutex<jdtls::configuration::ConfigurationCache>>,
    /// `window/showMessage` texts already surfaced; servers repeat them on every restart/reconfigure.
    shown_messages: Mutex<HashSet<(String, String)>>,
    /// rust-analyzer's watched-file notifications, held for the VCS commands rewriting the working tree.
    watched_hold: watched_hold::Held<LspManager>,
    /// Virtual (non-`file:`) URIs a server returned, by the server that owns them.
    virtual_origins: Mutex<HashMap<String, ide_core::ServerId>>,
    /// The provider of the last cached text for each `jdt:` URI.
    jdt_text_servers: Mutex<HashMap<String, ide_core::ServerId>>,
    /// Contents fetched for virtual URIs.
    virtual_docs: Mutex<HashMap<String, VirtualDocumentContent>>,
    /// Modification time of the archive behind a cached library class, so a jar
    /// replaced in place (a SNAPSHOT installed again) is read again.
    virtual_stamps: Mutex<HashMap<String, virtual_doc::ArchiveStamp>>,
    jdt_recovery_hook: RwLock<Option<Arc<JdtRecoveryFn>>>,
    jdt_recovery: tokio::sync::Mutex<()>,
    /// Orders opening, closing and moving documents between servers.
    attach_gate: Mutex<()>,
    /// Source archives attached via `java-analyzer/attachSources`, replayed after a server restart.
    attached_java_sources: Mutex<HashMap<PathBuf, PathBuf>>,
    java_classpath_revision: std::sync::atomic::AtomicU64,
    /// Called on a blocking worker when replayed Java source attachments rewrote stubs on disk.
    java_sources_replayed_hook: RwLock<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// How long a server keeps running with no open document.
    idle_stop: RwLock<Duration>,
    /// When each server without documents was last used.
    idle_since: Mutex<HashMap<ide_core::ServerId, std::time::Instant>>,
}

const IDLE_STOP: Duration = Duration::from_secs(3 * 60);

/// Fetched virtual documents kept before the cache is reset.
const VIRTUAL_CACHE_LIMIT: usize = 256;

fn runtime_handle() -> tokio::runtime::Handle {
    static FALLBACK: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    tokio::runtime::Handle::try_current().unwrap_or_else(|_| {
        FALLBACK
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("ide-lsp")
                    .enable_all()
                    .build()
                    .expect("build ide-lsp runtime")
            })
            .handle()
            .clone()
    })
}

fn goto_is_empty(r: &Option<lsp::GotoDefinitionResponse>) -> bool {
    match r {
        None => true,
        Some(lsp::GotoDefinitionResponse::Scalar(_)) => false,
        Some(lsp::GotoDefinitionResponse::Array(v)) => v.is_empty(),
        Some(lsp::GotoDefinitionResponse::Link(v)) => v.is_empty(),
    }
}

/// Whether every target of `r` lies in `uri`, the document asked about. While its semantic
/// server loads, vtsls answers from a single-file syntax server: a name imported from another
/// module (`import { getValue } from './lib'`) leads to its own import. Such an answer counts as
/// incomplete, so it is asked again once loading ends; afterwards a same-file answer is final.
fn goto_only_in(r: &Option<lsp::GotoDefinitionResponse>, uri: &lsp::Uri) -> bool {
    let own = |target: &lsp::Uri| target == uri || uri::uri_to_path(target.as_str()) == uri::uri_to_path(uri.as_str());
    match r {
        None => false,
        Some(lsp::GotoDefinitionResponse::Scalar(l)) => own(&l.uri),
        Some(lsp::GotoDefinitionResponse::Array(v)) => !v.is_empty() && v.iter().all(|l| own(&l.uri)),
        Some(lsp::GotoDefinitionResponse::Link(v)) => !v.is_empty() && v.iter().all(|l| own(&l.target_uri)),
    }
}

/// Whether the caret is on the method name of a Java method reference (`Type::method`).
/// A method reference can name a functional interface's method through JDT's selection-based
/// definition when the referenced method is inherited, so ask the AST binding command instead.
fn java_method_reference_at(text: &DocText, pos: Pos) -> bool {
    let line = text.line(pos.line as usize);
    let mut utf16 = 0u32;
    let mut at = line.len();
    for (i, c) in line.char_indices() {
        if utf16 >= pos.col {
            at = i;
            break;
        }
        utf16 += c.len_utf16() as u32;
    }
    let before = line[..at].trim_end();
    let Some(colon) = before.rfind("::") else { return false };
    before[colon + 2..].trim_start().chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

const TIMED_OUT: &str = " timed out";

fn rpc_err(server: &str, method: &str, e: RpcError) -> IdeError {
    match e {
        RpcError::Cancelled => IdeError::cancelled(),
        RpcError::Server { code, .. } if code == ide_jsonrpc::codes::CONTENT_MODIFIED => IdeError::cancelled(),
        RpcError::Closed => IdeError::unavailable(format!("{server} is not running")),
        RpcError::Timeout => IdeError::new(ErrorKind::Protocol, format!("{server}: {method}{TIMED_OUT}")),
        RpcError::Server { message, .. } => IdeError::new(ErrorKind::Protocol, format!("{server}: {message}")),
        RpcError::Protocol(m) => IdeError::new(ErrorKind::Protocol, format!("{server}: {m}")),
    }
}

/// Sends the user's `didOpen` for `path`, closing a transient copy of the file
/// first (one a references search opened).
fn user_did_open(server: &Server, run: &Running, path: &Path, uri: &lsp::Uri, params: Value) {
    if server.take_transient(path, run.generation)
        && let Err(e) = run.peer.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri } }))
    {
        tracing::debug!("{}: didClose: {e}", server.name);
    }
    if let Err(e) = run.peer.notify("textDocument/didOpen", params) {
        tracing::debug!("{}: didOpen: {e}", server.name);
    }
}

fn unsupported(servers: &[Arc<Server>], feature: &str) -> IdeError {
    let running: Vec<&str> = servers.iter().filter(|s| s.running().is_some()).map(|s| s.name.as_str()).collect();
    if running.is_empty() {
        IdeError::unavailable(format!("no running language server supports {feature}"))
    } else {
        let servers = running.join(", ");
        IdeError::unavailable(format!("{servers} doesn't support {feature}"))
    }
}

/// Folds per-server results: any success wins over errors; errors surface only
/// when every server failed (cancellation first).
struct Outcome<T> {
    value: Option<T>,
    error: Option<IdeError>,
}

impl<T> Outcome<T> {
    fn new() -> Self {
        Self { value: None, error: None }
    }
    fn fail(&mut self, e: IdeError) {
        if e.kind == ErrorKind::Cancelled || self.error.is_none() {
            self.error = Some(e);
        }
    }
    fn finish(self, empty: T) -> IdeResult<T> {
        match (self.value, self.error) {
            (Some(v), _) => Ok(v),
            (None, Some(e)) => Err(e),
            (None, None) => Ok(empty),
        }
    }
}

/// How often a semantic tokens, inlay hints or code lens request the server withdrew
/// (`ContentModified`) is asked again, and the pause between.
const STALE_RETRIES: u32 = 2;
const STALE_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

/// How a virtual document's content was decoded, and whether it can be
/// re-decoded ("Reload with Encoding").
struct Decoding {
    encoding: String,
    has_bom: bool,
    can_reload: bool,
}

/// A virtual document and the JDT server that supplied this copy of its text.
#[derive(Clone, Debug)]
pub struct VirtualDocumentContent {
    pub document: VirtualDocument,
    pub provider: Option<ide_core::ServerId>,
}

enum VirtualTextOrigin<'a> {
    Server(Option<ide_core::ServerId>),
    Jdt { target: &'a Target, replace: bool },
}

impl Decoding {
    /// Text the server decoded itself: no raw bytes here to re-read.
    fn server_text() -> Self {
        Decoding { encoding: "utf-8".into(), has_bom: false, can_reload: false }
    }
}

/// jdtls' source attachment of a `jdt:` class (`java.project.resolveSourceAttachment`).
struct SourceAttachment {
    path: Option<String>,
    encoding: Option<String>,
    can_edit_encoding: bool,
}

/// Reads a `jar:` document's source: an entry as is, a class from the sources
/// jar next to its binary. `encoding` decodes with it instead of detecting.
fn read_jar_source(uri: &str, encoding: Option<&str>) -> Option<(String, ide_vfs::LoadedText)> {
    match library_source::parse(uri) {
        Some(e) if !e.entry.ends_with(".class") => {
            library_source::read_entry(&e.jar, &e.entry, encoding).map(|loaded| (e.entry, loaded))
        }
        Some(_) => library_source::class_source(uri, encoding)
            .and_then(|(source, loaded)| Some((library_source::parse(&source)?.entry, loaded))),
        None => None,
    }
}

/// Library classes in `jar:` targets (the official Kotlin LSP) go to their source
/// in the artifact's sources jar when it is cached, at the declaration of the
/// name navigated from; [`LspManager::virtual_document`] serves it.
async fn library_sources(snap: &DocSnap, root: &Path, pos: Pos, locs: Vec<Location>) -> Vec<Location> {
    let jar_class = |u: &str| u.starts_with("jar:") && u.ends_with(".class");
    // The path names the class's source file (`Db.kt`); the handle in the query, the class.
    let jdt_class = |u: &str| u.starts_with("jdt://contents/") && u.contains(".class");
    if !locs.iter().any(|l| l.uri.as_deref().is_some_and(|u| jar_class(u) || jdt_class(u))) {
        return locs;
    }
    let name = library_source::identifier_at(snap.text.line(pos.line as usize), pos.col).map(str::to_owned);
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        locs.into_iter()
            .map(|loc| {
                // A class JDT finds in a project's class folder (Kotlin compiled for Java code):
                // the project's source file, not the decompiled class.
                if let Some(uri) = loc.uri.as_deref().filter(|u| jdt_class(u)) {
                    let source = library_source::folder_class(uri)
                        .and_then(|(package, class)| library_source::project_class_source(&root, &package, &class));
                    let Some(source) = source else { return loc };
                    let range = name
                        .as_deref()
                        .zip(std::fs::read_to_string(&source).ok())
                        .map(|(n, text)| library_source::declaration_range(&text, n))
                        .unwrap_or_default();
                    return Location { path: source.into(), range, uri: None };
                }
                let Some(uri) = loc.uri.as_deref().filter(|u| jar_class(u)) else {
                    return loc;
                };
                let Some((source, loaded)) = library_source::class_source(uri, None) else { return loc };
                let range =
                    name.as_deref().map(|n| library_source::declaration_range(&loaded.text, n)).unwrap_or_default();
                Location { path: source.clone().into(), range, uri: Some(source) }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

fn goto_method(kind: GotoKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        GotoKind::Definition => ("textDocument/definition", "definitionProvider", "go to definition"),
        GotoKind::Declaration => ("textDocument/declaration", "declarationProvider", "go to declaration"),
        GotoKind::TypeDefinition => ("textDocument/typeDefinition", "typeDefinitionProvider", "go to type definition"),
    }
}

impl LspManager {
    pub fn new(project_root: PathBuf, languages: Arc<LanguageRegistry>, sink: SharedSink) -> Arc<Self> {
        Self::with_launcher(project_root, languages, sink, Arc::new(ProcessLauncher))
    }

    /// Like [`LspManager::new`] with a custom way of starting servers (tests, remote setups).
    pub fn with_launcher(
        project_root: PathBuf,
        languages: Arc<LanguageRegistry>,
        sink: SharedSink,
        launcher: Arc<dyn Launcher>,
    ) -> Arc<Self> {
        Arc::<Self>::new_cyclic(|me| Self {
            me: me.clone(),
            project_root,
            content_roots: RwLock::new(Vec::new()),
            jdtls_import_roots: RwLock::new(Vec::new()),
            linked_build_roots: RwLock::new(Vec::new()),
            next_linked_build_roots: Mutex::new(None),
            java_build_exclusions: RwLock::new(ide_vfs::ExcludeMatcher::new(&[])),
            java_workspace_members: RwLock::new(Vec::new()),
            languages,
            sink,
            launcher,
            runtime: runtime_handle(),
            servers: Mutex::new(Vec::new()),
            docs: Mutex::new(HashMap::new()),
            swapped: Mutex::new(HashMap::new()),
            served: Mutex::new(HashMap::new()),
            revision_busy: Mutex::new(HashMap::new()),
            revision_versions: Mutex::new(HashMap::new()),
            config_hook: RwLock::new(None),
            prepare_hook: RwLock::new(None),
            servers_hook: RwLock::new(None),
            candidates_hook: RwLock::new(None),
            excludes_hook: RwLock::new(None),
            script_libraries: Mutex::default(),
            watch_roots_hook: RwLock::new(None),
            jdtls_shared_hook: RwLock::new(None),
            locale_hook: RwLock::new(None),
            jdtls_workspace: Mutex::new(Default::default()),
            java_build_coordinator: RwLock::new(Arc::default()),
            reconfigure_lock: tokio::sync::Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            execution_allowed: AtomicBool::new(true),
            loose_files: RwLock::new(None),
            configuration_cache: Arc::new(Mutex::new(Default::default())),
            shown_messages: Mutex::new(HashSet::new()),
            watched_hold: Default::default(),
            virtual_origins: Mutex::new(HashMap::new()),
            jdt_text_servers: Mutex::new(HashMap::new()),
            virtual_docs: Mutex::new(HashMap::new()),
            virtual_stamps: Mutex::new(HashMap::new()),
            jdt_recovery_hook: RwLock::new(None),
            jdt_recovery: tokio::sync::Mutex::new(()),
            attach_gate: Mutex::new(()),
            idle_stop: RwLock::new(IDLE_STOP),
            idle_since: Mutex::new(HashMap::new()),
            attached_java_sources: Mutex::new(HashMap::new()),
            java_classpath_revision: Default::default(),
            java_sources_replayed_hook: RwLock::new(None),
        })
    }

    // ---- server lookup & lifecycle ----

    pub fn set_content_roots(&self, roots: Vec<PathBuf>) {
        let changed = {
            let mut current = self.content_roots.write();
            let changed = *current != roots;
            *current = roots;
            changed
        };
        if changed
            && self.desired_jdtls_workspace().0
            && let Some(me) = self.me.upgrade()
        {
            me.reconfigure_soon();
        }
    }

    /// Folders whose build markers must not start a separate Java server.
    pub fn set_java_build_exclusions(&self, globs: &[String]) {
        *self.java_build_exclusions.write() = ide_vfs::ExcludeMatcher::new(globs);
    }

    /// Applies the last [`Self::set_linked_build_roots`]: the own server of a build that now shares
    /// one stops, and so does a shared server no build shares any more. Runs under `reconfigure_lock`.
    async fn apply_linked_build_roots(&self) {
        let (roots, left) = {
            let mut current = self.linked_build_roots.write();
            let Some(roots) = self.next_linked_build_roots.lock().take() else { return };
            let mut left = shared_builds(&current).to_vec();
            left.retain(|build| !shared_builds(&roots).contains(build));
            *current = roots.clone();
            (roots, left)
        };
        // A server with only library sources open has no project file that says where they go.
        let library_only: Vec<ide_core::ServerId> = {
            let docs = self.docs.lock();
            let ids = |library| {
                let docs = docs.values().filter(move |d| self.is_library(&d.path) == library);
                docs.flat_map(|d| d.servers.iter().map(|a| a.server.id)).collect::<Vec<_>>()
            };
            let project = ids(false);
            ids(true).into_iter().filter(|id| !project.contains(id)).collect()
        };
        self.replace_java_analyzers(|s| {
            s.java_workspace_folders.is_none()
                && !library_only.contains(&s.id)
                && ide_core::canonicalize(&s.root).is_ok_and(|root| {
                    // An opened folder that is a project itself serves every file in it either way.
                    let shared = shared_builds(&roots).iter().any(|build| s.root == self.project_root_for(build));
                    !shared
                        && left.iter().any(|build| {
                            *build != root
                                && s.root == self.project_root_for(build)
                                && launch::marked_root(&s.root, &s.root, &s.config.root_markers).is_none()
                        })
                        || (shared_builds(&roots).contains(&root) && s.root != self.project_root_for(&root))
                })
        })
        .await;
    }

    /// Stops the `stale` java-analyzers and attaches the open files to the servers they get now.
    async fn replace_java_analyzers(&self, stale: impl Fn(&Server) -> bool) {
        // Like `reconfigure`, under its lock: no start races a reconfiguration, and none follows a shutdown.
        if self.shutting_down.load(Ordering::Acquire) || !self.execution_allowed.load(Ordering::Acquire) {
            return;
        }
        let (retired, libraries) = {
            let _gate = self.attach_gate.lock();
            let mut servers = self.servers.lock();
            let retired: Vec<_> = servers.iter().filter(|s| s.name == "java-analyzer" && stale(s)).cloned().collect();
            let gone = |s: &Arc<Server>| retired.iter().any(|r| r.id == s.id);
            servers.retain(|s| !gone(s));
            let mut docs = self.docs.lock();
            // Library sources follow a project file of the server they were on.
            let mut libraries: Vec<(DocId, LanguageId, PathBuf)> = Vec::new();
            for (id, d) in docs.iter().filter(|(_, d)| self.is_library(&d.path)) {
                let Some(server) = d.servers.iter().map(|a| &a.server).find(|s| gone(s)) else { continue };
                let on_it =
                    |p: &&DocState| p.servers.iter().any(|a| a.server.id == server.id) && !self.is_library(&p.path);
                if let Some(project) = docs.values().find(on_it) {
                    libraries.push((*id, project.language.clone(), project.path.clone()));
                }
            }
            for doc in docs.values_mut() {
                doc.servers.retain(|a| !gone(&a.server));
            }
            (retired, libraries)
        };
        if retired.is_empty() {
            return;
        }
        for server in &retired {
            self.stop_instance(server, true).await;
        }
        self.forget(&retired);
        for (id, language, path) in libraries {
            let _gate = self.attach_gate.lock();
            let Some(server) = self.servers_for(&language, &path).into_iter().find(|s| s.name == "java-analyzer")
            else {
                continue;
            };
            if let Some(d) = self.docs.lock().get_mut(&id)
                && !d.servers.iter().any(|a| a.server.name == server.name)
            {
                let mut attached = Attached { server: server.clone(), opened_gen: None };
                self.open_attachment(d, &mut attached);
                d.servers.push(attached);
            }
            self.ensure_started(&server);
        }
        self.attach_fallbacks();
        // Stopping cleared the diagnostics of files that may be open on another java-analyzer by now.
        let running: Vec<_> = self.servers.lock().iter().filter(|s| s.name == "java-analyzer").cloned().collect();
        for server in running {
            self.resend_server_diagnostics(&server);
        }
    }

    /// The Java server root for a build marker, including the case of one java-analyzer
    /// shared by several Maven or Gradle builds; `project` is the root holding the file. java-analyzer
    /// imports one workspace: with several builds side by side in the opened
    /// folder, their files are served from the opened root (which the server scans for every
    /// project), and in a workspace window the members' files are served from the window's
    /// root, which imports every member (#8224).
    fn java_route(&self, cfg: &LanguageServerConfig, root: PathBuf, project: &Path) -> (PathBuf, Option<Vec<PathBuf>>) {
        if matches!(cfg.name.as_str(), "java-analyzer" | "jdtls")
            && root != project
            && (root
                .strip_prefix(&self.project_root)
                .is_ok_and(|rel| self.java_build_exclusions.read().is_excluded(rel))
                || root.ancestors().take_while(|dir| *dir != project).any(ide_core::project_roots::is_linked_worktree))
        {
            return (project.to_path_buf(), None);
        }
        if cfg.name != "java-analyzer" {
            return (root, None);
        }
        let Ok(marked) = ide_core::canonicalize(&root) else { return (root, None) };
        {
            let members = self.java_workspace_members.read();
            if !members.is_empty()
                && ide_core::canonicalize(project).is_ok_and(|project| {
                    members.contains(&project)
                        && (marked == project || (marked.starts_with(&project) && marked.join("pom.xml").is_file()))
                })
            {
                return (self.project_root.clone(), Some(members.clone()));
            }
        }
        let linked = self.linked_build_roots.read();
        (if shared_builds(&linked).contains(&marked) { project.to_path_buf() } else { root }, None)
    }

    /// Provides the UI locale (`appearance.locale`) sent in LSP `initialize.locale`.
    /// Callers invoke [`Self::reconfigure`] when the locale changes so running servers restart.
    pub fn set_locale_hook(&self, hook: Box<LocaleFn>) {
        *self.locale_hook.write() = Some(Arc::from(hook));
    }

    fn current_locale(&self) -> String {
        self.locale_hook.read().as_ref().map(|hook| lsp_locale(&hook())).unwrap_or_else(|| "en".into())
    }

    fn desired_jdtls_workspace(&self) -> (bool, Vec<PathBuf>) {
        let shared = self.jdtls_shared_hook.read().as_ref().is_some_and(|hook| hook());
        let mut roots = Vec::new();
        if shared {
            roots.push(self.project_root.clone());
            for root in self.content_roots.read().iter() {
                if root.is_absolute() && root.is_dir() && !roots.contains(root) {
                    roots.push(root.clone());
                }
            }
        }
        (shared, roots)
    }

    fn jdtls_workspace_state(&self) -> parking_lot::MutexGuard<'_, JdtlsWorkspace> {
        let mut state = self.jdtls_workspace.lock();
        if !state.initialized {
            (state.shared, state.roots) = self.desired_jdtls_workspace();
            state.initialized = true;
        }
        state
    }

    fn server_workspace_roots(&self, server: &Server) -> Vec<PathBuf> {
        if is_local_jdtls(&server.config) {
            let state = self.jdtls_workspace_state();
            if state.shared {
                return state.roots.clone();
            }
            // The opened project's server also scans linked external Maven projects.
            // Other in-root builds keep their own server and their own root.
            if server.root == self.project_root {
                return self.project_and_import_roots();
            }
        }
        // The members only: a container window's own folder holds no sources, and an attached
        // workspace's opened project is one of the members.
        let mut roots = server.java_workspace_folders.clone().unwrap_or_else(|| vec![server.root.clone()]);
        if server.name == "java-analyzer" {
            roots.extend(server.nested_java_builds());
        }
        roots
    }

    fn project_and_import_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.project_root.clone()];
        for root in self.jdtls_import_roots.read().iter() {
            if root.is_absolute() && root.is_dir() && !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        roots
    }

    fn imports_external_java(&self, config: &LanguageServerConfig, path: &Path) -> bool {
        is_local_jdtls(config) && self.jdtls_import_roots.read().iter().any(|root| path.starts_with(root))
    }

    /// Files edited without a project: each is served only while `trusted` says so, from its own
    /// folder and without workspace folders, so a server's project is the open files.
    pub fn set_loose_files(&self, trusted: Box<FileTrustFn>) {
        *self.loose_files.write() = Some(Arc::from(trusted));
    }

    /// Whether language servers may see the file at `path`.
    fn may_serve(&self, path: &Path) -> bool {
        let trusted = self.loose_files.read().clone();
        trusted.is_none_or(|trusted| trusted(path))
    }

    fn project_root_for(&self, path: &Path) -> PathBuf {
        if self.loose_files.read().is_some() {
            return path.parent().unwrap_or(&self.project_root).to_path_buf();
        }
        self.content_roots
            .read()
            .iter()
            .chain(std::iter::once(&self.project_root))
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
            .cloned()
            .unwrap_or_else(|| self.project_root.clone())
    }

    /// `path` as the project's roots spell it ([`ide_language::project_spelling`]).
    fn in_project_spelling<'a>(&self, path: &'a Path) -> std::borrow::Cow<'a, Path> {
        ide_language::project_spelling(path, |p| p.starts_with(self.project_root_for(p)))
    }

    /// Whether `path` is outside the project: a library source, served by some project's server.
    fn is_library(&self, path: &Path) -> bool {
        let path = self.in_project_spelling(path);
        !path.starts_with(self.project_root_for(&path))
    }

    fn server_for(&self, cfg: &LanguageServerConfig, language: &LanguageId, path: &Path) -> Arc<Server> {
        let shared = is_local_jdtls(cfg).then(|| self.jdtls_workspace_state());
        let project = self.project_root_for(path);
        let mut servers = self.servers.lock();
        let (root, java_workspace_folders) =
            if shared.as_ref().is_some_and(|state| state.shared) || self.imports_external_java(cfg, path) {
                // One server for the opened root and a linked external Maven project, so
                // Java completion and navigation see the import jdtls made of both.
                (self.project_root.clone(), None)
            } else {
                launch::find_root(&project, path, &cfg.root_markers)
                    .map(|root| self.java_route(cfg, root, &project))
                    .unwrap_or_else(|| {
                        // A configuration probe can register a root without starting it. Opening
                        // library sources should reuse a live module before importing that root.
                        servers
                            .iter()
                            .filter(|s| s.name == cfg.name)
                            .min_by_key(|s| (!s.is_starting() && s.running().is_none(), s.root != self.project_root))
                            .map(|s| (s.root.clone(), s.java_workspace_folders.clone()))
                            .unwrap_or_else(|| (self.project_root.clone(), None))
                    })
            };
        if let Some(s) = servers
            .iter()
            .find(|s| s.name == cfg.name && s.root == root && s.java_workspace_folders == java_workspace_folders)
        {
            if !path.starts_with(&project) {
                tracing::debug!(
                    server = ?s.id,
                    name = %s.name,
                    root = %s.root.display(),
                    "reusing language server for external file"
                );
            }
            let s = s.clone();
            drop(servers);
            if s.add_language(language) {
                s.announce_languages(&self.sink);
            }
            return s;
        }
        let mut server = Server::new(cfg.clone(), root, language.clone());
        server.java_workspace_folders = java_workspace_folders;
        let server = Arc::new(server);
        tracing::debug!(
            server = ?server.id,
            name = %server.name,
            root = %server.root.display(),
            external = !path.starts_with(&project),
            "created language server route"
        );
        servers.push(server.clone());
        server
    }

    /// The servers serving `path`: every regular one, and each `fallback` one
    /// only while all servers listed before it have given up (missing, not
    /// launchable, or crashed for good). One that requires a root marker serves
    /// only files below one, and stands in for no other. One that a server before
    /// it `replaces` is left out while that server serves the file.
    fn servers_for(&self, language: &LanguageId, path: &Path) -> Vec<Arc<Server>> {
        if !self.may_serve(path) {
            return Vec::new();
        }
        let mut out = self.declared_servers_for(language, path, true);
        let path = &*self.in_project_spelling(path);
        for server in self.servers.lock().iter().filter(|s| s.config.dynamic_documents && path.starts_with(&s.root)) {
            if !out.iter().any(|s| s.id == server.id)
                && server.instance().is_some_and(|run| run.documents.read().opens(language.as_str(), path))
            {
                server.add_language(language);
                out.push(server.clone());
            }
        }
        out
    }

    fn declared_servers_for(&self, language: &LanguageId, path: &Path, allow_joins: bool) -> Vec<Arc<Server>> {
        let path = &*self.in_project_spelling(path);
        let mut out = Vec::new();
        let mut available_before = false;
        let mut replaced: Vec<String> = Vec::new();
        for sc in &self.language_servers(language) {
            if !self.in_scope(sc, path) {
                continue;
            }
            if let Some(host) = sc.joins.as_deref().map(LanguageId::new).filter(|host| host != language) {
                // The instance that serves the other language here, when this server is that one.
                if allow_joins
                    && let Some(server) =
                        self.declared_servers_for(&host, path, false).into_iter().find(|s| s.name == sc.name)
                {
                    server.add_language(language);
                    out.push(server);
                }
                continue;
            }
            if (sc.fallback && available_before) || replaced.contains(&sc.name) {
                continue;
            }
            let server = self.server_for(sc, language, path);
            available_before |= !sc.require_root_marker && !server.gave_up();
            if !server.gave_up() {
                replaced.extend(sc.replaces.iter().cloned());
            }
            out.push(server);
        }
        out
    }

    /// Whether `sc` may serve `path` at all: below a root marker when it needs one
    /// (also when it only joins another language's server), and among its `files`.
    fn in_scope(&self, sc: &LanguageServerConfig, path: &Path) -> bool {
        if (sc.require_root_marker || sc.joins.is_some())
            && launch::marked_root(&self.project_root_for(path), path, &sc.root_markers).is_none()
        {
            return false;
        }
        sc.files.is_empty() || {
            let path = path.to_string_lossy().replace('\\', "/");
            sc.files.iter().any(|pattern| {
                globset::GlobBuilder::new(pattern)
                    .literal_separator(true)
                    .build()
                    .is_ok_and(|glob| glob.compile_matcher().is_match(&path))
            })
        }
    }

    /// Starts the servers a language of `path` joins, and the ones listed before
    /// them there: whether a joined server serves the file is known once those
    /// before it run or turn out to be missing.
    fn wake_joined(&self, language: &LanguageId, path: &Path) {
        if !self.may_serve(path) {
            return;
        }
        let path = &*self.in_project_spelling(path);
        for sc in self.language_servers(language).iter().filter(|sc| sc.joins.is_some() && self.in_scope(sc, path)) {
            let host = LanguageId::new(sc.joins.as_deref().unwrap_or_default());
            if &host == language {
                continue;
            }
            let chain = self.language_servers(&host);
            let upto = chain.iter().position(|c| c.name == sc.name).map_or(0, |at| at + 1);
            for server in self.declared_servers_for(&host, path, false) {
                if chain[..upto].iter().any(|c| c.name == server.name) {
                    self.ensure_started(&server);
                }
            }
        }
    }

    /// The definitions of the servers `language` uses.
    fn language_servers(&self, language: &LanguageId) -> Vec<LanguageServerConfig> {
        if !self.execution_allowed.load(Ordering::Acquire) {
            return Vec::new();
        }
        let Some(cfg) = self.languages.get(language) else { return Vec::new() };
        match self.servers_hook.read().clone() {
            Some(hook) => hook(language, &cfg.language_servers),
            None => cfg.language_servers,
        }
    }

    /// A server turned out to be missing: attach the fallbacks it was hiding
    /// to the open documents (and start them). Also attaches servers newly
    /// enabled in settings.
    fn attach_fallbacks(&self) {
        let _gate = self.attach_gate.lock();
        let open: Vec<(DocId, LanguageId, PathBuf)> = self
            .docs
            .lock()
            .iter()
            .filter(|(_, d)| virtual_doc::scheme(d.uri.as_str()) != "jdt")
            .map(|(id, d)| (*id, d.language.clone(), d.path.clone()))
            .collect();
        let wanted: Vec<(DocId, Vec<Arc<Server>>)> =
            open.into_iter().map(|(id, language, path)| (id, self.servers_for(&language, &path))).collect();
        let mut start = Vec::new();
        let mut opened = Vec::new();
        {
            let mut docs = self.docs.lock();
            for (id, servers) in wanted {
                let Some(d) = docs.get_mut(&id) else { continue };
                let library = self.is_library(&d.path);
                for server in &servers {
                    if d.servers.iter().any(|a| {
                        a.server.id == server.id
                            // A library source has no server of its own: it stays on the one it has.
                            || (library
                                && server.name == "java-analyzer"
                                && a.server.name == server.name
                                && (a.server.is_starting() || a.server.running().is_some()))
                    }) {
                        continue;
                    }
                    let mut attached = Attached { server: server.clone(), opened_gen: None };
                    if let Some(run) = server.running() {
                        if run.opens_document(&d.language, &d.path) {
                            let language_id = self.languages.server_language_id(&d.language, &server.name);
                            user_did_open(server, &run, &d.path, &d.uri, d.did_open_params(&language_id));
                        }
                        attached.opened_gen = Some(run.generation);
                        opened.push((id, server.clone()));
                    }
                    d.servers.push(attached);
                    if !start.iter().any(|s: &Arc<Server>| s.id == server.id) {
                        start.push(server.clone());
                    }
                }
                // In definition order: the first server answers hover, rename and symbols.
                d.servers.sort_by_key(|a| servers.iter().position(|s| s.id == a.server.id).unwrap_or(usize::MAX));
            }
        }
        for (doc, server) in opened {
            self.schedule_pull(doc, Some(&server), Duration::ZERO);
        }
        for server in &start {
            self.ensure_started(server);
        }
        self.schedule_jdt_recovery();
    }

    fn schedule_jdt_recovery(&self) {
        let Some(replace) = self.jdt_recovery_hook.read().clone() else { return };
        let registered = self.servers.lock().clone();
        if self.docs.lock().values().any(|d| d.orphaned_jdt(&registered))
            && let Some(me) = self.me.upgrade()
        {
            self.runtime.spawn(async move { me.recover_jdt_documents(replace).await });
        }
    }

    async fn recover_jdt_documents(self: Arc<Self>, replace: Arc<JdtRecoveryFn>) {
        let _recovery = self.jdt_recovery.lock().await;
        let (registered, orphans) = {
            // Wait for workspace recreation to finish before choosing a successor.
            let _reconfigure = self.reconfigure_lock.lock().await;
            if self.shutting_down.load(Ordering::Acquire) || !self.execution_allowed.load(Ordering::Acquire) {
                return;
            }
            let _gate = self.attach_gate.lock();
            let registered = self.servers.lock().clone();
            let orphans: Vec<_> = self
                .docs
                .lock()
                .iter_mut()
                .filter(|(_, d)| d.orphaned_jdt(&registered))
                .map(|(id, d)| {
                    // A later restart of a failed instance must re-fetch the
                    // class as well, even if it keeps its registered identity.
                    d.servers.clear();
                    (*id, d.uri.as_str().to_owned())
                })
                .collect();
            (registered, orphans)
        };
        if orphans.is_empty() {
            return;
        }
        if !registered.iter().any(|s| {
            (s.running().is_some() || s.is_starting()) && s.languages().iter().any(|lang| lang.as_str() == "java")
        }) {
            self.start_jdt_recovery_server();
        }
        for (doc, uri) in orphans {
            let Ok(content) = self.refresh_virtual(doc, &uri).await else {
                // The running modules may no longer know this class. A ready
                // workspace server schedules another recovery pass.
                self.start_jdt_recovery_server();
                continue;
            };
            let Some(provider) = content.provider else { continue };
            let manager = self.clone();
            let replace = replace.clone();
            let _ = tokio::task::spawn_blocking(move || {
                replace(doc, content, &|| {
                    let registered = manager.servers.lock().clone();
                    registered.iter().any(|s| s.id == provider && s.running().is_some())
                        && manager.docs.lock().get(&doc).is_some_and(|d| d.orphaned_jdt(&registered))
                });
            })
            .await;
        }
    }

    fn start_jdt_recovery_server(&self) {
        if !self.project_root.is_dir() {
            return;
        }
        let java = LanguageId::new("java");
        if let Some(config) = self
            .language_servers(&java)
            .into_iter()
            .find(|c| c.name == jdtls::SERVER && self.in_scope(c, &self.project_root))
        {
            let server = self.server_for(&config, &java, &self.project_root);
            self.ensure_started(&server);
        }
    }

    /// Reconciles open documents when a server registers or withdraws a selector.
    fn document_selectors_changed(&self) {
        if let Some(me) = self.me.upgrade() {
            self.runtime.spawn(async move { me.fallbacks_take_over().await });
        }
    }

    fn ensure_started(&self, server: &Arc<Server>) {
        if self.shutting_down.load(Ordering::Acquire) || !self.execution_allowed.load(Ordering::Acquire) {
            return;
        }
        // A server dropped meanwhile (disabled in settings, shadowed by another) must not come
        // back as a process nothing lists, serves or stops: a crash backoff can outlive it.
        if !self.servers.lock().iter().any(|s| s.id == server.id) {
            return;
        }
        let workspace = is_local_jdtls(&server.config).then(|| self.jdtls_workspace_state());
        if let Some(state) = &workspace {
            if state.transitioning {
                return;
            }
            let (shared, roots) = self.desired_jdtls_workspace();
            if state.shared != shared || (shared && state.roots != roots) {
                if let Some(me) = self.me.upgrade() {
                    me.reconfigure_soon();
                }
                return;
            }
        }
        let startup = if is_local_jdtls(&server.config) {
            match server.startup_lock.clone().try_lock_owned() {
                Ok(guard) => Some(guard),
                Err(_) => return,
            }
        } else {
            None
        };
        // `begin_start` only claims Idle servers, so a claimed server is never a
        // live one. Its root is the process's working directory: starting with
        // one deleted from disk fails (`os error 267` on Windows). Such a
        // server can never serve again, so drop it instead of leaving a
        // permanently "Crashed" entry behind (e.g. the root vanishing during
        // the crash-restart backoff, or an open-file request arriving later).
        let Some(generation) = server.begin_start() else { return };
        server.set_effective_locale(generation, self.current_locale());
        let Some(me) = self.me.upgrade() else { return };
        if !server.root.is_dir() {
            tracing::info!("{}: workspace root {} is gone, dropping", server.name, server.root.display());
            server.begin_stop(&self.sink, true);
            self.forget(std::slice::from_ref(server));
            return;
        }
        let server = server.clone();
        self.runtime.spawn(async move {
            let _startup = startup;
            me.run_instance(server, generation).await;
        });
    }

    async fn run_instance(self: Arc<Self>, server: Arc<Server>, generation: u64) {
        let Some(cancel) = server.starting_status(generation, &self.sink) else { return };
        let registration = if is_local_jdtls(&server.config) {
            let coordinator = self.java_build_coordinator.read().clone();
            match coordinator.register(&server, generation, self.server_workspace_roots(&server), &cancel).await {
                Ok(registration) => Some(registration),
                Err(_) => return,
            }
        } else {
            None
        };
        // Includes settings/prepare, blocking-pool queueing, launch and initialize.
        let started = std::time::Instant::now();
        tracing::info!(server = ?server.id, generation, name = %server.name, "starting language server");
        let handler = Arc::new(handler::ClientHandler::new(self.me.clone(), server.clone(), generation));
        let me = self.clone();
        let tail = server.clone();
        let launch_cancel = cancel.clone();
        // The settings hook may touch the filesystem (e.g. scanning for JDKs); TCP
        // servers may take a while to start listening.
        let launched = tokio::task::spawn_blocking(move || {
            // The project's direnv environment (a Nix devshell) may hold the server and its
            // toolchain: start once it has loaded.
            ide_core::project_env::wait(&tail.root, &launch_cancel);
            if !me.execution_allowed.load(Ordering::Acquire) {
                return Err(LaunchError::Config("Project is in Restricted Mode".into()));
            }
            let mut cfg = me.configured(&tail);
            if !me.execution_allowed.load(Ordering::Acquire) || launch_cancel.is_cancelled() {
                return Err(LaunchError::Config("Project is in Restricted Mode".into()));
            }
            tail.set_effective_config(generation, cfg.clone());
            let prepare = me.prepare_hook.read().clone();
            if !launch_cancel.is_cancelled()
                && me.launcher.available(&cfg, &tail.root)
                && let Some(prepare) = prepare
            {
                prepare(&cfg, &tail.root, &launch_cancel);
                cfg = me.configured(&tail);
            }
            tail.set_effective_config(generation, cfg.clone());
            let root = tail.root.clone();
            if let Some(message) = &cfg.launch_error {
                // A missing binary still asks to be installed first.
                let missing = !me.launcher.available(&cfg, &root);
                return Err(if missing { LaunchError::Missing } else { LaunchError::Config(message.clone()) });
            }
            if cfg.name == "java-analyzer" && root == me.project_root && tail.java_workspace_folders.is_none() {
                let linked = me.linked_build_roots.read().clone();
                let excludes = me.java_build_exclusions.read().clone();
                let builds = java_project::nested_builds(&root, &linked, excludes, &launch_cancel);
                tail.set_nested_java_builds(generation, builds);
            }
            if !me.execution_allowed.load(Ordering::Acquire) || launch_cancel.is_cancelled() {
                return Err(LaunchError::Config("Project is in Restricted Mode".into()));
            }
            let log = server_log::ServerLog::open(&cfg.name, &root);
            me.launcher.launch_resolved(
                &cfg,
                &root,
                handler,
                Box::new(move |line| {
                    if let Some(log) = &log {
                        log.line(&line);
                    }
                    tail.push_stderr(generation, line)
                }),
                &launch_cancel,
            )
        })
        .await
        .unwrap_or_else(|e| Err(LaunchError::Failed(e.to_string())));

        let peer = match launched {
            Ok((peer, binary)) => {
                if !server.set_resolved_binary(generation, binary) {
                    Self::kill_peer(&server, &peer).await;
                    return;
                }
                peer
            }
            Err(LaunchError::Missing) => {
                let cfg = server.effective_config();
                let message =
                    cfg.install_hint.clone().unwrap_or_else(|| format!("{} was not found on PATH", cfg.command));
                if server.fail_start(
                    generation,
                    Conn::Missing,
                    &self.sink,
                    ide_core::event::ServerStatus::Missing,
                    Some(message),
                ) {
                    self.fallbacks_take_over().await;
                }
                return;
            }
            Err(LaunchError::Config(message)) => {
                tracing::warn!("{}: {message}", server.name);
                if server.fail_start(
                    generation,
                    Conn::Failed,
                    &self.sink,
                    ide_core::event::ServerStatus::Misconfigured,
                    Some(message),
                ) {
                    self.fallbacks_take_over().await;
                }
                return;
            }
            Err(LaunchError::Failed(message)) => {
                tracing::warn!("{}: {message}", server.name);
                if server.fail_start(
                    generation,
                    Conn::Failed,
                    &self.sink,
                    ide_core::event::ServerStatus::Crashed,
                    Some(message),
                ) {
                    self.fallbacks_take_over().await;
                }
                return;
            }
        };

        let mut init = self.initialize_params(&server);
        if server.name == "jdtls"
            && init["initializationOptions"].get("triggerFiles").is_none()
            && let Some(paths) = init
                .pointer("/initializationOptions/settings/java/project/sourcePaths")
                .and_then(Value::as_array)
                .cloned()
        {
            let root = server.root.clone();
            if let Ok(Some(path)) = tokio::task::spawn_blocking(move || jdtls::source_trigger(&root, &paths)).await {
                init["initializationOptions"]["triggerFiles"] = json!([uri::path_to_uri_string(&path)]);
            }
        }
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                Self::kill_peer(&server, &peer).await;
                return;
            }
            result = tokio::time::timeout(INITIALIZE_TIMEOUT, peer.request::<_, Value>("initialize", init, Some(cancel.clone()))) => result.unwrap_or(Err(RpcError::Timeout)),
        };
        let caps = match result {
            Ok(result) => {
                tracing::info!(
                    server = ?server.id,
                    generation,
                    name = %server.name,
                    startup_to_initialize_ms = started.elapsed().as_millis() as u64,
                    "language server initialized"
                );
                if let Some(info) = result.get("serverInfo") {
                    tracing::info!(server = ?server.id, generation, "{} initialized: {info}", server.name);
                }
                let caps_val = result.get("capabilities").cloned().unwrap_or_else(|| json!({}));
                let mut caps = ServerCaps::parse(caps_val);
                let cfg = server.effective_config();
                caps.restrict(caps::Restriction::new(&server.name, &cfg.features, &cfg.code_action_kinds));
                caps
            }
            Err(e) => {
                tracing::warn!("{}: initialize failed: {e}", server.name);
                match e {
                    // The server is exiting: let it, so the crash report has its exit code and last output.
                    RpcError::Closed => {
                        let _ = tokio::time::timeout(Duration::from_secs(3), peer.closed()).await;
                    }
                    RpcError::Timeout => {
                        server.set_start_error(
                            generation,
                            format!("it did not answer initialize within {} s", INITIALIZE_TIMEOUT.as_secs()),
                        );
                    }
                    e => server.set_start_error(generation, format!("initialize failed ({e})")),
                }
                Self::kill_peer(&server, &peer).await;
                // Treated like a crash so transient failures retry with backoff.
                self.spawn_supervisor(server, generation, peer, registration);
                return;
            }
        };
        let run = Running {
            generation,
            peer: peer.clone(),
            caps: Arc::new(RwLock::new(caps)),
            watchers: Default::default(),
            documents: Default::default(),
        };
        if !server.set_initializing(run.clone()) {
            Self::kill_peer(&server, &peer).await;
            return;
        }
        if let Err(e) = peer.notify("initialized", json!({})) {
            tracing::warn!("{}: {e}", server.name);
        }
        // Sent even without settings: servers that don't ask with `workspace/configuration`
        // only learn settings this way, and Pyright, given workspace folders, waits for it
        // before asking and loading the workspace.
        let mut settings = handler::all_settings(&server.effective_config());
        if settings.is_null() {
            settings = json!({});
        }
        if let Err(e) = peer.notify("workspace/didChangeConfiguration", json!({ "settings": settings })) {
            tracing::debug!("{}: didChangeConfiguration: {e}", server.name);
        }
        self.refresh_external_project(&server, &run).await;
        self.replay_java_source_attachments(&server, &run).await;
        self.send_java_libraries(&server, &run, None);

        // Publish readiness and (re)open attached documents atomically w.r.t. did_change.
        let mut reopened = Vec::new();
        let ready = {
            let mut docs = self.docs.lock();
            if !server.mark_ready(generation, run.clone()) {
                false
            } else {
                for (id, d) in docs.iter_mut() {
                    let open_close = run.opens_document(&d.language, &d.path);
                    let params = d.did_open_params(&self.languages.server_language_id(&d.language, &server.name));
                    for a in
                        d.servers.iter_mut().filter(|a| a.server.id == server.id && a.opened_gen != Some(generation))
                    {
                        if open_close && let Err(e) = peer.notify("textDocument/didOpen", params.clone()) {
                            tracing::debug!("{}: didOpen: {e}", server.name);
                        }
                        a.opened_gen = Some(generation);
                        reopened.push(*id);
                    }
                }
                true
            }
        };
        if !ready {
            Self::kill_peer(&server, &peer).await;
            return;
        }
        for doc in reopened {
            self.schedule_pull(doc, Some(&server), Duration::ZERO);
        }
        if server.languages().iter().any(|language| language.as_str() == "java") {
            self.schedule_jdt_recovery();
        }
        self.check_ts_ancestor_modules(&server).await;
        server.refresh_busy_status(&self.sink);
        server.announce_ready(generation);
        self.spawn_supervisor(server, generation, peer, registration);
    }

    fn spawn_supervisor(
        &self,
        server: Arc<Server>,
        generation: u64,
        peer: ide_jsonrpc::Peer,
        registration: Option<java_build_coordinator::Registration>,
    ) {
        let weak = self.me.clone();
        self.runtime.spawn(async move {
            let code = peer.closed().await;
            if registration.is_some() && peer.pid().is_some() {
                peer.kill();
                peer.exited().await;
            }
            drop(registration);
            if let Some(me) = weak.upgrade() {
                me.on_instance_closed(server, generation, code).await;
            }
        });
    }

    async fn on_instance_closed(self: Arc<Self>, server: Arc<Server>, generation: u64, code: Option<i32>) {
        if self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let Some(delay) = server.on_closed(generation, &self.sink, code) else { return };
        self.file_watch_roots_changed();
        if server.config.dynamic_documents {
            self.document_selectors_changed();
        }
        if !server.root.is_dir() {
            self.forget(std::slice::from_ref(&server));
            return;
        }
        match delay {
            Some(delay) => {
                tokio::time::sleep(delay).await;
                if server.is_idle_gen(generation) {
                    self.ensure_started(&server);
                }
            }
            // Gave up (crashed repeatedly, or its build expired): the fallbacks it hid take over.
            None => self.fallbacks_take_over().await,
        }
    }

    fn initialize_params(&self, server: &Server) -> Value {
        let root = self.loose_files.read().is_none().then_some(&server.root);
        let cfg = server.effective_config();
        let mut init_options =
            cfg.initialization_options.as_ref().and_then(|v| serde_json::to_value(v).ok()).unwrap_or(Value::Null);
        if server.name == "jdtls" {
            if !init_options.is_object() {
                init_options = json!({});
            }
            init_options["settings"] = handler::all_settings(&cfg);
            let shared = is_local_jdtls(&server.config) && self.jdtls_workspace_state().shared;
            // jdtls imports `initializationOptions.workspaceFolders` by scanning each
            // directory. It ignores the LSP workspace folder list for that first import,
            // and a `projectConfigurations` list replaces the scan. Extra Maven projects
            // are therefore folders here, not an explicit build-file list, so projects
            // under the opened root are still discovered.
            let folders: Vec<String> =
                self.server_workspace_roots(server).iter().map(|root| uri::path_to_uri_string(root)).collect();
            if shared || folders.len() > 1 {
                init_options["workspaceFolders"] = json!(folders);
            }
            let triggers: Vec<_> = self
                .docs
                .lock()
                .values()
                .filter(|d| {
                    d.language.as_str() == "java"
                        && d.path.is_absolute()
                        && d.servers.iter().any(|a| a.server.id == server.id)
                })
                .map(|d| uri::path_to_uri_string(&d.path))
                .collect();
            if !triggers.is_empty() && init_options.get("triggerFiles").is_none() {
                // Re-import cached invisible projects with the current source model.
                init_options["triggerFiles"] = json!(triggers);
            }
        }
        if server.name == "java-analyzer" {
            // It imports the project right after `initialize`: with the Maven profiles only in the
            // `didChangeConfiguration` that follows, it would import twice.
            init_options = handler::all_settings(&cfg);
        }
        let locale = server.effective_locale().unwrap_or_else(|| self.current_locale());
        let mut params = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "OpenIDEA", "version": env!("CARGO_PKG_VERSION") },
            "locale": locale,
            "rootPath": root.map(|root| root.to_string_lossy()),
            "rootUri": root.map(|root| uri::path_to_uri(root)),
            "workspaceFolders": self.workspace_folders(server),
            "capabilities": caps::client_capabilities(),
            "trace": "off",
        });
        if server.name == "gopls" {
            params["capabilities"]["experimental"]["interactiveResolve"] =
                json!({ "inputTypes": ["string", "enum", "lazyEnum", "file"] });
        }
        if cfg.dynamic_documents {
            params["capabilities"]["textDocument"]["synchronization"]["dynamicRegistration"] = json!(true);
        }
        if !init_options.is_null() {
            params["initializationOptions"] = init_options;
        }
        params
    }

    pub(crate) fn workspace_folders(&self, server: &Server) -> Value {
        if self.loose_files.read().is_some() {
            return Value::Null;
        }
        json!(
            self.server_workspace_roots(server)
                .iter()
                .map(|root| {
                    let name =
                        root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "root".into());
                    json!({"uri": uri::path_to_uri(root), "name": name})
                })
                .collect::<Vec<_>>()
        )
    }

    pub fn sink(&self) -> &SharedSink {
        &self.sink
    }

    /// True the first time `server` shows `text` in this project.
    pub(crate) fn first_message(&self, server: &str, text: &str) -> bool {
        self.shown_messages.lock().insert((server.to_owned(), text.to_owned()))
    }

    /// Whether `server` has shown a message containing `needle` in this project.
    pub(crate) fn shown_message_containing(&self, server: &str, needle: &str) -> bool {
        self.shown_messages.lock().iter().any(|(s, text)| s == server && text.contains(needle))
    }

    /// Text of an open document by path, for position-encoding conversion.
    pub(crate) fn text_for_path(&self, path: &Path) -> Option<Arc<DocText>> {
        if let Some(t) = self.docs.lock().values().find(|d| d.path == path).map(|d| d.text.clone()) {
            return Some(t);
        }
        if let Ok(key) = ide_core::canonicalize(path)
            && let Some(text) = self.docs.lock().values().find(|d| d.canonical == key).map(|d| d.text.clone())
        {
            return Some(text);
        }
        let key = path.to_str().filter(|s| ide_core::is_virtual_uri(s))?;
        self.virtual_docs.lock().get(key).map(|d| Arc::new(DocText::new(&d.document.text)))
    }

    pub(crate) fn conv(&self, enc: Encoding) -> Conv<'_> {
        Conv::new(enc, move |p: &Path| self.text_for_path(p))
            .with_versions(move |p: &Path, v: i32| self.editor_version(p, v))
    }

    // ---- document sync (driven by ide-workspace's DocumentObserver) ----
    pub fn did_open(&self, doc: DocId, path: &Path, language: &LanguageId, version: u32, text: &str) {
        let _gate = self.attach_gate.lock();
        if self.docs.lock().contains_key(&doc) {
            self.close_document(doc);
        }
        let servers = self.servers_for(language, path);
        let uri = uri::path_to_uri(path);
        self.attach(doc, path.to_owned(), uri, language, version, text, servers);
        self.wake_joined(language, path);
    }

    /// Opens a read-only virtual document on the server that provided its text.
    pub fn did_open_virtual(&self, doc: DocId, uri: &str, language: &LanguageId, version: u32, text: &str) {
        self.did_open_virtual_from(doc, uri, language, version, text, None);
    }

    pub fn did_open_virtual_from(
        &self,
        doc: DocId,
        uri: &str,
        language: &LanguageId,
        version: u32,
        text: &str,
        provider: Option<ide_core::ServerId>,
    ) {
        let _gate = self.attach_gate.lock();
        if self.docs.lock().contains_key(&doc) {
            self.close_document(doc);
        }
        let Ok(lsp_uri) = uri.parse::<lsp::Uri>() else {
            tracing::debug!("not a valid URI: {uri}");
            return;
        };
        let servers = match provider {
            Some(id) => self.servers.lock().iter().filter(|s| s.id == id).cloned().collect(),
            None => match self.jdt_text_server(uri) {
                Some(s) => vec![s],
                None => self.servers_for(language, &self.project_root),
            },
        };
        self.attach(doc, PathBuf::from(uri), lsp_uri, language, version, text, servers);
        if virtual_doc::scheme(uri) == "jdt" {
            self.schedule_jdt_recovery();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn attach(
        &self,
        doc: DocId,
        path: PathBuf,
        uri: lsp::Uri,
        language: &LanguageId,
        version: u32,
        text: &str,
        servers: Vec<Arc<Server>>,
    ) {
        let canonical = ide_core::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let mut state = DocState {
            path,
            canonical,
            uri,
            language: language.clone(),
            version: version as i32,
            text: Arc::new(DocText::new(text)),
            servers: servers.iter().map(|s| Attached { server: s.clone(), opened_gen: None }).collect(),
            symbols: None,
            semantic_tokens: None,
            semantic_by_range: None,
        };
        // A diff pane may have this file swapped while an editor tab opens it:
        // put the working copy back first, so both documents agree again, then
        // take a version above whatever the restore sent to the servers.
        self.restore_revision_path(&state.path, false, None);
        // The same file can be open as two documents (an editor tab and a diff
        // pane) while the server keeps one version counter.
        state.version = self.send_version(&state.path, state.version);
        {
            let mut docs = self.docs.lock();
            let mut servers = std::mem::take(&mut state.servers);
            for a in &mut servers {
                self.open_attachment(&state, a);
            }
            state.servers = servers;
            docs.insert(doc, state);
        }
        self.schedule_pull(doc, None, Duration::ZERO);
        for s in &servers {
            self.ensure_started(s);
        }
    }

    fn open_attachment(&self, doc: &DocState, attachment: &mut Attached) {
        if let Some(run) = attachment.server.running() {
            if run.opens_document(&doc.language, &doc.path) {
                let language_id = self.languages.server_language_id(&doc.language, &attachment.server.name);
                let params = doc.did_open_params(&language_id);
                user_did_open(&attachment.server, &run, &doc.path, &doc.uri, params);
            }
            attachment.opened_gen = Some(run.generation);
        }
    }

    pub fn did_change(&self, doc: DocId, version: u32, changes: &[AppliedChange], full_text: &dyn Fn() -> String) {
        self.sync_change(doc, version, changes, full_text, None);
    }

    /// Syncs a virtual replacement with the server that supplied its text, even
    /// when the URI cache has since been invalidated or repopulated.
    pub fn did_reload_virtual(
        &self,
        doc: DocId,
        version: u32,
        changes: &[AppliedChange],
        full_text: &dyn Fn() -> String,
        provider: ide_core::ServerId,
    ) {
        self.sync_change(doc, version, changes, full_text, Some(provider));
    }

    fn sync_change(
        &self,
        doc: DocId,
        version: u32,
        changes: &[AppliedChange],
        full_text: &dyn Fn() -> String,
        provider: Option<ide_core::ServerId>,
    ) {
        // The servers may be holding a revision's text while a jump is being
        // answered. That text is stale the moment the user edits; drop it so
        // no later restore can put the pre-edit copy back. This edit is sent
        // in full below, since the servers cannot apply incremental changes
        // computed against the working copy to a revision.
        let had_swap = self.cancel_revision_swap(doc);
        let _gate = self.attach_gate.lock();
        let mut docs = self.docs.lock();
        let Some(d) = docs.get_mut(&doc) else { return };
        let new_provider = provider.filter(|id| !matches!(d.servers.as_slice(), [a] if a.server.id == *id));
        if provider.is_some() && changes.is_empty() && new_provider.is_none() {
            return;
        }
        // One counter per file, above the swap's versions too: a change the
        // server sees as stale would be dropped, leaving its text on the
        // revision.
        d.version = self.send_version(&d.path, version as i32);
        d.symbols = None;

        if let Some(id) = new_provider {
            let server = self.servers.lock().iter().find(|s| s.id == id).cloned();
            // Reload replaced the displayed source. Navigation on this DocId must use the
            // provider of that text, and the old provider must not reopen it after a restart.
            let old = std::mem::take(&mut d.servers);
            for attachment in &old {
                if let Some(run) = attachment.opened_gen.and_then(|g| attachment.server.running_gen(g))
                    && run.opens_document(&d.language, &d.path)
                    && let Err(e) =
                        run.peer.notify("textDocument/didClose", json!({ "textDocument": { "uri": d.uri } }))
                {
                    tracing::debug!("{}: didClose: {e}", attachment.server.name);
                }
            }
            d.text = Arc::new(DocText::new(&full_text()));
            if let Some(server) = &server {
                let mut attachment = Attached { server: server.clone(), opened_gen: None };
                self.open_attachment(d, &mut attachment);
                d.servers.push(attachment);
            }
            let path = d.path.clone();
            drop(docs);
            for attachment in old {
                self.forget_pulled(&attachment.server, &path, attachment.server.running().as_ref());
            }
            if let Some(server) = &server {
                self.ensure_started(server);
                self.schedule_pull(doc, None, Duration::ZERO);
            } else {
                self.schedule_jdt_recovery();
            }
            return;
        }

        // Servers that have this document open on their current instance.
        let targets: Vec<(Arc<Server>, Running, SyncKind, Encoding)> = d
            .servers
            .iter()
            .filter_map(|a| {
                let run = a.server.running()?;
                (a.opened_gen == Some(run.generation)).then_some(())?;
                let (sync, enc) = {
                    let caps = run.caps.read();
                    (caps.sync, caps.encoding)
                };
                (sync != SyncKind::None).then(|| (a.server.clone(), run, sync, enc))
            })
            .collect();
        let wants = |e: Encoding| targets.iter().any(|t| t.2 == SyncKind::Incremental && t.3 == e);
        let (need8, need16, need32) = (wants(Encoding::Utf8), wants(Encoding::Utf16), wants(Encoding::Utf32));

        let mut events: HashMap<u8, Vec<Value>> = HashMap::new();
        let text = Arc::make_mut(&mut d.text);
        let mut in_sync = true;
        if had_swap {
            // Both the local copy and the servers hold the revision's text.
            // The workspace has already applied the edit: take its full text
            // instead of replaying changes against the wrong content.
            text.set(&full_text());
            in_sync = false;
        } else {
            for c in changes {
                for (need, enc, key) in
                    [(need8, Encoding::Utf8, 8u8), (need16, Encoding::Utf16, 16), (need32, Encoding::Utf32, 32)]
                {
                    if need {
                        let range = lsp_range(text, enc, c.range);
                        events.entry(key).or_default().push(json!({ "range": range, "text": c.text }));
                    }
                }
                if text.apply(c.range, &c.text).is_err() {
                    in_sync = false;
                    break;
                }
            }
            if !in_sync {
                tracing::warn!("lsp text copy of {} out of sync; resending full text", d.path.display());
                text.set(&full_text());
            }
        }
        let full = OnceLock::new();
        for (server, run, sync, enc) in targets {
            let key = match enc {
                Encoding::Utf8 => 8,
                Encoding::Utf16 => 16,
                Encoding::Utf32 => 32,
            };
            let content = did_change_content(sync, in_sync, key, &events, &full, text.as_str());
            let params = json!({
                "textDocument": { "uri": d.uri, "version": d.version },
                "contentChanges": content,
            });
            if let Err(e) = run.peer.notify("textDocument/didChange", params) {
                tracing::debug!("{}: didChange: {e}", server.name);
            }
        }
        // The same file can be open twice (an editor tab and a diff pane): they
        // share one server document, so they must share its text.
        drop(docs);
        {
            let mut all = self.docs.lock();
            let shared = all.get(&doc).map(|d| (d.path.clone(), d.text.clone(), d.version));
            if let Some((path, text, version)) = shared {
                for other in all.values_mut().filter(|o| o.path == path) {
                    other.text = text.clone();
                    other.version = version;
                }
            }
        }
        self.schedule_pull(doc, None, pull::AFTER_EDIT);
        self.pull_dependents_after_edit(doc);
    }

    /// Sends the documents open on instance `generation` of `server` again, as a `didChange`
    /// with their unchanged text, so the server parses them with the settings it just read.
    pub(crate) fn resync_documents(&self, server: &Server, generation: u64) {
        let Some(run) = server.running_gen(generation) else { return };
        if run.caps.read().sync == SyncKind::None {
            return;
        }
        let mut docs = self.docs.lock();
        for d in docs.values_mut() {
            if !d.servers.iter().any(|a| a.server.id == server.id && a.opened_gen == Some(generation)) {
                continue;
            }
            d.symbols = None;
            let params = json!({
                "textDocument": { "uri": d.uri, "version": d.version },
                "contentChanges": [{ "text": d.text.as_str() }],
            });
            if let Err(e) = run.peer.notify("textDocument/didChange", params) {
                tracing::debug!("{}: didChange: {e}", server.name);
            }
        }
    }

    /// Reopens the Java files open on `server`'s instance `generation` (a `didClose`/`didOpen`
    /// pair each) once jdtls has imported the project. A file opened before the import resolves
    /// to the fallback standalone project, and jdtls never rebinds it to the real one: its later
    /// `didChange`s silently drop (the re-resolved compilation unit is no working copy), so the
    /// server's buffer keeps the text it was opened with and only workspace builds — nothing
    /// triggers one for an open file — refresh its diagnostics. Reopening resolves the file
    /// against the imported project; the document itself and its versions are unaffected.
    pub(crate) fn rebind_java_documents(&self, server: &Server, generation: u64) {
        let Some(run) = server.running_gen(generation) else { return };
        if run.caps.read().sync == SyncKind::None {
            return;
        }
        let mut docs = self.docs.lock();
        for d in docs.values_mut().filter(|d| d.language.as_str() == "java" && d.path.is_absolute()) {
            if !d.servers.iter().any(|a| a.server.id == server.id && a.opened_gen == Some(generation)) {
                continue;
            }
            if !run.opens_document(&d.language, &d.path) {
                continue;
            }
            d.symbols = None;
            if let Err(e) = run.peer.notify("textDocument/didClose", json!({ "textDocument": { "uri": d.uri } })) {
                tracing::debug!("{}: didClose: {e}", server.name);
                continue;
            }
            let language_id = self.languages.server_language_id(&d.language, &server.name);
            if let Err(e) = run.peer.notify("textDocument/didOpen", d.did_open_params(&language_id)) {
                tracing::debug!("{}: didOpen: {e}", server.name);
            }
        }
    }

    pub fn did_save(&self, doc: DocId, text: &str) {
        let mut docs = self.docs.lock();
        let Some(d) = docs.get_mut(&doc) else { return };
        // A save can rebuild the project (and the text may differ): ask for symbols again.
        d.symbols = None;
        if d.text.as_str() != text {
            Arc::make_mut(&mut d.text).set(text);
        }
        for a in &d.servers {
            let Some(run) = a.server.running() else { continue };
            if a.opened_gen != Some(run.generation) {
                continue;
            }
            let Some(include_text) = run.caps.read().save else { continue };
            let mut params = json!({ "textDocument": { "uri": d.uri } });
            if include_text {
                params["text"] = json!(text);
            }
            if let Err(e) = run.peer.notify("textDocument/didSave", params) {
                tracing::debug!("{}: didSave: {e}", a.server.name);
            }
        }
        drop(docs);
        self.schedule_pull(doc, None, Duration::ZERO);
        self.pull_dependents(doc);
    }

    pub fn did_close(&self, doc: DocId) {
        let _gate = self.attach_gate.lock();
        self.close_document(doc);
    }

    fn close_document(&self, doc: DocId) {
        let (d, path_closed) = {
            let mut docs = self.docs.lock();
            let Some(d) = docs.remove(&doc) else { return };
            let closed = !docs.values().any(|other| other.path == d.path);
            (d, closed)
        };
        if path_closed {
            // The servers forget the file with its last document, so their
            // version counter starts again with the next one.
            self.swapped.lock().remove(&d.path);
            self.served.lock().remove(&d.path);
            self.revision_versions.lock().remove(&d.path);
        }
        for a in &d.servers {
            self.forget_pulled(&a.server, &d.path, a.server.running().as_ref());
            let Some(run) = a.server.running() else { continue };
            if a.opened_gen == Some(run.generation)
                && run.opens_document(&d.language, &d.path)
                && let Err(e) = run.peer.notify("textDocument/didClose", json!({ "textDocument": { "uri": d.uri } }))
            {
                tracing::debug!("{}: didClose: {e}", a.server.name);
            }
        }
        for a in &d.servers {
            self.stop_when_idle(&a.server);
        }
    }

    // ---- idle servers ----

    /// Changes how long a server keeps running with no open document.
    pub fn set_idle_stop(&self, delay: Duration) {
        *self.idle_stop.write() = delay;
    }

    fn serves_documents(&self, server: &Server) -> bool {
        self.docs.lock().values().any(|d| d.servers.iter().any(|a| a.server.id == server.id))
    }

    /// Stops `server` once it has had no open document and no use for a while.
    fn stop_when_idle(&self, server: &Arc<Server>) {
        if self.serves_documents(server) {
            return;
        }
        self.idle_since.lock().insert(server.id, std::time::Instant::now());
        let (me, server, delay) = (self.me.clone(), server.clone(), *self.idle_stop.read());
        self.runtime.spawn(async move {
            tokio::time::sleep(delay).await;
            if let Some(me) = me.upgrade() {
                me.stop_idle(&server, delay).await;
            }
        });
    }

    async fn stop_idle(&self, server: &Arc<Server>, delay: Duration) {
        let _reconfigure = self.reconfigure_lock.lock().await;
        // Used again meanwhile: the later use has a timer of its own.
        if self.idle_since.lock().get(&server.id).is_none_or(|since| since.elapsed() < delay)
            || self.serves_documents(server)
        {
            return;
        }
        self.idle_since.lock().remove(&server.id);
        tracing::info!("{}: no open file needs it any more, stopping", server.name);
        self.stop_instance(server, true).await;
        let reopened = {
            let _gate = self.attach_gate.lock();
            let reopened = self.serves_documents(server);
            if !reopened {
                self.forget(std::slice::from_ref(server));
            }
            reopened
        };
        if reopened {
            self.ensure_started(server);
        }
    }

    // ---- request plumbing ----

    fn snapshot(&self, doc: DocId) -> IdeResult<DocSnap> {
        let docs = self.docs.lock();
        let d = docs.get(&doc).ok_or_else(|| IdeError::not_found(format!("{doc} is not open")))?;
        let servers = d.servers.iter().map(|a| a.server.clone()).collect();
        Ok(DocSnap {
            version: d.version,
            path: d.path.clone(),
            uri: d.uri.clone(),
            language: d.language.clone(),
            text: d.text.clone(),
            servers,
        })
    }

    async fn ready_targets(&self, servers: &[Arc<Server>], pred: impl Fn(&ServerCaps) -> bool) -> Vec<Target> {
        let ready = join_all(servers.iter().map(|s| s.wait_ready(START_WAIT))).await;
        servers.iter().zip(ready).filter_map(|(s, run)| Self::matching_target(s, run?, &pred)).collect()
    }

    fn matching_target(server: &Arc<Server>, run: Running, pred: impl Fn(&ServerCaps) -> bool) -> Option<Target> {
        let ok = pred(&run.caps.read());
        ok.then(|| Target::new(server.clone(), run))
    }

    async fn doc_targets(
        &self,
        doc: DocId,
        feature: &str,
        pred: impl Fn(&ServerCaps) -> bool,
    ) -> IdeResult<(DocSnap, Vec<Target>)> {
        self.doc_targets_impl(doc, feature, pred, true).await
    }

    async fn doc_targets_impl(
        &self,
        doc: DocId,
        feature: &str,
        pred: impl Fn(&ServerCaps) -> bool,
        restore: bool,
    ) -> IdeResult<(DocSnap, Vec<Target>)> {
        // A request on the working copy means the revision text must go.
        if restore {
            self.restore_revision(doc);
        }
        let snap = self.snapshot(doc)?;
        let targets = self.ready_targets(&snap.servers, pred).await;
        if targets.is_empty() {
            return Err(unsupported(&snap.servers, feature));
        }
        Ok((snap, targets))
    }

    async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        t: &Target,
        method: &str,
        params: P,
        cancel: Option<&CancellationToken>,
        timeout: Duration,
    ) -> IdeResult<R> {
        let params = serde_json::to_value(params).map_err(|e| IdeError::internal(e.to_string()))?;
        let cancel = cancel.cloned();
        let fut = async {
            let mut value = t.run.peer.request::<Value, Value>(method, params, cancel).await?;
            virtual_doc::normalize_uris(&mut value);
            convert::clamp_positions(&mut value);
            serde_json::from_value(value).map_err(|e| RpcError::Protocol(format!("{method}: {e}")))
        };

        match tokio::time::timeout(timeout, fut).await {
            Ok(r) => r.map_err(|e| rpc_err(&t.server.name, method, e)),
            Err(_) => Err(rpc_err(&t.server.name, method, RpcError::Timeout)),
        }
    }

    /// [`Self::call`], asked again when the server withdrew the answer because the text changed
    /// (`ContentModified`, which arrives as a cancellation as no cancel token is passed).
    /// The client advertises `retryOnContentModified` for the methods that use it.
    async fn call_retrying<P: Serialize + Clone, R: DeserializeOwned>(
        &self,
        t: &Target,
        method: &str,
        params: P,
        timeout: Duration,
    ) -> IdeResult<R> {
        let mut attempt = 0;
        loop {
            match self.call(t, method, params.clone(), None, timeout).await {
                Err(e) if e.kind == ErrorKind::Cancelled && attempt < STALE_RETRIES => {
                    attempt += 1;
                    tokio::time::sleep(STALE_RETRY_DELAY).await;
                }
                result => return result,
            }
        }
    }

    pub async fn hover(&self, doc: DocId, pos: Pos, cancel: CancellationToken) -> IdeResult<Option<Hover>> {
        let (snap, targets) = self.doc_targets(doc, "hover", |c| c.has("hoverProvider")).await?;
        let mut out = Outcome::new();
        for t in targets.iter() {
            let r: IdeResult<Option<lsp::Hover>> =
                loading::while_loading(&t.server, Some(&cancel), loading::LOADING_WAIT, Option::is_none, || {
                    self.call(t, "textDocument/hover", snap.pos_params(t, pos), Some(&cancel), DEFAULT_TIMEOUT)
                })
                .await;
            match r {
                // Still loading: no documentation yet, not an error.
                Err(e) if e.kind == ErrorKind::TimedOut && t.server.is_loading() => out.value = Some(None),
                Ok(Some(h)) => {
                    if let Some(h) = convert::hover(&self.conv(t.enc()), &snap.path, h) {
                        return Ok(Some(h));
                    }
                    out.value = Some(None);
                }
                Ok(None) => out.value = Some(None),
                Err(e) if e.kind == ErrorKind::Cancelled => return Err(e),
                Err(e) => out.fail(e),
            }
        }
        out.finish(None)
    }

    pub async fn goto(&self, doc: DocId, pos: Pos, kind: GotoKind) -> IdeResult<Vec<Location>> {
        self.goto_with(doc, pos, kind, true).await
    }

    /// [`Self::goto`]; `restore = false` answers with the text the servers
    /// already hold: the caller mapped its positions into that text, so putting
    /// the working copy back would both re-parse the file and invalidate the
    /// mapping.
    pub async fn goto_with(&self, doc: DocId, pos: Pos, kind: GotoKind, restore: bool) -> IdeResult<Vec<Location>> {
        if matches!(kind, GotoKind::Definition) {
            let snap = self.snapshot(doc)?;
            if let Some(result) =
                self.configuration_navigation(&snap, pos, false, false, &CancellationToken::new()).await?
                && !result.locations.is_empty()
            {
                return Ok(result.locations);
            }
        }
        let (method, cap, feature) = goto_method(kind);
        let (snap, targets) = self.doc_targets_impl(doc, feature, |c| c.has(cap), restore).await?;
        let result = self.goto_in(&snap, &targets, method, pos, None).await;
        // JDT's selection-based definition can name the functional interface method for an
        // inherited method reference. Ask the Java binding command when that is what came back,
        // when the caret is on a method reference, or when the server found no target at all.
        let method_reference = snap.language.as_str() == "java" && java_method_reference_at(&snap.text, pos);
        if kind == GotoKind::Definition
            && snap.language.as_str() == "java"
            && (method_reference
                || result.as_ref().is_ok_and(|locs| {
                    locs.is_empty()
                        || locs.iter().any(|l| {
                            let path = l.path.to_string_lossy().replace('\\', "/");
                            let uri = l.uri.as_deref().unwrap_or_default();
                            path.contains("java/util/function")
                                || path.contains("java.util.function")
                                || uri.contains("java/util/function")
                                || uri.contains("java.util.function")
                        })
                }))
            && let Ok(found) = self.java_method_reference_definition(&snap, pos, &targets).await
            && !found.is_empty()
        {
            return Ok(found);
        }
        result
    }

    /// Answers a definition inside a Git revision's text by swapping the working
    /// document in the server, the way a second isolated analysis would: the
    /// revision text stays in place while the diff pane is in use, and the
    /// working copy returns on the next request or edit that needs it.
    pub async fn revision_definition(&self, doc: DocId, text: &str, pos: Pos) -> IdeResult<Vec<Location>> {
        let path = {
            let docs = self.docs.lock();
            let Some(d) = docs.get(&doc) else { return Err(IdeError::not_found(format!("{doc} is not open"))) };
            d.path.clone()
        };
        *self.revision_busy.lock().entry(path.clone()).or_insert(0) += 1;
        // Cleared on drop as well: a cancelled request must not leave the file
        // marked busy, which would block every later restore. Keyed by path:
        // another document of the same file shares the server and the swap.
        let _busy = RevisionBusy { lsp: self, path: path.clone() };
        self.swap_revision_text(doc, text);
        self.goto(doc, pos, GotoKind::Definition).await
    }

    /// The version to send for a change the editor makes at `client`: the
    /// editor's own, unless a swap already moved the servers' counter on.
    fn send_version(&self, path: &Path, client: i32) -> i32 {
        let mut served = self.served.lock();
        let v = match served.get(path) {
            Some(e) => (client + e.offset).max(e.last + 1),
            None => client,
        };
        served.insert(path.to_path_buf(), ServedVersions { last: v, offset: v - client });
        v
    }

    /// The version the servers see when the file's text is swapped for a
    /// revision or put back: always new to them.
    fn swap_version(&self, path: &Path, client: i32) -> i32 {
        let mut served = self.served.lock();
        let v = served.get(path).map_or(client, |e| e.last) + 1;
        served.insert(path.to_path_buf(), ServedVersions { last: v, offset: v - client });
        v
    }

    /// The editor's version for a file the servers hold at `server`, so an edit
    /// they computed is checked against the document it belongs to.
    fn editor_version(&self, path: &Path, server: i32) -> i32 {
        self.served.lock().get(path).map_or(server, |e| server - e.offset)
    }

    /// Forgets a live swap when the working copy is edited: the text the
    /// servers hold is now stale, and the change that follows is sent in full.
    fn cancel_revision_swap(&self, doc: DocId) -> bool {
        let path = self.docs.lock().get(&doc).map(|d| d.path.clone());
        let Some(path) = path else { return false };
        self.swapped.lock().remove(&path).is_some()
    }

    /// Sends `text` as the document's content, keeping the working copy to
    /// restore. Notifications are sent after the lock is released.
    fn swap_revision_text(&self, doc: DocId, text: &str) {
        let mut docs = self.docs.lock();
        let Some(path) = docs.get(&doc).map(|d| d.path.clone()) else { return };
        // The working copy to restore: the entry's, if one is already swapped
        // (its text is the revision's now), else the document's own.
        let previous = match self.swapped.lock().get(&path).map(|s| s.text.clone()) {
            Some(working) => {
                // The document already holds this revision: nothing to send.
                if docs.get(&doc).is_some_and(|d| d.text.as_str() == text) {
                    return;
                }
                working
            }
            None => docs.get(&doc).map(|d| d.text.clone()).unwrap_or_else(|| Arc::new(DocText::new(""))),
        };
        let client = docs.get(&doc).map_or(0, |d| self.editor_version(&path, d.version));
        let version = self.swap_version(&path, client);
        let notifications = if let Some(d) = docs.get_mut(&doc) {
            d.version = version;
            d.text = Arc::new(DocText::new(text));
            full_text_notifications(d, text)
        } else {
            Vec::new()
        };
        self.swapped.lock().insert(path.clone(), SwappedRevision { text: previous });
        self.revision_versions.lock().insert(path.clone(), version);
        drop(docs);
        send_full_texts(notifications);
    }

    /// Whether a `publishDiagnostics` for `path` at `version` describes a Git revision's
    /// text: sent while the file is swapped, or naming the version the swap was sent at.
    pub(crate) fn revision_diagnostics(&self, path: &Path, version: Option<i32>) -> bool {
        self.is_swapped(path) || version.is_some_and(|v| self.revision_versions.lock().get(path) == Some(&v))
    }

    /// Whether the servers currently hold `path`'s text as a Git revision's.
    pub fn is_swapped(&self, path: &Path) -> bool {
        self.swapped.lock().contains_key(path)
    }

    /// While swapped: the revision's text the servers hold, and the working
    /// copy's text waiting to go back. Every document of the file shares both.
    pub fn swapped_texts(&self, path: &Path) -> Option<(String, String)> {
        let restored = self.swapped.lock().get(path)?.text.as_str().to_owned();
        let held = self.docs.lock().values().find(|d| d.path == path)?.text.as_str().to_owned();
        Some((held, restored))
    }

    /// Puts the working copy back on every document of the file: they share one
    /// server document, so they must share one text and one version too.
    fn restore_revision(&self, doc: DocId) -> bool {
        let path = self.docs.lock().get(&doc).map(|d| d.path.clone());
        let Some(path) = path else { return false };
        self.restore_revision_path(&path, true, Some(doc))
    }

    pub fn restore_revision_path(&self, path: &Path, check_busy: bool, caller: Option<DocId>) -> bool {
        if check_busy && self.revision_busy.lock().contains_key(path) {
            return false;
        }
        let Some(state) = self.swapped.lock().remove(path) else { return false };
        let mut docs = self.docs.lock();
        let client = docs.values().find(|d| d.path == path).map_or(0, |d| self.editor_version(path, d.version));
        let version = self.swap_version(path, client);
        for other in docs.values_mut().filter(|d| d.path == path) {
            other.text = state.text.clone();
            other.version = version;
        }
        // Send through a document the servers have open. Every document of the
        // file now holds the same text and the same version.
        let notifications = caller
            .and_then(|id| docs.get(&id))
            .or_else(|| docs.values().find(|d| d.path == path))
            .map(|d| full_text_notifications(d, d.text.as_str()))
            .unwrap_or_default();
        drop(docs);
        send_full_texts(notifications);
        true
    }

    /// Library classes in `jar:` targets that have no cached sources jar: the official Kotlin
    /// LSP decompiles them to signatures only (`/* compiled code */`). When jdtls is running,
    /// the same class from its Java model instead, decompiled with method bodies and navigable.
    /// Its documents belong to jdtls ([`Self::virtual_document`] records it).
    async fn jdt_library_classes(&self, snap: &DocSnap, pos: Pos, locs: Vec<Location>) -> Vec<Location> {
        let lib_class = |u: &str| {
            (u.starts_with("jar:") && u.ends_with(".class"))
                || (u.starts_with("jdt://contents/") && u.contains(".class"))
        };
        if !locs.iter().any(|l| l.uri.as_deref().is_some_and(lib_class))
            || !self.servers.lock().iter().any(|s| s.name == jdtls::SERVER && s.running().is_some())
        {
            return locs;
        }
        let name = library_source::identifier_at(snap.text.line(pos.line as usize), pos.col).map(str::to_owned);
        let mut out = Vec::with_capacity(locs.len());
        for loc in locs {
            let Some(original) = loc.uri.as_deref().filter(|u| lib_class(u)) else {
                out.push(loc);
                continue;
            };
            let jdt = original.starts_with("jdt:");
            let uri = if !jdt {
                let Some(entry) = library_source::parse(original) else {
                    out.push(loc);
                    continue;
                };
                // The Kotlin server may name the jar by another path than jdtls (its own copy of a
                // `system`-scope jar): its stub would be all the user gets, so take jdtls' only class
                // of that name.
                match self.archive_class(entry.jar, entry.entry, true).await {
                    Ok(uri) => uri,
                    Err(e) => {
                        tracing::info!("library class stays a stub: {}", e.message);
                        out.push(loc);
                        continue;
                    }
                }
            } else {
                original.to_owned()
            };
            let destination = if uri == snap.uri.as_str() { None } else { self.virtual_document(&uri).await.ok() };
            let text = if uri == snap.uri.as_str() {
                Some(snap.text.as_str())
            } else {
                destination.as_ref().map(|doc| doc.text.as_str())
            };
            let range = match (&name, text) {
                // jdtls' own class: its range is exact (overloads included) unless it maps a
                // Lombok-generated member onto the annotation or class header, which doesn't
                // name the member; only then look the declaration up in the source.
                (Some(name), Some(text)) if jdt => {
                    let line = text.lines().nth(loc.range.start.line as usize).unwrap_or_default();
                    if library_source::identifier_at(line, loc.range.start.col) == Some(name.as_str()) {
                        loc.range
                    } else {
                        Some(library_source::declaration_range(text, name))
                            .filter(|r| *r != Range::default())
                            .unwrap_or(loc.range)
                    }
                }
                (Some(name), Some(text)) => library_source::declaration_range(text, name),
                _ if jdt => loc.range,
                _ => Range::default(),
            };
            out.push(if jdt {
                Location { range, ..loc }
            } else {
                Location { path: uri.clone().into(), range, uri: Some(uri) }
            });
        }
        out
    }

    async fn goto_in(
        &self,
        snap: &DocSnap,
        targets: &[Target],
        method: &str,
        pos: Pos,
        cancel: Option<&CancellationToken>,
    ) -> IdeResult<Vec<Location>> {
        let mut out = Outcome::new();
        for t in targets.iter() {
            let incomplete = |r: &Option<lsp::GotoDefinitionResponse>| {
                goto_is_empty(r) || (t.server.config.tsserver_project && goto_only_in(r, &snap.uri))
            };
            let r = loading::while_loading(&t.server, cancel, loading::LOADING_WAIT, incomplete, || {
                self.call::<_, Option<lsp::GotoDefinitionResponse>>(
                    t,
                    method,
                    snap.pos_params(t, pos),
                    cancel,
                    DEFAULT_TIMEOUT,
                )
            })
            .await;
            match r {
                Ok(Some(r)) => {
                    let mut locs = convert::goto_response(&self.conv(t.enc()), r);
                    locs.iter_mut().for_each(|l| self.use_open_jdt_source(snap, &mut l.path, &mut l.uri));
                    let locs = library_sources(snap, &self.project_root, pos, locs).await;
                    self.note_virtual(&t.server, locs.iter().map(|l| l.uri.as_deref()));
                    let locs = self.jdt_library_classes(snap, pos, locs).await;
                    if !locs.is_empty() {
                        return Ok(locs);
                    }
                    out.value = Some(Vec::new());
                }
                Ok(None) => out.value = Some(Vec::new()),
                Err(e) => out.fail(e),
            }
        }
        out.finish(Vec::new())
    }

    pub async fn document_highlights(&self, doc: DocId, pos: Pos) -> IdeResult<Vec<Highlight>> {
        let (snap, targets) =
            self.doc_targets(doc, "document highlights", |c| c.has("documentHighlightProvider")).await?;
        let mut out = Outcome::new();
        for t in &targets {
            let r = self
                .call::<_, Option<Vec<lsp::DocumentHighlight>>>(
                    t,
                    "textDocument/documentHighlight",
                    snap.pos_params(t, pos),
                    None,
                    DEFAULT_TIMEOUT,
                )
                .await;
            match r {
                Ok(Some(hs)) if !hs.is_empty() => {
                    let conv = self.conv(t.enc());
                    return Ok(hs.into_iter().map(|h| convert::highlight(&conv, &snap.path, h)).collect());
                }
                Ok(_) => out.value = Some(Vec::new()),
                Err(e) => out.fail(e),
            }
        }
        out.finish(Vec::new())
    }

    pub async fn document_symbols(&self, doc: DocId) -> IdeResult<Option<Vec<OutlineItem>>> {
        let snap = self.snapshot(doc)?;
        let targets = self.ready_targets(&snap.servers, |c| c.has("documentSymbolProvider")).await;
        let servers: Vec<_> = targets.iter().map(|t| (t.server.id, t.run.generation)).collect();
        let version = snap.version;
        let started = std::time::Instant::now();
        let me = self.me.upgrade().ok_or_else(IdeError::cancelled)?;
        let (answer, joined) = {
            let mut docs = self.docs.lock();
            let mut d = docs.get_mut(&doc).filter(|d| d.version == version);
            let asking = d
                .as_ref()
                .and_then(|d| d.symbols.as_ref())
                .filter(|r| r.version == version && r.servers == servers)
                .and_then(|r| r.answer.upgrade())
                .filter(|s| s.peek().is_none());
            match asking {
                Some(shared) => (shared, Some((snap, targets))),
                None => {
                    let shared: SharedSymbols =
                        async move { me.ask_document_symbols(&snap, &targets).await }.boxed().shared();
                    if let Some(d) = d.as_mut() {
                        d.symbols = shared.downgrade().map(|answer| SymbolsRequest { version, servers, answer });
                    }
                    (shared, None)
                }
            }
        };
        let result = answer.clone().await;
        // Only requests in flight are shared: a server can answer differently for the same text
        // later (a build, a classpath or settings change), so the next caller asks again.
        {
            let mut docs = self.docs.lock();
            if let Some(d) = docs.get_mut(&doc)
                && d.symbols.as_ref().and_then(|r| r.answer.upgrade()).is_some_and(|s| s.ptr_eq(&answer))
            {
                d.symbols = None;
            }
        }
        // A caller that joined late would have had its own timeout: a failure isn't its answer.
        // It asks again within what is left of that timeout.
        match (result, joined) {
            (Err(e), Some((snap, targets))) => match DEFAULT_TIMEOUT.checked_sub(started.elapsed()) {
                Some(left) => {
                    tokio::time::timeout(left, self.ask_document_symbols(&snap, &targets)).await.unwrap_or(Err(e))
                }
                None => Err(e),
            },
            (result, _) => result,
        }
    }

    /// Callers after this don't join a symbols request of `path` (of every document for `None`)
    /// sent before: the server analysed again (a build, a classpath change).
    pub(crate) fn forget_document_symbols(&self, path: Option<&Path>) {
        for d in self.docs.lock().values_mut().filter(|d| path.is_none_or(|p| d.path == p)) {
            d.symbols = None;
        }
    }

    async fn ask_document_symbols(&self, snap: &DocSnap, targets: &[Target]) -> SymbolsAnswer {
        let mut out = Outcome::new();
        for t in targets {
            let params = json!({ "textDocument": snap.ident() });
            match self
                .call::<_, Option<lsp::DocumentSymbolResponse>>(
                    t,
                    "textDocument/documentSymbol",
                    params,
                    None,
                    DEFAULT_TIMEOUT,
                )
                .await
            {
                Ok(Some(r)) => return Ok(Some(convert::document_symbols(&self.conv(t.enc()), &snap.path, r))),
                Ok(None) => out.value = Some(Some(Vec::new())),
                Err(e) => out.fail(e),
            }
        }
        out.finish(None)
    }

    pub async fn workspace_symbols(&self, query: &str, cancel: CancellationToken) -> IdeResult<Vec<WorkspaceSymbol>> {
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        self.workspace_symbols_of(servers, query, cancel).await
    }

    pub(crate) async fn workspace_symbols_of(
        &self,
        servers: Vec<Arc<Server>>,
        query: &str,
        cancel: CancellationToken,
    ) -> IdeResult<Vec<WorkspaceSymbol>> {
        let targets = self.ready_targets(&servers, |c| c.has("workspaceSymbolProvider")).await;
        if targets.is_empty() {
            return Err(unsupported(&servers, "workspace symbols"));
        }
        let requests = targets.iter().map(|t| {
            let cancel = &cancel;
            async move {
                let r = self
                    .call::<_, Option<lsp::WorkspaceSymbolResponse>>(
                        t,
                        "workspace/symbol",
                        json!({ "query": query }),
                        Some(cancel),
                        DEFAULT_TIMEOUT,
                    )
                    .await;
                (t, r)
            }
        });
        let mut out = Outcome::new();
        for (t, r) in join_all(requests).await {
            match r {
                Ok(r) => {
                    let acc = out.value.get_or_insert_with(Vec::new);
                    if let Some(r) = r {
                        let syms = convert::workspace_symbols(&self.conv(t.enc()), r);
                        self.note_virtual(&t.server, syms.iter().map(|s| s.location.uri.as_deref()));
                        acc.extend(syms);
                    }
                }
                Err(e) => out.fail(e),
            }
        }
        if cancel.is_cancelled() {
            return Err(IdeError::cancelled());
        }
        out.finish(Vec::new())
    }

    // ---- file operations (`workspace/willRenameFiles`, `workspace/didRenameFiles`) ----

    /// `{ files: [{ oldUri, newUri }] }` for the moves `t`'s `op` filters accept.
    fn file_op_params(t: &Target, op: &str, moves: &[(PathBuf, PathBuf, bool)]) -> Option<Value> {
        let caps = t.caps();
        let filters = file_ops::parse_filters(caps.file_operation(op))?;
        let files: Vec<Value> = moves
            .iter()
            .filter(|(from, _, is_dir)| file_ops::any_match(&filters, from, *is_dir))
            .map(|(from, to, _)| json!({ "oldUri": uri::path_to_uri(from), "newUri": uri::path_to_uri(to) }))
            .collect();
        (!files.is_empty()).then(|| json!({ "files": files }))
    }

    /// Tells running servers that files or folders moved (`moves`: from → to, after the move).
    pub fn did_rename_files(&self, moves: &[(PathBuf, PathBuf)]) {
        if !moves.is_empty() {
            self.configuration_cache.lock().invalidate_paths();
        }
        let moves: Vec<(PathBuf, PathBuf, bool)> =
            moves.iter().map(|(f, t)| (f.clone(), t.clone(), t.is_dir())).collect();
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        for s in servers {
            let Some(run) = s.running() else { continue };
            let t = Target::new(s.clone(), run);
            let Some(params) = Self::file_op_params(&t, "didRename", &moves) else { continue };
            if let Err(e) = t.run.peer.notify("workspace/didRenameFiles", params) {
                tracing::debug!("{}: didRenameFiles: {e}", s.name);
            }
        }
    }

    /// Files that changed on disk, outside the editor too (a checkout, another tool), sent to
    /// running servers through `workspace/didChangeWatchedFiles`. A server that registered file
    /// watchers hears of what they match, including `excluded_dirs` (folders in excluded or
    /// ignored trees whose entries came or went, reported as created): a package installed
    /// into `.venv` or a `go.mod` rewritten by `go get` is picked up without a restart. Other
    /// servers hear of their languages' files under their root; without it jdtls's incremental
    /// build never sees them, so a launch runs stale classes.
    ///
    /// Creates and changes for documents synced on a server's current instance are left out.
    /// Their text reaches the server through `didOpen`/`didChange`, including clean-buffer
    /// reloads. A server that re-reads the file on the watched change (csharp-ls) would apply
    /// the reload and then the `didChange` computed against the pre-reload copy, so it would
    /// keep analysing content that diverges from both the disk and the editor (#1780).
    /// Deletions still reach it: document sync does not describe workspace membership.
    pub fn watched_files_changed(
        &self,
        created: &[PathBuf],
        modified: &[PathBuf],
        removed: &[PathBuf],
        excluded_dirs: &[PathBuf],
    ) {
        self.watched_files_changed_for(None, created, modified, removed, excluded_dirs);
    }

    /// As `watched_files_changed`, with ignored paths that require a matching registered watcher.
    pub fn watched_files_changed_with_ignored(
        &self,
        created: &[PathBuf],
        modified: &[PathBuf],
        removed: &[PathBuf],
        excluded_dirs: &[PathBuf],
        ignored: [&[PathBuf]; 3],
    ) {
        self.dispatch_watched_files(None, created, modified, removed, excluded_dirs, ignored);
    }

    /// Until the returned value is dropped, rust-analyzer hears of watched file changes only then,
    /// in order: it must not react to files a VCS command put aside while it runs (#11730).
    pub fn hold_watched_files(&self) -> WatchedFilesHold<'_> {
        self.watched_hold.hold();
        WatchedFilesHold(self)
    }

    /// [`Self::watched_files_changed`] for the servers in `only` (all when `None`).
    pub(crate) fn watched_files_changed_for(
        &self,
        only: Option<&HashSet<ide_core::ServerId>>,
        created: &[PathBuf],
        modified: &[PathBuf],
        removed: &[PathBuf],
        excluded_dirs: &[PathBuf],
    ) {
        self.dispatch_watched_files(only, created, modified, removed, excluded_dirs, [&[]; 3]);
    }

    fn dispatch_watched_files(
        &self,
        only: Option<&HashSet<ide_core::ServerId>>,
        created: &[PathBuf],
        modified: &[PathBuf],
        removed: &[PathBuf],
        excluded_dirs: &[PathBuf],
        [ignored_created, ignored_modified, ignored_removed]: [&[PathBuf]; 3],
    ) {
        use file_watch::Change;
        if !created.is_empty()
            || !removed.is_empty()
            || !excluded_dirs.is_empty()
            || !ignored_created.is_empty()
            || !ignored_removed.is_empty()
        {
            self.configuration_cache.lock().invalidate_paths();
        }
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        let open: HashMap<(ide_core::ServerId, u64), HashSet<PathBuf>> = {
            let docs = self.docs.lock();
            let mut open: HashMap<_, HashSet<_>> = HashMap::new();
            for d in docs.values() {
                for a in &d.servers {
                    if let Some(generation) = a.opened_gen {
                        open.entry((a.server.id, generation))
                            .or_default()
                            .extend([d.path.clone(), d.canonical.clone()]);
                    }
                }
            }
            open
        };
        let canonical: HashMap<_, _> = created
            .iter()
            .chain(modified)
            .chain(ignored_created)
            .chain(ignored_modified)
            .filter_map(|p| ide_core::canonicalize(p).ok().map(|c| (p, c)))
            .collect();
        // The tree also reports an ignored removal when it cannot tell whether a directory vanished.
        let ignored_deletions: HashSet<_> = ignored_removed.iter().collect();
        for s in servers {
            if only.is_some_and(|only| !only.contains(&s.id)) {
                continue;
            }
            let Some(run) = s.running() else { continue };
            let open = open.get(&(s.id, run.generation)).filter(|_| run.caps.read().sync != SyncKind::None);
            // jdtls owns its annotation-processor output; javac's copy of those files is not an edit.
            let jdtls = s.name == "jdtls";
            let send = |p: &PathBuf, change: Change| {
                if jdtls && jdtls::is_processor_output(p) {
                    return false;
                }
                change == Change::Deleted
                    || !open
                        .is_some_and(|paths| paths.contains(p) || canonical.get(p).is_some_and(|c| paths.contains(c)))
            };
            let all = [(created, Change::Created), (modified, Change::Changed), (removed, Change::Deleted)]
                .into_iter()
                .flat_map(|(paths, change)| paths.iter().map(move |p| (p, change)))
                .filter(|(p, change)| *change != Change::Deleted || !ignored_deletions.contains(p));
            let watchers = run.watchers.read();
            let roots = self.server_workspace_roots(&s);
            let changes: Vec<(&PathBuf, Change)> = if watchers.is_empty() {
                let languages = s.languages();
                all.filter(|(p, change)| {
                    roots.iter().any(|root| p.starts_with(root))
                        && languages.contains(&self.languages.detect(p, None))
                        && send(p, *change)
                })
                .collect()
            } else {
                let ignored = [
                    (ignored_created, Change::Created),
                    (ignored_modified, Change::Changed),
                    (ignored_removed, Change::Deleted),
                ]
                .into_iter()
                .flat_map(|(paths, change)| paths.iter().map(move |p| (p, change)));
                all.chain(excluded_dirs.iter().map(|p| (p, Change::Created)))
                    .chain(ignored)
                    .filter(|(p, change)| roots.iter().any(|root| watchers.wants(root, p, *change)) && send(p, *change))
                    .collect()
            };
            drop(watchers);
            if changes.is_empty() {
                continue;
            }
            // A Java server (jdtls, java-analyzer) rebuilds a source file that changed on disk but
            // keeps the diagnostics of the open files it checked before: a reference to a class
            // another tool adds (a code generator's output) stays "cannot be resolved" until the
            // file is edited or reopened. Sending the open files again makes it check them
            // against the new sources.
            let recheck_open = (jdtls || s.languages().iter().any(|l| l.as_str() == "java"))
                && changes.iter().any(|(p, _)| p.extension().is_some_and(|e| e == "java"));
            let changes: Vec<Value> =
                changes.iter().map(|(p, c)| json!({ "uri": uri::path_to_uri(p), "type": *c as u8 })).collect();
            let generation = run.generation;
            if s.name == "rust-analyzer" {
                self.watched_hold.run(
                    self,
                    Box::new(move |lsp: &LspManager| lsp.send_watched_files(&s, generation, changes, recheck_open)),
                );
            } else {
                self.send_watched_files(&s, generation, changes, recheck_open);
            }
        }
    }

    /// Tells `s` of `changes`, unless it restarted since they were worked out for it.
    fn send_watched_files(&self, s: &Server, generation: u64, changes: Vec<Value>, recheck_open: bool) {
        let Some(run) = s.running_gen(generation) else { return };
        if let Err(e) = run.peer.notify("workspace/didChangeWatchedFiles", json!({ "changes": changes })) {
            tracing::debug!("{}: didChangeWatchedFiles: {e}", s.name);
        } else if recheck_open {
            self.recheck_documents(s, generation);
        }
    }

    /// [`Self::resync_documents`], then pulls their diagnostics from `server` again.
    fn recheck_documents(&self, server: &Server, generation: u64) {
        self.resync_documents(server, generation);
        let docs: Vec<DocId> = self
            .docs
            .lock()
            .iter()
            .filter(|(_, d)| d.servers.iter().any(|a| a.server.id == server.id && a.opened_gen == Some(generation)))
            .map(|(id, _)| *id)
            .collect();
        for doc in docs {
            self.schedule_pull(doc, Some(server), pull::AFTER_EDIT);
        }
    }

    /// Called with the folders outside the project that servers registered file watchers
    /// for (a virtualenv elsewhere, a path dependency), whenever they change. Changes
    /// below them go to [`Self::watched_files_changed`].
    pub fn set_file_watch_roots_hook(&self, hook: Box<WatchRootsFn>) {
        *self.watch_roots_hook.write() = Some(Arc::from(hook));
        self.file_watch_roots_changed();
    }

    pub(crate) fn file_watch_roots_changed(&self) {
        let Some(hook) = self.watch_roots_hook.read().clone() else { return };
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        let mut roots: Vec<PathBuf> = Vec::new();
        for run in servers.iter().filter_map(|s| s.instance()) {
            roots.extend(
                run.watchers.read().bases().filter(|b| !b.starts_with(&self.project_root)).map(Path::to_path_buf),
            );
        }
        roots.sort();
        roots.dedup();
        // Sorted, so a folder's subfolders follow it.
        let mut outer: Vec<PathBuf> = Vec::new();
        for r in roots {
            if !outer.last().is_some_and(|o| r.starts_with(o)) {
                outer.push(r);
            }
        }
        hook(outer);
    }

    pub async fn semantic_tokens(&self, doc: DocId) -> IdeResult<Option<SemanticTokens>> {
        let snap = self.snapshot(doc)?;
        let targets = self
            .ready_targets(&snap.servers, |c| {
                (c.semantic_tokens_full() || c.semantic_tokens_range()) && c.semantic_legend.is_some()
            })
            .await;
        let Some(t) = targets.iter().find(|t| t.caps().semantic_tokens_full()).or(targets.first()) else {
            return Ok(None);
        };
        let by_range = |doc_state: Option<&DocState>| {
            !t.caps().semantic_tokens_full()
                || doc_state.and_then(|d| d.semantic_by_range) == Some((t.server.id, t.run.generation))
        };
        if by_range(self.docs.lock().get(&doc)) {
            return Ok(Some(self.decoded_semantic_tokens(t, &snap, &[], true)));
        }
        let data = match self.semantic_token_data(doc, &snap, t).await {
            Ok(Some(data)) => data,
            Ok(None) => return Ok(None),
            // Any failure, not one server's wording: a size limit, a timeout on a huge file…
            Err(e)
                if t.caps().semantic_tokens_range()
                    && !matches!(e.kind, ErrorKind::Cancelled | ErrorKind::Unavailable) =>
            {
                tracing::debug!("{}: semanticTokens/full: {}; asking by range", t.server.name, e.message);
                if let Some(d) = self.docs.lock().get_mut(&doc) {
                    d.semantic_by_range = Some((t.server.id, t.run.generation));
                    d.semantic_tokens = None;
                }
                return Ok(Some(self.decoded_semantic_tokens(t, &snap, &[], true)));
            }
            Err(e) => return Err(e),
        };
        Ok(Some(self.decoded_semantic_tokens(t, &snap, &data, false)))
    }

    /// The semantic tokens of `range` (`textDocument/semanticTokens/range`), for a document whose
    /// whole-file answer came back `by_range`.
    pub async fn semantic_tokens_range(
        &self,
        doc: DocId,
        range: Range,
        cancel: CancellationToken,
    ) -> IdeResult<Option<SemanticTokens>> {
        let snap = self.snapshot(doc)?;
        let targets =
            self.ready_targets(&snap.servers, |c| c.semantic_tokens_range() && c.semantic_legend.is_some()).await;
        let Some(t) = targets.first() else { return Ok(None) };
        let params = json!({ "textDocument": snap.ident(), "range": snap.range(t, range) });
        let r: Option<Value> =
            self.call(t, "textDocument/semanticTokens/range", params, Some(&cancel), DEFAULT_TIMEOUT).await?;
        let Some(data) = r.as_ref().and_then(semantic_token_array) else { return Ok(None) };
        Ok(Some(self.decoded_semantic_tokens(t, &snap, &data, false)))
    }

    fn decoded_semantic_tokens(&self, t: &Target, snap: &DocSnap, data: &[i64], by_range: bool) -> SemanticTokens {
        let (enc, legend) = {
            let caps = t.caps();
            (caps.encoding, caps.semantic_legend.clone().unwrap_or_default())
        };
        let text = (enc != Encoding::Utf16 && !data.is_empty())
            .then(|| self.text_for_path(&snap.path).unwrap_or(snap.text.clone()));
        SemanticTokens {
            data: convert::decode_semantic_tokens(data, enc, text.as_deref()),
            token_types: legend.0,
            token_modifiers: legend.1,
            by_range,
        }
    }

    /// The server's raw token data for the document: a delta on its previous answer when it
    /// supports them, else (or when the delta can't be used) everything.
    async fn semantic_token_data(&self, doc: DocId, snap: &DocSnap, t: &Target) -> IdeResult<Option<Arc<Vec<i64>>>> {
        let previous = t
            .caps()
            .semantic_tokens_delta()
            .then(|| {
                let docs = self.docs.lock();
                let p = docs.get(&doc)?.semantic_tokens.as_ref()?;
                (p.server == t.server.id && p.generation == t.run.generation)
                    .then(|| (p.result_id.clone(), p.data.clone()))
            })
            .flatten();
        let mut answer = None;
        if let Some((result_id, base)) = previous {
            let params = json!({ "textDocument": snap.ident(), "previousResultId": result_id });
            match self
                .call_retrying::<_, Option<Value>>(t, "textDocument/semanticTokens/full/delta", params, DEFAULT_TIMEOUT)
                .await
            {
                Ok(Some(v)) => {
                    let data = match v.get("edits").and_then(Value::as_array) {
                        Some(edits) => convert::apply_semantic_token_edits(&base, edits),
                        None => semantic_token_array(&v),
                    };
                    answer = data.map(|d| (v.get("resultId").and_then(Value::as_str).map(str::to_owned), d));
                }
                Ok(None) => {}
                Err(e) => tracing::debug!("{}: semanticTokens/full/delta: {}", t.server.name, e.message),
            }
        }
        if answer.is_none() {
            let params = json!({ "textDocument": snap.ident() });
            let r: Option<Value> =
                self.call_retrying(t, "textDocument/semanticTokens/full", params, DEFAULT_TIMEOUT).await?;
            answer = r.and_then(|v| {
                Some((v.get("resultId").and_then(Value::as_str).map(str::to_owned), semantic_token_array(&v)?))
            });
        }
        let Some((result_id, data)) = answer else {
            if let Some(d) = self.docs.lock().get_mut(&doc) {
                d.semantic_tokens = None;
            }
            return Ok(None);
        };
        let data = Arc::new(data);
        if let Some(d) = self.docs.lock().get_mut(&doc) {
            d.semantic_tokens = result_id.map(|result_id| SemanticTokensResult {
                server: t.server.id,
                generation: t.run.generation,
                result_id,
                data: data.clone(),
            });
        }
        Ok(Some(data))
    }

    // ---- virtual documents ----

    /// Remembers which server returned virtual URIs, so their contents and
    /// requests inside them go back to it.
    /// A library source that is open keeps its URI in jdtls' answers, which can come from another
    /// project of the workspace: the declaration at the caret would be a jump to itself in a
    /// second tab, and the file's own usages would be another file's.
    fn use_open_jdt_source(&self, snap: &DocSnap, path: &mut ide_core::IpcPath, uri: &mut Option<String>) {
        let Some(named) = uri.as_deref().filter(|u| u.starts_with("jdt:") && *u != snap.uri.as_str()) else {
            return;
        };
        let open = if virtual_doc::same_jdt_source(snap.uri.as_str(), named) {
            snap.uri.to_string()
        } else {
            let docs = self.docs.lock();
            let mut same = docs.values().map(|d| d.uri.as_str()).filter(|u| virtual_doc::same_jdt_source(u, named));
            let Some(first) = same.next() else { return };
            // The one it names comes first when several are open.
            if first == named || same.any(|u| u == named) {
                return;
            }
            first.to_owned()
        };
        *path = PathBuf::from(&open).into();
        *uri = Some(open);
    }

    fn note_virtual<'u>(&self, server: &Arc<Server>, uris: impl Iterator<Item = Option<&'u str>>) {
        let mut origins = None;
        for uri in uris.flatten() {
            origins.get_or_insert_with(|| self.virtual_origins.lock()).insert(uri.to_owned(), server.id);
        }
    }

    fn origin_server(&self, uri: &str) -> Option<Arc<Server>> {
        let id = *self.virtual_origins.lock().get(uri)?;
        self.servers.lock().iter().find(|s| s.id == id).cloned()
    }

    /// Contents of a virtual document, from the server that owns `uri`:
    /// `workspace/textDocumentContent` (LSP 3.18) when the server serves the
    /// scheme, jdtls' `java/classFileContents` for `jdt:` URIs. A `jar:` entry
    /// is read from its archive, a `jar:` class shown as its library source
    /// (see [`library_source`]) or else decompiled by the server. Cached.
    pub async fn virtual_document(&self, uri: &str) -> IdeResult<VirtualDocument> {
        self.virtual_document_with_provider(uri).await.map(|content| content.document)
    }

    /// Reads the content together with the provider of a JDT class.
    pub async fn virtual_document_with_provider(&self, uri: &str) -> IdeResult<VirtualDocumentContent> {
        self.read_virtual_document(uri, None).await
    }

    /// Re-reads an open library class, preferring the server that supplied its displayed text.
    pub(crate) async fn refresh_virtual(&self, doc: DocId, uri: &str) -> IdeResult<VirtualDocumentContent> {
        self.read_virtual_document(uri, Some(doc)).await
    }

    async fn read_virtual_document(&self, uri: &str, doc: Option<DocId>) -> IdeResult<VirtualDocumentContent> {
        let scheme = virtual_doc::scheme(uri);
        let refresh_jdt = scheme == "jdt" && doc.is_some();
        let cached = (!refresh_jdt).then(|| self.virtual_docs.lock().get(uri).cloned()).flatten();
        if let Some(d) = cached {
            let stamp = self.virtual_stamps.lock().get(uri).copied();
            let current = {
                let uri = uri.to_owned();
                tokio::task::spawn_blocking(move || virtual_doc::archive_modified(&uri)).await.ok().flatten()
            };
            if stamp.is_none() || stamp == current {
                return Ok(d);
            }
            let mut cache = self.virtual_docs.lock();
            cache.remove(uri);
            self.jdt_text_servers.lock().remove(uri);
        }
        let jar_class = scheme == "jar" && library_source::parse(uri).is_some_and(|e| e.entry.ends_with(".class"));
        if scheme == "jar" {
            let found = {
                let uri = uri.to_owned();
                tokio::task::spawn_blocking(move || read_jar_source(&uri, None)).await.ok().flatten()
            };
            if let Some((entry, loaded)) = found {
                return self.store_jar_entry(uri, entry, loaded);
            }
        }
        let class_file = scheme == "jdt" || (scheme == "file" && uri.ends_with(".class"));
        let origin = doc
            .and_then(|doc| self.docs.lock().get(&doc).and_then(DocState::jdt_provider))
            .or_else(|| self.jdt_text_server(uri));
        let mut servers: Vec<Arc<Server>> = origin.iter().cloned().collect();
        servers.extend(self.servers.lock().iter().filter(|s| Some(s.id) != origin.as_ref().map(|o| o.id)).cloned());
        let targets = self.ready_targets(&servers, |_| true).await;
        let mut error = None;
        for t in &targets {
            let languages = t.server.languages();
            let mut description = None;
            let serves_scheme = t.caps().content_schemes().iter().any(|s| s == scheme);
            let result: IdeResult<Option<String>> = if serves_scheme && !class_file {
                self.call::<_, Option<Value>>(
                    t,
                    "workspace/textDocumentContent",
                    json!({ "uri": uri }),
                    None,
                    LONG_TIMEOUT,
                )
                .await
                .map(|v| v.and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_owned)))
            } else if class_file && languages.iter().any(|l| l.as_str() == "java") {
                self.call::<_, Option<String>>(t, "java/classFileContents", json!({ "uri": uri }), None, LONG_TIMEOUT)
                    .await
            } else if scheme == "csharp" && t.server.name == "csharp-ls" {
                self.call::<_, Option<virtual_doc::CSharpMetadata>>(
                    t,
                    "csharp/metadata",
                    json!({ "textDocument": { "uri": uri } }),
                    None,
                    LONG_TIMEOUT,
                )
                .await
                .map(|metadata| {
                    metadata.map(|m| {
                        description = m.assembly_name.filter(|name| !name.is_empty());
                        m.source
                    })
                })
            } else if jar_class && t.caps().commands().iter().any(|c| c == "decompile") {
                // The official Kotlin LSP: `decompile` answers `{ code, language }`.
                self.call::<_, Option<Value>>(
                    t,
                    "workspace/executeCommand",
                    json!({ "command": "decompile", "arguments": [uri] }),
                    None,
                    LONG_TIMEOUT,
                )
                .await
                .map(|v| {
                    v.and_then(|v| match v {
                        Value::String(text) => Some(text),
                        v => ["code", "text", "content"]
                            .iter()
                            .find_map(|k| v.get(k).and_then(Value::as_str))
                            .map(str::to_owned),
                    })
                })
            } else {
                continue;
            };
            let text = match result {
                Ok(Some(text)) if !text.is_empty() => text,
                Ok(_) => continue,
                Err(e) => {
                    error.get_or_insert(e);
                    continue;
                }
            };
            // jdtls decodes attached sources itself: its attachment encoding is
            // the document's real charset, and editable ones can be re-decoded.
            let decoding = if scheme == "jdt" && t.server.name == jdtls::SERVER && !virtual_doc::is_decompiled(&text) {
                match self.jdt_source_attachment(uri, t).await {
                    Some(att) if att.path.is_some() => Decoding {
                        encoding: att.encoding.unwrap_or_else(|| "utf-8".into()),
                        has_bom: false,
                        can_reload: att.can_edit_encoding,
                    },
                    _ => Decoding::server_text(),
                }
            } else {
                Decoding::server_text()
            };
            let origin = if scheme == "jdt" {
                VirtualTextOrigin::Jdt { target: t, replace: refresh_jdt }
            } else {
                VirtualTextOrigin::Server(Some(t.server.id))
            };
            match self.store_virtual(uri, text, None, description, &languages, origin, decoding) {
                Ok(doc) => return Ok(doc),
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
        if jar_class && error.is_none() {
            return Err(IdeError::not_found(format!(
                "no source or decompiler is available for {}: its sources jar is not in the local Maven or Gradle cache, and no language server decompiles it",
                virtual_doc::title(uri, false)
            )));
        }
        Err(error.unwrap_or_else(|| IdeError::not_found(format!("no language server provides the contents of {uri}"))))
    }

    /// Caches `text` as the virtual document `uri`, titled `title` (else after the URI).
    #[allow(clippy::too_many_arguments)]
    fn store_virtual(
        &self,
        uri: &str,
        text: String,
        title: Option<String>,
        description: Option<String>,
        languages: &[LanguageId],
        origin: VirtualTextOrigin<'_>,
        decoding: Decoding,
    ) -> IdeResult<VirtualDocumentContent> {
        let decompiled = if virtual_doc::scheme(uri) == "csharp" {
            virtual_doc::is_csharp_decompiled(uri)
        } else {
            virtual_doc::is_decompiled(&text)
        };
        let title = title.unwrap_or_else(|| virtual_doc::title(uri, decompiled));
        let mut detected = self.languages.detect(Path::new(&title), None);
        if let Some(stem) = title.strip_suffix(".class").filter(|_| virtual_doc::is_java_class_stub(&text)) {
            detected = self.languages.detect(Path::new(&format!("{stem}.java")), None);
        }
        let language_id = if detected == LanguageId::plain_text() {
            languages.first().cloned().unwrap_or(detected)
        } else {
            detected
        };
        let doc = VirtualDocument {
            uri: uri.to_owned(),
            text,
            language_id,
            title,
            description: description.or_else(|| virtual_doc::description(uri)),
            decompiled,
            encoding: decoding.encoding,
            has_bom: decoding.has_bom,
            can_reload_encoding: decoding.can_reload,
        };
        let stamp = virtual_doc::archive_modified(uri);
        let mut cache = self.virtual_docs.lock();
        // Concurrent first reads share one text, encoding and provider. An explicit reload replaces them.
        if matches!(origin, VirtualTextOrigin::Jdt { replace: false, .. })
            && let Some(shown) = cache.get(uri)
        {
            return Ok(shown.clone());
        }
        let publish = |server, provider| {
            if let Some(server) = server {
                self.virtual_origins.lock().entry(uri.to_owned()).or_insert(server);
            }
            let mut stamps = self.virtual_stamps.lock();
            if cache.len() >= VIRTUAL_CACHE_LIMIT {
                cache.clear();
                stamps.clear();
            }
            let content = VirtualDocumentContent { document: doc, provider };
            cache.insert(uri.to_owned(), content.clone());
            match stamp {
                Some(stamp) => stamps.insert(uri.to_owned(), stamp),
                None => stamps.remove(uri),
            };
            content
        };
        match origin {
            VirtualTextOrigin::Server(server) => Ok(publish(server, None)),
            VirtualTextOrigin::Jdt { target, .. } => {
                // Keep registry membership and generation stable through publication.
                let servers = self.servers.lock();
                let server = servers.iter().find(|s| s.id == target.server.id).ok_or_else(IdeError::cancelled)?;
                server
                    .with_running_generation(target.run.generation, || {
                        self.jdt_text_servers.lock().insert(uri.to_owned(), server.id);
                        publish(Some(server.id), Some(server.id))
                    })
                    .ok_or_else(IdeError::cancelled)
            }
        }
    }

    /// Caches a decoded `jar:` entry under the document's original URI, titled
    /// after the entry; the backend owns these bytes, so they can be re-decoded.
    fn store_jar_entry(
        &self,
        uri: &str,
        entry: String,
        loaded: ide_vfs::LoadedText,
    ) -> IdeResult<VirtualDocumentContent> {
        let title = entry.rsplit('/').next().unwrap_or(&entry).to_owned();
        self.store_virtual(
            uri,
            loaded.text,
            Some(title),
            None,
            &[],
            VirtualTextOrigin::Server(self.origin_server(uri).map(|s| s.id)),
            Decoding { encoding: loaded.encoding, has_bom: loaded.has_bom, can_reload: true },
        )
    }

    /// Prefer the provider of cached JDT text when fetching class content. If it is
    /// unavailable, use the server that last returned the URI.
    pub(crate) fn jdt_text_server(&self, uri: &str) -> Option<Arc<Server>> {
        let id = self.jdt_text_servers.lock().get(uri).copied();
        id.and_then(|id| self.servers.lock().iter().find(|s| s.id == id).cloned())
            .filter(|s| !s.cannot_start())
            .or_else(|| self.origin_server(uri))
    }

    /// The source attachment the jdtls serving `jdt:` class `uri` resolves; `None` when the
    /// command is unavailable or the class's container cannot be queried.
    async fn jdt_source_attachment(&self, uri: &str, target: &Target) -> Option<SourceAttachment> {
        const COMMAND: &str = "java.project.resolveSourceAttachment";
        let arguments = vec![json!({ "classFileUri": uri })];
        let result: Value = self
            .call(
                target,
                "workspace/executeCommand",
                json!({ "command": COMMAND, "arguments": arguments }),
                None,
                jdtls::COMMAND_TIMEOUT,
            )
            .await
            .ok()?;
        if result.get("errorMessage").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
            return None;
        }
        let attrs = result.get("attributes")?;
        let non_empty = |key: &str| attrs.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        Some(SourceAttachment {
            path: non_empty("sourceAttachmentPath"),
            encoding: non_empty("sourceAttachmentEncoding"),
            can_edit_encoding: attrs.get("canEditEncoding").and_then(Value::as_bool).unwrap_or(true),
        })
    }

    /// Updates a `jdt:` class's source attachment encoding. The command drops
    /// the attachment when the path is omitted, so the resolved path is always
    /// sent along with the encoding.
    async fn update_jdt_source_encoding(
        &self,
        target: &Target,
        uri: &str,
        path: &str,
        encoding: &str,
    ) -> IdeResult<()> {
        let result: Value = self
            .call(
                target,
                "workspace/executeCommand",
                json!({ "command": "java.project.updateSourceAttachment", "arguments": [{
                    "classFileUri": uri,
                    "attributes": { "sourceAttachmentPath": path, "sourceAttachmentEncoding": encoding },
                }]}),
                None,
                jdtls::COMMAND_TIMEOUT,
            )
            .await?;
        if let Some(error) = result.get("errorMessage").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return Err(IdeError::unavailable(error));
        }
        Ok(())
    }

    /// Waits until the resolved attachment reports `encoding`; `false` once
    /// `until` passes. Maven applies attachment updates in a background job,
    /// so the new encoding is not visible immediately after the update.
    async fn wait_for_jdt_source_encoding(
        &self,
        target: &Target,
        uri: &str,
        encoding: &str,
        until: tokio::time::Instant,
    ) -> bool {
        loop {
            if target.server.running_gen(target.run.generation).is_none() {
                return false;
            }
            match self.jdt_source_attachment(uri, target).await {
                Some(att) if att.encoding.as_deref() == Some(encoding) => return true,
                _ if tokio::time::Instant::now() < until => {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                }
                _ => return false,
            }
        }
    }

    /// Re-decodes a virtual document and returns the JDT provider with its replacement text.
    pub async fn reload_virtual_with_provider(
        &self,
        uri: &str,
        encoding: &str,
        doc: Option<DocId>,
    ) -> IdeResult<VirtualDocumentContent> {
        ide_vfs::encode("", encoding, false)?;
        let provider = doc.and_then(|doc| self.docs.lock().get(&doc).and_then(DocState::jdt_provider));
        match virtual_doc::scheme(uri) {
            "jar" => {
                let (owned_uri, owned_encoding) = (uri.to_owned(), encoding.to_owned());
                let found = tokio::task::spawn_blocking(move || read_jar_source(&owned_uri, Some(&owned_encoding)))
                    .await
                    .map_err(|e| IdeError::internal(e.to_string()))?;
                let Some((entry, loaded)) = found else {
                    return Err(IdeError::not_found(format!(
                        "no source is available for {}",
                        virtual_doc::title(uri, false)
                    )));
                };
                self.store_jar_entry(uri, entry, loaded)
            }
            "jdt" if provider.clone().or_else(|| self.jdt_text_server(uri)).is_none_or(|s| s.name == jdtls::SERVER) => {
                let target = self.jdt_class_target(uri, provider, &CancellationToken::new()).await?;
                let Some(att) = self.jdt_source_attachment(uri, &target).await else {
                    return Err(IdeError::unavailable("jdtls cannot resolve the source attachment of this class"));
                };
                let Some(path) = att.path else {
                    return Err(IdeError::invalid("this class has no attached sources to re-decode"));
                };
                if !att.can_edit_encoding {
                    return Err(IdeError::invalid("the source attachment encoding of this library cannot be changed"));
                }
                self.update_jdt_source_encoding(&target, uri, &path, encoding).await?;
                // Maven containers apply the update in a background job (persist
                // attached sources, then refresh the classpath): wait until the
                // resolved attachment reports the new encoding, else the refetch
                // below would still decode with the old one.
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                let first_try = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
                if !self.wait_for_jdt_source_encoding(&target, uri, encoding, first_try).await {
                    // jdtls matches the existing encoding attribute by reference
                    // (`==`), so an entry restored from the saved container state
                    // gains a duplicate attribute and keeps the old value. That
                    // update still refreshes the container, after which a second
                    // update replaces the value correctly.
                    self.update_jdt_source_encoding(&target, uri, &path, encoding).await?;
                    if !self.wait_for_jdt_source_encoding(&target, uri, encoding, deadline).await {
                        return Err(IdeError::unavailable(
                            "jdtls did not apply the source attachment encoding; try reloading again",
                        ));
                    }
                }
                // JDT keeps the class file's decoded buffer cached, so
                // classFileContents would still return the old decoding: re-read
                // the attached source entry here, like `jar:` documents. The
                // server's open document is kept in sync by the regular
                // document change flow.
                let (owned_uri, owned_path, owned_encoding) = (uri.to_owned(), path.clone(), encoding.to_owned());
                let found = tokio::task::spawn_blocking(move || {
                    library_source::source_in_archive(&owned_uri, Path::new(&owned_path), Some(&owned_encoding))
                })
                .await
                .map_err(|e| IdeError::internal(e.to_string()))?;
                let (text, decoding) = if let Some((_source_uri, loaded)) = found {
                    (loaded.text, Decoding { encoding: loaded.encoding, has_bom: loaded.has_bom, can_reload: true })
                } else {
                    // For non-archive attachments, ask the same server for its contents.
                    let text: Option<String> =
                        self.call(&target, "java/classFileContents", json!({ "uri": uri }), None, LONG_TIMEOUT).await?;
                    let text = text.filter(|text| !text.is_empty()).ok_or_else(|| {
                        IdeError::not_found(format!("no language server provides the contents of {uri}"))
                    })?;
                    (text, Decoding { encoding: encoding.into(), has_bom: false, can_reload: true })
                };
                self.store_virtual(
                    uri,
                    text,
                    None,
                    None,
                    &[],
                    VirtualTextOrigin::Jdt { target: &target, replace: true },
                    decoding,
                )
            }
            _ => Err(IdeError::invalid(
                "this document's content is generated by a language server and cannot be re-decoded with another encoding",
            )),
        }
    }

    pub fn set_config_hook(&self, hook: Box<ConfigFn>) {
        *self.config_hook.write() = Some(Arc::from(hook));
    }

    /// Installed by `src-tauri` to apply the servers enabled / defined in settings.
    pub fn set_servers_hook(&self, hook: Box<ServersFn>) {
        *self.servers_hook.write() = Some(Arc::from(hook));
    }

    /// The server's base configuration with the settings hook applied.
    fn configured(&self, server: &Server) -> LanguageServerConfig {
        let mut cfg = server.config.clone();
        if !self.execution_allowed.load(Ordering::Acquire) {
            cfg.launch_error = Some("Project is in Restricted Mode".into());
            return cfg;
        }
        if let Some(hook) = self.config_hook.read().clone() {
            hook(&mut cfg, &server.root);
        }
        if cfg.name == xml_catalog::SERVER {
            xml_catalog::configure_lemminx_catalogs(&mut cfg);
        }
        cfg
    }

    /// Restarts running servers whose settings-derived configuration changed
    /// (e.g. a new project interpreter); stopped ones pick it up on their next start.
    /// A change of `settings` alone reaches a running server without a restart.
    /// Servers no longer enabled stop; newly enabled ones attach to open documents.
    pub fn set_execution_allowed(&self, allowed: bool) {
        let previous = self.execution_allowed.swap(allowed, Ordering::AcqRel);
        if !allowed {
            for server in self.servers.lock().iter() {
                server.start_token().cancel();
            }
        }
        if allowed && !previous {
            let servers = self.servers.lock().clone();
            for server in &servers {
                server.reset_for_restart();
                self.ensure_started(server);
            }
        }
    }

    /// [`Self::reconfigure`] on the manager's runtime, for callers outside one (file watchers).
    pub fn reconfigure_soon(self: &Arc<Self>) {
        let me = self.clone();
        self.runtime.spawn(async move { me.reconfigure().await });
    }

    pub async fn reconfigure(&self) {
        let _reconfigure = self.reconfigure_lock.lock().await;
        if !self.execution_allowed.load(Ordering::Acquire) {
            let servers = self.servers.lock().clone();
            join_all(servers.iter().map(|s| self.stop_instance(s, true))).await;
            return;
        }
        let existing: Vec<ide_core::ServerId> = self.servers.lock().iter().map(|s| s.id).collect();
        self.apply_linked_build_roots().await;
        self.reconfigure_jdtls_workspace().await;
        self.stop_unlisted().await;
        let Some(me) = self.me.upgrade() else { return };
        let next_locale = self.current_locale();
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        for s in servers {
            // Created in this pass (the jdtls of a new workspace layout): it starts with the
            // current configuration, though it may not have recorded it yet.
            if !existing.contains(&s.id) {
                continue;
            }
            // The settings hook may run tools (`npm root -g`), as when the server starts.
            let next = match tokio::task::spawn_blocking({
                let (me, s) = (me.clone(), s.clone());
                move || me.configured(&s)
            })
            .await
            {
                Ok(next) => next,
                Err(e) => {
                    tracing::warn!("{}: settings hook failed: {e}", s.name);
                    continue;
                }
            };
            let current = s.instance_config();
            let locale_changed = s.effective_locale().is_some_and(|l| l != next_locale);
            if next == current && !locale_changed {
                continue;
            }
            let without_settings = |c: &LanguageServerConfig| LanguageServerConfig { settings: None, ..c.clone() };
            if !locale_changed
                && let Some(run) = s.running()
                && without_settings(&next) == without_settings(&current)
                && !jdtls::source_paths_removed(&current, &next)
            {
                s.set_effective_config(run.generation, next);
                self.send_java_libraries(&s, &run, Some(&current));
                let params = json!({ "settings": handler::all_settings(&s.effective_config()) });
                if let Err(e) = run.peer.notify("workspace/didChangeConfiguration", params) {
                    tracing::debug!("{}: didChangeConfiguration: {e}", s.name);
                }
                continue;
            }
            match s.status() {
                ide_core::event::ServerStatus::Ready
                | ide_core::event::ServerStatus::Busy
                | ide_core::event::ServerStatus::Starting => {
                    tracing::info!(
                        "{}: {} changed, restarting",
                        s.name,
                        if locale_changed && next == current { "locale" } else { "configuration" }
                    );
                    self.stop_instance(&s, false).await;
                    s.reset_for_restart();
                    self.ensure_started(&s);
                }
                // Missing / crashed / misconfigured servers retry with the new configuration (e.g. a new PATH).
                ide_core::event::ServerStatus::Missing
                | ide_core::event::ServerStatus::Crashed
                | ide_core::event::ServerStatus::Misconfigured
                    if next != current =>
                {
                    s.reset_for_restart();
                    self.ensure_started(&s);
                }
                _ => {}
            }
        }
        self.attach_fallbacks();
        self.detach_shadowed_fallbacks().await;
    }

    async fn reconfigure_jdtls_workspace(&self) {
        let (shared, roots) = self.desired_jdtls_workspace();
        let retired = {
            // Opens attach atomically with root selection; no document can acquire an old
            // instance between removing the registry entries and detaching its documents.
            let _gate = self.attach_gate.lock();
            let mut state = self.jdtls_workspace_state();
            if state.shared == shared && (!shared || state.roots == roots) {
                return;
            }
            state.transitioning = true;
            state.shared = shared;
            state.roots = roots;
            let mut servers = self.servers.lock();
            let retired: Vec<_> = servers.iter().filter(|s| is_local_jdtls(&s.config)).cloned().collect();
            servers.retain(|s| !is_local_jdtls(&s.config));
            for doc in self.docs.lock().values_mut() {
                doc.servers.retain(|a| !is_local_jdtls(&a.server.config));
            }
            retired
        };
        for server in &retired {
            self.stop_instance(server, true).await;
        }
        self.forget(&retired);
        self.jdtls_workspace.lock().transitioning = false;
        self.attach_fallbacks();
        let pending: Vec<_> = self.servers.lock().iter().filter(|s| is_local_jdtls(&s.config)).cloned().collect();
        for server in pending {
            self.ensure_started(&server);
        }
    }

    /// A server gave up: its fallbacks take over the open documents, and the servers
    /// they replace leave.
    async fn fallbacks_take_over(&self) {
        self.attach_fallbacks();
        self.detach_shadowed_fallbacks().await;
    }

    /// A server enabled again shadows the fallbacks attached in its place, and a
    /// fallback that took over may replace a server attached earlier: they leave the
    /// open documents, and stop once no document uses them. So do the servers of a
    /// loose file that is no longer trusted.
    async fn detach_shadowed_fallbacks(&self) {
        let open: Vec<(DocId, LanguageId, PathBuf)> = self
            .docs
            .lock()
            .iter()
            .filter(|(_, d)| virtual_doc::scheme(d.uri.as_str()) != "jdt")
            .map(|(id, d)| (*id, d.language.clone(), d.path.clone()))
            .collect();
        let mut shadowed: Vec<(DocId, Vec<ide_core::ServerId>)> = Vec::new();
        for (id, language, path) in open {
            let configs = self.language_servers(&language);
            let wanted = self.servers_for(&language, &path);
            let docs = self.docs.lock();
            let Some(d) = docs.get(&id) else { continue };
            let gone: Vec<ide_core::ServerId> = d
                .servers
                .iter()
                .filter(|a| {
                    !wanted.iter().any(|w| w.id == a.server.id)
                        && (!self.may_serve(&path)
                            || a.server.config.dynamic_documents
                            || configs.iter().any(|c| (c.fallback || c.joins.is_some()) && c.name == a.server.name)
                            || configs.iter().any(|c| c.replaces.contains(&a.server.name)))
                })
                .map(|a| a.server.id)
                .collect();
            if !gone.is_empty() {
                shadowed.push((id, gone));
            }
        }
        if shadowed.is_empty() {
            return;
        }
        let mut detached: Vec<Arc<Server>> = Vec::new();
        {
            let mut docs = self.docs.lock();
            for (id, gone) in shadowed {
                let Some(d) = docs.get_mut(&id) else { continue };
                let (leaving, staying): (Vec<Attached>, Vec<Attached>) =
                    d.servers.drain(..).partition(|a| gone.contains(&a.server.id));
                d.servers = staying;
                for a in leaving {
                    if let Some(run) = a.server.running()
                        && a.opened_gen == Some(run.generation)
                        && (a.server.config.dynamic_documents || run.caps.read().open_close)
                        && let Err(e) =
                            run.peer.notify("textDocument/didClose", json!({ "textDocument": { "uri": d.uri } }))
                    {
                        tracing::debug!("{}: didClose: {e}", a.server.name);
                    }
                    self.sink.emit(ide_core::IdeEvent::Diagnostics {
                        path: d.path.clone().into(),
                        source: a.server.name.clone(),
                        items: Vec::new(),
                    });
                    if !detached.iter().any(|s| s.id == a.server.id) {
                        detached.push(a.server);
                    }
                }
            }
            let in_use = |s: &Arc<Server>| docs.values().any(|d| d.servers.iter().any(|a| a.server.id == s.id));
            detached.retain(|s| !in_use(s));
        }
        if detached.is_empty() {
            return;
        }
        for s in &detached {
            tracing::info!("{}: serves no open document any more, stopping", s.name);
            self.stop_instance(s, true).await;
        }
        self.forget(&detached);
    }

    /// Stops and forgets the servers that none of their languages uses any more.
    async fn stop_unlisted(&self) {
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        let unlisted: Vec<Arc<Server>> = servers
            .into_iter()
            .filter(|s| !s.languages().iter().any(|l| self.language_servers(l).iter().any(|c| c.name == s.name)))
            .collect();
        if unlisted.is_empty() {
            return;
        }
        for s in &unlisted {
            tracing::info!("{}: no longer enabled, stopping", s.name);
            self.stop_instance(s, true).await;
        }
        let _gate = self.attach_gate.lock();
        let gone = |s: &Arc<Server>| unlisted.iter().any(|u| u.id == s.id);
        for d in self.docs.lock().values_mut() {
            d.servers.retain(|a| !gone(&a.server));
        }
        self.forget(&unlisted);
    }

    /// Drops stopped servers from the list and tells the UI they are gone.
    fn forget(&self, gone: &[Arc<Server>]) {
        self.servers.lock().retain(|s| !gone.iter().any(|g| g.id == s.id));
        for s in gone {
            self.sink.emit(ide_core::IdeEvent::LanguageServerRemoved { server: s.id });
        }
        self.schedule_jdt_recovery();
    }

    /// Commits recovered class text through the workspace's document lock.
    pub fn set_jdt_recovery_hook(&self, hook: Box<JdtRecoveryFn>) {
        *self.jdt_recovery_hook.write() = Some(Arc::from(hook));
    }

    /// Called on a blocking worker after remembered `java-analyzer/attachSources` bindings are
    /// replayed on server startup, so open buffers reload any stubs rewritten on disk.
    pub fn set_java_sources_replayed_hook(&self, hook: Box<dyn Fn() + Send + Sync>) {
        *self.java_sources_replayed_hook.write() = Some(Arc::from(hook));
    }

    /// Emits every server's current diagnostics again: a UI that (re)loaded
    /// after they were published has missed those events.
    pub fn resend_diagnostics(&self) {
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        for server in servers {
            self.resend_server_diagnostics(&server);
        }
    }

    fn resend_server_diagnostics(&self, server: &Arc<Server>) {
        let encoding = server.running().map(|r| r.caps.read().encoding).unwrap_or_default();
        for (path, items) in server.diagnostics_by_path() {
            self.emit_diagnostics(server, path, items, encoding);
        }
    }

    pub fn servers(&self) -> Vec<ServerInfo> {
        self.servers
            .lock()
            .iter()
            .map(|s| ServerInfo {
                id: s.id,
                name: s.name.clone(),
                root: s.root.clone().into(),
                languages: s.languages(),
                status: s.status(),
                pid: s.running().and_then(|r| r.peer.pid()),
                label: s.display_name(),
            })
            .collect()
    }

    /// Stops `server` on request. It stays down until a document it serves is opened again,
    /// which starts it like any first start.
    pub async fn stop(&self, server: ide_core::ServerId) -> IdeResult<()> {
        let _reconfigure = self.reconfigure_lock.lock().await;
        let s = self
            .servers
            .lock()
            .iter()
            .find(|s| s.id == server)
            .cloned()
            .ok_or_else(|| IdeError::not_found(format!("unknown language server {server}")))?;
        self.stop_instance(&s, true).await;
        Ok(())
    }

    /// Gracefully stops the current instance (`shutdown` + `exit`, then kill).
    async fn stop_instance(&self, server: &Arc<Server>, final_stop: bool) {
        let Some(run) = server.begin_stop(&self.sink, final_stop) else {
            if is_local_jdtls(&server.config) {
                let _startup = server.startup_lock.lock().await;
            }
            return;
        };
        let peer = run.peer.clone();
        // A server we connected to without starting it (an open Godot editor) is not
        // ours to shut down: only the connection closes.
        if peer.pid().is_none() && server.effective_config().connect.is_some() {
            peer.kill();
            server.end_stop(run.generation, &self.sink);
            self.file_watch_roots_changed();
            return;
        }
        let graceful = async {
            self.close_external_project(server, &run).await;
            peer.request::<_, Value>("shutdown", (), None).await.ok();
            peer.notify("exit", ()).ok();
            peer.closed().await;
        };
        let budget = graceful_stop_budget(&server.config);
        if tokio::time::timeout(budget, graceful).await.is_err() {
            tracing::warn!(server = ?server.id, name = %server.name, "language server did not stop within {budget:?}; killing it");
            peer.kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), peer.closed()).await;
        }
        Self::kill_peer(server, &peer).await;
        if is_local_jdtls(&server.config) {
            let _startup = server.startup_lock.lock().await;
            self.java_build_coordinator.read().retire(server.id, run.generation);
        }
        server.end_stop(run.generation, &self.sink);
        self.file_watch_roots_changed();
    }

    async fn kill_peer(server: &Server, peer: &ide_jsonrpc::Peer) {
        peer.kill();
        if is_local_jdtls(&server.config) && peer.pid().is_some() {
            peer.exited().await;
        }
    }

    /// Force-kills every running server. Called after a graceful `shutdown_all`
    /// timed out, so a hung language server cannot keep the process alive (the
    /// remote daemon never drops the manager, so its `Drop` would not run).
    pub fn kill_all(&self) {
        self.shutting_down.store(true, Ordering::Release);
        for s in self.servers.lock().iter() {
            if let Some(run) = s.running() {
                run.peer.kill();
            }
        }
    }

    pub async fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::Release);
        let _reconfigure = self.reconfigure_lock.lock().await;
        let servers: Vec<Arc<Server>> = self.servers.lock().clone();
        join_all(servers.iter().map(|s| self.stop_instance(s, true))).await;
    }
}

impl Drop for LspManager {
    fn drop(&mut self) {
        for s in self.servers.get_mut().iter() {
            if let Some(run) = s.running() {
                run.peer.kill();
            }
        }
    }
}

#[cfg(test)]
mod java_method_reference_tests {
    use super::java_method_reference_at;
    use crate::text::DocText;
    use ide_core::Pos;

    #[test]
    fn finds_the_method_name_of_a_method_reference() {
        let text = DocText::new("wrapper.set(XbkBtbOutNotice::getUpdateTime, now);");
        let col = "wrapper.set(XbkBtbOutNotice::get".len() as u32;
        assert!(java_method_reference_at(&text, Pos::new(0, col)));
    }

    #[test]
    fn allows_whitespace_around_the_method_reference_operator() {
        let text = DocText::new("wrapper.set(XbkBtbOutNotice :: getUpdateTime, now);");
        let col = "wrapper.set(XbkBtbOutNotice :: get".len() as u32;
        assert!(java_method_reference_at(&text, Pos::new(0, col)));
    }

    #[test]
    fn ignores_regular_calls_and_the_referenced_type() {
        let text = DocText::new("wrapper.set(XbkBtbOutNotice::getUpdateTime, now);");
        let type_col = "wrapper.set(XbkBtbOutNotice".len() as u32;
        assert!(!java_method_reference_at(&text, Pos::new(0, type_col)));
        let call = DocText::new("wrapper.set(getUpdateTime(), now);");
        assert!(!java_method_reference_at(&call, Pos::new(0, "wrapper.set(get".len() as u32)));
    }
}

#[cfg(test)]
mod did_change_content_tests {
    use super::*;

    #[test]
    fn incremental_content_does_not_build_the_full_document() {
        let full = OnceLock::new();
        let key = 16;
        let events = HashMap::from([(
            key,
            vec![json!({
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 1 }
                },
                "text": "x"
            })],
        )]);

        let content = did_change_content(SyncKind::Incremental, true, key, &events, &full, "1 MB document");

        assert_eq!(content, Value::Array(events[&key].clone()));
        assert!(full.get().is_none(), "incremental sync must not materialize the full document");
    }

    #[test]
    fn full_sync_reuses_the_full_document_payload() {
        let full = OnceLock::new();
        let key = 16;
        let events = HashMap::new();

        let first = did_change_content(SyncKind::Full, true, key, &events, &full, "whole document");
        let second = did_change_content(SyncKind::Full, true, key, &events, &full, "whole document");

        assert_eq!(first, json!([{ "text": "whole document" }]));
        assert_eq!(second, first);
        assert!(full.get().is_some());
    }

    #[test]
    fn out_of_sync_incremental_change_sends_the_full_document() {
        let full = OnceLock::new();
        let events = HashMap::new();

        let content = did_change_content(SyncKind::Incremental, false, 16, &events, &full, "whole document");

        assert_eq!(content, json!([{ "text": "whole document" }]));
    }
}

#[cfg(test)]
mod external_go_routing_tests {
    use super::*;

    fn manager(root: &Path) -> Arc<LspManager> {
        LspManager::new(
            root.to_owned(),
            Arc::new(LanguageRegistry::load(None).unwrap()),
            Arc::new(|_: ide_core::IdeEvent| {}),
        )
    }

    fn route(manager: &LspManager, path: &Path) -> Arc<Server> {
        let language = LanguageId::new("go");
        let config = manager.languages.get(&language).unwrap();
        manager.server_for(&config.language_servers[0], &language, path)
    }

    fn module(root: &Path, name: &str) -> PathBuf {
        let root = root.join(name);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("go.mod"), format!("module example.test/{name}\n")).unwrap();
        root.join("main.go")
    }

    // Characterize the fallback, not a promise that this is the correct consumer
    // context for a shared dependency. No gopls process is launched in these tests.
    #[tokio::test]
    async fn external_go_file_reuses_first_module_without_creating_another_server() {
        let workspace = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let a = module(workspace.path(), "a");
        let b = module(workspace.path(), "b");
        let dependency = cache.path().join("dependency.go");
        for order in [[&a, &b], [&b, &a]] {
            let manager = manager(workspace.path());
            let first = route(&manager, order[0]);
            let second = route(&manager, order[1]);
            assert_ne!(first.id, second.id);
            assert_eq!(route(&manager, &dependency).id, first.id);
            assert_eq!(route(&manager, &dependency).id, first.id);
            assert_eq!(manager.servers.lock().len(), 2);
        }
    }

    #[tokio::test]
    async fn external_go_file_restored_first_keeps_project_root_fallback() {
        let workspace = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let a = module(workspace.path(), "a");
        let dependency = cache.path().join("dependency.go");
        let manager = manager(workspace.path());
        let restored = route(&manager, &dependency);
        assert_eq!(restored.root, workspace.path());
        let consumer = route(&manager, &a);
        assert_ne!(restored.id, consumer.id);
        assert_eq!(route(&manager, &dependency).id, restored.id);
        assert_eq!(manager.servers.lock().len(), 2);
    }
}

#[cfg(test)]
mod jdt_origin_tests {
    use super::*;
    use ide_jsonrpc::{NoopHandler, Peer};

    const URI: &str = "jdt://contents/lib.jar/p/A.java?=demo/%5C/m2%5C/lib.jar%3Cp%28A.class";

    fn start(server: Arc<Server>) -> Target {
        let generation = server.begin_start().unwrap();
        let run = Running {
            generation,
            peer: Peer::connect(tokio::io::empty(), tokio::io::sink(), Arc::new(NoopHandler)),
            caps: Arc::new(RwLock::new(ServerCaps::parse(json!({})))),
            watchers: Default::default(),
            documents: Default::default(),
        };
        assert!(server.mark_ready(generation, run.clone()));
        Target::new(server, run)
    }

    #[tokio::test]
    async fn java_markers_ignore_nested_checkouts_and_excluded_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let languages = Arc::new(LanguageRegistry::load(None).unwrap());
        let manager = LspManager::new(root.to_owned(), languages, Arc::new(|_: ide_core::IdeEvent| {}));
        manager.set_java_build_exclusions(&["/scratch".into()]);
        let language = LanguageId::new("java");
        let config = manager.languages.get(&language).unwrap();
        for dir in ["app", "sub/wt/app", "scratch/app"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("pom.xml"), "<project/>").unwrap();
        }
        std::fs::write(root.join("sub/wt/.git"), "gitdir: ../../.git/worktrees/wt").unwrap();
        for name in ["java-analyzer", "jdtls"] {
            let server = config.language_servers.iter().find(|s| s.name == name).unwrap();
            let route = |path: &str| manager.server_for(server, &language, &root.join(path)).root.clone();
            assert_eq!(route("sub/wt/app/A.java"), root);
            assert_eq!(route("scratch/app/A.java"), root);
            assert_eq!(route("app/A.java"), root.join("app"));
        }
    }

    fn routes(root: &Path) -> (Arc<LspManager>, Target, Target) {
        let languages = Arc::new(LanguageRegistry::load(None).unwrap());
        let manager = LspManager::new(root.to_owned(), languages, Arc::new(|_: ide_core::IdeEvent| {}));
        let language = LanguageId::new("java");
        let config = manager.languages.get(&language).unwrap();
        let jdtls = config.language_servers.iter().find(|s| s.name == "jdtls").unwrap();
        let module = root.join("app");
        std::fs::create_dir(&module).unwrap();
        std::fs::write(module.join("pom.xml"), "").unwrap();
        let first = start(manager.server_for(jdtls, &language, &module.join("A.java")));
        let second = start(manager.server_for(jdtls, &language, &root.join("B.java")));
        assert_ne!(first.server.id, second.server.id);
        (manager, first, second)
    }

    fn store(manager: &LspManager, text: &str, target: &Target, encoding: &str) -> IdeResult<VirtualDocumentContent> {
        manager.store_virtual(
            URI,
            text.to_owned(),
            None,
            None,
            &[LanguageId::new("java")],
            VirtualTextOrigin::Jdt { target, replace: false },
            Decoding { encoding: encoding.to_owned(), has_bom: false, can_reload: true },
        )
    }

    #[tokio::test]
    async fn concurrent_jdt_class_reads_keep_the_first_text_and_owner() {
        let workspace = tempfile::tempdir().unwrap();
        let (manager, first, second) = routes(workspace.path());
        let shown = store(&manager, "class A { /* first */ }", &first, "gbk").unwrap();
        let late = store(&manager, "class A { /* second */ }", &second, "utf-8").unwrap();
        assert_eq!(late.document, shown.document);
        assert_eq!(late.provider, Some(first.server.id));
        assert_eq!(manager.jdt_text_server(URI).map(|s| s.id), Some(first.server.id));
    }
}

#[cfg(test)]
mod lsp_locale_tests {
    use super::lsp_locale;

    #[test]
    fn maps_ui_locales_to_bcp47_tags() {
        for (setting, expected) in [
            ("en", "en"),
            ("zh", "zh-CN"),
            ("zh-TW", "zh-TW"),
            ("zh_tw", "zh-TW"),
            ("ko", "ko"),
            ("fr", "fr"),
            ("pl", "pl"),
            ("pt", "pt-BR"),
            ("es", "es-MX"),
            ("tr", "tr-TR"),
            ("ru", "ru"),
            ("zh-CN", "zh-CN"),
            ("ja_JP", "ja-JP"),
            ("", "en"),
            ("system", "en"),
            ("auto", "en"),
        ] {
            assert_eq!(lsp_locale(setting), expected, "setting={setting:?}");
        }
    }
}
