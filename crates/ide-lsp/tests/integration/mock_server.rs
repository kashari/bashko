//! Protocol tests against in-memory mock language servers.

use ide_core::event::{LspRefreshKind, ServerStatus};
use ide_core::{CancellationToken, DocId, IdeEvent, LanguageId, Pos, Range, ServerId, TaskId};
use ide_jsonrpc::{Handler, NoopHandler, Peer};
use ide_language::{LanguageConfig, LanguageRegistry, LanguageServerConfig};
use ide_lsp::types::*;
use ide_lsp::{LaunchError, Launcher, LspManager};
use ide_text::AppliedChange;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

// ------------------------------------------------------------------ mock server

#[derive(Default)]
struct MockState {
    caps: Mutex<Value>,
    missing: std::sync::atomic::AtomicBool,
    omit_server_info: std::sync::atomic::AtomicBool,
    binary: Mutex<Option<PathBuf>>,
    launches: AtomicUsize,
    notifications: Mutex<Vec<(String, Value)>>,
    requests: Mutex<Vec<(String, Value)>>,
    /// The launch (1-based) that served each `workspace/executeCommand`, with the command.
    commands_by_launch: Mutex<Vec<(usize, String)>>,
    hovers_by_launch: Mutex<Vec<usize>>,
    definitions_by_launch: Mutex<Vec<usize>>,
    /// uri → text as reconstructed by the mock from didOpen/didChange.
    docs: Mutex<HashMap<String, String>>,
    responses: Mutex<HashMap<String, Value>>,
    errors: Mutex<HashMap<String, (i64, String)>>,
    /// Computes a response from the request and the open documents (before `responses`).
    responder: Mutex<Option<Responder>>,
    /// Holds the handling of notifications of this method until the gate opens.
    held: Mutex<Option<(String, Arc<Gate>)>>,
    initialize_gate: Mutex<Option<Arc<Gate>>>,
    launch_gate: Mutex<Option<Arc<Gate>>>,
    peer: Mutex<Option<Peer>>,
}

type Responder = Arc<dyn Fn(&MockState, &str, &Value) -> Option<Value> + Send + Sync>;

impl MockState {
    fn notified(&self, method: &str) -> Vec<Value> {
        self.notifications.lock().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }
    fn requested(&self, method: &str) -> Vec<Value> {
        self.requests.lock().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }
    fn respond(&self, method: &str, v: Value) {
        self.responses.lock().insert(method.to_owned(), v);
    }
    fn peer(&self) -> Peer {
        self.peer.lock().clone().expect("server running")
    }
}

fn utf16_to_byte(text: &str, line: u64, col: u64) -> usize {
    let mut offset = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i as u64 == line {
            let mut units = 0u64;
            for (b, c) in l.char_indices() {
                if units >= col {
                    return offset + b;
                }
                units += c.len_utf16() as u64;
            }
            return offset + l.len();
        }
        offset += l.len() + 1;
    }
    text.len()
}

type MockConnection = Mutex<Option<Peer>>;

struct MockHandler(Arc<MockState>, std::sync::Weak<MockConnection>, usize);

impl Handler for MockHandler {
    fn on_notification(&self, method: &str, params: Value) {
        let s = &self.0;
        let held = s.held.lock().clone();
        if let Some((m, gate)) = held
            && m == method
        {
            gate.hold();
        }
        // Held throughout: a test that sees the effect (a document, the peer gone) also sees the record.
        let mut log = s.notifications.lock();
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default().to_owned();
        match method {
            "textDocument/didOpen" => {
                s.docs.lock().insert(uri, params["textDocument"]["text"].as_str().unwrap().to_owned());
            }
            "textDocument/didChange" => {
                let mut docs = s.docs.lock();
                let text = docs.get_mut(&uri).expect("didChange before didOpen");
                for change in params["contentChanges"].as_array().unwrap() {
                    let new = change["text"].as_str().unwrap();
                    match change.get("range") {
                        Some(r) => {
                            let a = utf16_to_byte(
                                text,
                                r["start"]["line"].as_u64().unwrap(),
                                r["start"]["character"].as_u64().unwrap(),
                            );
                            let b = utf16_to_byte(
                                text,
                                r["end"]["line"].as_u64().unwrap(),
                                r["end"]["character"].as_u64().unwrap(),
                            );
                            text.replace_range(a..b, new);
                        }
                        None => *text = new.to_owned(),
                    }
                }
            }
            "textDocument/didClose" => {
                s.docs.lock().remove(&uri);
            }
            "exit" => {
                if let Some(connection) = self.1.upgrade()
                    && let Some(peer) = connection.lock().take()
                {
                    peer.kill();
                }
                let mut latest = s.peer.lock();
                if latest.as_ref().is_some_and(Peer::is_closed) {
                    *latest = None;
                }
            }
            _ => {}
        }
        log.push((method.to_owned(), params));
    }

    fn on_request(&self, method: &str, params: Value) -> Result<Value, (i64, String)> {
        let s = &self.0;
        s.requests.lock().push((method.to_owned(), params.clone()));
        if method == "workspace/executeCommand" {
            s.commands_by_launch.lock().push((self.2, params["command"].as_str().unwrap_or_default().to_owned()));
        } else if method == "textDocument/hover" {
            s.hovers_by_launch.lock().push(self.2);
        } else if method == "textDocument/definition" {
            s.definitions_by_launch.lock().push(self.2);
        }
        match method {
            "initialize" => {
                let gate = s.initialize_gate.lock().take();
                if let Some(gate) = gate {
                    gate.hold();
                }
                if let Some(error) = s.errors.lock().get("initialize").cloned() {
                    return Err(error);
                }
                let mut result = json!({ "capabilities": s.caps.lock().clone() });
                if !s.omit_server_info.load(Ordering::SeqCst) {
                    result["serverInfo"] = json!({ "name": "mock" });
                }
                Ok(result)
            }
            "shutdown" => Ok(Value::Null),
            _ => {
                if let Some(error) = s.errors.lock().get(method).cloned() {
                    return Err(error);
                }
                let responder = s.responder.lock().clone();
                if let Some(v) = responder.and_then(|f| f(s, method, &params)) {
                    // A responder answers with an error as `{ "$error": [code, message] }`.
                    if let Some(e) = v.get("$error") {
                        return Err((e[0].as_i64().unwrap(), e[1].as_str().unwrap().to_owned()));
                    }
                    return Ok(v);
                }
                Ok(s.responses.lock().get(method).cloned().unwrap_or(Value::Null))
            }
        }
    }
}

#[derive(Default)]
struct MockLauncher {
    servers: Mutex<HashMap<String, Arc<MockState>>>,
    connections: Mutex<Vec<Arc<MockConnection>>>,
}

impl MockLauncher {
    fn state(&self, name: &str) -> Arc<MockState> {
        self.servers.lock().entry(name.to_owned()).or_default().clone()
    }
}

impl Launcher for MockLauncher {
    fn launch_resolved(
        &self,
        config: &LanguageServerConfig,
        root: &Path,
        handler: Arc<dyn Handler>,
        on_stderr: Box<dyn Fn(String) + Send + Sync>,
        cancel: &ide_core::CancellationToken,
    ) -> Result<(Peer, Option<PathBuf>), LaunchError> {
        self.launch_cancellable(config, root, handler, on_stderr, cancel)
            .map(|peer| (peer, self.state(&config.name).binary.lock().clone()))
    }

    fn launch(
        &self,
        config: &LanguageServerConfig,
        _root: &Path,
        handler: Arc<dyn Handler>,
        _on_stderr: Box<dyn Fn(String) + Send + Sync>,
    ) -> Result<Peer, LaunchError> {
        let state = self.state(&config.name);
        if state.missing.load(Ordering::SeqCst) {
            let gate = state.launch_gate.lock().take();
            if let Some(gate) = gate {
                gate.hold();
            }
            return Err(LaunchError::Missing);
        }
        let launch = state.launches.fetch_add(1, Ordering::SeqCst) + 1;
        state.docs.lock().clear();
        let (client_io, server_io) = tokio::io::duplex(1 << 20);
        let (sr, sw) = tokio::io::split(server_io);
        let connection = Arc::new(Mutex::new(None));
        let server = Peer::connect(sr, sw, Arc::new(MockHandler(state.clone(), Arc::downgrade(&connection), launch)));
        *connection.lock() = Some(server.clone());
        self.connections.lock().push(connection);
        *state.peer.lock() = Some(server);
        let (cr, cw) = tokio::io::split(client_io);
        let client = Peer::connect(cr, cw, handler);
        let gate = state.launch_gate.lock().take();
        if let Some(gate) = gate {
            gate.hold();
        }
        Ok(client)
    }

    fn available(&self, config: &LanguageServerConfig, _root: &Path) -> bool {
        !self.state(&config.name).missing.load(Ordering::SeqCst)
    }
}

// ------------------------------------------------------------------ harness

fn incremental_caps() -> Value {
    json!({
        "textDocumentSync": { "openClose": true, "change": 2, "save": { "includeText": true } },
        "completionProvider": { "resolveProvider": true, "triggerCharacters": ["."] },
        "hoverProvider": true,
        "definitionProvider": true,
        "referencesProvider": true,
        "codeActionProvider": { "resolveProvider": true },
        "renameProvider": { "prepareProvider": true },
        "documentFormattingProvider": true,
        "executeCommandProvider": { "commands": ["mock.run"] },
        "semanticTokensProvider": { "legend": { "tokenTypes": ["function", "variable"], "tokenModifiers": ["declaration"] }, "full": true },
        "codeLensProvider": { "resolveProvider": true },
        "callHierarchyProvider": true,
        "inlayHintProvider": true
    })
}

struct Harness {
    _dir: tempfile::TempDir,
    root: PathBuf,
    mgr: Arc<LspManager>,
    launcher: Arc<MockLauncher>,
    events: Arc<Mutex<Vec<IdeEvent>>>,
    lang: LanguageId,
}

fn server_cfg(name: &str) -> LanguageServerConfig {
    LanguageServerConfig {
        name: name.into(),
        command: name.into(),
        args: vec![],
        env: Default::default(),
        requires_env: Vec::new(),
        root_markers: vec!["mock.toml".into()],
        require_root_marker: false,
        initialization_options: Some(toml::Value::Table(toml::toml! { flag = true nested = { deep = 1 } })),
        settings: None,
        install_hint: Some(format!("install {name}")),
        connect: None,
        fallback: false,
        replaces: Vec::new(),
        dynamic_documents: false,
        language_id: None,
        joins: None,
        files: Vec::new(),
        features: Vec::new(),
        code_action_kinds: Vec::new(),
        max_java: None,
        launch_error: None,
        tsserver_project: false,
        tsserver_project_extras: Default::default(),
        resync_on_configuration: false,
        ignored_progress_token_prefixes: vec![],
        display_name: None,
    }
}

fn harness(servers: &[(&str, Value)]) -> Harness {
    harness_with_fallbacks(servers, &[])
}

/// `fallbacks`: servers configured as alternatives to the ones listed before them.
fn harness_with_fallbacks(servers: &[(&str, Value)], fallbacks: &[&str]) -> Harness {
    harness_for("mock", "mk", servers, fallbacks)
}

fn harness_for(lang_id: &str, ext: &str, servers: &[(&str, Value)], fallbacks: &[&str]) -> Harness {
    harness_configured(lang_id, ext, servers, |cfg| cfg.fallback = fallbacks.contains(&cfg.name.as_str()))
}

/// `adjust` changes each server's configuration.
fn harness_configured(
    lang_id: &str,
    ext: &str,
    servers: &[(&str, Value)],
    adjust: impl Fn(&mut LanguageServerConfig),
) -> Harness {
    harness_languages(&[(lang_id, ext, servers)], adjust)
}

/// A language as `(id, extension, servers)`.
type MockLanguage<'a> = (&'a str, &'a str, &'a [(&'a str, Value)]);

/// Several languages; documents open as the first.
fn harness_languages(languages: &[MockLanguage<'_>], adjust: impl Fn(&mut LanguageServerConfig)) -> Harness {
    harness_languages_in(tempfile::tempdir().unwrap(), languages, adjust)
}

fn harness_languages_in(
    dir: tempfile::TempDir,
    languages: &[MockLanguage<'_>],
    adjust: impl Fn(&mut LanguageServerConfig),
) -> Harness {
    // Edits and references report canonical paths.
    let root = ide_core::canonicalize(dir.path()).unwrap();
    let configs = languages
        .iter()
        .map(|(lang_id, ext, servers)| LanguageConfig {
            id: LanguageId::new(*lang_id),
            name: "Mock".into(),
            extensions: vec![ext.to_string()],
            filenames: vec![],
            first_line: None,
            line_comment: None,
            block_comment: None,
            indent: None,
            ui_mode: None,
            framework_ui_modes: Vec::new(),
            framework_files: Vec::new(),
            scratch_template: None,
            rainbow_brackets: Default::default(),
            editing: Default::default(),
            tree_sitter: None,
            language_servers: servers
                .iter()
                .map(|(n, _)| {
                    let mut cfg = server_cfg(n);
                    adjust(&mut cfg);
                    cfg
                })
                .collect(),
        })
        .collect();
    let registry = Arc::new(LanguageRegistry::from_configs(configs));
    let launcher = Arc::new(MockLauncher::default());
    for (name, caps) in languages.iter().flat_map(|(_, _, servers)| servers.iter()) {
        *launcher.state(name).caps.lock() = caps.clone();
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = {
        let events = events.clone();
        Arc::new(move |e: IdeEvent| events.lock().push(e))
    };
    let mgr = LspManager::with_launcher(root.clone(), registry, sink, launcher.clone());
    Harness { _dir: dir, root, mgr, launcher, events, lang: LanguageId::new(languages[0].0) }
}

impl Harness {
    fn open(&self, name: &str, text: &str) -> (DocId, PathBuf) {
        let path = self.root.join(name);
        std::fs::write(&path, text).unwrap();
        let doc = DocId::next();
        self.mgr.did_open(doc, &path, &self.lang, 1, text);
        (doc, path)
    }

    fn statuses(&self, name: &str) -> Vec<ServerStatus> {
        self.events
            .lock()
            .iter()
            .filter_map(|e| match e {
                IdeEvent::LanguageServer { name: n, status, .. } if n == name => Some(*status),
                _ => None,
            })
            .collect()
    }

    /// Whether every instance of `name` was reported as removed from the server list.
    fn removed(&self, name: &str) -> bool {
        let events = self.events.lock();
        let ids: HashSet<ServerId> = events
            .iter()
            .filter_map(|e| match e {
                IdeEvent::LanguageServer { server, name: n, .. } if n == name => Some(*server),
                _ => None,
            })
            .collect();
        !ids.is_empty()
            && ids.iter().all(|id| {
                events.iter().any(|e| matches!(e, IdeEvent::LanguageServerRemoved { server } if server == id))
            })
    }

    async fn wait_status(&self, name: &str, status: ServerStatus) {
        eventually(|| self.statuses(name).last() == Some(&status)).await;
    }
}

/// Waits for `f`; the bound only keeps a broken test from hanging (machines under load are slow).
async fn eventually(mut f: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(std::time::Instant::now() < deadline, "condition not reached in time");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Holds mock request handlers until the test opens it.
#[derive(Default)]
struct Gate {
    entered: std::sync::atomic::AtomicBool,
    open: std::sync::atomic::AtomicBool,
}

impl Gate {
    /// Called from a handler: blocks until [`Gate::open`] (or a generous bound).
    fn hold(&self) {
        self.entered.store(true, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !self.open.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst)
    }
    fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
    }
}

fn uri_of(path: &Path) -> String {
    ide_lsp::path_to_uri_string(path)
}

fn rng(l0: u32, c0: u32, l1: u32, c1: u32) -> Range {
    Range::new(Pos::new(l0, c0), Pos::new(l1, c1))
}

fn change(range: Range, text: &str) -> AppliedChange {
    AppliedChange { range, text: text.into() }
}

#[tokio::test(flavor = "multi_thread")]
async fn java_sources_changed_on_disk_send_the_open_files_to_jdtls_again() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let (_, main) = h.open("Main.java", "class Main { String s = Helper.greet(); }");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let s = h.launcher.state("jdtls");
    let resent = || {
        s.notified("textDocument/didChange")
            .iter()
            .filter(|v| v["textDocument"]["uri"] == uri_of(&main) && v["contentChanges"][0]["text"].is_string())
            .count()
    };
    // Another tool adds the class the open file refers to.
    let helper = h.root.join("Helper.java");
    h.mgr.watched_files_changed(std::slice::from_ref(&helper), &[], &[], &[]);
    eventually(|| s.notified("workspace/didChangeWatchedFiles").len() == 1).await;
    eventually(|| resent() == 1).await;
    // Files that are not Java sources leave the open files alone.
    h.mgr.watched_files_changed(&[], &[h.root.join("notes.txt")], &[], &[]);
    h.mgr.watched_files_changed(&[], &[h.root.join("pom.xml")], &[], &[]);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(resent(), 1);
    h.mgr.shutdown_all().await;
}

// jdtls never rebinds a file opened before the Maven import to the imported project: its
// changes drop and its diagnostics go stale. ServiceReady reopens the open Java files.
#[tokio::test(flavor = "multi_thread")]
async fn java_files_open_before_the_import_are_reopened_when_it_finishes() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let (_, main) = h.open("Main.java", "class Main { String s = Helper.greet(); }");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let s = h.launcher.state("jdtls");
    let closed =
        || s.notified("textDocument/didClose").iter().filter(|v| v["textDocument"]["uri"] == uri_of(&main)).count();
    let opened =
        || s.notified("textDocument/didOpen").iter().filter(|v| v["textDocument"]["uri"] == uri_of(&main)).count();
    assert_eq!(closed(), 0);
    assert_eq!(opened(), 1);
    s.peer().notify("language/status", json!({"type": "ServiceReady", "message": "ServiceReady"})).unwrap();
    eventually(|| closed() == 1 && opened() == 2).await;
    // The reopen carries the buffer's current text and version.
    let reopen =
        s.notified("textDocument/didOpen").iter().rfind(|v| v["textDocument"]["uri"] == uri_of(&main)).unwrap().clone();
    assert_eq!(reopen["textDocument"]["text"], "class Main { String s = Helper.greet(); }");
    h.mgr.shutdown_all().await;
}

// ------------------------------------------------------------------ tests

#[tokio::test(flavor = "multi_thread")]
async fn linked_projects_initialize_separate_language_server_roots() {
    let h = harness(&[("mock", incremental_caps())]);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let roots = vec![first.path().to_path_buf(), second.path().to_path_buf()];
    h.mgr.set_content_roots(roots.clone());
    for root in &roots {
        let file = root.join("same.mk");
        std::fs::write(&file, "hello").unwrap();
        h.mgr.did_open(DocId::next(), &file, &h.lang, 1, "hello");
    }
    let server = h.launcher.state("mock");
    eventually(|| server.requested("initialize").len() == 2).await;
    let mut actual: Vec<_> =
        server.requested("initialize").iter().map(|r| r["rootUri"].as_str().unwrap().to_owned()).collect();
    let mut expected: Vec<_> = roots.iter().map(|p| uri_of(p)).collect();
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected);
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn files_changed_on_disk_reach_the_servers_of_their_language() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    // `a.mk` is open on the server: its changes reach it through document sync, not here.
    let (created, modified, removed) = (h.root.join("new.mk"), h.root.join("changed.mk"), h.root.join("old.mk"));
    // Other languages and files outside the server's root are left out.
    let other = h.root.join("notes.txt");
    let outside = tempfile::tempdir().unwrap().path().join("far.mk");
    h.mgr.watched_files_changed(
        &[created.clone(), other],
        &[modified.clone(), outside],
        std::slice::from_ref(&removed),
        &[h.root.join(".venv/lib/site-packages")],
    );
    eventually(|| !s.notified("workspace/didChangeWatchedFiles").is_empty()).await;
    assert_eq!(
        s.notified("workspace/didChangeWatchedFiles")[0]["changes"],
        json!([
            { "uri": uri_of(&created), "type": 1 },
            { "uri": uri_of(&modified), "type": 2 },
            { "uri": uri_of(&removed), "type": 3 },
        ])
    );
    // Nothing of its languages: no notification.
    h.mgr.watched_files_changed(&[h.root.join("b.txt")], &[], &[], &[]);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(s.notified("workspace/didChangeWatchedFiles").len(), 1);
    h.mgr.shutdown_all().await;
}

/// jdtls runs the annotation processors itself and writes their output; a Maven build's
/// copy of those files must not reach it as an edit, or jdtls recompiles javac's copy and
/// overwrites its classes with broken ones (#4128).
#[tokio::test(flavor = "multi_thread")]
async fn jdtls_does_not_hear_of_annotation_processor_output() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let (doc, _) = h.open("Open.java", "class Open {}");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let s = h.launcher.state("jdtls");
    let source = h.root.join("m/src/main/java/com/x/FooMapping.java");
    let generated = h.root.join("m/target/generated-sources/annotations/com/x/FooMappingImpl.java");
    let test_generated = h.root.join("m/target/generated-test-sources/test-annotations/com/x/T.java");
    h.mgr.watched_files_changed(
        &[test_generated],
        &[generated.clone(), source.clone()],
        std::slice::from_ref(&generated),
        &[h.root.join("m/target/generated-sources/annotations")],
    );
    eventually(|| !s.notified("workspace/didChangeWatchedFiles").is_empty()).await;
    h.mgr.hover(doc, Pos::new(0, 0), Default::default()).await.unwrap();
    assert_eq!(
        s.notified("workspace/didChangeWatchedFiles"),
        vec![json!({ "changes": [{ "uri": uri_of(&source), "type": 2 }] })]
    );
    h.mgr.shutdown_all().await;
}

/// An external change to a document open on the server's current instance reaches it only
/// through the reload's `didChange`: a watched-file change for it too would make a server
/// that re-reads the file on one (csharp-ls) apply the reload and then the diff computed
/// against the pre-reload copy, so it would keep analysing stale content (#1780). A closed
/// file's change is watched as before, and the file is watched again once its document closes.
#[tokio::test(flavor = "multi_thread")]
async fn documents_open_on_a_server_are_left_out_of_watched_file_changes() {
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, path) = h.open("a.mk", "old");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    eventually(|| !s.notified("textDocument/didOpen").is_empty()).await;

    // The open document and a closed file changed outside the editor.
    let closed = h.root.join("b.mk");
    h.mgr.watched_files_changed(&[], &[path.clone(), closed.clone()], &[], &[]);
    eventually(|| !s.notified("workspace/didChangeWatchedFiles").is_empty()).await;
    assert_eq!(
        s.notified("workspace/didChangeWatchedFiles")[0]["changes"],
        json!([{ "uri": uri_of(&closed), "type": 2 }])
    );

    // The editor reloads the open buffer from disk; the server hears the new text.
    h.mgr.did_change(doc, 2, &[change(rng(0, 0, 0, 3), "new")], &|| "new".to_owned());
    eventually(|| s.docs.lock().get(uri_of(&path).as_str()).map(String::as_str) == Some("new")).await;

    // Once the document closes, the file is watched again.
    h.mgr.did_close(doc);
    h.mgr.watched_files_changed(&[], std::slice::from_ref(&path), &[], &[]);
    eventually(|| s.notified("workspace/didChangeWatchedFiles").len() == 2).await;
    assert_eq!(
        s.notified("workspace/didChangeWatchedFiles")[1]["changes"],
        json!([{ "uri": uri_of(&path), "type": 2 }])
    );
    h.mgr.shutdown_all().await;
}

async fn watch_all(s: &MockState) {
    s.peer()
        .request::<_, Value>(
            "client/registerCapability",
            json!({ "registrations": [{ "id": "all", "method": "workspace/didChangeWatchedFiles",
                "registerOptions": { "watchers": [{ "globPattern": "**/*" }] } }] }),
            None,
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn open_document_watches_keep_deletions_and_renames() {
    for registered in [false, true] {
        let h = harness(&[("mock", incremental_caps())]);
        let (_, path) = h.open("a.mk", "old");
        h.wait_status("mock", ServerStatus::Ready).await;
        let s = h.launcher.state("mock");
        if registered {
            watch_all(&s).await;
        }
        let closed = h.root.join("closed.mk");
        // An atomic replacement is reported as created and still uses document sync.
        h.mgr.watched_files_changed(std::slice::from_ref(&path), &[path.clone(), closed.clone()], &[], &[]);
        eventually(|| !s.notified("workspace/didChangeWatchedFiles").is_empty()).await;
        assert_eq!(
            s.notified("workspace/didChangeWatchedFiles")[0]["changes"],
            json!([{ "uri": uri_of(&closed), "type": 2 }])
        );

        let renamed = h.root.join("renamed.mk");
        std::fs::rename(&path, &renamed).unwrap();
        h.mgr.watched_files_changed(std::slice::from_ref(&renamed), &[], std::slice::from_ref(&path), &[]);
        eventually(|| s.notified("workspace/didChangeWatchedFiles").len() == 2).await;
        assert_eq!(
            s.notified("workspace/didChangeWatchedFiles")[1]["changes"],
            json!([
                { "uri": uri_of(&renamed), "type": 1 },
                { "uri": uri_of(&path), "type": 3 }
            ])
        );
        h.mgr.shutdown_all().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn open_document_watches_resolve_path_aliases() {
    for registered in [false, true] {
        let h = harness(&[("mock", incremental_caps())]);
        let (_, path) = h.open("Mixed.mk", "old");
        h.wait_status("mock", ServerStatus::Ready).await;
        let s = h.launcher.state("mock");
        if registered {
            watch_all(&s).await;
        }
        let mut aliases = vec![path.clone()];
        let case_alias = h.root.join("mixed.mk");
        if ide_core::canonicalize(&case_alias).ok() == Some(path.clone()) {
            aliases.push(case_alias);
        }
        #[cfg(unix)]
        {
            let link = h.root.join("alias.mk");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            aliases.push(link);
        }
        let closed = h.root.join("closed.mk");
        aliases.push(closed.clone());
        h.mgr.watched_files_changed(&[], &aliases, &[], &[]);
        eventually(|| !s.notified("workspace/didChangeWatchedFiles").is_empty()).await;
        assert_eq!(
            s.notified("workspace/didChangeWatchedFiles")[0]["changes"],
            json!([{ "uri": uri_of(&closed), "type": 2 }])
        );
        h.mgr.shutdown_all().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn open_document_watches_are_scoped_to_the_attached_server() {
    let h = harness(&[("mock", incremental_caps()), ("other", incremental_caps())]);
    h.mgr.set_servers_hook(Box::new(|_, configs| configs.iter().filter(|c| c.name == "mock").cloned().collect()));
    let (_, path) = h.open("a.mk", "old");
    h.wait_status("mock", ServerStatus::Ready).await;
    h.mgr.set_servers_hook(Box::new(|_, configs| configs.iter().filter(|c| c.name == "other").cloned().collect()));
    h.open("b.mk", "other");
    h.wait_status("other", ServerStatus::Ready).await;
    let first = h.launcher.state("mock");
    let second = h.launcher.state("other");
    watch_all(&first).await;
    watch_all(&second).await;
    let closed = h.root.join("closed.mk");
    h.mgr.watched_files_changed(&[], &[path.clone(), closed.clone()], &[], &[]);
    eventually(|| {
        !first.notified("workspace/didChangeWatchedFiles").is_empty()
            && !second.notified("workspace/didChangeWatchedFiles").is_empty()
    })
    .await;
    assert_eq!(
        first.notified("workspace/didChangeWatchedFiles")[0]["changes"],
        json!([{ "uri": uri_of(&closed), "type": 2 }])
    );
    assert_eq!(
        second.notified("workspace/didChangeWatchedFiles")[0]["changes"],
        json!([
            { "uri": uri_of(&path), "type": 2 }, { "uri": uri_of(&closed), "type": 2 }
        ])
    );
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn servers_without_document_sync_keep_open_document_watches() {
    let h = harness(&[("mock", json!({ "textDocumentSync": 0 }))]);
    let (_, path) = h.open("a.mk", "old");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    let closed = h.root.join("closed.mk");
    h.mgr.watched_files_changed(&[], &[path.clone(), closed.clone()], &[], &[]);
    eventually(|| !s.notified("workspace/didChangeWatchedFiles").is_empty()).await;
    assert_eq!(
        s.notified("workspace/didChangeWatchedFiles")[0]["changes"],
        json!([{ "uri": uri_of(&path), "type": 2 }, { "uri": uri_of(&closed), "type": 2 }])
    );
    h.mgr.shutdown_all().await;
}

/// A server that registers file watchers hears of what they match, inside excluded folders
/// too (`uv add` into `.venv`, `go get` rewriting `go.mod`); folders outside the project
/// that relative patterns name are reported for watching; unregistered, it falls back to
/// its languages' files.
#[tokio::test(flavor = "multi_thread")]
async fn registered_file_watchers_choose_the_changes_a_server_hears_of() {
    let h = harness(&[("mock", incremental_caps())]);
    let roots = Arc::new(Mutex::new(Vec::<Vec<PathBuf>>::new()));
    {
        let roots = roots.clone();
        h.mgr.set_file_watch_roots_hook(Box::new(move |r| roots.lock().push(r)));
    }
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    let outside = tempfile::tempdir().unwrap();
    let outside = ide_core::canonicalize(outside.path()).unwrap();
    let external = outside.join("venv/lib/site-packages");
    s.peer()
        .request::<_, Value>(
            "client/registerCapability",
            json!({ "registrations": [{ "id": "w", "method": "workspace/didChangeWatchedFiles", "registerOptions": { "watchers": [
                { "globPattern": "**/*.{mk,mod}" },
                { "globPattern": "**/pyrightconfig.json", "kind": 2 },
                { "globPattern": "**/site-packages/**" },
                { "globPattern": { "baseUri": uri_of(&external), "pattern": "**" } },
                { "globPattern": { "baseUri": uri_of(&h.root.join("sub")), "pattern": "**" } },
            ] } }] }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(roots.lock().last(), Some(&vec![external.clone()]), "only folders outside the project");

    let sp = h.root.join(".venv/lib/python3.14/site-packages");
    let notified = || s.notified("workspace/didChangeWatchedFiles");
    let ignored = h.root.join(".generated/settings.mk");
    let unmatched = h.root.join(".generated/notes.txt");
    let deleted = h.root.join(".generated/deleted.mk");
    h.mgr.watched_files_changed_with_ignored(
        &[h.root.join("go.mod"), h.root.join("notes.txt"), h.root.join("pyrightconfig.json")],
        &[h.root.join("pyrightconfig.json"), external.join("idna/core.py")],
        &[h.root.join("old.mk"), deleted.clone()],
        &[sp.join("idna"), h.root.join("node_modules/x")],
        [&[ignored.clone(), unmatched], &[], std::slice::from_ref(&deleted)],
    );
    eventually(|| !notified().is_empty()).await;
    assert_eq!(
        notified()[0]["changes"],
        json!([
            { "uri": uri_of(&h.root.join("go.mod")), "type": 1 },
            { "uri": uri_of(&h.root.join("pyrightconfig.json")), "type": 2 },
            { "uri": uri_of(&external.join("idna/core.py")), "type": 2 },
            { "uri": uri_of(&h.root.join("old.mk")), "type": 3 },
            { "uri": uri_of(&sp.join("idna")), "type": 1 },
            { "uri": uri_of(&ignored), "type": 1 },
            { "uri": uri_of(&deleted), "type": 3 },
        ])
    );

    s.peer()
        .request::<_, Value>(
            "client/unregisterCapability",
            json!({ "unregisterations": [{ "id": "w", "method": "workspace/didChangeWatchedFiles" }] }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(roots.lock().last(), Some(&vec![]));
    h.mgr.watched_files_changed_with_ignored(
        &[h.root.join("go.mod"), h.root.join("b.mk")],
        &[],
        std::slice::from_ref(&deleted),
        &[sp.join("idna")],
        [&[ignored], &[], std::slice::from_ref(&deleted)],
    );
    eventually(|| notified().len() == 2).await;
    assert_eq!(notified()[1]["changes"], json!([{ "uri": uri_of(&h.root.join("b.mk")), "type": 1 }]));
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_server_reports_a_language_it_is_given_later() {
    // One server for two languages (clangd for C and C++): the UI's server list must learn of the
    // second one, or it keeps checking syntax in files the server already checks.
    let caps = incremental_caps();
    let h = harness_languages(&[("cpp", "cpp", &[("shared", caps.clone())]), ("c", "h", &[("shared", caps)])], |_| {});
    h.open("main.cpp", "int main() {}\n");
    h.wait_status("shared", ServerStatus::Ready).await;
    let languages =
        || h.mgr.servers().into_iter().flat_map(|s| s.languages).map(|l| l.as_str().to_owned()).collect::<Vec<_>>();
    assert_eq!(languages(), ["cpp"]);
    let before = h.statuses("shared").len();

    let path = h.root.join("util.h");
    std::fs::write(&path, "int f();\n").unwrap();
    h.mgr.did_open(DocId::next(), &path, &LanguageId::new("c"), 1, "int f();\n");
    eventually(|| h.statuses("shared").len() > before).await;
    assert_eq!(h.statuses("shared").last(), Some(&ServerStatus::Ready));
    assert_eq!(languages(), ["cpp", "c"]);
    assert_eq!(h.launcher.state("shared").launches.load(Ordering::SeqCst), 1);

    // The same language again changes nothing.
    let after = h.statuses("shared").len();
    h.mgr.did_open(DocId::next(), &path, &LanguageId::new("c"), 1, "int f();\n");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(h.statuses("shared").len(), after);
}

#[tokio::test(flavor = "multi_thread")]
async fn initialize_and_incremental_sync() {
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, path) = h.open("a.mk", "fn main() {\n}\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");

    let init = &s.requested("initialize")[0];
    assert_eq!(init["clientInfo"]["name"], "OpenIDEA");
    assert_eq!(init["capabilities"]["general"]["positionEncodings"], json!(["utf-16"]));
    // Servers only colour names and mark errors here.
    for unused in ["completion", "codeAction", "rename", "formatting"] {
        assert_eq!(init["capabilities"]["textDocument"][unused], Value::Null, "{unused}");
    }
    assert_eq!(init["initializationOptions"], json!({ "flag": true, "nested": { "deep": 1 } }));
    assert_eq!(init["rootUri"], json!(uri_of(&h.root)));
    eventually(|| s.notified("initialized").len() == 1).await;
    assert_eq!(h.statuses("mock"), vec![ServerStatus::Starting, ServerStatus::Ready]);

    let uri = uri_of(&path);
    eventually(|| s.docs.lock().get(&uri).map(String::as_str) == Some("fn main() {\n}\n")).await;
    let open = &s.notified("textDocument/didOpen")[0];
    assert_eq!(open["textDocument"]["languageId"], "mock");
    assert_eq!(open["textDocument"]["version"], 1);

    let full = || -> String { panic!("full text must not be needed") };
    h.mgr.did_change(doc, 2, &[change(rng(0, 11, 0, 11), "\n    let é😀 = 1;")], &full);
    h.mgr.did_change(doc, 3, &[change(rng(1, 10, 1, 10), "x"), change(rng(1, 4, 1, 7), "const")], &full);
    let expected = "fn main() {\n    const é😀x = 1;\n}\n";
    eventually(|| s.docs.lock().get(&uri).map(String::as_str) == Some(expected)).await;
    let changes = s.notified("textDocument/didChange");
    assert_eq!(changes.last().unwrap()["textDocument"]["version"], 3);
    assert_eq!(changes.last().unwrap()["contentChanges"].as_array().unwrap().len(), 2);

    h.mgr.did_save(doc, expected);
    eventually(|| s.notified("textDocument/didSave").len() == 1).await;
    assert_eq!(s.notified("textDocument/didSave")[0]["text"], expected);

    h.mgr.did_close(doc);
    eventually(|| s.notified("textDocument/didClose").len() == 1).await;
    assert!(s.docs.lock().is_empty());

    let infos = h.mgr.servers();
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].name, "mock");
    assert_eq!(infos[0].root, h.root);
    assert_eq!(infos[0].status, ServerStatus::Ready);
}

/// java-analyzer imports right after `initialize`, so what the import depends on (the selected
/// Maven profiles) is there already.
#[tokio::test(flavor = "multi_thread")]
async fn java_analyzer_initializes_with_its_settings() {
    let h = harness_configured("java", "java", &[("java-analyzer", incremental_caps())], |cfg| {
        cfg.initialization_options = Some(toml::Value::try_from(json!({ "maven": { "useCli": false } })).unwrap());
        cfg.settings = Some(json!({ "maven": { "profiles": ["test"] } }));
    });
    h.open("Main.java", "class Main {}");
    h.wait_status("java-analyzer", ServerStatus::Ready).await;
    let s = h.launcher.state("java-analyzer");
    let expected = json!({ "maven": { "useCli": false, "profiles": ["test"] } });
    assert_eq!(s.requested("initialize")[0]["initializationOptions"], expected);
    eventually(|| !s.notified("workspace/didChangeConfiguration").is_empty()).await;
    assert_eq!(s.notified("workspace/didChangeConfiguration"), vec![json!({ "settings": expected })]);
}

/// Pyright, told the client has workspace folders, asks for its configuration and loads the
/// workspace only after a `workspace/didChangeConfiguration`: every server gets one at startup.
#[tokio::test(flavor = "multi_thread")]
async fn every_server_hears_its_configuration_once_initialized() {
    let cases = [
        (None, None, json!({})),
        (Some(json!({ "flag": true })), None, json!({ "flag": true })),
        (
            None,
            Some(json!({ "python": { "pythonPath": "/venv/bin/python" } })),
            json!({ "python": { "pythonPath": "/venv/bin/python" } }),
        ),
        (Some(json!({ "flag": true })), Some(json!({ "other": 2 })), json!({ "flag": true, "other": 2 })),
    ];
    for (init, settings, expected) in cases {
        let h = harness_configured("mock", "mk", &[("pyright", incremental_caps())], |cfg| {
            cfg.initialization_options = init.clone().map(|v| toml::Value::try_from(v).unwrap());
            cfg.settings = settings.clone();
        });
        h.open("a.mk", "x");
        h.wait_status("pyright", ServerStatus::Ready).await;
        let s = h.launcher.state("pyright");
        eventually(|| !s.notified("workspace/didChangeConfiguration").is_empty()).await;
        assert_eq!(s.notified("workspace/didChangeConfiguration"), vec![json!({ "settings": expected })]);
        let order: Vec<String> = s.notifications.lock().iter().map(|(m, _)| m.clone()).collect();
        let at = |m: &str| order.iter().position(|n| n == m).unwrap();
        assert!(at("initialized") < at("workspace/didChangeConfiguration"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn full_sync_and_desync_recovery() {
    let h = harness(&[("full", json!({ "textDocumentSync": 1 })), ("inc", json!({ "textDocumentSync": 2 }))]);
    let (doc, path) = h.open("a.mk", "abc");
    h.wait_status("full", ServerStatus::Ready).await;
    h.wait_status("inc", ServerStatus::Ready).await;
    let (full, inc) = (h.launcher.state("full"), h.launcher.state("inc"));
    let uri = uri_of(&path);
    eventually(|| full.docs.lock().contains_key(&uri) && inc.docs.lock().contains_key(&uri)).await;

    h.mgr.did_change(doc, 2, &[change(rng(0, 3, 0, 3), "d")], &|| unreachable!());
    eventually(|| full.docs.lock()[&uri] == "abcd" && inc.docs.lock()[&uri] == "abcd").await;
    assert!(full.notified("textDocument/didChange")[0]["contentChanges"][0].get("range").is_none());
    assert!(inc.notified("textDocument/didChange")[0]["contentChanges"][0].get("range").is_some());

    // A change that does not fit the tracked text forces a full resync from the source of truth.
    h.mgr.did_change(doc, 3, &[change(rng(7, 0, 7, 0), "zz")], &|| "truth".to_owned());
    eventually(|| full.docs.lock()[&uri] == "truth" && inc.docs.lock()[&uri] == "truth").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn diagnostics_of_a_swapped_revision_are_not_shown_for_the_working_copy() {
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, path) = h.open("a.mk", "let working = 1;\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    s.respond("textDocument/definition", Value::Null);
    let publish = |message: &str, version: Option<i64>| {
        let mut params = json!({ "uri": uri_of(&path), "diagnostics": [
            { "range": {"start":{"line":0,"character":4},"end":{"line":0,"character":11}}, "message": message }] });
        if let Some(v) = version {
            params["version"] = json!(v);
        }
        s.peer().notify("textDocument/publishDiagnostics", params).unwrap();
    };

    // The diff pane swaps the file to the revision's text; nothing is found, so it stays swapped.
    let _ = h.mgr.revision_definition(doc, "let revision = 1;\n", Pos::new(0, 5)).await;
    assert!(h.mgr.is_swapped(&path));
    let revision_version = s.notified("textDocument/didChange").last().unwrap()["textDocument"]["version"].as_i64();
    publish("of the revision", None);
    // Notifications are handled in order on the server's connection: give this one time to arrive.
    tokio::time::sleep(Duration::from_millis(200)).await;
    // A later report on the working copy is what shows; the revision's never did.
    assert!(h.mgr.restore_revision_path(&path, false, None));
    publish("late, of the revision", revision_version);
    publish("of the working copy", None);
    eventually(|| shown(&h, &path, "mock").is_some()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let reports: Vec<Vec<String>> = h
        .events
        .lock()
        .iter()
        .filter_map(|e| match e {
            IdeEvent::Diagnostics { path: p, items, .. } if **p == *path => {
                Some(items.iter().map(|d| d.message.clone()).collect())
            }
            _ => None,
        })
        .collect();
    assert_eq!(reports, [vec!["of the working copy".to_owned()]]);
}

/// The diagnostics shown last for `path` by `source`, as their messages.
fn shown(h: &Harness, path: &Path, source: &str) -> Option<Vec<String>> {
    h.events.lock().iter().rev().find_map(|e| match e {
        IdeEvent::Diagnostics { path: p, source: s, items } if **p == *path && s == source => {
            Some(items.iter().map(|d| d.message.clone()).collect())
        }
        _ => None,
    })
}

/// Reports a "bad" diagnostic per line containing `bad`, as `textDocument/diagnostic`; answers
/// `unchanged` when the text is what `previousResultId` was computed from.
fn pull_responder() -> Responder {
    Arc::new(|s: &MockState, method: &str, params: &Value| {
        if method != "textDocument/diagnostic" {
            return None;
        }
        let text = s.docs.lock().get(params["textDocument"]["uri"].as_str()?).cloned()?;
        let id = format!("{}", text.len() * 31 + text.matches("bad").count());
        if params["previousResultId"].as_str() == Some(id.as_str()) {
            return Some(json!({ "kind": "unchanged", "resultId": id }));
        }
        let items: Vec<Value> = text
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains("bad"))
            .map(|(i, _)| {
                json!({ "range": {"start":{"line":i,"character":0},"end":{"line":i,"character":3}},
                        "severity": 1, "message": "bad" })
            })
            .collect();
        Some(json!({ "kind": "full", "resultId": id, "items": items }))
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_pull_is_retried_and_a_refresh_pulls_again() {
    let mut caps = incremental_caps();
    caps["diagnosticProvider"] = json!({ "interFileDependencies": false, "workspaceDiagnostics": false });
    let h = harness(&[("mock", caps)]);
    let s = h.launcher.state("mock");
    *s.responder.lock() = Some(pull_responder());
    // Busy indexing: the server cancels and asks to be asked again.
    s.errors.lock().insert("textDocument/diagnostic".into(), (-32802, "indexing".into()));
    let (_doc, path) = h.open("a.mk", "bad\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    eventually(|| s.requested("textDocument/diagnostic").len() >= 2).await;
    assert_eq!(shown(&h, &path, "mock"), None);
    s.errors.lock().clear();
    eventually(|| shown(&h, &path, "mock") == Some(vec!["bad".into()])).await;

    // `workspace/diagnostic/refresh` (e.g. after a project reload) pulls open files again.
    *s.responder.lock() = Some(Arc::new(|_: &MockState, method: &str, _: &Value| {
        (method == "textDocument/diagnostic").then(|| {
            json!({ "kind": "full", "items": [
            { "range": {"start":{"line":0,"character":0},"end":{"line":0,"character":3}}, "message": "reloaded" } ] })
        })
    }));
    let refreshed: Value = s.peer().request("workspace/diagnostic/refresh", Value::Null, None).await.unwrap();
    assert_eq!(refreshed, Value::Null);
    eventually(|| shown(&h, &path, "mock") == Some(vec!["reloaded".into()])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_rejected_with_content_modified_is_retried() {
    let mut caps = incremental_caps();
    caps["diagnosticProvider"] = json!({ "interFileDependencies": false, "workspaceDiagnostics": false });
    let h = harness(&[("mock", caps)]);
    let s = h.launcher.state("mock");
    *s.responder.lock() = Some(pull_responder());
    // An edit landed while the server was answering (rust-analyzer): ask again.
    s.errors.lock().insert("textDocument/diagnostic".into(), (-32801, "content modified".into()));
    let (_doc, path) = h.open("a.mk", "bad\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    eventually(|| s.requested("textDocument/diagnostic").len() >= 2).await;
    assert_eq!(shown(&h, &path, "mock"), None);
    s.errors.lock().clear();
    eventually(|| shown(&h, &path, "mock") == Some(vec!["bad".into()])).await;
}

/// Servers whose diagnostics depend on other files (`interFileDependencies`) get the other open
/// files pulled again once typing pauses, not only after a save.
#[tokio::test(flavor = "multi_thread")]
async fn edits_pull_dependent_files_once_typing_pauses() {
    let mut caps = incremental_caps();
    caps["diagnosticProvider"] = json!({ "interFileDependencies": true, "workspaceDiagnostics": false });
    let h = harness(&[("mock", caps)]);
    let s = h.launcher.state("mock");
    *s.responder.lock() = Some(pull_responder());
    let (doc, _) = h.open("a.mk", "ok\n");
    let (_, other_path) = h.open("b.mk", "ok\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    let other = uri_of(&other_path);
    let pulls_of_other =
        || s.requested("textDocument/diagnostic").iter().filter(|p| p["textDocument"]["uri"] == other.as_str()).count();
    eventually(|| pulls_of_other() >= 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = pulls_of_other();

    for version in 2..12 {
        h.mgr.did_change(doc, version, &[change(rng(0, 0, 0, 0), "x")], &|| unreachable!());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    eventually(|| pulls_of_other() > before).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    // One per pause; a stalled runner may split the burst into two.
    let pulls = pulls_of_other() - before;
    assert!((1..=2).contains(&pulls), "{pulls} pulls of the other file for 10 edits");
}

/// Typing in one file does not hold back what another file's own save asked for, even from a
/// server slower than the pauses in typing.
#[tokio::test(flavor = "multi_thread")]
async fn typing_elsewhere_does_not_hold_back_a_saved_files_pull() {
    let mut caps = incremental_caps();
    caps["diagnosticProvider"] = json!({ "interFileDependencies": true, "workspaceDiagnostics": false });
    let h = harness(&[("mock", caps)]);
    let s = h.launcher.state("mock");
    let pull = pull_responder();
    *s.responder.lock() = Some(Arc::new(move |s: &MockState, method: &str, params: &Value| {
        if method == "textDocument/diagnostic"
            && params["textDocument"]["uri"].as_str().is_some_and(|u| u.ends_with("b.mk"))
        {
            std::thread::sleep(Duration::from_millis(600));
        }
        pull(s, method, params)
    }));
    let (typed, _) = h.open("a.mk", "ok\n");
    let (saved, saved_path) = h.open("b.mk", "ok\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    eventually(|| shown(&h, &saved_path, "mock") == Some(vec![])).await;

    h.mgr.did_change(saved, 2, &[change(rng(0, 0, 0, 2), "bad")], &|| unreachable!());
    h.mgr.did_save(saved, "bad\n");
    // Keep typing in the other file with pauses longer than the one that pulls dependents but
    // shorter than the server's answer.
    let mut version = 2;
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    while shown(&h, &saved_path, "mock") != Some(vec!["bad".into()]) {
        assert!(std::time::Instant::now() < deadline, "the saved file's diagnostics never arrived while typing");
        h.mgr.did_change(typed, version, &[change(rng(0, 0, 0, 0), "x")], &|| unreachable!());
        version += 1;
        tokio::time::sleep(Duration::from_millis(450)).await;
    }
}

/// A file still waiting for an answer when typing elsewhere pauses is pulled again after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_dependent_waiting_for_an_answer_is_pulled_again_after_it() {
    let mut caps = incremental_caps();
    caps["diagnosticProvider"] = json!({ "interFileDependencies": true, "workspaceDiagnostics": false });
    let h = harness(&[("mock", caps)]);
    let s = h.launcher.state("mock");
    let pull = pull_responder();
    *s.responder.lock() = Some(Arc::new(move |s: &MockState, method: &str, params: &Value| {
        if method == "textDocument/diagnostic"
            && params["textDocument"]["uri"].as_str().is_some_and(|u| u.ends_with("b.mk"))
        {
            std::thread::sleep(Duration::from_millis(600));
        }
        pull(s, method, params)
    }));
    let (typed, _) = h.open("a.mk", "ok\n");
    let (saved, saved_path) = h.open("b.mk", "ok\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    eventually(|| shown(&h, &saved_path, "mock") == Some(vec![])).await;
    let saved_uri = uri_of(&saved_path);
    let pulls_of_saved = || {
        s.requested("textDocument/diagnostic").iter().filter(|p| p["textDocument"]["uri"] == saved_uri.as_str()).count()
    };

    h.mgr.did_change(saved, 2, &[change(rng(0, 0, 0, 2), "bad")], &|| unreachable!());
    h.mgr.did_save(saved, "bad\n");
    eventually(|| pulls_of_saved() >= 2).await;
    let before = pulls_of_saved();
    // The pause after this edit comes while the saved file's pull is still being answered.
    h.mgr.did_change(typed, 2, &[change(rng(0, 0, 0, 0), "x")], &|| unreachable!());
    eventually(|| shown(&h, &saved_path, "mock") == Some(vec!["bad".into()])).await;
    eventually(|| pulls_of_saved() == before + 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_tasks_and_busy_status() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let peer = h.launcher.state("mock").peer();
    peer.notify(
        "$/progress",
        json!({ "token": 1, "value": { "kind": "begin", "title": "Indexing", "percentage": 0 } }),
    )
    .unwrap();
    peer.notify(
        "$/progress",
        json!({ "token": 1, "value": { "kind": "report", "message": "3/10", "percentage": 30 } }),
    )
    .unwrap();
    h.wait_status("mock", ServerStatus::Busy).await;
    peer.notify("$/progress", json!({ "token": 1, "value": { "kind": "end" } })).unwrap();
    h.wait_status("mock", ServerStatus::Ready).await;
    let tasks: Vec<(String, Option<String>, Option<f32>, bool)> = h
        .events
        .lock()
        .iter()
        .filter_map(|e| match e {
            IdeEvent::Task { title, message, fraction, done, .. } => {
                Some((title.clone(), message.clone(), *fraction, *done))
            }
            _ => None,
        })
        .collect();
    assert_eq!(tasks.len(), 3);
    assert_eq!(tasks[0], ("Indexing".into(), None, Some(0.0), false));
    assert_eq!(tasks[1], ("Indexing".into(), Some("3/10".into()), Some(0.3), false));
    assert!(tasks[2].3);
}

#[tokio::test(start_paused = true)]
async fn a_progress_task_that_stops_reporting_is_marked_but_stays_open() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let peer = h.launcher.state("mock").peer();
    peer.notify(
        "$/progress",
        json!({ "token": "mvn", "value": {
            "kind": "begin",
            "title": "Initialize Workspace",
            "message": "Importing Maven project(s) - https://maven.example/",
            "percentage": 44,
        } }),
    )
    .unwrap();
    h.wait_status("mock", ServerStatus::Busy).await;
    // The import is blocked on a repository that never answers: nothing reports again.
    tokio::time::advance(Duration::from_secs(200)).await;
    h.wait_status("mock", ServerStatus::Ready).await;
    let marked = h.events.lock().iter().rev().find_map(|e| match e {
        IdeEvent::Task { title, message, fraction, done, .. } if title == "Initialize Workspace" && !done => {
            Some((message.clone(), *fraction))
        }
        _ => None,
    });
    let (message, fraction) = marked.expect("the task stays open");
    let message = message.expect("the last message is kept");
    assert!(message.contains("no progress for 180 s"), "{message}");
    assert_eq!(fraction, Some(0.44), "the bar keeps its last value");
    assert!(
        !h.events
            .lock()
            .iter()
            .any(|e| matches!(e, IdeEvent::Task { title, done: true, .. } if title == "Initialize Workspace")),
        "a stalled task must not be closed"
    );

    // A late report brings it back to Busy and finishes in the same task.
    peer.notify(
        "$/progress",
        json!({ "token": "mvn", "value": { "kind": "report", "message": "halfway", "percentage": 60 } }),
    )
    .unwrap();
    h.wait_status("mock", ServerStatus::Busy).await;
    peer.notify("$/progress", json!({ "token": "mvn", "value": { "kind": "end" } })).unwrap();
    h.wait_status("mock", ServerStatus::Ready).await;
    assert!(
        h.events.lock().iter().any(|e| matches!(e, IdeEvent::Task { title, message: Some(m), done: true, .. } if title == "Initialize Workspace" && m == "halfway")),
        "the same task ends with the final message"
    );
}

/// While a server says it is loading the project (rust-analyzer: `serverStatus`
/// not quiescent) an empty or withdrawn answer is asked again once loading moves
/// on. `$/progress` alone (background indexing, `cargo check`) doesn't wait.
#[tokio::test(flavor = "multi_thread")]
async fn navigation_waits_for_a_server_that_is_still_loading() {
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Empty,
        ContentModified,
    }
    for answer in [Answer::Empty, Answer::ContentModified] {
        let h = harness(&[("mock", incremental_caps())]);
        let (doc, path) = h.open("a.mk", "fn foo() {}\nfoo();\n");
        h.wait_status("mock", ServerStatus::Ready).await;
        let s = h.launcher.state("mock");
        let peer = s.peer();
        peer.notify("experimental/serverStatus", json!({ "health": "ok", "quiescent": false })).unwrap();
        h.wait_status("mock", ServerStatus::Busy).await;
        if let Answer::ContentModified = answer {
            s.errors.lock().insert("textDocument/definition".into(), (-32801, "content modified".into()));
        }
        let mgr = h.mgr.clone();
        let goto = tokio::spawn(async move { mgr.goto(doc, Pos::new(1, 1), GotoKind::Definition).await });
        eventually(|| !s.requested("textDocument/definition").is_empty()).await;
        assert!(!goto.is_finished(), "{answer:?}: an answer while loading is not final");

        s.errors.lock().clear();
        let r = json!({"start":{"line":0,"character":3},"end":{"line":0,"character":6}});
        s.respond("textDocument/definition", json!({ "uri": uri_of(&path), "range": r }));
        peer.notify("experimental/serverStatus", json!({ "health": "ok", "quiescent": true })).unwrap();
        let defs = tokio::time::timeout(Duration::from_secs(10), goto).await.unwrap().unwrap().unwrap();
        assert_eq!(defs, vec![ide_core::Location::file(path.clone(), rng(0, 3, 0, 6))], "{answer:?}");
        h.wait_status("mock", ServerStatus::Ready).await;
    }

    // Hover documentation the same way.
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, _) = h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    s.peer().notify("experimental/serverStatus", json!({ "health": "ok", "quiescent": false })).unwrap();
    h.wait_status("mock", ServerStatus::Busy).await;
    let mgr = h.mgr.clone();
    let hover = tokio::spawn(async move { mgr.hover(doc, Pos::new(0, 0), Default::default()).await });
    eventually(|| !s.requested("textDocument/hover").is_empty()).await;
    s.respond("textDocument/hover", json!({ "contents": "docs" }));
    s.peer().notify("experimental/serverStatus", json!({ "health": "ok", "quiescent": true })).unwrap();
    let hover = tokio::time::timeout(Duration::from_secs(10), hover).await.unwrap().unwrap().unwrap();
    assert!(hover.is_some());

    // "Nothing here" is the answer at once: rust-analyzer loaded with `cargo check`
    // running, and a server without `serverStatus` indexing in the background.
    for quiescent in [Some(true), None] {
        let h = harness(&[("mock", incremental_caps())]);
        let (doc, _) = h.open("a.mk", "x");
        h.wait_status("mock", ServerStatus::Ready).await;
        let s = h.launcher.state("mock");
        let peer = s.peer();
        if let Some(q) = quiescent {
            peer.notify("experimental/serverStatus", json!({ "health": "ok", "quiescent": q })).unwrap();
        }
        peer.notify("$/progress", json!({ "token": "bg", "value": { "kind": "begin", "title": "Indexing" } })).unwrap();
        h.wait_status("mock", ServerStatus::Busy).await;
        let defs = tokio::time::timeout(Duration::from_secs(2), h.mgr.goto(doc, Pos::new(0, 0), GotoKind::Definition))
            .await
            .unwrap_or_else(|_| panic!("{quiescent:?}: no wait for background work"))
            .unwrap();
        assert!(defs.is_empty());
        assert_eq!(s.requested("textDocument/definition").len(), 1, "{quiescent:?}");
    }
}

/// vtsls answers from a single-file syntax server until its semantic server has loaded the
/// project: Go to Definition on an imported name leads to the import itself. While vtsls
/// reports `Initializing '…'`, such an answer is asked again once loading ends; afterwards a
/// same-file answer (a local declaration) is final at once.
#[tokio::test(flavor = "multi_thread")]
async fn vtsls_definition_into_its_own_import_waits_for_the_project_to_load() {
    let h = harness_configured("typescript", "ts", &[("vtsls", incremental_caps())], |cfg| cfg.tsserver_project = true);
    std::fs::write(h.root.join("tsconfig.json"), "{}").unwrap();
    let leaf = h.root.join("lib/leaf.ts");
    std::fs::create_dir_all(leaf.parent().unwrap()).unwrap();
    std::fs::write(&leaf, "export const getValue = () => 1;\n").unwrap();
    let (doc, path) = h.open("consumer.ts", "import { getValue } from './lib';\ngetValue();\n");
    h.wait_status("vtsls", ServerStatus::Ready).await;
    let s = h.launcher.state("vtsls");
    let peer = s.peer();
    let begin = json!({ "kind": "begin", "title": "Initializing 'tsconfig.json'" });
    peer.notify("$/progress", json!({ "token": "init", "value": begin })).unwrap();
    h.wait_status("vtsls", ServerStatus::Busy).await;
    let import = json!({"start":{"line":0,"character":9},"end":{"line":0,"character":17}});
    s.respond("textDocument/definition", json!({ "uri": uri_of(&path), "range": import }));
    let mgr = h.mgr.clone();
    let goto = tokio::spawn(async move { mgr.goto(doc, Pos::new(1, 1), GotoKind::Definition).await });
    eventually(|| !s.requested("textDocument/definition").is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!goto.is_finished(), "the import is not the declaration while the project loads");

    let declaration = json!({"start":{"line":0,"character":13},"end":{"line":0,"character":21}});
    s.respond("textDocument/definition", json!({ "uri": uri_of(&leaf), "range": declaration }));
    peer.notify("$/progress", json!({ "token": "init", "value": { "kind": "end" } })).unwrap();
    let defs = tokio::time::timeout(Duration::from_secs(10), goto).await.unwrap().unwrap().unwrap();
    assert_eq!(defs, vec![ide_core::Location::file(leaf.clone(), rng(0, 13, 0, 21))]);

    // Loaded: a declaration in the same file is the answer at once.
    let asked = s.requested("textDocument/definition").len();
    s.respond("textDocument/definition", json!({ "uri": uri_of(&path), "range": import }));
    let defs = tokio::time::timeout(Duration::from_secs(2), h.mgr.goto(doc, Pos::new(0, 10), GotoKind::Definition))
        .await
        .expect("no wait once the project is loaded")
        .unwrap();
    assert_eq!(defs, vec![ide_core::Location::file(path.clone(), rng(0, 9, 0, 17))]);
    assert_eq!(s.requested("textDocument/definition").len(), asked + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_titled_with_an_executable_path_shows_the_program_name() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let peer = h.launcher.state("mock").peer();
    let title = "/Users/thomas/Library/Application Support/mbx/bin/cargo check";
    peer.notify("$/progress", json!({ "token": "fc", "value": { "kind": "begin", "title": title } })).unwrap();
    peer.notify("$/progress", json!({ "token": "fc", "value": { "kind": "report", "message": "tauri_plugin (lib)" } }))
        .unwrap();
    peer.notify("$/progress", json!({ "token": "fc", "value": { "kind": "end" } })).unwrap();
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::Task { done: true, .. }))).await;
    let titles: Vec<String> = h
        .events
        .lock()
        .iter()
        .filter_map(|e| match e {
            IdeEvent::Task { title, .. } => Some(title.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(titles, ["cargo check"; 3]);
}

/// PHPantom reuses a fixed token for concurrent requests: begin, begin, end, end.
/// Every task it started ends, and the server reads ready afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_progress_token_begun_again_ends_the_task_it_replaces() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let peer = h.launcher.state("mock").peer();
    let progress =
        |token: &str, kind: &str, title: &str| json!({ "token": token, "value": { "kind": kind, "title": title } });
    for kind in ["begin", "begin", "end", "end"] {
        peer.notify("$/progress", progress("find_references", kind, "Finding references")).unwrap();
    }
    // Notifications are handled in order: once this task ended, so did everything above.
    peer.notify("$/progress", progress("later", "begin", "Indexing")).unwrap();
    peer.notify("$/progress", progress("later", "end", "Indexing")).unwrap();
    eventually(|| {
        h.events.lock().iter().any(|e| matches!(e, IdeEvent::Task { title, done: true, .. } if title == "Indexing"))
    })
    .await;
    let (mut begun, mut ended) = (Vec::new(), Vec::new());
    for e in h.events.lock().iter() {
        if let IdeEvent::Task { id, title, done, .. } = e
            && title == "Finding references"
        {
            if *done { ended.push(*id) } else { begun.push(*id) }
        }
    }
    assert_eq!(begun.len(), 2);
    for id in &begun {
        assert_eq!(ended.iter().filter(|e| *e == id).count(), 1, "every task ends once: {begun:?} {ended:?}");
    }
    h.wait_status("mock", ServerStatus::Ready).await;
}

/// A server that ignores `window/workDoneProgress/cancel` (Pyright waiting on a workspace
/// that never loads) does not keep the task "Cancelling…": it ends after a grace period,
/// once, and later reports on the token change nothing. A server that ends it in time ends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_progress_the_server_never_ends_ends_on_its_own() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    let peer = s.peer();
    let begin = |token: &str, title: &str| json!({ "token": token, "value": { "kind": "begin", "title": title, "cancellable": true } });
    let task_of = |title: &str| {
        h.events.lock().iter().find_map(|e| match e {
            IdeEvent::Task { id, title: t, done: false, .. } if t == title => Some(*id),
            _ => None,
        })
    };
    let ends = |task: TaskId| {
        h.events.lock().iter().filter(|e| matches!(e, IdeEvent::Task { id, done: true, .. } if *id == task)).count()
    };
    peer.notify("$/progress", begin("ignored", "Finding references")).unwrap();
    peer.notify("$/progress", begin("honoured", "Indexing")).unwrap();
    eventually(|| task_of("Finding references").is_some() && task_of("Indexing").is_some()).await;
    h.wait_status("mock", ServerStatus::Busy).await;
    let (ignored, honoured) = (task_of("Finding references").unwrap(), task_of("Indexing").unwrap());

    assert!(ide_core::task::cancel(ignored));
    assert!(ide_core::task::cancel(honoured));
    eventually(|| s.notified("window/workDoneProgress/cancel").len() == 2).await;
    peer.notify("$/progress", json!({ "token": "honoured", "value": { "kind": "end" } })).unwrap();
    eventually(|| ends(honoured) == 1).await;
    assert_eq!(ends(ignored), 0, "the server still has its grace period");

    eventually(|| ends(ignored) == 1).await;
    h.wait_status("mock", ServerStatus::Ready).await;
    // Late reports on the token reach no task.
    peer.notify("$/progress", json!({ "token": "ignored", "value": { "kind": "report", "message": "late" } })).unwrap();
    peer.notify("$/progress", json!({ "token": "ignored", "value": { "kind": "end" } })).unwrap();
    peer.notify("$/progress", begin("after", "After")).unwrap();
    eventually(|| task_of("After").is_some()).await;
    assert_eq!(ends(ignored), 1);
    assert_eq!(ends(honoured), 1);
    assert!(!h.events.lock().iter().any(|e| matches!(e, IdeEvent::Task { message: Some(m), .. } if m == "late")));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_cancellable_progress_task_asks_the_server_to_stop() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    let peer = s.peer();
    let begin = |token: Value, cancellable: bool| json!({ "token": token, "value": { "kind": "begin", "title": "Building", "cancellable": cancellable } });
    peer.notify("$/progress", begin(json!(7), true)).unwrap();
    peer.notify("$/progress", begin(json!("plain"), false)).unwrap();
    let task_of = |want: bool| {
        h.events.lock().iter().find_map(|e| match e {
            IdeEvent::Task { id, cancellable, done: false, .. } if *cancellable == want => Some(*id),
            _ => None,
        })
    };
    eventually(|| task_of(true).is_some() && task_of(false).is_some()).await;
    let (cancellable, plain) = (task_of(true).unwrap(), task_of(false).unwrap());
    assert!(!ide_core::task::cancel(plain), "the server did not offer to cancel it");
    assert!(ide_core::task::cancel(cancellable));
    eventually(|| !s.notified("window/workDoneProgress/cancel").is_empty()).await;
    assert_eq!(s.notified("window/workDoneProgress/cancel"), [json!({ "token": 7 })]);
    // Once it ended there is nothing left to cancel.
    peer.notify("$/progress", json!({ "token": 7, "value": { "kind": "end" } })).unwrap();
    eventually(|| {
        h.events.lock().iter().any(|e| matches!(e, IdeEvent::Task { id, done: true, .. } if *id == cancellable))
    })
    .await;
    assert!(!ide_core::task::cancel(cancellable));
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_restarts_and_reopens_documents() {
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, path) = h.open("a.mk", "one");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    let uri = uri_of(&path);
    eventually(|| s.docs.lock().contains_key(&uri)).await;
    s.peer()
        .notify(
            "textDocument/publishDiagnostics",
            json!({ "uri": uri, "diagnostics": [
        { "range": {"start":{"line":0,"character":0},"end":{"line":0,"character":1}}, "message": "e" }] }),
        )
        .unwrap();
    eventually(|| {
        h.events.lock().iter().any(|e| matches!(e, IdeEvent::Diagnostics { items, .. } if !items.is_empty()))
    })
    .await;

    // Edit while running, then crash.
    h.mgr.did_change(doc, 2, &[change(rng(0, 3, 0, 3), " two")], &|| unreachable!());
    eventually(|| s.docs.lock().get(&uri).map(String::as_str) == Some("one two")).await;
    s.peer().kill();

    eventually(|| h.statuses("mock").contains(&ServerStatus::Crashed)).await;
    // Diagnostics of the dead instance are withdrawn.
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::Diagnostics { items, .. } if items.is_empty())))
        .await;
    eventually(|| s.launches.load(Ordering::SeqCst) == 2).await;
    h.wait_status("mock", ServerStatus::Ready).await;
    eventually(|| s.docs.lock().get(&uri).map(String::as_str) == Some("one two")).await;
    let opens = s.notified("textDocument/didOpen");
    assert_eq!(opens.last().unwrap()["textDocument"]["version"], 2);

    // Features work again on the new instance.
    s.respond("textDocument/hover", json!({ "contents": { "kind": "markdown", "value": "hi" } }));
    let hover = h.mgr.hover(doc, Pos::new(0, 1), Default::default()).await.unwrap().unwrap();
    assert_eq!(hover.contents.value, "hi");
}

/// One malformed diagnostic costs only itself, not the file's other problems.
#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_diagnostic_does_not_drop_the_others() {
    let h = harness(&[("mock", incremental_caps())]);
    let (_, path) = h.open("a.mk", "one");
    h.wait_status("mock", ServerStatus::Ready).await;
    let uri = uri_of(&path);
    let range = json!({"start":{"line":0,"character":0},"end":{"line":0,"character":1}});
    h.launcher
        .state("mock")
        .peer()
        .notify(
            "textDocument/publishDiagnostics",
            json!({ "uri": uri, "diagnostics": [
                { "range": range, "message": "first" },
                { "message": "no range" },
                { "range": range, "message": 7 },
                { "range": range, "message": "last" }] }),
        )
        .unwrap();
    eventually(|| {
        h.events.lock().iter().any(|e| match e {
            IdeEvent::Diagnostics { items, .. } => {
                items.iter().map(|d| d.message.as_str()).collect::<Vec<_>>() == ["first", "last"]
            }
            _ => false,
        })
    })
    .await;
}

/// The `initialize` error is the crash report's reason, not "terminated unexpectedly", and
/// a server that never gets past `initialize` gives up like any other crash loop.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_initialize_is_reported_with_its_reason_and_gives_up() {
    let h = harness(&[("mock", incremental_caps())]);
    let s = h.launcher.state("mock");
    s.errors.lock().insert("initialize".into(), (-32603, "no workspace".into()));
    h.open("a.mk", "x");
    let count = |status| h.statuses("mock").iter().filter(|s| **s == status).count();
    eventually(|| count(ServerStatus::Crashed) == 4).await;
    let messages: Vec<String> = h
        .events
        .lock()
        .iter()
        .filter_map(|e| match e {
            IdeEvent::LanguageServer { status: ServerStatus::Crashed, message, .. } => message.clone(),
            _ => None,
        })
        .collect();
    assert!(
        messages[0].contains("failed to start: initialize failed (server error -32603: no workspace)"),
        "{messages:?}"
    );
    assert!(messages[0].ends_with("Restarting…"));
    assert!(messages[3].ends_with("restart it manually."), "{messages:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 4, "initial start + 3 restarts");
}

/// A server that supports semantic token deltas is asked for one after its first answer, and
/// the edits are applied to the tokens it sent; a delta it can't give falls back to everything.
#[tokio::test(flavor = "multi_thread")]
async fn semantic_tokens_are_updated_with_deltas() {
    let mut caps = incremental_caps();
    caps["semanticTokensProvider"]["full"] = json!({ "delta": true });
    let h = harness(&[("mock", caps)]);
    let (doc, _) = h.open("a.mk", "let x = 1\nlet y = 2");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    const FULL: &str = "textDocument/semanticTokens/full";
    const DELTA: &str = "textDocument/semanticTokens/full/delta";

    s.respond(FULL, json!({ "resultId": "1", "data": [0, 4, 1, 1, 1, 1, 4, 1, 1, 1] }));
    assert_eq!(h.mgr.semantic_tokens(doc).await.unwrap().unwrap().data, [0, 4, 1, 1, 1, 1, 4, 1, 1, 1]);
    assert!(s.requested(DELTA).is_empty());

    // `y` loses its declaration modifier and becomes a function.
    s.respond(DELTA, json!({ "resultId": "2", "edits": [{ "start": 8, "deleteCount": 2, "data": [0, 0] }] }));
    assert_eq!(h.mgr.semantic_tokens(doc).await.unwrap().unwrap().data, [0, 4, 1, 1, 1, 1, 4, 1, 0, 0]);
    assert_eq!(s.requested(DELTA)[0]["previousResultId"], "1");
    assert_eq!(s.requested(FULL).len(), 1);

    // The next delta builds on the one before.
    s.respond(DELTA, json!({ "resultId": "3", "edits": [{ "start": 5, "deleteCount": 5 }] }));
    assert_eq!(h.mgr.semantic_tokens(doc).await.unwrap().unwrap().data, [0, 4, 1, 1, 1]);
    assert_eq!(s.requested(DELTA)[1]["previousResultId"], "2");

    // An edit outside the tokens it was computed from: everything is asked for again.
    s.respond(DELTA, json!({ "resultId": "4", "edits": [{ "start": 50, "deleteCount": 1 }] }));
    s.respond(FULL, json!({ "resultId": "5", "data": [1, 4, 1, 0, 0] }));
    assert_eq!(h.mgr.semantic_tokens(doc).await.unwrap().unwrap().data, [1, 4, 1, 0, 0]);
    assert_eq!(s.requested(FULL).len(), 2);

    // So is a delta the server refuses.
    s.errors.lock().insert(DELTA.into(), (-32603, "unknown result id".into()));
    s.respond(FULL, json!({ "data": [0, 0, 3, 0, 0] }));
    assert_eq!(h.mgr.semantic_tokens(doc).await.unwrap().unwrap().data, [0, 0, 3, 0, 0]);
    assert_eq!(s.requested(DELTA).last().unwrap()["previousResultId"], "5");
    assert_eq!(s.requested(FULL).len(), 3);

    // Without a `resultId` there is nothing to build on.
    s.errors.lock().remove(DELTA);
    let deltas = s.requested(DELTA).len();
    h.mgr.semantic_tokens(doc).await.unwrap();
    assert_eq!(s.requested(DELTA).len(), deltas);
    assert_eq!(s.requested(FULL).len(), 4);
}

/// A server that can't send a whole file's tokens (gopls refuses files over 100 KB) but answers
/// ranges: the document is asked by range from then on, without a whole-file request each time.
#[tokio::test(flavor = "multi_thread")]
async fn semantic_tokens_fall_back_to_ranges_when_the_whole_file_fails() {
    let mut caps = incremental_caps();
    caps["semanticTokensProvider"]["range"] = json!(true);
    let h = harness(&[("mock", caps)]);
    let (doc, _) = h.open("a.mk", "let x = 1\nlet y = 2\nlet z = 3");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    const FULL: &str = "textDocument/semanticTokens/full";
    const RANGE: &str = "textDocument/semanticTokens/range";

    s.errors.lock().insert(FULL.into(), (0, "semantic tokens: range a.mk too large (258839 > 100000)".into()));
    let answer = h.mgr.semantic_tokens(doc).await.unwrap().unwrap();
    assert!(answer.by_range && answer.data.is_empty());
    assert_eq!(answer.token_types, ["function", "variable"]);

    // Range answers are relative to the start of the file, like whole-file ones.
    s.respond(RANGE, json!({ "data": [1, 4, 1, 1, 1, 1, 4, 1, 0, 0] }));
    let lines = Range::new(Pos::new(1, 0), Pos::new(2, 9));
    let tokens = h.mgr.semantic_tokens_range(doc, lines, CancellationToken::new()).await.unwrap().unwrap();
    assert_eq!(tokens.data, [1, 4, 1, 1, 1, 2, 4, 1, 0, 0]);
    assert_eq!(
        s.requested(RANGE)[0]["range"],
        json!({"start":{"line":1,"character":0},"end":{"line":2,"character":9}})
    );

    // The whole file is not asked again for this server instance.
    assert!(h.mgr.semantic_tokens(doc).await.unwrap().unwrap().by_range);
    assert_eq!(s.requested(FULL).len(), 1);
}

/// Without range support a failed whole-file request stays an error: there is nothing to fall back to.
#[tokio::test(flavor = "multi_thread")]
async fn semantic_tokens_without_range_support_report_the_failure() {
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, _) = h.open("a.mk", "let x = 1");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    s.errors.lock().insert("textDocument/semanticTokens/full".into(), (0, "too large".into()));
    assert!(h.mgr.semantic_tokens(doc).await.is_err());
    let lines = Range::new(Pos::new(0, 0), Pos::new(0, 9));
    assert!(h.mgr.semantic_tokens_range(doc, lines, CancellationToken::new()).await.unwrap().is_none());
}

/// A server disabled in settings while its crash backoff is still sleeping stays gone: the
/// pending restart must not bring it back as a process nothing lists or stops.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_disabled_during_its_crash_backoff_does_not_restart() {
    let h = harness(&[("mock", incremental_caps()), ("other", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    s.peer().kill();
    eventually(|| h.statuses("mock").contains(&ServerStatus::Crashed)).await;
    h.mgr.set_servers_hook(Box::new(|_, configs| configs.iter().filter(|c| c.name == "other").cloned().collect()));
    h.mgr.reconfigure().await;
    eventually(|| h.removed("mock")).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 1, "no restart after the server was dropped");
}

/// The whole workspace root deleted: the server can never start again
/// (its cwd is gone), so the crash drops the entry instead of restarting.
#[tokio::test(flavor = "multi_thread")]
async fn a_crash_below_a_deleted_workspace_root_drops_the_server() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");

    // A crash on a root that still exists restarts; removing it changes that.
    s.peer().kill();
    eventually(|| h.statuses("mock").contains(&ServerStatus::Crashed)).await;
    eventually(|| s.launches.load(Ordering::SeqCst) == 2).await;
    h.wait_status("mock", ServerStatus::Ready).await;

    std::fs::remove_dir_all(&h.root).unwrap();
    s.peer().kill();
    eventually(|| h.removed("mock")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 2, "no restart with a dead working directory");
}

/// The root deleted while a crash backoff is still sleeping: the pending
/// restart must drop the server rather than leave a permanently "Crashed" row.
#[tokio::test(flavor = "multi_thread")]
async fn root_deleted_during_crash_backoff_drops_the_server() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");

    // Crash with the root alive: "Crashed" is published before the backoff
    // sleep, so removing the root here lands inside that window.
    s.peer().kill();
    eventually(|| h.statuses("mock").contains(&ServerStatus::Crashed)).await;
    std::fs::remove_dir_all(&h.root).unwrap();
    eventually(|| h.removed("mock")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 1, "no restart with a dead working directory");
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_server_reports_once() {
    let h = harness(&[("ghost", json!({}))]);
    h.launcher.state("ghost").missing.store(true, Ordering::SeqCst);
    let (doc, _) = h.open("a.mk", "x");
    h.wait_status("ghost", ServerStatus::Missing).await;
    h.open("b.mk", "y");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let missing: Vec<Option<String>> = h
        .events
        .lock()
        .iter()
        .filter_map(|e| match e {
            IdeEvent::LanguageServer { status: ServerStatus::Missing, message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(missing, vec![Some("install ghost".to_owned())]);
    let err = h.mgr.hover(doc, Pos::new(0, 0), Default::default()).await.unwrap_err();
    assert_eq!(err.kind, ide_core::error::ErrorKind::Unavailable);
    assert_eq!(h.mgr.document_symbols(doc).await.unwrap(), None);
    assert!(h.mgr.semantic_tokens(doc).await.unwrap().is_none());
}

/// Intelephense applies the PHP version only to documents it parses after reading its
/// configuration: once that is answered, servers that opt in get their open documents again.
#[tokio::test(flavor = "multi_thread")]
async fn configuration_answer_resyncs_open_documents_of_opted_in_servers() {
    let h = harness_configured("mock", "mk", &[("mock", incremental_caps()), ("extra", incremental_caps())], |cfg| {
        cfg.resync_on_configuration = cfg.name == "mock"
    });
    let (doc, path) = h.open("a.mk", "enum A {}");
    let uri = uri_of(&path);
    let (s, extra) = (h.launcher.state("mock"), h.launcher.state("extra"));
    h.wait_status("mock", ServerStatus::Ready).await;
    h.wait_status("extra", ServerStatus::Ready).await;
    eventually(|| s.docs.lock().contains_key(&uri) && extra.docs.lock().contains_key(&uri)).await;
    h.mgr.did_change(doc, 2, &[change(rng(0, 9, 0, 9), "\n")], &|| unreachable!());
    eventually(|| s.notified("textDocument/didChange").len() == 1).await;

    let items = |section: &str| json!({ "items": [{ "section": section }] });
    let options = json!([{ "flag": true, "nested": { "deep": 1 } }]);
    let answer: Value = extra.peer().request("workspace/configuration", items("extra"), None).await.unwrap();
    assert_eq!(answer, options);
    // The mock handles what arrives in order, answers included: a re-sync sent before the
    // answer would hold it back here.
    let gate = Arc::new(Gate::default());
    *s.held.lock() = Some(("textDocument/didChange".into(), gate.clone()));
    let peer = s.peer();
    let request = peer.request::<_, Value>("workspace/configuration", items("mock"), None);
    let answer = tokio::time::timeout(Duration::from_secs(10), request).await.expect("re-sync sent before the answer");
    assert_eq!(answer.unwrap(), options);
    eventually(|| gate.entered()).await;
    assert_eq!(s.notified("textDocument/didChange").len(), 1);
    gate.open();
    eventually(|| s.notified("textDocument/didChange").len() == 2).await;
    assert_eq!(
        s.notified("textDocument/didChange")[1],
        json!({ "textDocument": { "uri": uri, "version": 2 }, "contentChanges": [{ "text": "enum A {}\n" }] })
    );
    assert_eq!(s.docs.lock()[&uri], "enum A {}\n");

    // A notification sent after both answers reaches the servers after anything they triggered.
    h.mgr.did_save(doc, "enum A {}\n");
    eventually(|| extra.notified("textDocument/didSave").len() == 1 && s.notified("textDocument/didSave").len() == 1)
        .await;
    assert_eq!(s.notified("textDocument/didChange").len(), 2, "one re-sync per answer");
    let methods: Vec<String> = extra.notifications.lock().iter().map(|(m, _)| m.clone()).collect();
    assert_eq!(
        methods,
        [
            "initialized",
            "workspace/didChangeConfiguration",
            "textDocument/didOpen",
            "textDocument/didChange",
            "textDocument/didSave"
        ]
    );
    assert_eq!(s.launches.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_eslint_probes_only_html_for_a_matching_parser() {
    let servers = [("eslint", incremental_caps())];
    let h = harness_languages(&[("javascript", "js", &servers), ("html", "html", &servers)], |cfg| {
        cfg.settings = Some(json!({ "validate": "on" }));
    });
    let (_, script) = h.open("app.js", "alert(1)");
    h.wait_status("eslint", ServerStatus::Ready).await;
    let template = h.root.join("demo.component.html");
    h.mgr.did_open(DocId::next(), &template, &LanguageId::new("html"), 1, "<div/>");
    let items = json!({ "items": [
        { "scopeUri": uri_of(&template), "section": "" },
        { "scopeUri": uri_of(&script), "section": "" },
    ] });
    let response: Value =
        h.launcher.state("eslint").peer().request("workspace/configuration", items, None).await.unwrap();
    assert_eq!(response[0]["validate"], "probe");
    assert_eq!(response[1]["validate"], "on");
    let params = json!({ "textDocument": { "uri": uri_of(&template) } });
    h.launcher.state("eslint").peer().request::<_, Value>("eslint/probeFailed", params, None).await.unwrap();
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn eslint_configuration_includes_workspace_folder() {
    let h = harness_configured("mock", "mk", &[("eslint", incremental_caps()), ("mock", incremental_caps())], |cfg| {
        if cfg.name == "eslint" {
            cfg.settings = Some(json!({ "workingDirectory": { "mode": "auto" } }));
        }
    });
    h.open("a.mk", "x");
    h.wait_status("eslint", ServerStatus::Ready).await;
    h.wait_status("mock", ServerStatus::Ready).await;
    let items = json!({ "items": [{ "section": "" }] });
    let eslint: Value =
        h.launcher.state("eslint").peer().request("workspace/configuration", items.clone(), None).await.unwrap();
    assert_eq!(
        eslint,
        json!([{
            "flag": true,
            "nested": { "deep": 1 },
            "workingDirectory": { "mode": "auto" },
            "workspaceFolder": {
                "uri": uri_of(&h.root),
                "name": h.root.file_name().unwrap().to_string_lossy(),
            },
        }])
    );
    let other: Value = h.launcher.state("mock").peer().request("workspace/configuration", items, None).await.unwrap();
    assert_eq!(other, json!([{ "flag": true, "nested": { "deep": 1 } }]));
}

/// Pyright asks only for `python`: the interpreter is at the top of the options, the analysis
/// settings are under `settings` (#11280).
#[tokio::test(flavor = "multi_thread")]
async fn a_section_kept_in_both_places_is_answered_whole() {
    let h = harness_configured("mock", "mk", &[("mock", incremental_caps())], |cfg| {
        cfg.initialization_options = Some(
            toml::Value::try_from(json!({
                "python": { "pythonPath": "/env/python", "analysis": { "logLevel": "Trace" } },
                "settings": { "python": { "analysis": { "extraPaths": ["/deps/lib"], "logLevel": "Error" } } },
            }))
            .unwrap(),
        );
    });
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let items = json!({ "items": [{ "section": "python" }, { "section": "python.analysis" }] });
    let answer: Value = h.launcher.state("mock").peer().request("workspace/configuration", items, None).await.unwrap();
    let analysis = json!({ "extraPaths": ["/deps/lib"], "logLevel": "Trace" });
    assert_eq!(answer, json!([{ "pythonPath": "/env/python", "analysis": analysis }, analysis]));
}

/// The server's own section is answered with its own settings block, not with the whole
/// configuration wrapped again: Intelephense asks `intelephense` and reads `files` and
/// `environment` off the answer, and the Workspace Configuration editor saves the
/// settings under the server's name (`{"intelephense": {...}}`) (#7609).
#[tokio::test(flavor = "multi_thread")]
async fn the_server_s_own_section_is_answered_with_its_own_block() {
    let h = harness_configured("mock", "mk", &[("mock", incremental_caps())], |cfg| {
        cfg.settings = Some(json!({ "mock": { "files": { "maxSize": 5000000, "exclude": ["**/var/**"] } } }));
    });
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let state = h.launcher.state("mock");
    let items = json!({ "items": [{ "section": "mock" }, { "section": "mock.files" }, { "section": "" }] });
    let answer: Value = state.peer().request("workspace/configuration", items, None).await.unwrap();
    assert_eq!(answer[0], json!({ "files": { "maxSize": 5000000, "exclude": ["**/var/**"] } }));
    // A dotted sub-section is looked up inside the wrapped block.
    assert_eq!(answer[1], json!({ "maxSize": 5000000, "exclude": ["**/var/**"] }));
    // An empty section still names the whole configuration (merged with the defaults).
    assert_eq!(
        answer[2],
        json!({
            "flag": true,
            "mock": { "files": { "maxSize": 5000000, "exclude": ["**/var/**"] } },
            "nested": { "deep": 1 },
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_changes_reach_servers_without_restarts() {
    let h = harness(&[("mock", incremental_caps()), ("extra", incremental_caps())]);
    let settings: Arc<Mutex<Option<Value>>> = Default::default();
    let disabled: Arc<Mutex<Vec<String>>> = Default::default();
    {
        let settings = settings.clone();
        h.mgr.set_config_hook(Box::new(move |cfg, _| cfg.settings = settings.lock().clone()));
    }
    {
        let disabled = disabled.clone();
        h.mgr.set_servers_hook(Box::new(move |_, defined| {
            defined.iter().filter(|c| !disabled.lock().contains(&c.name)).cloned().collect()
        }));
    }
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    h.wait_status("extra", ServerStatus::Ready).await;

    // Only `settings` changed: pushed to the running server, which keeps running.
    let s = h.launcher.state("mock");
    *settings.lock() = Some(json!({ "nested": { "other": 2 } }));
    h.mgr.reconfigure().await;
    eventually(|| s.notified("workspace/didChangeConfiguration").len() == 2).await;
    assert_eq!(
        s.notified("workspace/didChangeConfiguration")[1],
        json!({ "settings": { "flag": true, "nested": { "deep": 1, "other": 2 } } })
    );
    assert_eq!(s.launches.load(Ordering::SeqCst), 1);
    let cfg: Value = s
        .peer()
        .request("workspace/configuration", json!({ "items": [{ "section": "nested.other" }] }), None)
        .await
        .unwrap();
    assert_eq!(cfg, json!([2]));

    // Disabled: stopped and forgotten; enabled again: attached to the open document.
    disabled.lock().push("extra".into());
    h.mgr.reconfigure().await;
    assert_eq!(h.mgr.servers().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["mock"]);
    assert_eq!(h.statuses("extra").last(), Some(&ServerStatus::Stopped));
    assert!(h.removed("extra"));
    assert!(!h.removed("mock"));
    disabled.lock().clear();
    h.mgr.reconfigure().await;
    h.wait_status("extra", ServerStatus::Ready).await;
    eventually(|| h.launcher.state("extra").notified("textDocument/didOpen").len() == 2).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn open_java_files_are_checked_again_after_a_project_update() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let (_, a) = h.open("A.java", "class A {}");
    let (_, b) = h.open("B.java", "class B {}");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let state = h.launcher.state("jdtls");
    let refreshed = || {
        let mut uris: Vec<Value> = state
            .requested("workspace/executeCommand")
            .iter()
            .filter(|p| p["command"] == "java.project.refreshDiagnostics")
            .map(|p| {
                assert_eq!(p["arguments"][1], "thisFile");
                p["arguments"][0].clone()
            })
            .collect();
        uris.sort_by_key(|u| u.to_string());
        uris
    };
    // Other status messages leave the documents alone.
    state
        .peer()
        .notify("language/status", json!({ "type": "Message", "message": "Updating project configurations..." }))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(refreshed().is_empty());

    state.peer().notify("language/status", json!({ "type": "ProjectStatus", "message": "OK" })).unwrap();
    let mut expected = vec![json!(uri_of(&a)), json!(uri_of(&b))];
    expected.sort_by_key(|u| u.to_string());
    eventually(|| refreshed() == expected).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_java_files_with_diagnostics_are_refreshed_on_service_ready_and_project_update() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"]["commands"].as_array_mut().unwrap().push(json!("java.project.refreshDiagnostics"));
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    let (_, open) = h.open("Open.java", "class Open {}");
    let closed = h.root.join("Closed.java");
    std::fs::write(&closed, "class Closed {}").unwrap();

    // Wait for the server to initialize, before ServiceReady.
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let state = h.launcher.state("jdtls");
    let diag = json!({
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 5}},
        "severity": 1,
        "message": "stale error before import"
    });
    state
        .peer()
        .notify("textDocument/publishDiagnostics", json!({ "uri": uri_of(&closed), "diagnostics": [diag] }))
        .unwrap();
    eventually(|| diagnostics_for(&h, &closed) == 1).await;

    let refreshed_uris = || {
        state
            .requested("workspace/executeCommand")
            .iter()
            .filter(|p| p["command"] == "java.project.refreshDiagnostics")
            .map(|p| {
                assert_eq!(p["arguments"][1], "thisFile");
                p["arguments"][0].clone()
            })
            .collect::<Vec<_>>()
    };

    state.peer().notify("language/status", json!({ "type": "ServiceReady", "message": "ServiceReady" })).unwrap();
    eventually(|| refreshed_uris().contains(&json!(uri_of(&closed)))).await;

    // A ProjectStatus update also refreshes closed files that still hold diagnostics.
    state.peer().notify("language/status", json!({ "type": "ProjectStatus", "message": "OK" })).unwrap();
    eventually(|| {
        let uris = refreshed_uris();
        uris.iter().filter(|u| **u == json!(uri_of(&closed))).count() >= 2 && uris.contains(&json!(uri_of(&open)))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_update_refreshes_java_libraries_tokens_and_inheritance() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let _ = h.open("A.java", "class A { private String name; }");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let state = h.launcher.state("jdtls");
    let refreshes = || {
        h.events
            .lock()
            .iter()
            .filter_map(|e| match e {
                IdeEvent::LspRefresh { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    state
        .peer()
        .notify("language/status", json!({ "type": "Message", "message": "Updating project configurations..." }))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(refreshes().is_empty());

    // A later import may add tokens and implementation targets to open editors.
    state.peer().notify("language/status", json!({ "type": "ProjectStatus", "message": "OK" })).unwrap();
    eventually(|| {
        refreshes() == [LspRefreshKind::JavaClasspath, LspRefreshKind::SemanticTokens, LspRefreshKind::Inheritance]
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_update_attaches_maven_generated_sources_before_rechecking() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"]["commands"].as_array_mut().unwrap().push(json!("openidea.java.generatedSources"));
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    let (_, _) = h.open("App.java", "package com.example;\nclass App {}");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let write = |rel: &str, text: &str| {
        let path = h.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("pom.xml", "<project><artifactId>app</artifactId></project>");
    write(
        "target/generated-sources/protobuf/java/com/example/hello/Hello.java",
        "package com.example.hello;\npublic class Hello {}",
    );
    write(
        "target/generated-sources/protobuf/grpc-java/com/example/hello/HelloGrpc.java",
        "package com.example.hello;\npublic class HelloGrpc {}",
    );
    write(
        "target/generated-sources/annotations/com/example/hello/HelloMapperImpl.java",
        "package com.example.hello;\nclass HelloMapperImpl {}",
    );
    let state = h.launcher.state("jdtls");
    state.peer().notify("language/status", json!({ "type": "ProjectStatus", "message": "OK" })).unwrap();
    eventually(|| {
        let requests = state.requested("workspace/executeCommand");
        let generated = requests.iter().position(|p| p["command"] == "openidea.java.generatedSources");
        let refresh = requests.iter().position(|p| p["command"] == "java.project.refreshDiagnostics");
        matches!((generated, refresh), (Some(generated), Some(refresh)) if generated < refresh)
    })
    .await;
    let requests = state.requested("workspace/executeCommand");
    let generated = requests.iter().find(|p| p["command"] == "openidea.java.generatedSources").unwrap();
    let paths: Vec<_> = generated["arguments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| (PathBuf::from(arg["path"].as_str().unwrap()), arg["test"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        paths,
        vec![
            (h.root.join("target/generated-sources/protobuf/grpc-java"), false),
            (h.root.join("target/generated-sources/protobuf/java"), false),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn library_classes_in_jars_open_as_their_source_or_decompiled() {
    use std::io::Write;
    let jar = |path: &Path, entries: &[(&str, &str)]| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, text) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    };
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path().join("org/springframework/boot/spring-boot/3.5.16");
    let source = "package org.springframework.boot\n\ninline fun <reified T : Any> runApplication(vararg args: String) =\n    SpringApplication.run(T::class.java, *args)\n";
    jar(
        &dir.join("spring-boot-3.5.16.jar"),
        &[("org/springframework/boot/SpringApplicationExtensionsKt.class", "\u{0}")],
    );
    jar(
        &dir.join("spring-boot-3.5.16-sources.jar"),
        &[("org/springframework/boot/SpringApplicationExtensions.kt", source)],
    );
    let other = repo.path().join("acme/lib/1.0/lib-1.0.jar");
    jar(&other, &[("acme/Thing.class", "\u{0}")]);
    let jar_uri = |jar: &Path, entry: &str| format!("jar://{}!/{entry}", uri_of(jar).trim_start_matches("file://"));
    let r = |l: u32, c0: u32, c1: u32| json!({"start":{"line":l,"character":c0},"end":{"line":l,"character":c1}});

    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({ "commands": ["decompile"] });
    let h = harness_for("kotlin", "kt", &[("kotlin-lsp", caps)], &[]);
    let (doc, _) = h.open("Main.kt", "fun main(args: Array<String>) {\n    runApplication<App>(*args)\n}\n");
    h.wait_status("kotlin-lsp", ServerStatus::Ready).await;
    let s = h.launcher.state("kotlin-lsp");

    // A class with a cached sources jar: navigation lands on the declaration in its source.
    let class =
        jar_uri(&dir.join("spring-boot-3.5.16.jar"), "org/springframework/boot/SpringApplicationExtensionsKt.class");
    s.respond("textDocument/definition", json!({ "uri": class, "range": r(7, 43, 57) }));
    let defs = h.mgr.goto(doc, Pos::new(1, 8), GotoKind::Definition).await.unwrap();
    let sources =
        jar_uri(&dir.join("spring-boot-3.5.16-sources.jar"), "org/springframework/boot/SpringApplicationExtensions.kt");
    assert_eq!(
        defs,
        vec![ide_core::Location { path: sources.clone().into(), range: rng(2, 29, 2, 43), uri: Some(sources.clone()) }]
    );
    let vd = h.mgr.virtual_document(&sources).await.unwrap();
    assert_eq!((vd.text.as_str(), vd.title.as_str(), vd.decompiled), (source, "SpringApplicationExtensions.kt", false));
    assert_eq!(vd.language_id.as_str(), "kotlin");
    // The class URI itself (from usages, say) shows the same source.
    assert_eq!(h.mgr.virtual_document(&class).await.unwrap().text, source);
    assert!(s.requested("workspace/executeCommand").is_empty(), "no server round trip for cached sources");

    // No sources jar: the server's `decompile` command.
    let thing = jar_uri(&other, "acme/Thing.class");
    s.respond("textDocument/definition", json!({ "uri": thing, "range": r(0, 6, 11) }));
    let defs = h.mgr.goto(doc, Pos::new(1, 8), GotoKind::Definition).await.unwrap();
    assert_eq!(defs[0].uri.as_deref(), Some(thing.as_str()), "kept as the server returned it");
    s.respond("workspace/executeCommand", json!({ "code": "package acme\n\nclass Thing", "language": "kotlin" }));
    let vd = h.mgr.virtual_document(&thing).await.unwrap();
    assert_eq!(vd.text, "package acme\n\nclass Thing");
    let asked = s.requested("workspace/executeCommand");
    assert_eq!(asked[0], json!({ "command": "decompile", "arguments": [thing] }));
}

#[tokio::test(flavor = "multi_thread")]
async fn library_classes_without_sources_open_decompiled_by_a_running_jdtls() {
    use std::io::Write;
    let repo = tempfile::tempdir().unwrap();
    let jar = ide_core::canonicalize(repo.path()).unwrap().join("acme/lib/1.0/lib-1.0.jar");
    std::fs::create_dir_all(jar.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
    zip.start_file("acme/Thing.class", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"\0").unwrap();
    zip.finish().unwrap();
    let class = format!("jar://{}!/acme/Thing.class", uri_of(&jar).trim_start_matches("file://"));
    // jdtls writes the portable path (forward slashes on Windows too), each `/` escaped.
    let escaped = jar.to_string_lossy().replace('\\', "/").replace('/', "%5C/");
    let jdt = format!("jdt://contents/lib-1.0.jar/acme/Thing.class?=app/{escaped}%3Cacme%28Thing.class");
    let decompiled =
        "package acme;\n\npublic class Thing {\n   public void run() {\n      System.out.println();\n   }\n}\n";

    let mut kotlin = incremental_caps();
    kotlin["executeCommandProvider"] = json!({ "commands": ["decompile"] });
    let mut java = incremental_caps();
    java["workspaceSymbolProvider"] = json!(true);
    let h =
        harness_languages(&[("kotlin", "kt", &[("kotlin-lsp", kotlin)]), ("java", "java", &[("jdtls", java)])], |_| {});
    let (doc, _) = h.open("Main.kt", "val thing = Thing()\n");
    h.wait_status("kotlin-lsp", ServerStatus::Ready).await;
    let k = h.launcher.state("kotlin-lsp");
    k.respond(
        "textDocument/definition",
        json!({ "uri": class, "range": {"start":{"line":0,"character":6},"end":{"line":0,"character":11}} }),
    );
    let r = json!({"start":{"line":2,"character":13},"end":{"line":2,"character":18}});

    // jdtls not running: the Kotlin server's own target and decompiler.
    let defs = h.mgr.goto(doc, Pos::new(0, 14), GotoKind::Definition).await.unwrap();
    assert_eq!(defs[0].uri.as_deref(), Some(class.as_str()));

    let path = h.root.join("Sample.java");
    std::fs::write(&path, "class Sample {}").unwrap();
    h.mgr.did_open(DocId::next(), &path, &LanguageId::new("java"), 1, "class Sample {}");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let j = h.launcher.state("jdtls");
    j.respond(
        "workspace/symbol",
        json!([{ "name": "Thing", "kind": 5, "containerName": "acme", "location": { "uri": jdt, "range": r } }]),
    );
    j.respond("java/classFileContents", json!(decompiled));

    let defs = h.mgr.goto(doc, Pos::new(0, 14), GotoKind::Definition).await.unwrap();
    assert_eq!(
        defs,
        vec![ide_core::Location { path: jdt.clone().into(), range: rng(2, 13, 2, 18), uri: Some(jdt.clone()) }]
    );
    assert_eq!(j.requested("workspace/symbol")[0]["query"], "acme.Thing");
    let vd = h.mgr.virtual_document(&jdt).await.unwrap();
    assert_eq!(vd.text, decompiled);
    assert!(k.requested("workspace/executeCommand").is_empty(), "the Kotlin stub is not asked for");
}

#[tokio::test(flavor = "multi_thread")]
async fn fallback_servers_only_run_when_the_preferred_one_is_missing() {
    // Preferred installed: the alternative is never started.
    let h = harness_with_fallbacks(&[("main", incremental_caps()), ("alt", incremental_caps())], &["alt"]);
    let (doc, _) = h.open("a.mk", "x");
    h.wait_status("main", ServerStatus::Ready).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.statuses("alt").is_empty());
    assert!(h.mgr.hover(doc, Pos::new(0, 0), Default::default()).await.is_ok());

    // Preferred missing: open documents move to the alternative.
    let h = harness_with_fallbacks(&[("ghost", json!({})), ("alt", incremental_caps())], &["alt"]);
    h.launcher.state("ghost").missing.store(true, Ordering::SeqCst);
    let (doc, path) = h.open("a.mk", "x");
    h.wait_status("ghost", ServerStatus::Missing).await;
    h.wait_status("alt", ServerStatus::Ready).await;
    let uri = uri_of(&path);
    eventually(|| h.launcher.state("alt").docs.lock().contains_key(&uri)).await;
    let (_, other) = h.open("b.mk", "y");
    let other = uri_of(&other);
    eventually(|| h.launcher.state("alt").docs.lock().contains_key(&other)).await;
    assert!(h.mgr.hover(doc, Pos::new(0, 0), Default::default()).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn fallback_servers_take_over_from_a_preferred_one_that_cannot_be_launched() {
    let h = harness_with_fallbacks(&[("main", incremental_caps()), ("alt", incremental_caps())], &["alt"]);
    h.mgr.set_config_hook(Box::new(|cfg, _| {
        if cfg.name == "main" {
            cfg.launch_error = Some("needs JDK 21".into());
        }
    }));
    let (doc, path) = h.open("a.mk", "x");
    h.wait_status("main", ServerStatus::Misconfigured).await;
    h.wait_status("alt", ServerStatus::Ready).await;
    let uri = uri_of(&path);
    eventually(|| h.launcher.state("alt").docs.lock().contains_key(&uri)).await;
    assert!(h.mgr.hover(doc, Pos::new(0, 0), Default::default()).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_requiring_a_root_marker_serves_only_files_below_one() {
    // `framework` next to `main` (one instance for the whole project), like the
    // Angular server next to vtsls.
    let servers = [("main", incremental_caps()), ("framework", incremental_caps())];
    let h = harness_configured("mock", "mk", &servers, |cfg| match cfg.name.as_str() {
        "framework" => cfg.require_root_marker = true,
        _ => cfg.root_markers.clear(),
    });
    for dir in ["plain", "app"] {
        std::fs::create_dir_all(h.root.join(dir)).unwrap();
    }
    std::fs::write(h.root.join("app/mock.toml"), "").unwrap();
    let (_, plain) = h.open("plain/a.mk", "x");
    h.wait_status("main", ServerStatus::Ready).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.statuses("framework").is_empty());

    let (_, app) = h.open("app/b.mk", "y");
    h.wait_status("framework", ServerStatus::Ready).await;
    let framework = h.launcher.state("framework");
    eventually(|| framework.docs.lock().contains_key(&uri_of(&app))).await;
    assert!(!framework.docs.lock().contains_key(&uri_of(&plain)));
    eventually(|| h.launcher.state("main").docs.lock().len() == 2).await;

    // It stands in for no other server: with `ghost` missing, its fallback serves too.
    let servers = [("ghost", json!({})), ("framework", incremental_caps()), ("alt", incremental_caps())];
    let h = harness_configured("mock", "mk", &servers, |cfg| match cfg.name.as_str() {
        "framework" => cfg.require_root_marker = true,
        "alt" => cfg.fallback = true,
        _ => {}
    });
    h.launcher.state("ghost").missing.store(true, Ordering::SeqCst);
    std::fs::write(h.root.join("mock.toml"), "").unwrap();
    h.open("a.mk", "x");
    h.wait_status("framework", ServerStatus::Ready).await;
    h.wait_status("alt", ServerStatus::Ready).await;
}

/// #4061: an Angular template opened under another spelling of the project's
/// (canonical) path, other letter case on macOS or a symlinked folder, still
/// gets the Angular server, which answers hover and Go to Declaration there.
#[tokio::test(flavor = "multi_thread")]
async fn a_framework_server_serves_files_spelt_differently_from_the_project() {
    let h = harness_configured("mock", "html", &[("framework", incremental_caps())], |cfg| {
        cfg.root_markers = vec!["angular.json".into()];
        cfg.require_root_marker = true;
    });
    std::fs::write(h.root.join("angular.json"), "{}").unwrap();
    let app = h.root.join("apps/myapp/src/app");
    std::fs::create_dir_all(&app).unwrap();
    let (template, component) = (app.join("example.component.html"), app.join("example.component.ts"));
    std::fs::write(&template, "<button (click)=\"onConfirm()\">Confirm</button>\n").unwrap();
    std::fs::write(&component, "export class ExampleComponent {\n  onConfirm() {}\n}\n").unwrap();
    let framework = h.launcher.state("framework");
    framework.respond("textDocument/hover", json!({ "contents": "(method) ExampleComponent.onConfirm(): void" }));
    let target = Range::new(Pos::new(1, 2), Pos::new(1, 11));
    let range = json!({ "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 11 } });
    framework.respond("textDocument/definition", json!([{ "uri": uri_of(&component), "range": range }]));

    #[cfg(unix)]
    let links = tempfile::tempdir().unwrap();
    let mut spellings = Vec::new();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&h.root, links.path().join("linked")).unwrap();
        spellings.push(links.path().join("linked").join(template.strip_prefix(&h.root).unwrap()));
    }
    // Only on a case-insensitive disk (macOS, Windows).
    let upper = PathBuf::from(template.to_string_lossy().to_uppercase());
    if upper.exists() {
        spellings.push(upper);
    }
    for path in spellings {
        let doc = DocId::next();
        h.mgr.did_open(doc, &path, &h.lang, 1, "<button (click)=\"onConfirm()\">Confirm</button>\n");
        eventually(|| framework.docs.lock().contains_key(&uri_of(&path))).await;
        let hover = h.mgr.hover(doc, Pos::new(0, 20), Default::default()).await.unwrap();
        assert!(hover.is_some_and(|h| h.contents.value.contains("onConfirm")), "{}", path.display());
        let defs = h.mgr.goto(doc, Pos::new(0, 20), GotoKind::Definition).await.unwrap();
        assert_eq!((&*defs[0].path, defs[0].range), (component.as_path(), target), "{}", path.display());
    }
    assert_eq!(h.statuses("framework").iter().filter(|s| **s == ServerStatus::Starting).count(), 1);
}

/// A server that `replaces` another (a PHP server with its own Laravel support and
/// `laravel-lsp`) keeps it away while it serves, and only then.
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_server_stays_away_while_its_replacement_serves() {
    let servers = [("main", incremental_caps()), ("alt", incremental_caps()), ("framework", incremental_caps())];
    let configure = |cfg: &mut LanguageServerConfig| match cfg.name.as_str() {
        "alt" => {
            cfg.fallback = true;
            cfg.replaces = vec!["framework".into()];
        }
        "framework" => cfg.require_root_marker = true,
        _ => {}
    };
    let h = harness_configured("mock", "mk", &servers, configure);
    let disabled: Arc<Mutex<Vec<String>>> = Default::default();
    {
        let disabled = disabled.clone();
        h.mgr.set_servers_hook(Box::new(move |_, defined| {
            defined.iter().filter(|c| !disabled.lock().contains(&c.name)).cloned().collect()
        }));
    }
    std::fs::write(h.root.join("mock.toml"), "").unwrap();
    let (_, path) = h.open("a.mk", "x");
    let uri = uri_of(&path);

    // The preferred server serves: the framework's server joins it, the alternative stays away.
    h.wait_status("main", ServerStatus::Ready).await;
    h.wait_status("framework", ServerStatus::Ready).await;
    eventually(|| h.launcher.state("framework").docs.lock().contains_key(&uri)).await;
    assert!(h.statuses("alt").is_empty());

    // The alternative takes over: the server it replaces closes the document and stops.
    disabled.lock().push("main".into());
    h.mgr.reconfigure().await;
    h.wait_status("alt", ServerStatus::Ready).await;
    eventually(|| h.launcher.state("alt").docs.lock().contains_key(&uri)).await;
    assert!(!h.launcher.state("framework").notified("textDocument/didClose").is_empty());
    assert_eq!(h.statuses("framework").last(), Some(&ServerStatus::Stopped));
    assert_eq!(h.mgr.servers().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["alt"]);

    // The preferred server again: the framework's server comes back with it.
    disabled.lock().clear();
    h.mgr.reconfigure().await;
    h.wait_status("main", ServerStatus::Ready).await;
    eventually(|| h.statuses("framework").last() == Some(&ServerStatus::Ready)).await;
    assert_eq!(h.statuses("alt").last(), Some(&ServerStatus::Stopped));

    // A preferred server that is not installed: the alternative replaces the framework's
    // server although that one attached first.
    let servers = [("ghost", json!({})), ("alt", incremental_caps()), ("framework", incremental_caps())];
    let h = harness_configured("mock", "mk", &servers, configure);
    h.launcher.state("ghost").missing.store(true, Ordering::SeqCst);
    std::fs::write(h.root.join("mock.toml"), "").unwrap();
    let (_, path) = h.open("a.mk", "x");
    let uri = uri_of(&path);
    h.wait_status("ghost", ServerStatus::Missing).await;
    h.wait_status("alt", ServerStatus::Ready).await;
    eventually(|| h.launcher.state("alt").docs.lock().contains_key(&uri)).await;
    eventually(|| !h.mgr.servers().iter().any(|s| s.name == "framework")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fallback_leaves_when_the_preferred_server_is_enabled_again() {
    let h = harness_with_fallbacks(&[("main", incremental_caps()), ("alt", incremental_caps())], &["alt"]);
    let disabled: Arc<Mutex<Vec<String>>> = Default::default();
    {
        let disabled = disabled.clone();
        h.mgr.set_servers_hook(Box::new(move |_, defined| {
            defined.iter().filter(|c| !disabled.lock().contains(&c.name)).cloned().collect()
        }));
    }
    let (doc, path) = h.open("a.mk", "x");
    let uri = uri_of(&path);
    h.wait_status("main", ServerStatus::Ready).await;
    assert!(h.statuses("alt").is_empty());

    // Preferred disabled: the fallback takes over the open document.
    disabled.lock().push("main".into());
    h.mgr.reconfigure().await;
    h.wait_status("alt", ServerStatus::Ready).await;
    eventually(|| h.launcher.state("alt").docs.lock().contains_key(&uri)).await;
    assert_eq!(h.mgr.servers().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["alt"]);
    assert!(h.removed("main"));

    // Enabled again: the fallback closes the document and stops.
    disabled.lock().clear();
    h.mgr.reconfigure().await;
    h.wait_status("main", ServerStatus::Ready).await;
    eventually(|| h.launcher.state("main").docs.lock().contains_key(&uri)).await;
    assert!(!h.launcher.state("alt").notified("textDocument/didClose").is_empty());
    assert_eq!(h.statuses("alt").last(), Some(&ServerStatus::Stopped));
    assert!(h.removed("alt"));
    assert_eq!(h.mgr.servers().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["main"]);
    assert!(h.mgr.hover(doc, Pos::new(0, 0), Default::default()).await.is_ok());
    assert_eq!(h.launcher.state("alt").requested("textDocument/hover").len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_diagnostics_retries_when_the_server_withdraws_a_pull() {
    for code in [-32801, -32802] {
        let mut caps = incremental_caps();
        caps["diagnosticProvider"] = json!({ "interFileDependencies": false, "workspaceDiagnostics": false });
        let h = harness(&[("mock", caps)]);
        let s = h.launcher.state("mock");
        *s.responder.lock() = Some(pull_responder());
        s.errors.lock().insert("textDocument/diagnostic".into(), (code, "retry".into()));
        let path = h.root.join("a.mk");
        std::fs::write(&path, "clean disk\n").unwrap();
        let (mgr, request_path, language) = (h.mgr.clone(), path.clone(), h.lang.clone());
        let request = tokio::spawn(async move {
            mgr.snapshot_diagnostics(&request_path, &language, "bad\n", &CancellationToken::new()).await
        });

        // The first request was withdrawn, and the retry is now in flight. Stop withdrawing.
        eventually(|| s.requested("textDocument/diagnostic").len() >= 2).await;
        s.errors.lock().clear();
        let items = request.await.unwrap().unwrap();
        assert_eq!(items.iter().map(|d| d.message.as_str()).collect::<Vec<_>>(), ["bad"]);
        assert_eq!(items[0].range, rng(0, 0, 0, 3));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "clean disk\n");
        let requests = uris(&s.requested("textDocument/diagnostic"));
        let shadow = &requests[0];
        assert_ne!(shadow, &uri_of(&path));
        assert!(requests.iter().all(|uri| uri == shadow));
        assert_eq!(uris(&s.notified("textDocument/didOpen")), vec![shadow.clone()]);
        eventually(|| uris(&s.notified("textDocument/didClose")) == vec![shadow.clone()]).await;
        assert_eq!(shown(&h, &path, "mock"), None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_withdrawn_snapshot_diagnostics_pull_stops_retries() {
    let mut caps = incremental_caps();
    caps["diagnosticProvider"] = json!({ "interFileDependencies": false, "workspaceDiagnostics": false });
    let h = harness(&[("mock", caps)]);
    let s = h.launcher.state("mock");
    s.errors.lock().insert("textDocument/diagnostic".into(), (-32801, "content modified".into()));
    let path = h.root.join("a.mk");
    std::fs::write(&path, "clean disk\n").unwrap();
    let token = CancellationToken::new();
    let (mgr, language, cancel) = (h.mgr.clone(), h.lang.clone(), token.clone());
    let request = tokio::spawn(async move { mgr.snapshot_diagnostics(&path, &language, "bad\n", &cancel).await });
    eventually(|| s.requested("textDocument/diagnostic").len() >= 2).await;
    token.cancel();
    assert_eq!(request.await.unwrap().unwrap_err().kind, ide_core::error::ErrorKind::Cancelled);
    let count = s.requested("textDocument/diagnostic").len();
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(s.requested("textDocument/diagnostic").len(), count);
    let opens = uris(&s.notified("textDocument/didOpen"));
    assert_eq!(opens.len(), 1);
    eventually(|| uris(&s.notified("textDocument/didClose")) == opens).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_diagnostics_retries_are_bounded_when_the_server_stays_busy() {
    let mut caps = incremental_caps();
    caps["diagnosticProvider"] = json!({ "interFileDependencies": false, "workspaceDiagnostics": false });
    let h = harness(&[("mock", caps)]);
    let s = h.launcher.state("mock");
    s.errors.lock().insert("textDocument/diagnostic".into(), (-32802, "indexing".into()));
    let path = h.root.join("a.mk");
    std::fs::write(&path, "clean disk\n").unwrap();
    let token = CancellationToken::new();
    let result =
        tokio::time::timeout(Duration::from_secs(5), h.mgr.snapshot_diagnostics(&path, &h.lang, "bad\n", &token))
            .await
            .expect("a withdrawn diagnostic pull must not retry indefinitely");
    assert!(result.is_err(), "a withdrawn response is not a clean report");
    assert!(s.requested("textDocument/diagnostic").len() >= 2);
    let opens = uris(&s.notified("textDocument/didOpen"));
    assert_eq!(opens.len(), 1);
    eventually(|| uris(&s.notified("textDocument/didClose")) == opens).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_diagnostics_collect_pull_and_push_without_publishing_problems() {
    let mut pull_caps = incremental_caps();
    pull_caps["diagnosticProvider"] = json!({ "interFileDependencies": false, "workspaceDiagnostics": false });
    let mut push_caps = incremental_caps();
    push_caps["positionEncoding"] = json!("utf-8");
    let h = harness(&[("mock", pull_caps), ("push", push_caps)]);
    let pull = h.launcher.state("mock");
    *pull.responder.lock() = Some(pull_responder());
    let (_, path) = h.open("a.mk", "clean editor\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    h.wait_status("push", ServerStatus::Ready).await;
    let push = h.launcher.state("push");
    let live = uri_of(&path);
    let shadow = || {
        push.notified("textDocument/didOpen")
            .into_iter()
            .find(|n| n["textDocument"]["text"] == "🙂bad\n")
            .and_then(|n| n["textDocument"]["uri"].as_str().map(str::to_owned))
    };
    let send = async {
        eventually(|| shadow().is_some()).await;
        let uri = shadow().unwrap();
        for (version, message) in [(1, "wrong version"), (0, "snapshot only")] {
            push.peer()
                .notify(
                    "textDocument/publishDiagnostics",
                    json!({
                        "uri": uri, "version": version, "diagnostics": [{
                            "range": {"start": {"line":0,"character":4}, "end": {"line":0,"character":7}},
                            "severity": 2, "message": message
                        }]
                    }),
                )
                .unwrap();
        }
        uri
    };
    let language = LanguageId("mock".into());
    let cancel = Default::default();
    let (result, shadow) = tokio::join!(h.mgr.snapshot_diagnostics(&path, &language, "🙂bad\n", &cancel), send);
    assert_ne!(shadow, live);
    let mut items = result.unwrap();
    items.sort_by(|a, b| a.message.cmp(&b.message));
    assert_eq!(items.iter().map(|d| d.message.as_str()).collect::<Vec<_>>(), ["bad", "snapshot only"]);
    assert_eq!(items[1].range, rng(0, 2, 0, 5));
    eventually(|| uris(&push.notified("textDocument/didClose")) == vec![shadow.clone()]).await;
    assert!(uris(&push.notified("textDocument/didChange")).is_empty());
    assert!(push.docs.lock().contains_key(&live));
    assert!(!h.events.lock().iter().any(|event| matches!(
        event,
        IdeEvent::Diagnostics { items, .. } if !items.is_empty()
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn utf8_server_positions_are_converted() {
    let h = harness(&[(
        "u8",
        json!({ "positionEncoding": "utf-8", "textDocumentSync": 2, "hoverProvider": true, "definitionProvider": true }),
    )]);
    let (doc, path) = h.open("a.mk", "é😀x = é😀x\n");
    h.wait_status("u8", ServerStatus::Ready).await;
    let s = h.launcher.state("u8");
    let uri = uri_of(&path);
    s.respond(
        "textDocument/definition",
        json!([{ "uri": uri, "range": {"start":{"line":0,"character":0},"end":{"line":0,"character":7}} }]),
    );
    // UTF-16 col 3 ("x" after "é😀") is byte 6.
    let defs = h.mgr.goto(doc, Pos::new(0, 3), GotoKind::Definition).await.unwrap();
    assert_eq!(s.requested("textDocument/definition")[0]["position"], json!({ "line": 0, "character": 6 }));
    assert_eq!(defs[0].range, rng(0, 0, 0, 4));
    // didChange ranges are converted too.
    h.mgr.did_change(doc, 2, &[change(rng(0, 4, 0, 4), "y")], &|| unreachable!());
    eventually(|| !s.notified("textDocument/didChange").is_empty()).await;
    assert_eq!(s.notified("textDocument/didChange")[0]["contentChanges"][0]["range"]["start"]["character"], 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_is_propagated() {
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, _) = h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let token = ide_core::CancellationToken::new();
    token.cancel();
    let err = h.mgr.hover(doc, Pos::new(0, 0), token).await.unwrap_err();
    assert_eq!(err.kind, ide_core::error::ErrorKind::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_server_starts_again_when_a_file_it_serves_opens() {
    let h = harness(&[("mock", incremental_caps())]);
    let (_, a) = h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    let id = h.mgr.servers()[0].id;
    tokio::time::timeout(Duration::from_secs(5), h.mgr.stop(id)).await.unwrap().unwrap();
    assert_eq!(s.requested("shutdown").len(), 1);
    assert_eq!(s.notified("exit").len(), 1);
    assert_eq!(h.statuses("mock").last(), Some(&ServerStatus::Stopped));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 1, "stays down until needed");

    let (_, b) = h.open("b.mk", "y");
    h.wait_status("mock", ServerStatus::Ready).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 2);
    let opened: Vec<Value> =
        s.notified("textDocument/didOpen").iter().map(|p| p["textDocument"]["uri"].clone()).collect();
    assert!(opened.contains(&json!(uri_of(&a))) && opened.contains(&json!(uri_of(&b))), "{opened:?}");
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_stops_a_while_after_its_last_file_closes() {
    let h = harness(&[("mock", incremental_caps())]);
    h.mgr.set_idle_stop(Duration::from_millis(300));
    let (a, _) = h.open("a.mk", "x");
    let (b, _) = h.open("b.mk", "y");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");

    // One file is still open.
    h.mgr.did_close(a);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(s.requested("shutdown").is_empty());

    // Opened again in time: the server stays.
    h.mgr.did_close(b);
    let (c, _) = h.open("c.mk", "z");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(s.requested("shutdown").is_empty());

    h.mgr.did_close(c);
    eventually(|| h.mgr.servers().is_empty()).await;
    assert_eq!(s.requested("shutdown").len(), 1);

    h.open("d.mk", "w");
    eventually(|| s.launches.load(Ordering::SeqCst) == 2).await;
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_all_stops_gracefully() {
    let h = harness(&[("mock", incremental_caps())]);
    h.open("a.mk", "x");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    tokio::time::timeout(Duration::from_secs(5), h.mgr.shutdown_all()).await.unwrap();
    assert_eq!(s.requested("shutdown").len(), 1);
    assert_eq!(s.notified("exit").len(), 1);
    assert_eq!(h.statuses("mock").last(), Some(&ServerStatus::Stopped));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 1, "no restart after shutdown");
    // Opening more documents after shutdown does not start servers.
    h.open("b.mk", "y");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.launches.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn noop_handler_is_usable_for_raw_peers() {
    // Sanity check that the public jsonrpc API composes with the launcher seam.
    let (a, b) = tokio::io::duplex(1024);
    let (ar, aw) = tokio::io::split(a);
    let (br, bw) = tokio::io::split(b);
    let _server = Peer::connect(br, bw, Arc::new(MockHandler(Arc::default(), std::sync::Weak::new(), 0)));
    let client = Peer::connect(ar, aw, Arc::new(NoopHandler));
    let v: Value = client.request("shutdown", (), None).await.unwrap();
    assert_eq!(v, Value::Null);
}

// ------------------------------------------------------------------ virtual documents

#[tokio::test(flavor = "multi_thread")]
async fn csharp_metadata_failures_can_be_retried() {
    let h = harness_for("csharp", "cs", &[("csharp-ls", incremental_caps())], &[]);
    h.open("App.cs", "class App {}\n");
    h.wait_status("csharp-ls", ServerStatus::Ready).await;
    let s = h.launcher.state("csharp-ls");
    let uri = "csharp:/work/App.csproj/decompiled/System.String.cs";
    for response in [Value::Null, json!({"source":""})] {
        s.respond("csharp/metadata", response);
        let err = h.mgr.virtual_document(uri).await.unwrap_err();
        assert_eq!(err.kind, ide_core::error::ErrorKind::NotFound);
        assert!(err.message.contains("System.String.cs"));
    }
    s.errors.lock().insert("csharp/metadata".into(), (-32603, "decompilation failed".into()));
    assert!(h.mgr.virtual_document(uri).await.unwrap_err().message.contains("decompilation failed"));
    s.errors.lock().remove("csharp/metadata");
    s.respond("csharp/metadata", json!({"source":"public class String {}", "assemblyName":""}));
    let vd = h.mgr.virtual_document(uri).await.unwrap();
    assert!(vd.decompiled);
    assert!(vd.description.is_none());
    assert_eq!(s.requested("csharp/metadata").len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn jdt_class_file_contents() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let (doc, _) = h.open("App.java", "import org.example.Lib;\n");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let s = h.launcher.state("jdtls");
    let jdt = "jdt://contents/lib-1.0.jar/org.example/Lib.class?=demo/%5C/m2%5C/lib-1.0.jar%3Corg.example%28Lib.class";
    s.respond(
        "textDocument/definition",
        json!([{ "uri": jdt, "range": { "start": { "line": 3, "character": 13 }, "end": { "line": 3, "character": 16 } } }]),
    );
    let defs = h.mgr.goto(doc, Pos::new(0, 20), GotoKind::Definition).await.unwrap();
    assert_eq!(defs[0].uri.as_deref(), Some(jdt));

    s.respond(
        "java/classFileContents",
        json!("// Source code is unavailable, and was generated by the Fernflower decompiler.\npackage org.example;\n\npublic class Lib {}\n"),
    );
    let vd = h.mgr.virtual_document(jdt).await.unwrap();
    assert_eq!(s.requested("java/classFileContents")[0], json!({ "uri": jdt }));
    assert!(vd.decompiled);
    assert_eq!(vd.title, "Lib.class");
    assert_eq!(vd.language_id.as_str(), "java");
    assert_eq!(vd.description.as_deref(), Some("/m2/lib-1.0.jar"));
    let source_uri = jdt.replace("Lib.class", "WithSources.class");
    s.respond(
        "java/classFileContents",
        json!("/* Copyright library author */\npackage org.example;\npublic class WithSources {}"),
    );
    let source = h.mgr.virtual_document(&source_uri).await.unwrap();
    assert!(!source.decompiled);
    assert_eq!(source.title, "WithSources.java");
}

#[tokio::test(flavor = "multi_thread")]
async fn css_configuration_returns_default_objects() {
    for language in ["css"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let registry = Arc::new(LanguageRegistry::load(None).unwrap());
        let launcher = Arc::new(MockLauncher::default());
        let state = launcher.state("vscode-css-language-server");
        *state.caps.lock() = incremental_caps();
        let mgr = LspManager::with_launcher(root.clone(), registry, Arc::new(|_| {}), launcher);
        let path = root.join(format!("a.{language}"));
        let text = ".qa { colr: red; }";
        std::fs::write(&path, text).unwrap();
        mgr.did_open(DocId::next(), &path, &LanguageId::new(language), 1, text);
        eventually(|| !state.notified("textDocument/didOpen").is_empty()).await;
        let reply: Value = state
            .peer()
            .request(
                "workspace/configuration",
                json!({ "items": [
            { "section": "css", "scopeUri": uri_of(&path) },
            { "section": "scss", "scopeUri": uri_of(&path) },
            { "section": "less", "scopeUri": uri_of(&path) },
            { "section": "unknown" }
        ] }),
                None,
            )
            .await
            .unwrap();
        assert_eq!(reply, json!([{}, {}, {}, null]), "{language}");
        assert_eq!(state.requested("initialize")[0]["initializationOptions"]["provideFormatter"], true);
    }
}

// ------------------------------------------------------------------ references beyond the analysis scope

fn uris(params: &[Value]) -> Vec<String> {
    params.iter().map(|p| p["textDocument"]["uri"].as_str().unwrap().to_owned()).collect()
}

fn diagnostics_for(h: &Harness, path: &Path) -> usize {
    h.events.lock().iter().filter(|e| matches!(e, IdeEvent::Diagnostics { path: p, .. } if p == path)).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_diagnostic_past_the_u32_range_is_kept() {
    let h = harness(&[("mock", incremental_caps())]);
    let (_, path) = h.open("a.mk", "x\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    let range = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": f64::MAX, "character": f64::MAX } });
    let diagnostic = json!({ "range": range, "message": "whole file" });
    s.peer()
        .notify("textDocument/publishDiagnostics", json!({ "uri": uri_of(&path), "diagnostics": [diagnostic] }))
        .unwrap();
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::Diagnostics { .. }))).await;
    let items = h
        .events
        .lock()
        .iter()
        .find_map(|e| match e {
            IdeEvent::Diagnostics { items, .. } => Some(items.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].range, rng(0, 0, u32::MAX, u32::MAX));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn apple_clangd_warns_for_tidy_config_once_across_languages_and_restarts() {
    for language in ["c", "cpp", "objective-c", "objective-cpp"] {
        let h = harness_for(language, "src", &[("clangd", incremental_caps())], &[]);
        *h.launcher.state("clangd").binary.lock() = Some(PathBuf::from("/usr/bin/clangd"));
        std::fs::write(h.root.join(".clang-tidy"), "Checks: '-*,modernize-use-nullptr'").unwrap();
        h.open("main.src", "int *p = 0;");
        eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::LanguageServerWarning { .. }))).await;
        let id = h.mgr.servers()[0].id;
        h.mgr.restart(id).await.unwrap();
        h.wait_status("clangd", ServerStatus::Ready).await;
        h.open("other.src", "int *p = 0;");
        h.mgr.shutdown_all().await;
        let events = h.events.lock();
        let warnings: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                IdeEvent::LanguageServerWarning { name, message, install_tool } => Some((name, message, install_tool)),
                _ => None,
            })
            .collect();
        assert_eq!(warnings.len(), 1, "{language}");
        assert_eq!(warnings[0].0, "clangd");
        assert!(warnings[0].1.contains(".clang-tidy"));
        assert_eq!(warnings[0].2, "clangd");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn clang_tidy_warning_requires_apple_binary_and_a_config() {
    for (binary, config) in [
        ("/usr/bin/clangd", false),
        ("/opt/homebrew/opt/llvm/bin/clangd", true),
        ("/Users/me/Library/Application Support/openidea/tools/clangd/bin/clangd", true),
    ] {
        let h = harness_for("cpp", "cpp", &[("clangd", incremental_caps())], &[]);
        *h.launcher.state("clangd").binary.lock() = Some(PathBuf::from(binary));
        if config {
            std::fs::write(h.root.join(".clang-tidy"), "Checks: '-*,modernize-use-nullptr'").unwrap();
        }
        h.open("main.cpp", "int *p = 0;");
        h.wait_status("clangd", ServerStatus::Ready).await;
        h.mgr.shutdown_all().await;
        assert!(!h.events.lock().iter().any(|e| matches!(e, IdeEvent::LanguageServerWarning { .. })), "{binary}");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn clang_tidy_config_for_a_later_opened_file_warns_on_a_running_server() {
    let h = harness_for("cpp", "cpp", &[("clangd", incremental_caps())], &[]);
    *h.launcher.state("clangd").binary.lock() = Some(PathBuf::from("/usr/bin/clangd"));
    h.open("main.cpp", "int *p = 0;");
    h.wait_status("clangd", ServerStatus::Ready).await;
    assert!(!h.events.lock().iter().any(|e| matches!(e, IdeEvent::LanguageServerWarning { .. })));
    std::fs::create_dir(h.root.join("nested")).unwrap();
    std::fs::write(h.root.join("nested/.clang-tidy"), "Checks: '-*,modernize-use-nullptr'").unwrap();
    h.open("nested/other.cpp", "int *p = 0;");
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::LanguageServerWarning { .. }))).await;
    assert_eq!(h.mgr.servers().len(), 1);
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_definition_uses_java_without_yaml_definition_capability() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    let s = h.launcher.state("jdtls");
    let target = uri_of(&h.root.join("Settings.java"));
    s.respond("workspace/executeCommand", json!({
        "locations": [{"uri": target, "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 11}}}],
        "keys": [{"name": "app.timeOut", "relaxed": true}], "roots": []
    }));
    let path = h.root.join("application.yml");
    let doc = DocId::next();
    h.mgr.did_open(doc, &path, &LanguageId::new("yaml"), 1, "app:\n  time-out: 5\n");
    let locations = h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition).await.unwrap();
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0].range.start, Pos::new(2, 4));
    assert_eq!(s.requested("workspace/executeCommand")[0]["arguments"][1], "app.time-out");
    assert!(s.requested("textDocument/definition").is_empty());
}

/// Where java-analyzer is turned off or not installed, the files are left to their own servers.
#[tokio::test(flavor = "multi_thread")]
async fn spring_configuration_navigation_skips_java_analyzer_when_it_is_not_the_java_server() {
    for missing in [false, true] {
        let h = harness_for(
            "java",
            "java",
            &[("java-analyzer", incremental_caps()), ("jdtls", incremental_caps())],
            &["jdtls"],
        );
        std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
        if missing {
            h.launcher.state("java-analyzer").missing.store(true, Ordering::SeqCst);
        } else {
            h.mgr.set_servers_hook(Box::new(|_, configs| {
                configs.iter().filter(|c| c.name != "java-analyzer").cloned().collect()
            }));
        }
        let path = h.root.join("application.yml");
        std::fs::write(&path, "app:\n  timeout: 5\n").unwrap();
        let doc = DocId::next();
        h.mgr.did_open(doc, &path, &LanguageId::new("yaml"), 1, "app:\n  timeout: 5\n");
        let found = h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition).await.unwrap_or_default();
        assert!(found.is_empty(), "missing={missing}");
        let s = h.launcher.state("java-analyzer");
        assert!(s.notified("textDocument/didOpen").is_empty() && s.requested("textDocument/definition").is_empty());
        if !missing {
            assert!(h.statuses("java-analyzer").is_empty());
        }
        h.mgr.shutdown_all().await;
    }
}

const SPRING_YAML: &str = "app:\n  timeout: 5\n";

fn app_props_field(h: &Harness) -> Value {
    json!([{"uri": uri_of(&h.root.join("AppProps.java")), "range": {
        "start": {"line": 6, "character": 16}, "end": {"line": 6, "character": 23}}}])
}

/// Opens `application.yml` as YAML once java-analyzer is ready.
async fn open_spring_yaml(h: &Harness) -> (DocId, PathBuf) {
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    h.open("AppProps.java", "class AppProps {}");
    h.wait_status("java-analyzer", ServerStatus::Ready).await;
    let yaml = h.root.join("application.yml");
    std::fs::write(&yaml, SPRING_YAML).unwrap();
    let doc = DocId::next();
    h.mgr.did_open(doc, &yaml, &LanguageId::new("yaml"), 1, SPRING_YAML);
    (doc, yaml)
}

fn notified_for(s: &MockState, path: &Path, method: &str) -> usize {
    s.notified(method).iter().filter(|v| v["textDocument"]["uri"] == uri_of(path)).count()
}

/// Navigation left out of java-analyzer's features is not asked of it.
#[tokio::test(flavor = "multi_thread")]
async fn spring_configuration_navigation_follows_java_analyzer_features() {
    let h = harness_configured("java", "java", &[("java-analyzer", incremental_caps())], |cfg| {
        cfg.features = vec!["diagnostics".into()];
    });
    let s = h.launcher.state("java-analyzer");
    s.respond("textDocument/definition", app_props_field(&h));
    let (doc, yaml) = open_spring_yaml(&h).await;
    assert!(h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition).await.unwrap_or_default().is_empty());
    assert_eq!(notified_for(&s, &yaml, "textDocument/didOpen"), 0);
    assert!(s.requested("textDocument/definition").is_empty());
    h.mgr.shutdown_all().await;
}

/// While a request holds the file on java-analyzer, another one would share text it may not
/// have: it leaves the file to its own servers. An answer the server withdraws is not a
/// cancelled navigation either.
#[tokio::test(flavor = "multi_thread")]
async fn spring_configuration_navigation_does_not_share_a_held_file() {
    let h = harness_for("java", "java", &[("java-analyzer", incremental_caps())], &[]);
    let s = h.launcher.state("java-analyzer");
    let gate = Arc::new(Gate::default());
    let (held, answer) = (gate.clone(), app_props_field(&h));
    *s.responder.lock() = Some(Arc::new(move |_, method, _| {
        (method == "textDocument/definition").then(|| {
            held.hold();
            answer.clone()
        })
    }));
    let (doc, yaml) = open_spring_yaml(&h).await;
    let first = h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition);
    let second = async {
        eventually(|| gate.entered()).await;
        let found = h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition).await.unwrap_or_default();
        gate.open();
        found
    };
    let (first, second) = tokio::join!(first, second);
    assert_eq!(first.unwrap().len(), 1);
    assert!(second.is_empty());
    assert_eq!(s.requested("textDocument/definition").len(), 1);
    assert_eq!(notified_for(&s, &yaml, "textDocument/didOpen"), 1);

    *s.responder.lock() = None;
    s.errors.lock().insert("textDocument/definition".into(), (-32801, "content modified".into()));
    // No YAML server here: the navigation goes on to report that, not a cancellation.
    let withdrawn = h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition).await;
    assert!(withdrawn.is_err_and(|e| e.kind == ide_core::error::ErrorKind::Unavailable));
    h.mgr.shutdown_all().await;
}

/// A java-analyzer that stops answering holds up the YAML server's answer only briefly.
#[tokio::test(flavor = "multi_thread")]
async fn spring_configuration_navigation_does_not_wait_long_for_a_stuck_java_analyzer() {
    let (ja, yaml_ls) = ([("java-analyzer", incremental_caps())], [("yaml-ls", incremental_caps())]);
    let h = harness_languages(&[("java", "java", &ja), ("yaml", "yml", &yaml_ls)], |_| {});
    let s = h.launcher.state("java-analyzer");
    let gate = Arc::new(Gate::default());
    let held = gate.clone();
    *s.responder.lock() = Some(Arc::new(move |_, method, _| {
        (method == "textDocument/definition").then(|| {
            held.hold();
            Value::Null
        })
    }));
    let key = json!({"uri": uri_of(&h.root.join("application.yml")), "range": {
        "start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 9}}});
    h.launcher.state("yaml-ls").respond("textDocument/definition", key);
    let (doc, _) = open_spring_yaml(&h).await;
    h.wait_status("yaml-ls", ServerStatus::Ready).await;
    let started = std::time::Instant::now();
    let found = h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition).await.unwrap();
    let waited = started.elapsed();
    gate.open();
    assert!(gate.entered());
    assert_eq!(found.len(), 1);
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    h.mgr.shutdown_all().await;
}

/// With java-analyzer configured for YAML too, the editor's document is not closed under it.
#[tokio::test(flavor = "multi_thread")]
async fn spring_configuration_navigation_keeps_a_document_open_on_java_analyzer() {
    let ja = [("java-analyzer", incremental_caps())];
    let h = harness_languages(&[("java", "java", &ja), ("yaml", "yml", &ja)], |_| {});
    let s = h.launcher.state("java-analyzer");
    s.respond("textDocument/definition", app_props_field(&h));
    let (doc, yaml) = open_spring_yaml(&h).await;
    eventually(|| notified_for(&s, &yaml, "textDocument/didOpen") == 1).await;
    assert_eq!(h.mgr.goto(doc, Pos::new(1, 4), GotoKind::Definition).await.unwrap().len(), 1);
    assert_eq!(notified_for(&s, &yaml, "textDocument/didOpen"), 1);
    assert_eq!(notified_for(&s, &yaml, "textDocument/didClose"), 0);
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_extension_failure_preserves_native_java_navigation() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    let s = h.launcher.state("jdtls");
    let (doc, path) = h.open("Settings.java", "@Value(\"${app.port}\") int port;");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    s.errors.lock().insert("workspace/executeCommand".into(), (-32603, "old server".into()));
    s.respond(
        "textDocument/definition",
        json!({"uri": uri_of(&path), "range": {
            "start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 6}
        }}),
    );
    let result = h.mgr.goto(doc, Pos::new(0, 12), GotoKind::Definition).await.unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(s.requested("workspace/executeCommand").len(), 1);
    assert_eq!(s.requested("textDocument/definition").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_placeholder_definition_lands_in_spring_xml_and_properties() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let s = h.launcher.state("jdtls");
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    let resources = h.root.join("src/main/resources");
    std::fs::create_dir_all(&resources).unwrap();
    std::fs::write(
        resources.join("context.xml"),
        r#"<beans><util:properties id="db"><prop key="db.user">sa</prop></util:properties></beans>"#,
    )
    .unwrap();
    std::fs::write(h.root.join("db.properties"), "db.user=root\n").unwrap();
    let config = h.root.join("application.yml");
    let doc = DocId::next();
    h.mgr.did_open(doc, &config, &LanguageId::new("yaml"), 1, "spring:\n  datasource:\n    username: ${db.user}\n");
    let locations = h.mgr.goto(doc, Pos::new(2, 16), GotoKind::Definition).await.unwrap();
    // The Java extension is not needed: the declarations come from the XML
    // wiring and the properties file, and the open YAML never matches itself.
    assert_eq!(locations.len(), 2, "{locations:?}");
    assert!(locations.iter().any(|l| l.path.to_path_buf() == resources.join("context.xml")));
    assert!(locations.iter().any(|l| l.path.to_path_buf() == h.root.join("db.properties")));
    assert!(s.requested("workspace/executeCommand").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_placeholders_use_java_module_roots_and_utf16_columns() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    std::fs::write(
        h.root.join("pom.xml"),
        "<project><packaging>pom</packaging><modules><module>child</module></modules></project>",
    )
    .unwrap();
    let child = h.root.join("child");
    let resources = child.join("src/main/resources");
    std::fs::create_dir_all(&resources).unwrap();
    std::fs::write(child.join("pom.xml"), "<project/>").unwrap();
    let definition = resources.join("application.properties");
    std::fs::write(&definition, "db.user=sa\n").unwrap();
    let sibling = h.root.join("sibling");
    std::fs::create_dir(&sibling).unwrap();
    std::fs::write(sibling.join("pom.xml"), "<project/>").unwrap();
    std::fs::write(sibling.join("application.properties"), "db.user=wrong\n").unwrap();
    h.launcher.state("jdtls").respond("workspace/executeCommand", json!({
        "locations": [], "keys": [], "roots": [uri_of(&h.root), uri_of(&child), uri_of(&child.join("src/main/java"))]
    }));
    for (file, language, text) in [
        ("references.properties", "properties", "message=你好😀 ${db.user}"),
        ("references.yml", "yaml", "message: 你好😀 ${db.user}"),
        ("context.xml", "xml", "<bean value=\"你好😀 ${db.user}\"/>"),
    ] {
        let doc = DocId::next();
        h.mgr.did_open(doc, &h.root.join(file), &LanguageId::new(language), 1, text);
        let col = text[..text.find("db.user").unwrap()].encode_utf16().count() as u32;
        let locations = h.mgr.goto(doc, Pos::new(0, col + 2), GotoKind::Definition).await.unwrap();
        assert_eq!(locations.len(), 1, "{file}: {locations:?}");
        assert_eq!(locations[0].path.to_path_buf(), definition);
        assert_eq!(locations[0].range.start, Pos::new(0, 0));
        assert_eq!(locations[0].range.end, Pos::new(0, 7));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_file_list_refreshes_on_watched_changes_and_renames() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    let child = h.root.join("child");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(child.join("pom.xml"), "<project/>").unwrap();
    let file = child.join("application.properties");
    std::fs::write(&file, "db.user=sa\n").unwrap();
    let doc = DocId::next();
    h.mgr.did_open(doc, &child.join("reference.yml"), &LanguageId::new("yaml"), 1, "message: ${db.user}");
    assert_eq!(h.mgr.goto(doc, Pos::new(0, 13), GotoKind::Definition).await.unwrap().len(), 1);
    let profile = child.join("application-dev.properties");
    std::fs::write(&profile, "db.user=dev\n").unwrap();
    // No notification yet: the existing file list is reused.
    assert_eq!(h.mgr.goto(doc, Pos::new(0, 13), GotoKind::Definition).await.unwrap().len(), 1);
    h.mgr.watched_files_changed(std::slice::from_ref(&profile), &[], &[], &[]);
    assert_eq!(h.mgr.goto(doc, Pos::new(0, 13), GotoKind::Definition).await.unwrap().len(), 2);
    std::fs::write(&profile, "db.user=development\n").unwrap();
    h.mgr.watched_files_changed(&[], std::slice::from_ref(&profile), &[], &[]);
    assert_eq!(h.mgr.goto(doc, Pos::new(0, 13), GotoKind::Definition).await.unwrap().len(), 2);
    let renamed = child.join("application-test.properties");
    std::fs::rename(&profile, &renamed).unwrap();
    h.mgr.did_rename_files(&[(profile, renamed.clone())]);
    let locations = h.mgr.goto(doc, Pos::new(0, 13), GotoKind::Definition).await.unwrap();
    assert_eq!(locations.len(), 2);
    assert!(locations.iter().any(|l| l.path.to_path_buf() == renamed));
    std::fs::remove_file(&renamed).unwrap();
    h.mgr.watched_files_changed(&[], &[], &[renamed], &[]);
    assert_eq!(h.mgr.goto(doc, Pos::new(0, 13), GotoKind::Definition).await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_placeholder_definition_merges_java_members_with_xml_declarations() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    std::fs::write(h.root.join("context.xml"), r#"<beans><prop key="db.user">sa</prop></beans>"#).unwrap();
    let s = h.launcher.state("jdtls");
    let target = uri_of(&h.root.join("Db.java"));
    s.respond(
        "workspace/executeCommand",
        json!({
            "locations": [{"uri": target, "range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 8}}}],
            "keys": [{"name": "db.user", "relaxed": true}], "roots": []
        }),
    );
    let config = h.root.join("application.yml");
    let doc = DocId::next();
    h.mgr.did_open(doc, &config, &LanguageId::new("yaml"), 1, "spring:\n  datasource:\n    username: ${db.user}\n");
    let locations = h.mgr.goto(doc, Pos::new(2, 16), GotoKind::Definition).await.unwrap();
    // A bound Java member and the XML declaration are both candidates.
    assert_eq!(locations.len(), 2, "{locations:?}");
    assert!(locations.iter().any(|l| l.range.start == Pos::new(1, 4)));
    assert!(locations.iter().any(|l| l.path.to_path_buf() == h.root.join("context.xml")));
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_placeholder_definition_survives_a_failing_java_extension() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    std::fs::write(h.root.join("context.xml"), r#"<beans><prop key="db.user">sa</prop></beans>"#).unwrap();
    let s = h.launcher.state("jdtls");
    s.errors.lock().insert("workspace/executeCommand".into(), (-32603, "old server".into()));
    let config = h.root.join("application.yml");
    let doc = DocId::next();
    h.mgr.did_open(doc, &config, &LanguageId::new("yaml"), 1, "spring:\n  datasource:\n    username: ${db.user}\n");
    let locations = h.mgr.goto(doc, Pos::new(2, 16), GotoKind::Definition).await.unwrap();
    // The XML declaration still answers when the Java extension fails.
    assert_eq!(locations.len(), 1, "{locations:?}");
    assert!(locations.iter().any(|l| l.path.to_path_buf() == h.root.join("context.xml")));
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_key_definition_stays_java_only() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    std::fs::write(h.root.join("context.xml"), r#"<beans><prop key="spring.datasource.username">sa</prop></beans>"#)
        .unwrap();
    let s = h.launcher.state("jdtls");
    let target = uri_of(&h.root.join("Settings.java"));
    s.respond(
        "workspace/executeCommand",
        json!({
            "locations": [{"uri": target, "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 11}}}],
            "keys": [{"name": "spring.datasource.username", "relaxed": true}], "roots": []
        }),
    );
    let config = h.root.join("application.yml");
    let doc = DocId::next();
    h.mgr.did_open(doc, &config, &LanguageId::new("yaml"), 1, "spring:\n  datasource:\n    username: sa\n");
    let locations = h.mgr.goto(doc, Pos::new(2, 6), GotoKind::Definition).await.unwrap();
    // A key keeps the Java-only definition path; the XML declaration is not a candidate.
    assert_eq!(locations.len(), 1, "{locations:?}");
    assert_eq!(locations[0].range.start, Pos::new(2, 4));
    assert_eq!(s.requested("workspace/executeCommand")[0]["arguments"][1], "spring.datasource.username");
}

#[tokio::test(flavor = "multi_thread")]
async fn configuration_definition_on_an_xml_property_asks_java() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    let s = h.launcher.state("jdtls");
    let target = uri_of(&h.root.join("Db.java"));
    s.respond(
        "workspace/executeCommand",
        json!({
            "locations": [{"uri": target, "range": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 8}}}],
            "keys": [{"name": "db.user", "relaxed": true}], "roots": []
        }),
    );
    let xml = h.root.join("context.xml");
    let doc = DocId::next();
    h.mgr.did_open(doc, &xml, &LanguageId::new("xml"), 1, "<beans><prop key=\"db.user\">sa</prop></beans>\n");
    let locations = h.mgr.goto(doc, Pos::new(0, 19), GotoKind::Definition).await.unwrap();
    // A Spring XML declaration is a configuration site: it navigates to the
    // binding member through the Java index.
    assert_eq!(locations.len(), 1, "{locations:?}");
    assert_eq!(s.requested("workspace/executeCommand")[0]["arguments"][1], "db.user");
}

/// The configuration command indexes the whole project, so Go to Definition (and
/// every Ctrl+hover probe) consults it only inside a key argument; ordinary Java
/// symbols in a Spring file go straight to JDT.
#[tokio::test(flavor = "multi_thread")]
async fn java_definition_consults_configuration_only_inside_key_arguments() {
    let mut caps = incremental_caps();
    caps["executeCommandProvider"] = json!({"commands": ["openidea.java.configuration"]});
    let h = harness_for("java", "java", &[("jdtls", caps)], &[]);
    let s = h.launcher.state("jdtls");
    let text = "class A {\n  @Value(\"${app.port}\") int port;\n  String a() { return env.getProperty(Keys.HOST) + x.getValue(); }\n}\n";
    let (doc, path) = h.open("A.java", text);
    h.wait_status("jdtls", ServerStatus::Ready).await;
    s.respond("workspace/executeCommand", json!({"locations": [], "keys": [], "roots": []}));
    s.respond(
        "textDocument/definition",
        json!({"uri": uri_of(&path), "range": {
            "start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 7}
        }}),
    );
    // Field type, field name, method name, the lookup's receiver and name, another call.
    for pos in [Pos::new(1, 24), Pos::new(1, 28), Pos::new(2, 9), Pos::new(2, 22), Pos::new(2, 28), Pos::new(2, 53)] {
        assert_eq!(h.mgr.goto(doc, pos, GotoKind::Definition).await.unwrap().len(), 1, "{pos:?}");
    }
    assert!(s.requested("workspace/executeCommand").is_empty());
    assert_eq!(s.requested("textDocument/definition").len(), 6);
    // Inside a placeholder and a constant lookup key: configuration first, JDT as fallback.
    for pos in [Pos::new(1, 13), Pos::new(2, 41)] {
        h.mgr.goto(doc, pos, GotoKind::Definition).await.unwrap();
    }
    assert_eq!(s.requested("workspace/executeCommand").len(), 2);
}

/// JDT LS aborts its Maven import on Windows when the project holds a file with a
/// reserved device name (`nul` left by `2>nul`); the error names those files there
/// and stays silent elsewhere, where such names are ordinary files.
#[tokio::test(flavor = "multi_thread")]
async fn jdtls_import_failure_names_reserved_device_files_on_windows() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let s = h.launcher.state("jdtls");
    std::fs::write(h.root.join("pom.xml"), "<project/>").unwrap();
    // A file named `nul` cannot be created through the Win32 namespace; on Windows use the verbatim path.
    let nul = if cfg!(windows) && !h.root.to_string_lossy().starts_with(r"\\?\") {
        PathBuf::from(format!(r"\\?\{}", h.root.join("nul").display()))
    } else {
        h.root.join("nul")
    };
    std::fs::write(&nul, "54 bytes").unwrap();
    h.open("A.java", "class A {}");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let failure = "Initialization failed | java.lang.IllegalArgumentException: Path must include project and resource name: /demo | at UnifiedTree.createChildNodeFromFileSystem(UnifiedTree.java:320)";
    for _ in 0..2 {
        s.peer().notify("window/logMessage", json!({ "type": 1, "message": failure })).unwrap();
    }
    s.peer().notify("window/showMessage", json!({ "type": 2, "message": "after" })).unwrap();
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::Notify { body: Some(b), .. } if b == "after")))
        .await;
    // The scan runs off the RPC thread; give it time to report.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let failures: Vec<String> = h
        .events
        .lock()
        .iter()
        .filter_map(|e| match e {
            IdeEvent::Notify { title, body: Some(b), .. } if title == "Java project import failed" => Some(b.clone()),
            _ => None,
        })
        .collect();
    if cfg!(windows) {
        assert_eq!(failures.len(), 1, "reported once: {failures:?}");
        assert!(failures[0].contains("nul"), "{failures:?}");
    } else {
        assert!(failures.is_empty(), "{failures:?}");
    }
    let _ = std::fs::remove_file(&nul);
}

#[tokio::test(flavor = "multi_thread")]
async fn gradle_incompatible_jdk_log_is_surfaced_once_across_message_channels() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let s = h.launcher.state("jdtls");
    h.open("A.java", "class A {}");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let failure = "Can't use Java 27.0.1.0.3 and Gradle 9.7.1 to import Gradle project kotlin-gradle.";
    for _ in 0..2 {
        s.peer()
            .notify(
                "window/logMessage",
                json!({ "type": 1, "message": format!("{failure}\njava.lang.Exception: details stay in the log") }),
            )
            .unwrap();
    }
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::Notify { body: Some(b), .. } if b == failure)))
        .await;
    s.peer().notify("window/showMessage", json!({ "type": 1, "message": failure })).unwrap();
    s.peer().notify("window/logMessage", json!({ "type": 1, "message": "unrelated internal error" })).unwrap();
    s.peer().notify("window/showMessage", json!({ "type": 2, "message": "after" })).unwrap();
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::Notify { body: Some(b), .. } if b == "after")))
        .await;
    let events = h.events.lock();
    let messages: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            IdeEvent::Notify { body: Some(body), .. } => Some(body.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(messages, vec![failure, "after"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_gradle_sync_is_surfaced_once_unless_an_incompatible_jdk_explains_it() {
    let h = harness_for("java", "java", &[("jdtls", incremental_caps())], &[]);
    let s = h.launcher.state("jdtls");
    h.open("A.java", "class A {}");
    h.wait_status("jdtls", ServerStatus::Ready).await;
    let sync = |project: &str, cause: &str| {
        format!(
            "Nov 25, 2026, 2:00:14 PM Synchronize project {project} failed due to an error connecting to the Gradle build.\n\
             org.gradle.tooling.BuildActionFailureException: The supplied phased action failed with an exception.\n\
             \tat org.gradle.tooling.internal.consumer.DefaultPhasedBuildActionExecuter.run(DefaultPhasedBuildActionExecuter.java:68)\n\
             Caused by: java.lang.IllegalArgumentException: {cause}\n\
             \tat org.gradle.groovy.scripts.DefaultScript.apply(DefaultScript.java:133)"
        )
    };
    // jdtls logs it below error level, and again on every sync.
    for _ in 0..2 {
        let message = sync("repro", "Unable to determine constructor argument #2");
        s.peer().notify("window/logMessage", json!({ "type": 3, "message": message })).unwrap();
    }
    // An incompatible JDK fails the sync too, and jdtls then says so with its own fix.
    s.peer()
        .notify(
            "window/logMessage",
            json!({ "type": 3, "message": sync("old", "Unsupported class file major version 71") }),
        )
        .unwrap();
    let jdk = "Can't use Java 27.0.1 and Gradle 7.5.1 to import Gradle project old.";
    s.peer()
        .notify("window/logMessage", json!({ "type": 1, "message": format!("{jdk}\njava.lang.Exception: details") }))
        .unwrap();
    let notes = || -> Vec<(String, String)> {
        h.events
            .lock()
            .iter()
            .filter_map(|e| match e {
                IdeEvent::Notify { title, body: Some(b), .. } => Some((title.clone(), b.clone())),
                _ => None,
            })
            .collect()
    };
    eventually(|| notes().iter().any(|(t, _)| t == "Gradle project sync failed")).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let notes = notes();
    let synced: Vec<_> =
        notes.iter().filter(|(t, _)| t == "Gradle project sync failed").map(|(_, b)| b.as_str()).collect();
    assert_eq!(synced.len(), 1, "{notes:?}");
    assert!(synced[0].starts_with("Gradle could not sync repro. "), "{notes:?}");
    assert!(synced[0].ends_with(" Cause: Unable to determine constructor argument #2"), "{notes:?}");
    assert!(notes.iter().any(|(_, b)| b == jdk), "{notes:?}");
}

// ------------------------------------------------------------------ kotlin-lsp debug server

// ------------------------------------------------------------------ notebooks

/// A `dynamic-documents` server registers for documents of another language by selector:
/// it is sent those, opened before or after, and keeps the capabilities it started with
/// when it takes the registrations back.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_sent_the_documents_it_registers_a_selector_for() {
    let mut caps = incremental_caps();
    caps["textDocumentSync"]["openClose"] = json!(false);
    let h =
        harness_languages(&[("code", "cd", &[("fw", caps)]), ("data", "dt", &[("own", incremental_caps())])], |cfg| {
            cfg.dynamic_documents = cfg.name == "fw";
        });
    let data = LanguageId::new("data");
    let open_data = |name: &str| {
        let path = h.root.join(name);
        std::fs::write(&path, "x").unwrap();
        h.mgr.did_open(DocId::next(), &path, &data, 1, "x");
        path
    };
    let (code, _) = h.open("a.cd", "x");
    let before = open_data("before.dt");
    let unrelated = open_data("notes.txt");
    h.wait_status("fw", ServerStatus::Ready).await;
    h.wait_status("own", ServerStatus::Ready).await;
    let (fw, own) = (h.launcher.state("fw"), h.launcher.state("own"));
    let dynamic = |s: &MockState| {
        s.requested("initialize")[0]["capabilities"]["textDocument"]["synchronization"]["dynamicRegistration"].clone()
    };
    assert_eq!((dynamic(&fw), dynamic(&own)), (json!(true), json!(false)));
    eventually(|| own.docs.lock().contains_key(&uri_of(&before))).await;
    assert!(!fw.docs.lock().contains_key(&uri_of(&before)));

    let selector = json!({ "documentSelector": [{ "scheme": "file", "pattern": "**/*.dt" }] });
    let registrations: Vec<Value> = ["textDocument/didOpen", "textDocument/hover"]
        .iter()
        .map(|method| json!({ "id": format!("data:{method}"), "method": method, "registerOptions": selector }))
        .collect();
    fw.peer()
        .request::<_, Value>("client/registerCapability", json!({ "registrations": registrations }), None)
        .await
        .unwrap();
    eventually(|| fw.docs.lock().contains_key(&uri_of(&before))).await;
    let told = fw.notified("textDocument/didOpen");
    let opened = told.iter().find(|o| o["textDocument"]["uri"] == json!(uri_of(&before))).unwrap();
    assert_eq!(opened["textDocument"]["languageId"], "data");
    let after = open_data("after.dt");
    eventually(|| fw.docs.lock().contains_key(&uri_of(&after))).await;
    // Its own server keeps the documents, and one the selector doesn't name stays with it alone.
    eventually(|| own.docs.lock().contains_key(&uri_of(&after)) && own.docs.lock().contains_key(&uri_of(&unrelated)))
        .await;
    assert!(!fw.docs.lock().contains_key(&uri_of(&unrelated)));
    // The server list names the language among the ones it serves.
    let served = h.mgr.servers().into_iter().find(|s| s.name == "fw").unwrap().languages;
    assert!(served.contains(&data), "{served:?}");

    // Taken back: existing documents close, later ones stay local, and hover still works for code.
    let gone: Vec<Value> = registrations.iter().map(|r| json!({ "id": r["id"], "method": r["method"] })).collect();
    fw.peer()
        .request::<_, Value>("client/unregisterCapability", json!({ "unregisterations": gone }), None)
        .await
        .unwrap();
    eventually(|| !fw.docs.lock().contains_key(&uri_of(&before)) && !fw.docs.lock().contains_key(&uri_of(&after)))
        .await;
    let later = open_data("later.dt");
    eventually(|| own.docs.lock().contains_key(&uri_of(&later))).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!fw.docs.lock().contains_key(&uri_of(&later)));
    let asked = fw.requested("textDocument/hover").len();
    assert!(h.mgr.hover(code, Pos::new(0, 0), Default::default()).await.is_ok());
    assert_eq!(fw.requested("textDocument/hover").len(), asked + 1);
    h.mgr.shutdown_all().await;
}

/// A server that knows a language's documents under another id (a PHP server on a
/// Blade view) is told that one; the others are told the language's own.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_told_the_language_id_it_knows_the_documents_by() {
    let servers = [("known", incremental_caps()), ("own", incremental_caps())];
    let h = harness_languages(&[("view", "vw", &servers), ("base", "bs", &servers)], |cfg| {
        if cfg.name == "known" {
            cfg.language_id = Some("base".into());
        }
    });
    let told = |server: &str, path: &Path| -> Option<Value> {
        let uri = json!(uri_of(path));
        let opened = h.launcher.state(server).notified("textDocument/didOpen");
        opened.iter().find(|o| o["textDocument"]["uri"] == uri).map(|o| o["textDocument"]["languageId"].clone())
    };
    // Opened before the servers run, once they do, and as the other language.
    let (_, first) = h.open("a.vw", "one");
    h.wait_status("known", ServerStatus::Ready).await;
    h.wait_status("own", ServerStatus::Ready).await;
    let (_, second) = h.open("b.vw", "two");
    let base = h.root.join("c.bs");
    std::fs::write(&base, "three").unwrap();
    h.mgr.did_open(DocId::next(), &base, &LanguageId::new("base"), 1, "three");
    eventually(|| told("known", &base).is_some() && told("own", &base).is_some()).await;
    for view in [&first, &second] {
        assert_eq!(told("known", view), Some(json!("base")), "{}", view.display());
        assert_eq!(told("own", view), Some(json!("view")), "{}", view.display());
    }
    assert_eq!((told("known", &base), told("own", &base)), (Some(json!("base")), Some(json!("base"))));
    // One process each, for both languages.
    assert_eq!(h.launcher.state("known").requested("initialize").len(), 1);
    h.mgr.shutdown_all().await;
}

/// `code` is served by `main`, or by `alt` while `main` is missing; `tpl` by `own`, and by
/// `alt` wherever `alt` is the server of `code` (`joins`), for the files `files` names.
fn joining_harness(files: &[&str]) -> Harness {
    let caps = incremental_caps;
    let h = harness_languages(
        &[("tpl", "tp", &[("own", caps()), ("alt", caps())]), ("code", "cd", &[("main", caps()), ("alt", caps())])],
        |cfg| {
            if cfg.name == "alt" {
                cfg.fallback = true;
                cfg.joins = Some("code".into());
                cfg.files = files.iter().map(|f| f.to_string()).collect();
            }
        },
    );
    std::fs::write(h.root.join("mock.toml"), "").unwrap();
    h
}

#[tokio::test(flavor = "multi_thread")]
async fn a_joining_server_reads_the_files_only_while_it_serves_the_other_language() {
    let opened =
        |h: &Harness, server: &str, path: &Path| h.launcher.state(server).docs.lock().contains_key(&uri_of(path));

    // The other language has its preferred server: the template is not sent to the alternative,
    // which never starts.
    let h = joining_harness(&[]);
    let (_, template) = h.open("page.tp", "x");
    h.wait_status("own", ServerStatus::Ready).await;
    h.wait_status("main", ServerStatus::Ready).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.statuses("alt").is_empty());
    assert!(opened(&h, "own", &template) && !opened(&h, "main", &template));
    h.mgr.shutdown_all().await;

    // The preferred one is missing: the alternative serves the other language, so it reads
    // the template too, opened before any file of that language.
    let h = joining_harness(&[]);
    h.launcher.state("main").missing.store(true, Ordering::SeqCst);
    let (_, template) = h.open("page.tp", "x");
    h.wait_status("main", ServerStatus::Missing).await;
    h.wait_status("alt", ServerStatus::Ready).await;
    eventually(|| opened(&h, "alt", &template)).await;
    eventually(|| opened(&h, "own", &template)).await;
    let code = h.root.join("a.cd");
    std::fs::write(&code, "y").unwrap();
    h.mgr.did_open(DocId::next(), &code, &LanguageId::new("code"), 1, "y");
    let (_, later) = h.open("later.tp", "z");
    eventually(|| opened(&h, "alt", &code) && opened(&h, "alt", &later)).await;
    assert!(!opened(&h, "own", &code));
    // One process for both languages.
    assert_eq!(h.launcher.state("alt").requested("initialize").len(), 1);
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_languages_cannot_join_each_others_joined_server() {
    let h = harness_languages(
        &[
            ("tpl", "tp", &[("own", incremental_caps()), ("to-code", incremental_caps())]),
            ("code", "cd", &[("to-tpl", incremental_caps())]),
        ],
        |cfg| {
            cfg.joins = match cfg.name.as_str() {
                "to-code" => Some("code".into()),
                "to-tpl" => Some("tpl".into()),
                _ => None,
            };
        },
    );
    std::fs::write(h.root.join("mock.toml"), "").unwrap();
    h.open("page.tp", "x");
    h.wait_status("own", ServerStatus::Ready).await;
    assert!(h.statuses("to-code").is_empty() && h.statuses("to-tpl").is_empty());
    h.mgr.shutdown_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_joining_server_is_left_alone_outside_its_root_markers_and_files() {
    // No root marker of the server above the file: the other language's servers are not
    // started for a template, however they would fare.
    let h = joining_harness(&[]);
    std::fs::remove_file(h.root.join("mock.toml")).unwrap();
    h.launcher.state("main").missing.store(true, Ordering::SeqCst);
    h.open("page.tp", "x");
    h.wait_status("own", ServerStatus::Ready).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.statuses("main").is_empty() && h.statuses("alt").is_empty());
    h.mgr.shutdown_all().await;

    // Only the files its patterns name.
    let h = joining_harness(&["**/lang/**/*.tp"]);
    h.launcher.state("main").missing.store(true, Ordering::SeqCst);
    std::fs::create_dir_all(h.root.join("lang/en")).unwrap();
    let (_, named) = h.open("lang/en/messages.tp", "x");
    let (_, other) = h.open("language.tp", "y");
    h.wait_status("alt", ServerStatus::Ready).await;
    let alt = h.launcher.state("alt");
    eventually(|| alt.docs.lock().contains_key(&uri_of(&named))).await;
    h.wait_status("own", ServerStatus::Ready).await;
    eventually(|| h.launcher.state("own").docs.lock().contains_key(&uri_of(&other))).await;
    assert!(!alt.docs.lock().contains_key(&uri_of(&other)));
    h.mgr.shutdown_all().await;
}

// ------------------------------------------------------------------ Razor

#[tokio::test(flavor = "multi_thread")]
async fn initialize_sends_active_locale_and_restarts_on_locale_change() {
    let h = harness_for("java", "java", &[("java-analyzer", incremental_caps())], &[]);
    let locale = Arc::new(Mutex::new(String::from("zh")));
    {
        let locale = locale.clone();
        h.mgr.set_locale_hook(Box::new(move || locale.lock().clone()));
    }
    h.open("StreamReader.java", "class StreamReader {}\n");
    h.wait_status("java-analyzer", ServerStatus::Ready).await;
    let state = h.launcher.state("java-analyzer");
    assert_eq!(state.requested("initialize")[0]["locale"], "zh-CN");

    // Reconfiguring without a locale or config change does not restart the server.
    h.mgr.reconfigure().await;
    assert_eq!(state.requested("initialize").len(), 1);

    // Switching the UI locale restarts the server with the new BCP 47 tag.
    *locale.lock() = "en".into();
    h.mgr.reconfigure().await;
    eventually(|| state.requested("initialize").len() == 2).await;
    h.wait_status("java-analyzer", ServerStatus::Ready).await;
    assert_eq!(state.requested("initialize")[1]["locale"], "en");

    // Switching to Traditional Chinese restarts with zh-TW.
    *locale.lock() = "zh-TW".into();
    h.mgr.reconfigure().await;
    eventually(|| state.requested("initialize").len() == 3).await;
    h.wait_status("java-analyzer", ServerStatus::Ready).await;
    assert_eq!(state.requested("initialize")[2]["locale"], "zh-TW");
    h.mgr.shutdown_all().await;
}

fn symbol_caps() -> Value {
    json!({ "textDocumentSync": 1, "documentSymbolProvider": true })
}

fn one_symbol(name: &str) -> Value {
    let span = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 3 } });
    json!([{ "name": name, "kind": 12, "range": span, "selectionRange": span }])
}

/// Opens a document on a ready server whose next `documentSymbol` answers wait for the gate.
async fn gated_symbols(h: &Harness, answer: impl Fn(usize) -> Value + Send + Sync + 'static) -> (DocId, Arc<Gate>) {
    let server = h.launcher.state("mock");
    server.respond("textDocument/documentSymbol", one_symbol("warm"));
    let (doc, _) = h.open("a.mk", "abc");
    h.mgr.document_symbols(doc).await.unwrap();
    let gate = Arc::new(Gate::default());
    let held = gate.clone();
    let calls = AtomicUsize::new(0);
    *server.responder.lock() = Some(Arc::new(move |_, method, _| {
        (method == "textDocument/documentSymbol").then(|| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            held.hold();
            answer(n)
        })
    }));
    server.requests.lock().clear();
    (doc, gate)
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_document_symbols_share_one_request() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, gate) = gated_symbols(&h, |_| one_symbol("a")).await;
    let mut a = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(a.as_mut()).is_pending());
    eventually(|| gate.entered()).await;
    let mut b = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(b.as_mut()).is_pending());
    gate.open();
    let (a, b) = (a.await.unwrap().unwrap(), b.await.unwrap().unwrap());
    assert_eq!(a[0].name, "a");
    assert_eq!(a, b, "the joined caller gets the same outline");
    assert_eq!(server.requested("textDocument/documentSymbol").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn document_symbols_answered_before_are_asked_again() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, _) = h.open("a.mk", "abc");
    // Same text, another answer: jdtls reports Lombok members once its build has run.
    server.respond("textDocument/documentSymbol", one_symbol("a"));
    assert_eq!(h.mgr.document_symbols(doc).await.unwrap().unwrap()[0].name, "a");
    server.respond("textDocument/documentSymbol", one_symbol("b"));
    assert_eq!(h.mgr.document_symbols(doc).await.unwrap().unwrap()[0].name, "b");
    assert_eq!(server.requested("textDocument/documentSymbol").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn document_symbols_after_an_edit_or_new_diagnostics_dont_join_the_earlier_request() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, gate) = gated_symbols(&h, |_| one_symbol("a")).await;
    let path = h.root.join("a.mk");
    let asked = || server.requested("textDocument/documentSymbol").len();

    let mut first = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(first.as_mut()).is_pending());
    eventually(|| gate.entered()).await;
    h.mgr.did_change(doc, 2, &[change(rng(0, 0, 0, 3), "xyz")], &|| "xyz".to_owned());
    let mut edited = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(edited.as_mut()).is_pending());
    server
        .peer()
        .notify(
            "textDocument/publishDiagnostics",
            json!({ "uri": uri_of(&path), "diagnostics": [{
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
            "message": "rebuilt",
        }] }),
        )
        .unwrap();
    eventually(|| h.events.lock().iter().any(|e| matches!(e, IdeEvent::Diagnostics { .. }))).await;
    let rebuilt = h.mgr.document_symbols(doc);
    gate.open();
    let (a, b, c) = tokio::join!(first, edited, rebuilt);
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(asked(), 3, "a new version, then a new analysis, each ask again");
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_or_failed_document_symbols_are_asked_again() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, _) = h.open("a.mk", "abc");
    let asked = || server.requested("textDocument/documentSymbol").len();
    server.respond("textDocument/documentSymbol", json!([]));
    assert_eq!(h.mgr.document_symbols(doc).await.unwrap(), Some(Vec::new()));
    server.errors.lock().insert("textDocument/documentSymbol".into(), (-32603, "busy".into()));
    assert!(h.mgr.document_symbols(doc).await.is_err());
    server.errors.lock().clear();
    server.respond("textDocument/documentSymbol", one_symbol("a"));
    assert_eq!(h.mgr.document_symbols(doc).await.unwrap().unwrap()[0].name, "a");
    assert_eq!(asked(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_giving_up_leaves_the_shared_document_symbols_request_to_the_others() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, gate) = gated_symbols(&h, |_| one_symbol("a")).await;
    let mut dropped = Box::pin(h.mgr.document_symbols(doc));
    assert!(futures::poll!(dropped.as_mut()).is_pending());
    eventually(|| gate.entered()).await;
    let mut kept = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(kept.as_mut()).is_pending());
    drop(dropped);
    gate.open();
    assert_eq!(kept.await.unwrap().unwrap()[0].name, "a");
    assert_eq!(server.requested("textDocument/documentSymbol").len(), 1);
    assert!(server.notified("$/cancelRequest").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn document_symbols_are_cancelled_when_every_caller_gives_up() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, gate) = gated_symbols(&h, |_| one_symbol("a")).await;
    let mut a = Box::pin(h.mgr.document_symbols(doc));
    assert!(futures::poll!(a.as_mut()).is_pending());
    eventually(|| gate.entered()).await;
    let mut b = Box::pin(h.mgr.document_symbols(doc));
    assert!(futures::poll!(b.as_mut()).is_pending());
    drop((a, b));
    gate.open();
    eventually(|| !server.notified("$/cancelRequest").is_empty()).await;
    assert_eq!(server.requested("textDocument/documentSymbol").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_caller_asks_again_when_the_shared_document_symbols_request_fails() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, gate) =
        gated_symbols(&h, |n| if n == 0 { json!({ "$error": [-32603, "busy"] }) } else { one_symbol("a") }).await;
    let mut first = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(first.as_mut()).is_pending());
    eventually(|| gate.entered()).await;
    let mut late = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(late.as_mut()).is_pending());
    gate.open();
    assert!(first.await.is_err());
    assert_eq!(late.await.unwrap().unwrap()[0].name, "a");
    assert_eq!(server.requested("textDocument/documentSymbol").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn document_symbols_after_a_progress_end_dont_join_the_earlier_request() {
    let h = harness(&[("mock", symbol_caps())]);
    let server = h.launcher.state("mock");
    let (doc, gate) = gated_symbols(&h, |_| one_symbol("a")).await;
    let mut first = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(first.as_mut()).is_pending());
    eventually(|| gate.entered()).await;
    // Indexing ran while the request was in flight: its answer may miss what was found.
    let peer = server.peer();
    peer.notify("$/progress", json!({ "token": 1, "value": { "kind": "begin", "title": "Indexing" } })).unwrap();
    h.wait_status("mock", ServerStatus::Busy).await;
    peer.notify("$/progress", json!({ "token": 1, "value": { "kind": "end" } })).unwrap();
    h.wait_status("mock", ServerStatus::Ready).await;
    let after = h.mgr.document_symbols(doc);
    gate.open();
    let (a, b) = tokio::join!(first, after);
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(server.requested("textDocument/documentSymbol").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_caller_asks_again_only_within_its_own_timeout() {
    let h = harness(&[("mock", symbol_caps())]);
    let (doc, gate) = gated_symbols(&h, |_| one_symbol("a")).await;
    // The server doesn't answer until the shared request has timed out.
    let mut first = std::pin::pin!(h.mgr.document_symbols(doc));
    assert!(futures::poll!(first.as_mut()).is_pending());
    eventually(|| gate.entered()).await;
    let started = std::time::Instant::now();
    let (a, late) = tokio::join!(first, h.mgr.document_symbols(doc));
    let waited = started.elapsed();
    gate.open();
    assert!(a.is_err() && late.is_err());
    // Its own timeout is 10 s; a second full timeout after the shared one would take 20 s.
    assert!(waited < Duration::from_secs(15), "the late caller waited {waited:?}");
}

/// What a revision pane's document relies on when it is read again while a revision request on it
/// runs: restoring with `check_busy` leaves that request its text, and the next request with the
/// pane's new text swaps that text in.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_revision_request_keeps_its_text_and_the_next_one_swaps_a_new_text_in() {
    let h = harness(&[("mock", incremental_caps())]);
    let (doc, path) = h.open("a.mk", "let working = 1;\n");
    h.wait_status("mock", ServerStatus::Ready).await;
    let s = h.launcher.state("mock");
    eventually(|| !s.notified("textDocument/didOpen").is_empty()).await;
    s.respond("textDocument/definition", Value::Null);
    let sent = || {
        let changes = s.notified("textDocument/didChange");
        changes.last().unwrap()["contentChanges"][0]["text"].as_str().unwrap().to_owned()
    };
    let gate = Arc::new(Gate::default());
    let held = gate.clone();
    *s.responder.lock() = Some(Arc::new(move |_, method, _| {
        if method == "textDocument/definition" {
            held.hold();
        }
        None
    }));

    let mgr = h.mgr.clone();
    let click = tokio::spawn(async move { mgr.revision_definition(doc, "let old = 1;\n", Pos::new(0, 5)).await });
    eventually(|| gate.entered()).await;
    assert!(!h.mgr.restore_revision_path(&path, true, None));
    assert!(h.mgr.is_swapped(&path));
    assert_eq!(sent(), "let old = 1;\n");
    gate.open();
    click.await.unwrap().unwrap();

    h.mgr.revision_definition(doc, "let new = 1;\n", Pos::new(0, 5)).await.unwrap();
    assert_eq!(sent(), "let new = 1;\n");
    assert!(h.mgr.restore_revision_path(&path, true, None));
    eventually(|| sent() == "let working = 1;\n").await;
}

/// A TS file opened under another letter case is still the Svelte server's, which knows it
/// by its real path (the one TypeScript resolved from the component's import).
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn svelte_server_follows_typescript_documents_opened_under_another_case() {
    const METHOD: &str = "$/onDidChangeTsOrJsFile";
    let svelte_servers = [("svelte-language-server", incremental_caps())];
    let h = harness_languages(&[("svelte", "svelte", &svelte_servers), ("typescript", "ts", &[])], |_| {});
    let svelte = h.launcher.state("svelte-language-server");
    h.open("App.svelte", "<script lang=\"ts\">import { value } from './util';</script>\n");
    eventually(|| !svelte.notified("textDocument/didOpen").is_empty()).await;

    let util = h.root.join("util.ts");
    std::fs::write(&util, "export const value = 1;\n").unwrap();
    let folder = h.root.file_name().unwrap().to_string_lossy().to_uppercase();
    let respelled = h.root.with_file_name(folder).join("util.ts");
    assert_ne!(respelled, util);
    let util_doc = DocId::next();
    h.mgr.did_open(util_doc, &respelled, &LanguageId::new("typescript"), 1, "export const value = 1;\n");
    h.mgr.did_change(util_doc, 2, &[AppliedChange { range: rng(0, 21, 0, 22), text: "2".into() }], &|| {
        "export const value = 2;\n".into()
    });
    eventually(|| !svelte.notified(METHOD).is_empty()).await;
    assert_eq!(
        svelte.notified(METHOD),
        [json!({ "uri": uri_of(&util), "changes": [{ "text": "export const value = 2;\n" }] })]
    );
    h.mgr.did_close(util_doc);
    eventually(|| svelte.notified(METHOD).len() == 2).await;
    assert_eq!(svelte.notified(METHOD)[1], json!({ "uri": uri_of(&util) }));
    h.mgr.shutdown_all().await;
}
