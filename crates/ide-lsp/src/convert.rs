//! `lsp-types` ⇄ IDE type mapping, including position-encoding conversion.

use crate::text::{DocText, Encoding, convert_offsets};
use crate::types::*;
use crate::uri::uri_target;
use ide_core::{Diagnostic, Location, OutlineItem, Pos, Range, Severity, SymbolKind};
use lsp_types as lsp;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) type Lookup<'a> = Box<dyn Fn(&Path) -> Option<Arc<DocText>> + Send + Sync + 'a>;

/// Converts server positions to IDE coordinates. For UTF-16 servers this is
/// the identity; otherwise line text comes from open documents or disk.
type MapVersion<'a> = Box<dyn Fn(&Path, i32) -> i32 + Send + Sync + 'a>;

pub(crate) struct Conv<'a> {
    pub enc: Encoding,
    map_version: Option<MapVersion<'a>>,
    lookup: Lookup<'a>,
    cache: Mutex<HashMap<PathBuf, Option<Arc<DocText>>>>,
}

impl<'a> Conv<'a> {
    pub fn new(enc: Encoding, lookup: impl Fn(&Path) -> Option<Arc<DocText>> + Send + Sync + 'a) -> Self {
        Self { enc, lookup: Box::new(lookup), cache: Mutex::new(HashMap::new()), map_version: None }
    }

    /// Maps a version the servers hold for `path` to the editor's own, since a
    /// revision swap moves the servers' counter away from the editor's.
    pub(crate) fn with_versions(mut self, version: impl Fn(&Path, i32) -> i32 + Send + Sync + 'a) -> Self {
        self.map_version = Some(Box::new(version));
        self
    }

    #[cfg(test)]
    pub fn utf16() -> Conv<'static> {
        Conv::new(Encoding::Utf16, |_| None)
    }

    fn text(&self, path: &Path) -> Option<Arc<DocText>> {
        // A hit is the common case (`pos` runs for every token, diagnostic and edit), so look
        // it up by borrowed key rather than allocating one. The lookup and file read of a miss
        // run outside the lock: they can be slow and lookup takes locks of its own.
        let cached = self.cache.lock().get(path).cloned();
        if let Some(cached) = cached {
            return cached;
        }
        let text =
            (self.lookup)(path).or_else(|| std::fs::read_to_string(path).ok().map(|t| Arc::new(DocText::new(&t))));
        self.cache.lock().entry(path.to_owned()).or_insert(text).clone()
    }

    pub fn pos(&self, path: &Path, p: lsp::Position) -> Pos {
        if self.enc == Encoding::Utf16 {
            return Pos::new(p.line, p.character);
        }
        match self.text(path) {
            Some(text) => text.lsp_to_ide(self.enc, p),
            None => Pos::new(p.line, p.character),
        }
    }

    pub fn range(&self, path: &Path, r: lsp::Range) -> Range {
        Range::new(self.pos(path, r.start), self.pos(path, r.end))
    }

    /// Non-`file:` targets (library classes from `jdt://` and the like) are
    /// kept as virtual locations rather than dropped.
    pub fn location(&self, loc: &lsp::Location) -> Option<Location> {
        let (path, uri) = uri_target(loc.uri.as_str());
        let range = self.range(&path, loc.range);
        Some(Location { path: path.into(), range, uri })
    }
}

/// IDE → server for positions inside an open document.
pub(crate) fn lsp_range(text: &DocText, enc: Encoding, r: Range) -> lsp::Range {
    lsp::Range::new(text.ide_to_lsp(enc, r.start), text.ide_to_lsp(enc, r.end))
}

/// Saturates the `line` and `character` of each position in a server's message to `u32`, the type
/// they are read into, where one out of range rejects the whole message. bash-language-server
/// formats a file up to `Number.MAX_VALUE` (a float on the wire); applying an edit clamps a
/// position past the end of the text.
pub(crate) fn clamp_positions(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(clamp_positions),
        Value::Object(fields) => {
            if fields.contains_key("line") && fields.contains_key("character") {
                for key in ["line", "character"] {
                    if let Some(number) = fields.get_mut(key) {
                        saturate(number);
                    }
                }
            }
            for (key, value) in fields.iter_mut() {
                // Opaque payloads must survive resolve/execute round trips unchanged.
                if !matches!(key.as_str(), "data" | "arguments") {
                    clamp_positions(value);
                }
            }
        }
        _ => {}
    }
}

/// Makes a number that isn't a `u32` one: saturated, without its fraction.
fn saturate(number: &mut Value) {
    let Some(n) = number.as_f64() else { return };
    let saturated = n.clamp(0.0, f64::from(u32::MAX)) as u32;
    if number.as_u64() != Some(u64::from(saturated)) {
        *number = saturated.into();
    }
}

// ---------------------------------------------------------------- kinds

pub fn symbol_kind(k: lsp::SymbolKind) -> SymbolKind {
    use lsp::SymbolKind as L;
    match k {
        L::FILE => SymbolKind::File,
        L::MODULE => SymbolKind::Module,
        L::NAMESPACE => SymbolKind::Namespace,
        L::PACKAGE => SymbolKind::Package,
        L::CLASS => SymbolKind::Class,
        L::METHOD => SymbolKind::Method,
        L::PROPERTY => SymbolKind::Property,
        L::FIELD => SymbolKind::Field,
        L::CONSTRUCTOR => SymbolKind::Constructor,
        L::ENUM => SymbolKind::Enum,
        L::INTERFACE => SymbolKind::Interface,
        L::FUNCTION => SymbolKind::Function,
        L::VARIABLE | L::ARRAY | L::OBJECT => SymbolKind::Variable,
        L::CONSTANT | L::STRING | L::NUMBER | L::BOOLEAN | L::NULL => SymbolKind::Constant,
        L::KEY => SymbolKind::Key,
        L::ENUM_MEMBER => SymbolKind::EnumMember,
        L::STRUCT => SymbolKind::Struct,
        L::EVENT => SymbolKind::Event,
        L::OPERATOR => SymbolKind::Operator,
        L::TYPE_PARAMETER => SymbolKind::TypeParameter,
        _ => SymbolKind::Unknown,
    }
}

// ---------------------------------------------------------------- markup

pub(crate) fn markup_content(m: lsp::MarkupContent) -> Markup {
    let kind = match m.kind {
        lsp::MarkupKind::Markdown => "markdown",
        lsp::MarkupKind::PlainText => "plaintext",
    };
    Markup { kind: kind.into(), value: m.value }
}

fn marked_string(m: lsp::MarkedString) -> String {
    match m {
        lsp::MarkedString::String(s) => s,
        lsp::MarkedString::LanguageString(ls) => format!("```{}\n{}\n```", ls.language, ls.value),
    }
}

pub fn hover(conv: &Conv, path: &Path, h: lsp::Hover) -> Option<Hover> {
    let contents = match h.contents {
        lsp::HoverContents::Scalar(m) => Markup { kind: "markdown".into(), value: marked_string(m) },
        lsp::HoverContents::Array(ms) => Markup {
            kind: "markdown".into(),
            value: ms.into_iter().map(marked_string).filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n\n"),
        },
        lsp::HoverContents::Markup(m) => markup_content(m),
    };
    if contents.value.trim().is_empty() {
        return None;
    }
    Some(Hover { contents, range: h.range.map(|r| conv.range(path, r)) })
}

// ---------------------------------------------------------------- navigation

pub(crate) fn goto_response(conv: &Conv, r: lsp::GotoDefinitionResponse) -> Vec<Location> {
    let mut out: Vec<Location> = match r {
        lsp::GotoDefinitionResponse::Scalar(l) => conv.location(&l).into_iter().collect(),
        lsp::GotoDefinitionResponse::Array(ls) => ls.iter().filter_map(|l| conv.location(l)).collect(),
        lsp::GotoDefinitionResponse::Link(links) => links
            .into_iter()
            .filter_map(|l| conv.location(&lsp::Location::new(l.target_uri, l.target_selection_range)))
            .collect(),
    };
    dedup_locations(&mut out);
    out
}

/// Canonicalizes ordinary file locations for project membership and collapses aliases. Roslyn's
/// generated metadata sources keep their spelling so Roslyn recognizes them when opened.
pub(crate) fn dedup_locations(v: &mut Vec<Location>) {
    let mut canonical = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    v.retain_mut(|location| {
        let mut key = location.clone();
        if location.uri.is_none() {
            let real =
                canonical.entry(location.path.clone()).or_insert_with(|| ide_core::canonicalize(&location.path).ok());
            if let Some(real) = real {
                key.path = real.clone().into();
                if !roslyn_metadata_source(&location.path) || !roslyn_metadata_source(real) {
                    location.path = key.path.clone();
                }
            }
        }
        seen.insert(key)
    });
}

fn roslyn_metadata_source(path: &Path) -> bool {
    path.ancestors().skip(1).any(|dir| {
        dir.parent().and_then(Path::file_name).is_some_and(|name| name == "MetadataAsSource")
            && dir
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
    })
}

pub fn highlight(conv: &Conv, path: &Path, h: lsp::DocumentHighlight) -> Highlight {
    let kind = match h.kind {
        Some(lsp::DocumentHighlightKind::READ) => HighlightKind::Read,
        Some(lsp::DocumentHighlightKind::WRITE) => HighlightKind::Write,
        _ => HighlightKind::Text,
    };
    Highlight { range: conv.range(path, h.range), kind }
}

pub fn document_symbols(conv: &Conv, path: &Path, r: lsp::DocumentSymbolResponse) -> Vec<OutlineItem> {
    match r {
        lsp::DocumentSymbolResponse::Nested(syms) => syms.into_iter().map(|s| document_symbol(conv, path, s)).collect(),
        lsp::DocumentSymbolResponse::Flat(syms) => {
            let mut flat: Vec<OutlineItem> = syms
                .into_iter()
                .filter(|s| uri_target(s.location.uri.as_str()).0 == path)
                .map(|s| {
                    let range = conv.range(path, s.location.range);
                    OutlineItem {
                        name: s.name,
                        detail: s.container_name,
                        kind: symbol_kind(s.kind),
                        range,
                        selection_range: range,
                        children: Vec::new(),
                        visibility: None,
                        implements: None,
                        self_type: None,
                        flavor: None,
                    }
                })
                .collect();
            // Containers first: by start, then larger extent first.
            flat.sort_by(|a, b| a.range.start.cmp(&b.range.start).then(b.range.end.cmp(&a.range.end)));
            nest(flat)
        }
    }
}

fn document_symbol(conv: &Conv, path: &Path, s: lsp::DocumentSymbol) -> OutlineItem {
    OutlineItem {
        name: s.name,
        detail: s.detail.filter(|d| !d.is_empty()),
        kind: symbol_kind(s.kind),
        range: conv.range(path, s.range),
        selection_range: conv.range(path, s.selection_range),
        children: s.children.unwrap_or_default().into_iter().map(|c| document_symbol(conv, path, c)).collect(),
        visibility: None,
        implements: None,
        self_type: None,
        flavor: None,
    }
}

/// Builds a tree from flat items sorted by (start asc, end desc) using range containment.
fn nest(sorted: Vec<OutlineItem>) -> Vec<OutlineItem> {
    fn contains(outer: &Range, inner: &Range) -> bool {
        outer.start <= inner.start && inner.end <= outer.end && outer != inner
    }
    let mut roots: Vec<OutlineItem> = Vec::new();
    let mut stack: Vec<OutlineItem> = Vec::new();
    for item in sorted {
        while let Some(top) = stack.last() {
            if contains(&top.range, &item.range) {
                break;
            }
            let done = stack.pop().expect("non-empty");
            match stack.last_mut() {
                Some(parent) => parent.children.push(done),
                None => roots.push(done),
            }
        }
        stack.push(item);
    }
    while let Some(done) = stack.pop() {
        match stack.last_mut() {
            Some(parent) => parent.children.push(done),
            None => roots.push(done),
        }
    }
    roots
}

pub fn workspace_symbols(conv: &Conv, r: lsp::WorkspaceSymbolResponse) -> Vec<WorkspaceSymbol> {
    match r {
        lsp::WorkspaceSymbolResponse::Flat(syms) => syms
            .into_iter()
            .filter_map(|s| {
                Some(WorkspaceSymbol {
                    location: conv.location(&s.location)?,
                    name: s.name,
                    kind: symbol_kind(s.kind),
                    container: s.container_name,
                })
            })
            .collect(),
        lsp::WorkspaceSymbolResponse::Nested(syms) => syms
            .into_iter()
            .filter_map(|s| {
                let location = match s.location {
                    lsp::OneOf::Left(l) => conv.location(&l)?,
                    lsp::OneOf::Right(w) => {
                        let (path, uri) = uri_target(w.uri.as_str());
                        Location { path: path.into(), range: Range::default(), uri }
                    }
                };
                Some(WorkspaceSymbol { name: s.name, kind: symbol_kind(s.kind), container: s.container_name, location })
            })
            .collect(),
    }
}

// ---------------------------------------------------------------- decorations

/// Decodes relative semantic token data into absolute UTF-16 quintuples, sorted by position.
/// Deltas are read as signed because some servers (JDT LS) emit tokens out of order; tokens that
/// land before the document start are dropped and exact duplicates removed.
pub(crate) fn decode_semantic_tokens(data: &[i64], enc: Encoding, text: Option<&DocText>) -> Vec<u32> {
    let mut out: Vec<[u32; 5]> = Vec::with_capacity(data.len() / 5);
    let (mut line, mut start) = (0i64, 0i64);
    for &[dl, ds, len, ty, mods] in data.as_chunks::<5>().0 {
        if dl == 0 {
            start = start.saturating_add(ds);
        } else {
            line = line.saturating_add(dl);
            start = ds;
        }
        let (Ok(line), Ok(start), Ok(len)) = (u32::try_from(line), u32::try_from(start), u32::try_from(len)) else {
            continue;
        };
        let (col, len16) = match (enc, text) {
            (Encoding::Utf16, _) | (_, None) => (start, len),
            (_, Some(t)) => {
                let (a, b) = convert_offsets(t.line(line as usize), start as usize, start as usize + len as usize, enc);
                (a, b - a)
            }
        };
        out.push([line, col, len16, ty as u32, mods as u32]);
    }
    out.sort_by_key(|t| (t[0], t[1]));
    out.dedup();
    out.into_flattened()
}

/// Applies a `SemanticTokensDelta`'s `edits` to the raw (relative) data they were computed
/// from. `None` when an edit is malformed, overlaps another or falls outside `base`.
pub(crate) fn apply_semantic_token_edits(base: &[i64], edits: &[Value]) -> Option<Vec<i64>> {
    let mut parsed = Vec::with_capacity(edits.len());
    for edit in edits {
        let start = usize::try_from(edit.get("start")?.as_u64()?).ok()?;
        let delete = usize::try_from(edit.get("deleteCount")?.as_u64()?).ok()?;
        let data = match edit.get("data") {
            None | Some(Value::Null) => &[][..],
            Some(Value::Array(a)) => a.as_slice(),
            Some(_) => return None,
        };
        parsed.push((start, delete, data));
    }
    parsed.sort_by_key(|&(start, ..)| start);
    let inserted: usize = parsed.iter().map(|(_, _, d)| d.len()).sum();
    let mut out = Vec::with_capacity(base.len() + inserted);
    let mut at = 0;
    for (start, delete, data) in parsed {
        if start < at || start.checked_add(delete)? > base.len() {
            return None;
        }
        out.extend_from_slice(&base[at..start]);
        for n in data {
            out.push(n.as_i64()?);
        }
        at = start + delete;
    }
    out.extend_from_slice(&base[at..]);
    Some(out)
}

// ---------------------------------------------------------------- diagnostics

pub(crate) fn diagnostic(conv: &Conv, path: &Path, d: lsp::Diagnostic, server_name: &str) -> Diagnostic {
    let severity = match d.severity {
        Some(lsp::DiagnosticSeverity::WARNING) => Severity::Warning,
        Some(lsp::DiagnosticSeverity::INFORMATION) => Severity::Info,
        Some(lsp::DiagnosticSeverity::HINT) => Severity::Hint,
        _ => Severity::Error,
    };
    let tags = d.tags.unwrap_or_default();
    // svelte-language-server reports an unused selector without the tag; IDEA greys it as unused code.
    let unused_selector = d.source.as_deref() == Some("svelte")
        && matches!(&d.code, Some(lsp::NumberOrString::String(c)) if c == "css_unused_selector" || c == "css-unused-selector");
    Diagnostic {
        range: conv.range(path, d.range),
        severity,
        message: d.message,
        source: Some(d.source.unwrap_or_else(|| server_name.to_owned())),
        code: d.code.map(|c| match c {
            lsp::NumberOrString::Number(n) => n.to_string(),
            lsp::NumberOrString::String(s) => s,
        }),
        unnecessary: unused_selector || tags.contains(&lsp::DiagnosticTag::UNNECESSARY),
        deprecated: tags.contains(&lsp::DiagnosticTag::DEPRECATED),
        server: Some(server_name.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn positions_are_saturated_to_u32_and_nothing_else_changes() {
        let mut value = json!({
            "range": { "start": { "line": -1, "character": 2.5 }, "end": { "line": f64::MAX, "character": 7 } },
            "position": { "line": 4_294_967_296_u64, "character": 3 },
            "foldingRange": { "startLine": 1e10, "endLine": 2 },
            "data": { "line": -1, "character": 0.5 },
        });
        clamp_positions(&mut value);
        assert_eq!(
            value,
            json!({
                "range": { "start": { "line": 0, "character": 2 }, "end": { "line": u32::MAX, "character": 7 } },
                "position": { "line": u32::MAX, "character": 3 },
                "foldingRange": { "startLine": 1e10, "endLine": 2 },
                "data": { "line": -1, "character": 0.5 },
            })
        );
    }

    fn p(l: u32, c: u32) -> Pos {
        Pos::new(l, c)
    }

    #[test]
    fn hover_normalisation() {
        let conv = Conv::utf16();
        let h: lsp::Hover = serde_json::from_value(json!({
            "contents": [ "plain *md*", { "language": "rust", "value": "fn f()" } ]
        }))
        .unwrap();
        let h = hover(&conv, Path::new("/a"), h).unwrap();
        assert_eq!(h.contents.kind, "markdown");
        assert_eq!(h.contents.value, "plain *md*\n\n```rust\nfn f()\n```");
        let empty: lsp::Hover =
            serde_json::from_value(json!({ "contents": { "kind": "markdown", "value": " " } })).unwrap();
        assert!(hover(&conv, Path::new("/a"), empty).is_none());
    }

    #[test]
    fn location_links_use_target_selection_range() {
        let conv = Conv::utf16();
        let r: lsp::GotoDefinitionResponse = serde_json::from_value(json!([{
            "targetUri": "file:///x/a.rs",
            "targetRange": {"start": {"line": 1, "character": 0}, "end": {"line": 5, "character": 1}},
            "targetSelectionRange": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 7}}
        }]))
        .unwrap();
        let locs = goto_response(&conv, r);
        assert_eq!(locs.len(), 1);
        assert_eq!(locs[0].range, Range::new(p(1, 3), p(1, 7)));
        assert_eq!(locs[0].path, PathBuf::from("/x/a.rs"));
    }

    #[test]
    fn flat_symbols_nest_by_range() {
        let conv = Conv::utf16();
        let sym = |name: &str, kind: u32, l0: u32, l1: u32| {
            json!({ "name": name, "kind": kind, "location": { "uri": "file:///a.ts",
                "range": {"start": {"line": l0, "character": 0}, "end": {"line": l1, "character": 0}} } })
        };
        let r: lsp::DocumentSymbolResponse = serde_json::from_value(json!([
            sym("m", 6, 2, 3),
            sym("C", 5, 1, 9),
            sym("f", 12, 10, 12),
            sym("n", 6, 4, 5)
        ]))
        .unwrap();
        let out = document_symbols(&conv, Path::new("/a.ts"), r);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "C");
        assert_eq!(out[0].kind, SymbolKind::Class);
        assert_eq!(out[0].children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["m", "n"]);
        assert_eq!(out[1].name, "f");
    }

    #[test]
    fn semantic_token_decoding() {
        let data: [i64; 15] = [1, 2, 3, 0, 1, 0, 5, 2, 1, 0, 2, 0, 4, 2, 3];
        let out = decode_semantic_tokens(&data, Encoding::Utf16, None);
        assert_eq!(out, vec![1, 2, 3, 0, 1, 1, 7, 2, 1, 0, 3, 0, 4, 2, 3]);
        // UTF-8 server: "😀ab" token "ab" at byte 4 len 2 → utf16 col 2 len 2.
        let text = DocText::new("😀ab");
        assert_eq!(decode_semantic_tokens(&[0, 4, 2, 0, 0], Encoding::Utf8, Some(&text)), vec![0, 2, 2, 0, 0]);
    }

    #[test]
    fn semantic_tokens_out_of_order() {
        // JDT LS for `public class Repro<T extends Number> extends\n        ArrayList<T> {`: the bound's
        // `extends` comes after `Number`, the superclass is emitted twice and the line goes backwards.
        let data: [i64; 95] = [
            0, 8, 4, 0, 0, 2, 7, 4, 0, 4096, 0, 5, 4, 0, 4096, 0, 5, 9, 1, 5184, 2, 0, 6, 11, 0, 0, 7, 5, 11, 0, 0, 6,
            5, 1, 1104, 0, 6, 1, 6, 16, 0, 10, 6, 1, 65, 0, -8, 7, 11, 0, 1, 8, 9, 1, 1088, 0, 10, 1, 6, 2048, -1, 37,
            7, 11, 0, 1, 8, 9, 1, 1088, 0, 10, 1, 6, 2048, 1, 4, 7, 11, 0, 0, 12, 5, 8, 144, 2, 9, 1, 7, 1040, 1, 8, 5,
            8, 128,
        ];
        let out = decode_semantic_tokens(&data, Encoding::Utf16, None);
        let positions: Vec<(u32, u32)> = out.chunks(5).map(|t| (t[0], t[1])).collect();
        #[rustfmt::skip]
        assert_eq!(positions, [
            (0, 8), (2, 7), (2, 12), (2, 17),
            (4, 0), (4, 7), (4, 13), (4, 19), (4, 21), (4, 29), (4, 37),
            (5, 8), (5, 18), (6, 4), (6, 16), (8, 9), (9, 8),
        ]);
        // A token that would start before the document is dropped rather than wrapped.
        assert_eq!(decode_semantic_tokens(&[0, -1, 2, 0, 0, 0, 5, 1, 0, 0], Encoding::Utf16, None), [0, 4, 1, 0, 0]);
    }

    #[test]
    fn semantic_token_edits() {
        let base = [0, 0, 3, 1, 0, 1, 2, 4, 2, 0, 0, 6, 1, 3, 0];
        let edits = |v: Value| v.as_array().unwrap().clone();
        // Replace the second token, append one, out of order (the spec doesn't sort them).
        let out = apply_semantic_token_edits(
            &base,
            &edits(serde_json::json!([
                { "start": 15, "deleteCount": 0, "data": [1, 0, 2, 5, 0] },
                { "start": 5, "deleteCount": 5, "data": [1, 4, 4, 2, 1] },
            ])),
        );
        assert_eq!(out.unwrap(), [0, 0, 3, 1, 0, 1, 4, 4, 2, 1, 0, 6, 1, 3, 0, 1, 0, 2, 5, 0]);
        // A deletion without `data`.
        let out = apply_semantic_token_edits(&base, &edits(serde_json::json!([{ "start": 0, "deleteCount": 5 }])));
        assert_eq!(out.unwrap(), base[5..]);
        // Past the end, overlapping or malformed: rejected, so the caller asks for everything.
        for bad in [
            serde_json::json!([{ "start": 14, "deleteCount": 2 }]),
            serde_json::json!([{ "start": 0, "deleteCount": 6 }, { "start": 5, "deleteCount": 0, "data": [] }]),
            serde_json::json!([{ "start": 0, "deleteCount": 0, "data": ["x"] }]),
            serde_json::json!([{ "deleteCount": 0 }]),
        ] {
            assert_eq!(apply_semantic_token_edits(&base, &edits(bad)), None);
        }
    }

    #[test]
    fn diagnostics_mapping() {
        let conv = Conv::utf16();
        let d: lsp::Diagnostic = serde_json::from_value(json!({
            "range": {"start": {"line":0,"character":1}, "end": {"line":0,"character":2}},
            "severity": 2, "code": 42, "message": "unused", "tags": [1, 2]
        }))
        .unwrap();
        let d = diagnostic(&conv, Path::new("/a"), d, "srv");
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(d.code.as_deref(), Some("42"));
        assert_eq!(d.source.as_deref(), Some("srv"));
        assert!(d.unnecessary && d.deprecated);
    }

    #[test]
    fn utf8_conversion_uses_lookup() {
        let lookup = |_: &Path| Some(Arc::new(DocText::new("é = 1")));
        let conv = Conv::new(Encoding::Utf8, lookup);
        assert_eq!(conv.pos(Path::new("/a"), lsp::Position::new(0, 2)), p(0, 1));
    }

    /// A miss runs the lookup outside the cache lock: converting another path from a second
    /// thread must not wait for it.
    #[test]
    fn lookup_runs_without_holding_the_cache_lock() {
        let state = Arc::new((std::sync::Mutex::new((false, false)), std::sync::Condvar::new()));
        let lookup_state = state.clone();
        let conv = Arc::new(Conv::new(Encoding::Utf8, move |path: &Path| {
            if path == Path::new("/slow") {
                let (lock, condvar) = &*lookup_state;
                let mut flags = lock.lock().unwrap();
                flags.0 = true;
                condvar.notify_all();
                let (_guard, timeout) =
                    condvar.wait_timeout_while(flags, std::time::Duration::from_secs(5), |f| !f.1).unwrap();
                assert!(!timeout.timed_out(), "the cache lock was held across the lookup");
            }
            Some(Arc::new(DocText::new("ab")))
        }));
        let slow = {
            let conv = conv.clone();
            std::thread::spawn(move || conv.pos(Path::new("/slow"), lsp::Position::new(0, 1)))
        };
        let (lock, condvar) = &*state;
        let mut flags = lock.lock().unwrap();
        while !flags.0 {
            flags = condvar.wait(flags).unwrap();
        }
        drop(flags);
        assert_eq!(conv.pos(Path::new("/fast"), lsp::Position::new(0, 1)), p(0, 1));
        lock.lock().unwrap().1 = true;
        condvar.notify_all();
        assert_eq!(slow.join().unwrap(), p(0, 1));
    }
}

#[cfg(all(test, unix))]
mod alias_tests {
    use super::*;

    #[test]
    fn a_single_alias_outside_the_workspace_resolves_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let src = workspace.join("Main.cs");
        let alias = dir.path().join("alias.cs");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(&src, "class Main {}").unwrap();
        std::os::unix::fs::symlink(&src, &alias).unwrap();
        let mut locations =
            vec![Location { path: alias.into(), range: Range::new(Pos::new(0, 6), Pos::new(0, 10)), uri: None }];
        dedup_locations(&mut locations);
        assert_eq!(locations[0].path.as_ref(), ide_core::canonicalize(src).unwrap());
    }

    #[test]
    fn references_to_a_file_and_its_symlink_are_one_location() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("main.cpp");
        let alias = dir.path().join("alias.cpp");
        std::fs::write(&real, "add()").unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let mut locations: Vec<Location> = [real.clone(), alias]
            .into_iter()
            .map(|p| Location { path: p.into(), range: Range::new(Pos::new(0, 0), Pos::new(0, 3)), uri: None })
            .collect();
        dedup_locations(&mut locations);
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].path.as_ref(), ide_core::canonicalize(real).unwrap());
    }

    #[test]
    fn roslyn_metadata_locations_keep_the_servers_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path(), &link).unwrap();
        let file = link.join("MetadataAsSource/0123456789abcdef0123456789abcdef/DecompilationMetadataAsSourceFileProvider/JsonConvert.cs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "class JsonConvert {}").unwrap();
        let at = |line| Location {
            path: file.clone().into(),
            range: Range::new(Pos::new(line, 0), Pos::new(line, 1)),
            uri: None,
        };
        let mut locations =
            vec![at(0), Location { path: ide_core::canonicalize(&file).unwrap().into(), ..at(0) }, at(2)];
        dedup_locations(&mut locations);
        assert_eq!(locations, vec![at(0), at(2)]);
    }
}
