//! IDE-side, IPC-stable equivalents of the LSP types we surface.

use ide_core::event::ServerStatus;
use ide_core::{Location, Range, ServerId, SymbolKind};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Markup {
    /// `markdown` or `plaintext`.
    pub kind: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Hover {
    pub contents: Markup,
    pub range: Option<Range>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub label: String,
    pub documentation: Option<Markup>,
    /// UTF-16 ranges of each parameter within `label`.
    pub parameters: Vec<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum GotoKind {
    Definition,
    Declaration,
    TypeDefinition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum HighlightKind {
    Text,
    Read,
    Write,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct Highlight {
    pub range: Range,
    pub kind: HighlightKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSymbol {
    pub name: String,
    pub kind: SymbolKind,
    pub container: Option<String>,
    pub location: Location,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub title: String,
    pub command: String,
    #[specta(type = Vec<String>)]
    pub arguments: Vec<serde_json::Value>,
}

/// Decoded semantic tokens (absolute positions) with the server legend applied.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SemanticTokens {
    /// Flattened `[line, col, len, typeIdx, modifierBits]` quintuples (absolute).
    pub data: Vec<u32>,
    pub token_types: Vec<String>,
    pub token_modifiers: Vec<String>,
    /// The server can't send the whole file's tokens (gopls refuses files over 100 KB): `data`
    /// is empty, and the editor asks `lsp_semantic_tokens_range` for the lines it shows.
    #[serde(default)]
    pub by_range: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CodeLens {
    pub range: Range,
    pub command: Option<Command>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub id: ServerId,
    pub name: String,
    pub root: ide_core::IpcPath,
    pub languages: Vec<ide_core::LanguageId>,
    pub status: ServerStatus,
    /// OS process of the running instance (for memory attribution).
    pub pid: Option<u32>,
    /// What the user sees as the server when another program serves in its place.
    #[serde(default)]
    #[specta(optional)]
    pub label: Option<String>,
}

/// Read-only contents a language server provides for a non-`file:` URI
/// (library class source or decompiled code from `jdt://`, …).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDocument {
    pub uri: String,
    pub text: String,
    pub language_id: ide_core::LanguageId,
    /// Tab title, e.g. `SpringApplication.class` (decompiled) or `SpringApplication.java`.
    pub title: String,
    /// Origin shown in the tooltip / banner, e.g. the jar path.
    pub description: Option<String>,
    /// Generated Java from a decompiler, rather than real source or a disassembler stub.
    pub decompiled: bool,
    /// Charset the content was decoded with (a WHATWG label, e.g. `gbk`);
    /// `utf-8` for text the server decoded itself.
    pub encoding: String,
    pub has_bom: bool,
    /// "Reload with Encoding" can re-decode the origin's bytes (archive
    /// entries, JDT sources with an editable attachment encoding); false for
    /// server-generated content such as decompiled code.
    pub can_reload_encoding: bool,
}

/// Why a references search may have missed usages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReferencesIncomplete {
    /// A language server was still indexing.
    Indexing,
    /// More project files mention the name than were checked.
    TooManyFiles,
    /// Files that mention the name were too large or unreadable to check.
    FilesSkipped,
    /// A native query failed; indexed anchors are still available.
    ServerFailed,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct References {
    /// Semantic classifications supplied by a language extension. Missing entries are unknown.
    #[serde(default)]
    #[specta(optional)]
    pub classified: Vec<ClassifiedReference>,
    pub locations: Vec<Location>,
    pub incomplete: Option<ReferencesIncomplete>,
    /// The dependencies and the JDK were not searched (asked for without `libraries`).
    #[serde(default)]
    #[specta(optional)]
    pub libraries_skipped: bool,
    /// This search covers the dependencies and the JDK, also while it still goes on.
    #[serde(default)]
    #[specta(optional)]
    pub libraries_searched: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReferenceKind {
    Getter,
    Setter,
    Field,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReferenceAccess {
    Read,
    Write,
    ReadWrite,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub(crate) struct ClassifiedReference {
    /// Optional for older Java extensions; missing means unclassified.
    #[serde(default)]
    #[specta(optional)]
    pub access: Option<ReferenceAccess>,
    pub location: Location,
    pub kind: ReferenceKind,
    /// The usage's line, when the server has it at hand (a library class's).
    #[serde(default)]
    #[specta(optional)]
    pub text: Option<String>,
}
