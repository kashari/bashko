//! Reference searches beyond a server's analysis scope.
//!
//! Servers answer `textDocument/references` (and rename, incoming calls) from
//! the files they analyse: their configured scope (Pyright's `include`, a
//! `tsconfig.json`, a compilation database) plus the open documents. Usages in
//! other project files are silently missing. So, as a word index would, the
//! project files of the server's languages that contain the symbol's name as a
//! whole word (found through the host's [`CandidateFn`]) and that the first
//! answer and the server's analysis scope did not cover are opened for a second
//! request, then closed again. Diagnostics the server publishes for them are dropped.

use crate::server::{Running, Server};
use crate::{LspManager, Target};
use ide_core::{CancellationToken, IdeError, IdeResult, LanguageId};
use ide_jsonrpc::{Peer, PreparedNotify};
use lsp_types as lsp;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Project files that may mention a symbol.
#[derive(Clone, Debug)]
pub struct CandidateQuery {
    /// Matched as a whole word, case-sensitively.
    pub word: String,
    /// Only files under this directory (the server's workspace root).
    pub root: PathBuf,
    /// Only files of these languages.
    pub languages: Vec<LanguageId>,
    pub limit: usize,
    /// Directories not to look in: the server already analyses every file there.
    pub skip: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct CandidateFiles {
    pub files: Vec<PathBuf>,
    /// More files matched than `limit`.
    pub limit_hit: bool,
}

/// Finds [`CandidateFiles`] (honouring the project's ignore rules); runs on a
/// blocking thread and should stop early when cancelled.
pub(crate) type CandidateFn = dyn Fn(&CandidateQuery, &CancellationToken) -> CandidateFiles + Send + Sync;

impl LspManager {
    /// Finds the project files a references search may open (see the module docs).
    pub fn set_candidates_hook(&self, hook: Box<CandidateFn>) {
        *self.candidates_hook.write() = Some(Arc::from(hook));
    }
}

fn send_prepared_did_open(peer: &Peer, server: &str, message: Result<PreparedNotify, ide_jsonrpc::RpcError>) {
    match message.and_then(|prepared| peer.send_prepared(prepared)) {
        Ok(()) => {}
        Err(e) => tracing::debug!("{server}: didOpen: {e}"),
    }
}

fn prepare_hold_open(
    files: &TransientFiles<'_>,
    path: &Path,
    language: &LanguageId,
    text: &str,
) -> Result<PreparedNotify, ide_jsonrpc::RpcError> {
    let uri = crate::uri::path_to_uri(path);
    let language_id = files.mgr.languages.server_language_id(language, &files.server.name);
    let params = json!({ "textDocument": { "uri": uri, "languageId": language_id, "version": 0, "text": text } });
    Peer::prepare_notify("textDocument/didOpen", params)
}

/// A separate URI in the source directory, with the language's existing extension.
pub(crate) fn snapshot_path(path: &Path, purpose: &str) -> IdeResult<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    let name = path.file_name().ok_or_else(|| IdeError::invalid("a text snapshot requires a file path"))?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut unique = std::ffi::OsString::from(format!(".openidea-{purpose}-{}-{serial}-", std::process::id()));
        unique.push(name);
        let candidate = path.with_file_name(unique);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
}

/// Files opened by [`LspManager::open_transient`]; closed on drop.
pub(crate) struct TransientFiles<'a> {
    mgr: &'a LspManager,
    server: Arc<Server>,
    run: Running,
    pub files: Vec<(PathBuf, lsp::Uri)>,
}

impl TransientFiles<'_> {
    /// Opens `path` only when nothing else has it open on this server, so `text` is what the
    /// server sees: not held by another request (which may have sent other text) nor opened
    /// by an editor. False when it was left alone.
    pub(crate) fn hold_alone(&mut self, path: &Path, language: &LanguageId, text: &str) -> bool {
        let prepared = prepare_hold_open(self, path, language, text);
        let docs = self.mgr.docs.lock();
        let opened = docs.values().any(|d| {
            d.path == path && d.servers.iter().any(|a| a.server.id == self.server.id && a.opened_gen.is_some())
        });
        if opened || self.server.holds_transient(path) {
            return false;
        }
        if self.server.running().is_none_or(|run| run.generation != self.run.generation) {
            return false;
        }
        self.hold_locked(path, language, prepared, false);
        true
    }

    /// Opens one file outside a references search (a file operation needs a loaded project).
    pub fn hold(&mut self, path: &Path, language: &LanguageId, text: &str) {
        self.hold_file(path, language, text, false);
    }

    pub(crate) fn hold_for_diagnostics(
        &mut self,
        path: &Path,
        language: &LanguageId,
        text: &str,
    ) -> tokio::sync::watch::Receiver<Vec<lsp::Diagnostic>> {
        self.hold_file(path, language, text, true).expect("diagnostics subscription")
    }

    fn hold_file(
        &mut self,
        path: &Path,
        language: &LanguageId,
        text: &str,
        diagnostics: bool,
    ) -> Option<tokio::sync::watch::Receiver<Vec<lsp::Diagnostic>>> {
        let prepared = prepare_hold_open(self, path, language, text);
        let _docs = self.mgr.docs.lock();
        self.hold_locked(path, language, prepared, diagnostics)
    }

    /// [`Self::hold_file`] under the documents lock.
    fn hold_locked(
        &mut self,
        path: &Path,
        _language: &LanguageId,
        prepared: Result<PreparedNotify, ide_jsonrpc::RpcError>,
        diagnostics: bool,
    ) -> Option<tokio::sync::watch::Receiver<Vec<lsp::Diagnostic>>> {
        let uri = crate::uri::path_to_uri(path);
        if self.server.running().is_none_or(|run| run.generation != self.run.generation) {
            self.files.push((path.to_owned(), uri));
            return diagnostics.then(|| self.server.watch_transient_diagnostics(path));
        }
        let open = self.server.hold_transient(path, self.run.generation);
        let receiver = diagnostics.then(|| self.server.watch_transient_diagnostics(path));
        if open {
            send_prepared_did_open(&self.run.peer, &self.server.name, prepared);
        }
        self.files.push((path.to_owned(), uri));
        receiver
    }
}

impl<'a> TransientFiles<'a> {
    pub fn empty(mgr: &'a LspManager, t: &Target) -> Self {
        Self { mgr, server: t.server.clone(), run: t.run.clone(), files: Vec::new() }
    }
}

impl Drop for TransientFiles<'_> {
    fn drop(&mut self) {
        if !self.files.is_empty() {
            // Under the documents lock, so a user `didOpen` of the same file can't interleave.
            let _docs = self.mgr.docs.lock();
            for (path, uri) in self.files.drain(..) {
                if self.server.release_transient(&path, self.run.generation)
                    && let Err(e) =
                        self.run.peer.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri } }))
                {
                    tracing::debug!("{}: didClose: {e}", self.server.name);
                }
            }
        }
    }
}
