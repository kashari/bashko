//! The project model that ties documents, settings and history together.

pub mod caches;
pub mod documents;
pub mod editorconfig;
pub mod file_defaults;
pub(crate) mod file_moves;
pub mod file_ops;
pub mod file_refs;
pub mod history;
pub mod process;
pub mod project_discovery;
pub mod recent;
pub mod roots;
pub mod settings;
mod style_imports;
pub mod system;
pub mod window_groups;
pub mod workspace;

pub use documents::{DocumentEncoding, DocumentInfo, DocumentLanguage, Documents, SaveIoBlock};
pub use editorconfig::EditorConfig;
pub use file_defaults::FileDefaults;
pub use file_moves::{FileMove, FileMoves, UndoOutcome};
pub use history::{DeletionUndo, DirectoryHistory, HistoryEntry, HistoryKind, LocalHistory, Retention};
pub use recent::{RecentProject, RecentProjectGroup, RecentProjects};
pub use roots::{ProjectRoots, RootKind, SourceFolder};
pub use settings::{SettingsScope, SettingsStore};

#[cfg(test)]
mod assertions {
    fn send_sync<T: Send + Sync>() {}

    #[test]
    fn types_are_thread_safe() {
        send_sync::<super::Documents>();
        send_sync::<super::LocalHistory>();
        send_sync::<super::RecentProjects>();
        send_sync::<super::SettingsStore>();
    }
}
