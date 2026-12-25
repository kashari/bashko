//! Diagnostics of a text that is no file on disk: a merge result, or the text about to be committed.

use crate::caps::ServerCaps;
use crate::convert;
use crate::text::DocText;
use crate::{LspManager, Outcome, Target, scope, unsupported};
use ide_core::error::ErrorKind;
use ide_core::{CancellationToken, Diagnostic, IdeError, IdeResult, LanguageId};
use lsp_types as lsp;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Longest wait for a snapshot's diagnostics.
const TIMEOUT: Duration = Duration::from_secs(2);
/// Quiet period after a publish before the snapshot counts as checked: syntax errors come first,
/// the others later.
const SETTLE: Duration = Duration::from_millis(400);
/// ECJ's `PublicClassMustMatchFileName` problem id (`IProblem.TypeRelated + 325`).
const ECJ_PUBLIC_CLASS_MUST_MATCH_FILE_NAME: &str = "16777541";

/// True when `d` only exists because a snapshot's generated name is not its public type's:
/// ECJ requires `Foo.java` for `public class Foo`, and a snapshot named
/// `.openidea-diagnostics-<pid>-<serial>-Foo.java` fails that check while the file it stands
/// in for passes it. A mismatch whose type is not the real file's stem (`Foo.java` holding
/// `public class Bar`) is genuine and kept. The type is the name the finding underlines in
/// `doc` (the message is translated when jdtls runs in another locale), else the message's.
fn snapshot_file_name_artifact(path: &Path, language: &LanguageId, doc: &DocText, d: &Diagnostic) -> bool {
    if language.as_str() != "java" || d.code.as_deref() != Some(ECJ_PUBLIC_CLASS_MUST_MATCH_FILE_NAME) {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { return false };
    let (from, to) = (doc.byte_offset(d.range.start), doc.byte_offset(d.range.end));
    let underlined = doc.as_str().get(from..to).filter(|t| !t.is_empty());
    let named = underlined.or_else(|| {
        d.message.strip_prefix("The public type ").and_then(|m| m.strip_suffix(" must be defined in its own file"))
    });
    named == Some(stem)
}

impl LspManager {
    /// Checks a snapshot without publishing to Problems or changing the live document.
    pub async fn snapshot_diagnostics(
        &self,
        path: &Path,
        language: &LanguageId,
        text: &str,
        cancel: &CancellationToken,
    ) -> IdeResult<Vec<Diagnostic>> {
        let snapshot = scope::snapshot_path(path, "diagnostics")?;
        let diagnoses = |c: &ServerCaps| c.restriction.diagnostics();
        let targets = tokio::select! {
            r = self.snapshot_targets(path, language, "snapshot diagnostics", diagnoses) => r?,
            () = cancel.cancelled() => return Err(IdeError::cancelled()),
        };
        // The merge editor asks without opening the file, so nothing else would stop these.
        targets.iter().for_each(|t| self.stop_when_idle(&t.server));
        let doc = Arc::new(DocText::new(text));
        let mut result = Outcome::<Vec<_>>::new();
        let reports = targets.iter().map(|t| async {
            let mut opened = scope::TransientFiles::empty(self, t);
            let raw = if t.caps().has("diagnosticProvider") {
                opened.hold(&snapshot, language, text);
                self.pull_diagnostics(t, &opened.files[0].1, cancel, TIMEOUT).await
            } else {
                let receiver = opened.hold_for_diagnostics(&snapshot, language, text);
                wait_for_snapshot_publish(receiver, cancel).await
            };
            raw.map(|items| {
                let conv = convert::Conv::new(t.enc(), |_| Some(doc.clone()));
                let mut items =
                    items.into_iter().map(|d| convert::diagnostic(&conv, path, d, &t.server.name)).collect::<Vec<_>>();
                items.retain(|d| !snapshot_file_name_artifact(path, language, &doc, d));
                items
            })
        });
        for report in futures::future::join_all(reports).await {
            match report {
                Ok(items) => result.value.get_or_insert_with(Vec::new).extend(items),
                Err(error) => result.fail(error),
            }
        }
        if cancel.is_cancelled() {
            return Err(IdeError::cancelled());
        }
        result.finish(Vec::new())
    }

    /// Servers for a snapshot of `path`.
    async fn snapshot_targets(
        &self,
        path: &Path,
        language: &LanguageId,
        feature: &str,
        supports: impl Fn(&ServerCaps) -> bool,
    ) -> IdeResult<Vec<Target>> {
        let supports = |caps: &ServerCaps| caps.open_close && supports(caps);
        let servers = self.servers_for(language, path);
        for server in &servers {
            self.ensure_started(server);
        }
        let mut targets = self.ready_targets(&servers, supports).await;
        if targets.is_empty() {
            // A primary server can become unavailable while it initializes.
            let candidates = self.servers_for(language, path);
            if candidates.iter().any(|server| !servers.iter().any(|old| old.id == server.id)) {
                for server in &candidates {
                    self.ensure_started(server);
                }
                targets = self.ready_targets(&candidates, supports).await;
            }
        }
        if targets.is_empty() {
            return Err(unsupported(&servers, feature));
        }
        Ok(targets)
    }

    async fn pull_diagnostics(
        &self,
        t: &Target,
        uri: &lsp::Uri,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> IdeResult<Vec<lsp::Diagnostic>> {
        let params = json!({ "textDocument": { "uri": uri } });
        let deadline = tokio::time::Instant::now() + timeout;
        let left = || deadline.saturating_duration_since(tokio::time::Instant::now());
        let report: Value = loop {
            if cancel.is_cancelled() {
                return Err(IdeError::cancelled());
            }
            match self.call(t, "textDocument/diagnostic", params.clone(), Some(cancel), left()).await {
                // Parallel snapshot opens and closes can withdraw an in-flight pull
                // (ContentModified/ServerCancelled). Retry within the original deadline.
                Err(e)
                    if e.kind == ErrorKind::Cancelled
                        && !cancel.is_cancelled()
                        && left() > crate::STALE_RETRY_DELAY =>
                {
                    tokio::select! {
                        _ = tokio::time::sleep(crate::STALE_RETRY_DELAY) => {},
                        () = cancel.cancelled() => return Err(IdeError::cancelled()),
                    }
                }
                result => break result?,
            }
        };
        let items = report.get("items").cloned().unwrap_or(Value::Array(Vec::new()));
        serde_json::from_value(items).map_err(|e| {
            IdeError::new(ErrorKind::Protocol, format!("{}: bad textDocument/diagnostic report: {e}", t.server.name))
        })
    }
}

async fn wait_for_snapshot_publish(
    mut receiver: tokio::sync::watch::Receiver<Vec<lsp::Diagnostic>>,
    cancel: &CancellationToken,
) -> IdeResult<Vec<lsp::Diagnostic>> {
    let listen = async {
        if receiver.changed().await.is_ok() {
            while matches!(tokio::time::timeout(SETTLE, receiver.changed()).await, Ok(Ok(()))) {}
        }
    };
    tokio::select! {
        _ = tokio::time::timeout(TIMEOUT, listen) => Ok(receiver.borrow().clone()),
        () = cancel.cancelled() => Err(IdeError::cancelled()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_core::{Pos, Range, Severity};

    fn java_diagnostic(code: Option<&str>, message: &str) -> Diagnostic {
        Diagnostic {
            range: Range::point(Pos::new(0, 0)),
            severity: Severity::Error,
            message: message.to_owned(),
            source: None,
            code: code.map(str::to_owned),
            unnecessary: false,
            deprecated: false,
            server: None,
        }
    }

    #[test]
    fn a_snapshot_file_name_finding_for_the_real_stem_is_an_artifact() {
        let path = Path::new("/proj/src/main/java/com/example/Foo.java");
        let java = LanguageId::new("java");
        let d = java_diagnostic(Some("16777541"), "The public type Foo must be defined in its own file");
        assert!(snapshot_file_name_artifact(path, &java, &DocText::new(""), &d));
    }

    #[test]
    fn a_file_name_finding_for_another_type_is_genuine() {
        let path = Path::new("/proj/Foo.java");
        let java = LanguageId::new("java");
        let d = java_diagnostic(Some("16777541"), "The public type Bar must be defined in its own file");
        assert!(!snapshot_file_name_artifact(path, &java, &DocText::new(""), &d));
    }

    #[test]
    fn a_file_name_finding_of_a_non_java_snapshot_is_kept() {
        let path = Path::new("/proj/Foo.java");
        let kotlin = LanguageId::new("kotlin");
        let d = java_diagnostic(Some("16777541"), "The public type Foo must be defined in its own file");
        assert!(!snapshot_file_name_artifact(path, &kotlin, &DocText::new(""), &d));
    }

    #[test]
    fn a_java_finding_without_the_ecj_code_is_kept() {
        let path = Path::new("/proj/Foo.java");
        let java = LanguageId::new("java");
        let d = java_diagnostic(None, "The public type Foo must be defined in its own file");
        assert!(!snapshot_file_name_artifact(path, &java, &DocText::new(""), &d));
    }

    #[test]
    fn the_underlined_type_name_decides_whatever_the_message_language() {
        let path = Path::new("/proj/Foo.java");
        let java = LanguageId::new("java");
        let doc = DocText::new("public class Foo {}\npublic class Bar {}\n");
        let mut d = java_diagnostic(Some("16777541"), "公共类型 Foo 必须在它自己的文件中定义");
        d.range = Range::new(Pos::new(0, 13), Pos::new(0, 16));
        assert!(snapshot_file_name_artifact(path, &java, &doc, &d));
        d.range = Range::new(Pos::new(1, 13), Pos::new(1, 16));
        assert!(!snapshot_file_name_artifact(path, &java, &doc, &d));
    }
}
