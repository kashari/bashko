//! Language servers for the editor: hover, go to definition, name colours and problems.

use crate::Host;
use ide_command::command;
use ide_core::{DocId, IdeError, IdeResult, Location, Pos, Range, RequestId};
use ide_lsp::types::*;
use std::path::Path;

/// What the language server says about the name at `pos`.
#[command(trust = trusted_file)]
pub async fn lsp_mouse_hover(
    host: &Host,
    window: &str,
    request: RequestId,
    doc: DocId,
    pos: Pos,
) -> IdeResult<Option<Hover>> {
    let lsp = host.project(window)?.lsp.clone();
    let cancel = host.begin_request(request);
    let result = lsp.hover(doc, pos, cancel).await;
    host.end_request(request);
    result
}

#[command(trust = trusted_file)]
pub async fn lsp_goto(
    host: &Host,
    window: &str,
    doc: DocId,
    pos: Pos,
    kind: GotoKind,
    exact: Option<bool>,
) -> IdeResult<Vec<Location>> {
    let exact = exact.unwrap_or(false);
    if kind == GotoKind::Definition
        && let Some(uri) = is_revision_document(host, window, doc)
    {
        return revision_targets(host, window, &uri, pos, exact).await;
    }
    let project = host.project(window)?;
    // The servers hold a revision's text for this working document. A hover
    // answers from that text, its position mapped into it. A click puts the
    // working copy back first: the query and the jump describe the copy it
    // points at, not the text the servers were left holding.
    if kind == GotoKind::Definition
        && let Ok((path, _)) = project.documents.identity(doc)
        && project.lsp.is_swapped(&path)
    {
        if exact {
            project.lsp.restore_revision_path(&path, false, None);
        } else {
            return mapped_working_goto(&project, doc, &path, pos).await;
        }
    }
    let mut result = project.lsp.goto(doc, pos, kind).await;
    // An answer carries the lines of the text the servers hold per file — a
    // target's own file may sit on its revision's side in another panel's
    // session, so every target is reconciled with the text it came from.
    if let Ok(targets) = &mut result {
        reconcile_targets(&project, targets);
    }
    result
}

/// Whether `doc` is a Git revision's blob (a `git-revision:` document).
fn is_revision_document(host: &Host, window: &str, doc: DocId) -> Option<String> {
    let (path, _) = host.project(window).ok()?.documents.identity(doc).ok()?;
    let uri = path.to_string_lossy();
    uri.starts_with("git-revision:").then(|| uri.into_owned())
}

/// Navigates inside a Git revision's blob. Exact when the servers already hold
/// the revision's text, or when the gesture is exact (a click, which flips them
/// to it); a hover never flips — it maps its position into whatever text the
/// servers hold, and stays silent where the mapping cannot stand in for a
/// difference word the working copy lacks.
async fn revision_targets(host: &Host, window: &str, uri: &str, pos: Pos, exact: bool) -> IdeResult<Vec<Location>> {
    let project = host.project(window)?;
    let path = crate::ops::vcs::revision_blob_path(uri)?;
    // The pane that sent this request already holds the blob's text as an open
    // document (`is_revision_document` resolved its DocId), so reading it here
    // is free and is exactly the text the pane shows — it moves with the pane's
    // text, with nothing to invalidate. No document, no answer: the pane is
    // what asks, and the pane is a document.
    let Some(head) = project.documents.text_of(std::path::Path::new(uri)).filter(|t| !t.is_empty()) else {
        return Ok(Vec::new());
    };
    // Without a working copy there is nothing to swap and nothing to map onto.
    let Some(working_doc) = project.documents.by_path(&path) else {
        return Ok(Vec::new());
    };
    let working = working_text(&project, &path);

    // A left session is active: the servers hold the revision's text, so hover
    // and click both answer natively (the ensure-swap is a no-op).
    if project.lsp.is_swapped(&path) {
        let mut targets = project.lsp.revision_definition(working_doc, &head, pos).await?;
        reconcile_targets(&project, &mut targets);
        // A click lands the editor on the working copy, so the servers go back
        // with it before anything else is analysed: a held revision poisons
        // the diagnostics of every file that references this one. A click
        // without an answer goes back too: it stays on the diff.
        if exact {
            project.lsp.restore_revision_path(&path, false, None);
        }
        return Ok(targets);
    }

    // The servers hold the working copy. A click flips them only when the
    // clicked line differs from the other side's — that difference is what the
    // working copy cannot answer, and the flip re-analyses the whole file. A
    // line both texts share is asked where it already is: in the working copy,
    // at the position the diff maps it to.
    let shared = working.as_deref().and_then(|w| shared_position(&head, w, pos));
    if exact && shared.is_none() {
        let mut targets = project.lsp.revision_definition(working_doc, &head, pos).await?;
        reconcile_targets(&project, &mut targets);
        // The flip exists only to answer this click. With targets in hand the
        // editor leaves the diff for the working copy, so the servers follow
        // it back at once — the same tab would otherwise be analysed against
        // the revision's text it does not show. A click without an answer
        // goes back too: it stays on the diff, and a held revision poisons
        // the diagnostics of every file that references this one.
        project.lsp.restore_revision_path(&path, false, None);
        return Ok(targets);
    }

    // A hover on a differing line stays silent.
    let Some(mapped) = shared else { return Ok(Vec::new()) };
    if exact {
        let mut targets = project.lsp.goto_with(working_doc, mapped, GotoKind::Definition, false).await?;
        reconcile_targets(&project, &mut targets);
        return Ok(targets);
    }
    let Some(word) = word_at(&head, pos) else { return Ok(Vec::new()) };
    let mapped_line = mapped.line;
    let line = head.lines().nth(pos.line as usize).unwrap_or("");
    let Some(col) = identifier_col(line, &word, pos.col) else {
        // The word is not in the working copy's line: a difference the mapping
        // cannot stand in for. The hover stays silent rather than flipping the
        // servers for an unintended gesture.
        return Ok(Vec::new());
    };
    // Answered against the working copy: already working-copy coordinates.
    let mut targets =
        project.lsp.goto_with(working_doc, Pos { line: mapped_line, col }, GotoKind::Definition, false).await?;
    reconcile_targets(&project, &mut targets);
    Ok(targets)
}

/// Answers a hover while the servers hold a revision's text for `path`: the
/// working position maps into that text instead of putting the working copy
/// back mid-query. Each target's line is translated through its own file's
/// diff for display.
async fn mapped_working_goto(project: &crate::Project, doc: DocId, path: &Path, pos: Pos) -> IdeResult<Vec<Location>> {
    let Some((head, working)) = project.lsp.swapped_texts(path) else {
        // The state changed under us (a restore slipped in): a hover may miss.
        return Ok(Vec::new());
    };
    let Some(word) = word_at(&working, pos) else { return Ok(Vec::new()) };
    let map = LineMap::new(&working, &head);
    let mapped_line = map.map(pos.line);
    let line = head.split_inclusive('\n').nth(mapped_line as usize).unwrap_or("");
    let Some(col) = identifier_col(line, &word, pos.col) else {
        // The word is not in the revision's line: a difference the mapping
        // cannot stand in for. The hover stays silent rather than flipping.
        return Ok(Vec::new());
    };
    let mut targets = project.lsp.goto_with(doc, Pos { line: mapped_line, col }, GotoKind::Definition, false).await?;
    reconcile_targets(project, &mut targets);
    Ok(targets)
}

/// The editor opens the working copy of every target, while a server answers
/// in the text it holds for that file — its revision's when a diff panel's
/// session swapped it (this click's or another panel's). Each target checks
/// its own file and translates its line through that file's diff; a file the
/// servers hold on the working copy already carries working-copy lines.
fn reconcile_targets(project: &crate::Project, targets: &mut [Location]) {
    for target in targets.iter_mut() {
        let path: &Path = target.path.as_ref();
        if !project.lsp.is_swapped(path) {
            continue;
        }
        let Some((held, working)) = project.lsp.swapped_texts(path) else { continue };
        LineMap::new(&held, &working).map_range(&held, &mut target.range);
    }
}

/// The working copy's text of `path`: the open document's (unsaved edits
/// included), else the file on disk.
fn working_text(project: &crate::Project, path: &Path) -> Option<String> {
    project
        .documents
        .text_of(path)
        .or_else(|| std::fs::read(path).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

/// Only an equal diff run has a counterpart for this line. `str::lines`
/// excludes LF and CRLF, preserving all other bytes and the UTF-16 column.
fn shared_position(revision: &str, working: &str, pos: Pos) -> Option<Pos> {
    let map = LineMap::new(revision, working);
    let line = pos.line as usize;
    let op = map.ops.iter().find(|op| op.old_range().contains(&line))?;
    (op.tag() == similar::DiffTag::Equal)
        .then(|| Pos::new((op.new_range().start + (line - op.old_range().start)) as u32, pos.col))
}

/// The identifier containing `pos` in `text`. `pos.col` is a UTF-16 column,
/// the convention the frontend sends (CodeMirror offsets are UTF-16 too).
fn word_at(text: &str, pos: Pos) -> Option<String> {
    let line = text.split_inclusive('\n').nth(pos.line as usize)?;
    let chars: Vec<char> = line.chars().collect();
    let mut units = 0u32;
    let mut caret = chars.len();
    for (i, ch) in chars.iter().enumerate() {
        if units >= pos.col {
            caret = i;
            break;
        }
        units += ch.len_utf16() as u32;
    }
    // The caret may sit on the character right after a word: the word ending
    // there still counts, punctuation does not.
    let mut at = caret;
    if at >= chars.len() || !is_ident(chars[at]) {
        if at == 0 || !is_ident(chars[at - 1]) {
            return None;
        }
        at -= 1;
    }
    let mut start = at;
    while start > 0 && is_ident(chars[start - 1]) {
        start -= 1;
    }
    let mut end = at + 1;
    while end < chars.len() && is_ident(chars[end]) {
        end += 1;
    }
    Some(chars[start..end].iter().collect())
}

/// The UTF-16 column of the whole-identifier occurrence of `word` in `line`
/// nearest to `near`; `None` when the word is not there.
fn identifier_col(line: &str, word: &str, near: u32) -> Option<u32> {
    if word.is_empty() {
        return None;
    }
    let mut best: Option<(u32, u32)> = None;
    let mut from = 0;
    while from < line.len() {
        let Some(rel) = line[from..].find(word) else { break };
        let s = from + rel;
        let e = s + word.len();
        let before = line[..s].chars().next_back();
        let after = line.get(e..).and_then(|t| t.chars().next());
        if before.is_none_or(|c| !is_ident(c)) && after.is_none_or(|c| !is_ident(c)) {
            let col: u32 = line[..s].chars().map(|c| c.len_utf16() as u32).sum();
            if best.is_none_or(|(d, _)| col.abs_diff(near) < d) {
                best = Some((col.abs_diff(near), col));
            }
        }
        // Advance one character: `s + 1` could land inside a multi-byte char.
        from = match line[s..].chars().next() {
            Some(c) => s + c.len_utf8(),
            None => break,
        };
    }
    best.map(|(_, col)| col)
}

/// One diff of two texts: maps a line of `from` onto `to`. Built once per
/// request and reused for every line it maps, so answering several targets
/// does not re-run the diff per target.
struct LineMap {
    to: Vec<String>,
    ops: Vec<similar::DiffOp>,
}

impl LineMap {
    fn new(from: &str, to: &str) -> Self {
        let from: Vec<String> = from.lines().map(str::to_owned).collect();
        let to: Vec<String> = to.lines().map(str::to_owned).collect();
        let ops = similar::capture_diff_slices(similar::Algorithm::Myers, &from, &to);
        Self { to, ops }
    }

    /// The line of `to` that corresponds to 0-based `line` of `from`. A line
    /// that only `from` has lands on the line that replaced it.
    fn map(&self, line: u32) -> u32 {
        let target = line as usize;
        let (mut o, mut n) = (0usize, 0usize);
        for op in &self.ops {
            let (old_len, new_len) = (op.old_range().len(), op.new_range().len());
            if target < o + old_len {
                let offset = target - o;
                let mapped = if op.tag() == similar::DiffTag::Equal {
                    n + offset
                } else {
                    n + offset.min(new_len.saturating_sub(1))
                };
                return mapped.min(self.to.len().saturating_sub(1)) as u32;
            }
            o += old_len;
            n += new_len;
        }
        self.to.len().saturating_sub(1) as u32
    }
}

impl LineMap {
    /// Refine only nearby, unambiguous replacements. A deletion has no
    /// replacement rows, so the following equal row is never a candidate.
    fn replacement(&self, revision: &str, range: Range, anchor: u32) -> Option<Pos> {
        let pos = range.start;
        let op = self.ops.iter().find(|op| op.old_range().contains(&(pos.line as usize)))?;
        if op.tag() != similar::DiffTag::Replace || range.end.line != pos.line {
            return None;
        }
        let word = word_at(revision, pos)?;
        if range.end.col != pos.col + word.encode_utf16().count() as u32 {
            return None;
        }
        let old = op.old_range();
        let source = unique_identifier(revision.lines().skip(old.start).take(old.len()), &word)?;
        if source.line + old.start as u32 != pos.line || source.col != pos.col {
            return None;
        }
        let new = op.new_range();
        let mut target = unique_identifier(self.to[new.clone()].iter().map(String::as_str), &word)?;
        target.line += new.start as u32;
        // A large rewrite can contain an unrelated occurrence far from this hit.
        (target.line.abs_diff(anchor) <= 3).then_some(target)
    }

    fn map_range(&self, revision: &str, range: &mut Range) {
        let anchor = self.map(range.start.line);
        if let Some(pos) = self.replacement(revision, *range, anchor) {
            let width = range.end.col - range.start.col;
            *range = Range::new(pos, Pos::new(pos.line, pos.col + width));
            return;
        }
        let delta = i64::from(anchor) - i64::from(range.start.line);
        range.start.line = anchor;
        range.end.line = (i64::from(range.end.line) + delta).max(0) as u32;
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A single whole identifier in a changed segment. Repeated occurrences
/// (even on one line) do not establish a correspondence.
fn unique_identifier<'a>(lines: impl Iterator<Item = &'a str>, word: &str) -> Option<Pos> {
    let mut found = None;
    let ident = |c| is_ident(c) || c == '$';
    for (line, text) in lines.enumerate() {
        for (at, _) in text.match_indices(word) {
            if text[..at].chars().next_back().is_some_and(ident)
                || text[at + word.len()..].chars().next().is_some_and(ident)
            {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(Pos::new(line as u32, text[..at].encode_utf16().count() as u32));
        }
    }
    found
}

pub(super) async fn virtual_document_content(
    host: &Host,
    window: &str,
    uri: &str,
) -> IdeResult<ide_lsp::VirtualDocumentContent> {
    if uri.starts_with("git-revision:") {
        let document = crate::ops::vcs::revision_virtual_document(host, window, uri, None).await?;
        return Ok(ide_lsp::VirtualDocumentContent { document, provider: None });
    }
    host.project(window)?.lsp.virtual_document_with_provider(uri).await
}

/// Contents of a read-only language-server document, including JDT library
/// classes and disk class files. Cached per project.
#[command(trust = trusted)]
pub async fn lsp_virtual_document(host: &Host, window: &str, uri: String) -> IdeResult<VirtualDocument> {
    virtual_document_content(host, window, &uri).await.map(|content| content.document)
}

#[command(trust = trusted_file)]
pub async fn lsp_document_highlights(host: &Host, window: &str, doc: DocId, pos: Pos) -> IdeResult<Vec<Highlight>> {
    host.project(window)?.lsp.document_highlights(doc, pos).await
}

#[command(trust = trusted)]
pub async fn lsp_workspace_symbols(
    host: &Host,
    window: &str,
    request: RequestId,
    query: String,
) -> IdeResult<Vec<WorkspaceSymbol>> {
    let lsp = host.project(window)?.lsp.clone();
    let cancel = host.begin_request(request);
    let result = lsp.workspace_symbols(&query, cancel).await;
    host.end_request(request);
    result
}

#[command(trust = trusted)]
pub async fn lsp_snapshot_diagnostics(
    host: &Host,
    window: &str,
    path: std::path::PathBuf,
    text: String,
    request: RequestId,
) -> IdeResult<Vec<ide_core::Diagnostic>> {
    let project = host.project(window)?;
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(IdeError::invalid("a text snapshot requires a file path"));
    }
    if text.len() as u64 > project.documents.max_code_insight_bytes() {
        return Ok(Vec::new());
    }
    let language = project.documents.language_of(&path, text.lines().next()).language;
    let cancel = host.begin_project_read_request(window, request);
    let result = project.lsp.snapshot_diagnostics(&path, &language, &text, &cancel).await;
    host.end_request(request);
    result
}

/// Puts the working copy back on `path`'s servers when a revision pane goes away, so the pane's session never outlives it (a file nobody else has open closes with the pane and needs no restore).
#[command(trust = trusted)]
pub fn lsp_restore_revision(host: &Host, window: &str, path: String) -> IdeResult<bool> {
    let project = host.project(window)?;
    Ok(project.lsp.restore_revision_path(std::path::Path::new(&path), false, None))
}

#[command(trust = trusted_file)]
pub async fn lsp_semantic_tokens(host: &Host, window: &str, doc: DocId) -> IdeResult<Option<SemanticTokens>> {
    // A revision pane's colours would need the server's revision token request;
    // until it exists, no tokens is the honest answer (not an error).
    if is_revision_document(host, window, doc).is_some() {
        return Ok(None);
    }
    host.project(window)?.lsp.semantic_tokens(doc).await
}

/// The semantic tokens of `range`, for a document whose `lsp_semantic_tokens` answer came back
/// `by_range` (a file too large for the server's whole-file answer); cancellable while scrolling.
#[command(trust = trusted_file)]
pub async fn lsp_semantic_tokens_range(
    host: &Host,
    window: &str,
    request: RequestId,
    doc: DocId,
    range: Range,
) -> IdeResult<Option<SemanticTokens>> {
    let lsp = host.project(window)?.lsp.clone();
    let cancel = host.begin_request(request);
    let result = tokio::select! {
        r = lsp.semantic_tokens_range(doc, range, cancel.clone()) => r,
        _ = cancel.cancelled() => Err(IdeError::cancelled()),
    };
    host.end_request(request);
    result
}

#[command(trust = always)]
pub fn lsp_servers(host: &Host, window: &str) -> IdeResult<Vec<ServerInfo>> {
    Ok(host.project(window)?.lsp.servers())
}

/// Re-emits the language servers' current diagnostics (the UI loaded after they arrived).
#[command(trust = always)]
pub fn lsp_resend_diagnostics(host: &Host, window: &str) -> IdeResult<()> {
    host.project(window)?.lsp.resend_diagnostics();
    Ok(())
}

ide_command::domain!(
    lsp:
    lsp_document_highlights,
    lsp_goto,
    lsp_mouse_hover,
    lsp_resend_diagnostics,
    lsp_restore_revision,
    lsp_semantic_tokens,
    lsp_semantic_tokens_range,
    lsp_servers,
    lsp_snapshot_diagnostics,
    lsp_virtual_document,
    lsp_workspace_symbols,
);
