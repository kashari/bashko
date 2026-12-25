//! The backend → UI event bus.
//!
//! Feature crates emit through an [`EventSink`]; `src-tauri` implements it by
//! forwarding to the webview as the single `ide://event` Tauri event. High
//! volume streams (terminal bytes, search hits, process output) do *not* use
//! this bus; they use per-request `tauri::ipc::Channel`s.

use crate::{Diagnostic, DocId, ServerId, TaskId, TextChange};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;

/// The file-parsing pass that the user can pause or resume.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Type)]
pub struct IndexScan {
    pub id: TaskId,
    pub paused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum IdeEvent {
    /// Project window membership or selection changed.
    WindowGroupsChanged,
    /// A window entered or left full screen, itself or as a member of a full-screen window group.
    WindowFullscreenChanged,
    ProjectTrustChanged {
        root: crate::IpcPath,
        trusted: bool,
    },
    /// Trust decisions changed: the files open without a project may have gained or lost it.
    FileTrustChanged,
    /// Files or directories changed on disk (after debouncing, ignore rules applied).
    FsChanged {
        created: Vec<crate::IpcPath>,
        modified: Vec<crate::IpcPath>,
        removed: Vec<crate::IpcPath>,
        /// Subtrees whose ignore rules changed, after the matchers were rebuilt.
        #[serde(default)]
        #[specta(optional)]
        ignore_rules: Vec<crate::IpcPath>,
    },
    /// Excluded or ignored folders whose contents changed; they stay out of `FsChanged`.
    ExcludedDirsChanged {
        dirs: Vec<crate::IpcPath>,
    },
    /// The backend changed a document (reload from disk, formatting, refactoring).
    /// The UI applies `changes` on top of `base_version`, yielding `version`.
    DocPatched {
        doc: DocId,
        base_version: u32,
        version: u32,
        changes: Vec<TextChange>,
    },
    /// A document's dirty flag changed (saved / modified externally).
    DocDirty {
        doc: DocId,
        dirty: bool,
        /// Text version when this transition occurred, including when it was saved.
        version: u32,
    },
    /// An open document's file changed on disk while the buffer had unsaved changes. The buffer
    /// keeps them (autosave leaves the file alone); the UI offers to load the disk version.
    DocDiskConflict {
        doc: DocId,
        path: String,
        /// The file no longer exists: saving recreates it, and there is nothing to load.
        deleted: bool,
    },
    /// An open document's language changed (Settings › File Types, Override File
    /// Type), or its UI mode (a framework's root marker appeared or went).
    DocLanguage {
        doc: DocId,
        language: crate::LanguageId,
        /// See `DocumentInfo::ui_mode`.
        ui_mode: Option<String>,
    },
    /// A reload from disk changed an open document's encoding, BOM or line ending (the file
    /// was rewritten by another program), which the editor only learns when it opens.
    DocEncoding {
        doc: DocId,
        encoding: String,
        has_bom: bool,
        /// A `LineEnding` in its serialized form: `lf`, `crLf` or `cr`.
        line_ending: String,
    },
    /// An open file was made read-only or writable outside the IDE (`chmod`, a VCS sync), which
    /// the editor only reads when it opens the file.
    DocReadOnly {
        doc: DocId,
        read_only: bool,
    },
    /// Full replacement of diagnostics for one file from one producer.
    Diagnostics {
        path: crate::IpcPath,
        source: String,
        items: Vec<Diagnostic>,
    },
    /// Progress of a background task; `fraction` is `None` when indeterminate.
    Task {
        id: TaskId,
        title: String,
        message: Option<String>,
        fraction: Option<f32>,
        done: bool,
        /// The UI may stop it with `cancel_task(id)` (see [`crate::task`]).
        cancellable: bool,
    },
    /// A background clone/checkout finished after its dialog closed.
    CloneFinished {
        request: crate::RequestId,
        dest: crate::IpcPath,
        vcs: String,
        error: Option<String>,
        cancelled: bool,
    },
    /// Project indexing state changed (dumb mode on/off).
    IndexState {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scan: Option<IndexScan>,
        indexing: bool,
        files: u32,
        symbols: u32,
    },
    /// Git status / branch information should be refreshed.
    VcsChanged {
        root: crate::IpcPath,
    },
    /// A mailmap of the repository at `root` changed: the Log shows other authors for the same
    /// commits and its User filter matches others.
    MailmapChanged {
        root: crate::IpcPath,
    },
    LanguageServer {
        server: ServerId,
        name: String,
        /// What the user sees as the server when another program serves in its place.
        #[serde(default)]
        #[specta(optional)]
        label: Option<String>,
        status: ServerStatus,
        message: Option<String>,
    },
    /// A stopped language server left the project's list (disabled in settings, or a
    /// fallback that a preferred server took over from again).
    LanguageServerRemoved {
        server: ServerId,
    },
    /// A language server asked clients to re-request one kind of data for its
    /// open documents (`workspace/inlayHint/refresh`, …), e.g. after indexing.
    LspRefresh {
        server: ServerId,
        kind: LspRefreshKind,
    },
    Notify {
        level: NotifyLevel,
        title: String,
        body: Option<String>,
    },
    /// A setting was written (any window); the windows it concerns (all for a
    /// global value, the project's for a project value) re-read their effective settings.
    SettingsChanged {
        key: String,
    },
    /// The project's source / test / resource / excluded roots changed (build files
    /// changed or folders were marked); the UI re-reads them with `project_roots`.
    ProjectRootsChanged {
        root: crate::IpcPath,
    },
    /// A child process (`ssh`, `git`) asks for a credential; answered with `ssh_askpass_answer`.
    Askpass {
        id: u64,
        prompt: String,
        kind: AskpassKind,
        /// The dialog offers "Remember" for the answer (git HTTPS passwords).
        remember: bool,
    },
    /// Prompt `id` was answered (in any window) or gave up.
    AskpassDone {
        id: u64,
    },
}

/// What an askpass prompt asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AskpassKind {
    /// Password or passphrase: hidden input.
    Secret,
    /// User name: visible input.
    Text,
    /// Yes / no (an unknown host key); answered with `yes` or `no`.
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ServerStatus {
    Starting,
    Ready,
    Busy,
    Crashed,
    Stopped,
    Missing,
    /// Not started: its configuration can't launch it (e.g. no JDK new enough);
    /// the message says what to change, and a settings change retries.
    Misconfigured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LspRefreshKind {
    InlayHints,
    SemanticTokens,
    CodeLens,
    /// An import or classpath update may have changed inheritance search results.
    Inheritance,
    /// A Java import completed. The resolved libraries may have changed.
    JavaClasspath,
    /// The Dart server published a document's Flutter outline.
    FlutterOutline,
    /// Spring bean markers of open documents may have changed.
    SpringBeanMarkers,
    /// Spring AOP markers of open documents may have changed.
    SpringAopMarkers,
    /// Spring event markers of open documents may have changed.
    SpringEventMarkers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum NotifyLevel {
    Info,
    Warning,
    Error,
}

/// Where backend crates publish [`IdeEvent`]s. Cheap to clone via `Arc`.
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: IdeEvent);
}

impl<F: Fn(IdeEvent) + Send + Sync + 'static> EventSink for F {
    fn emit(&self, event: IdeEvent) {
        self(event)
    }
}

pub type SharedSink = Arc<dyn EventSink>;

/// Discards events; for tests and headless tools.
pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _: IdeEvent) {}
}
