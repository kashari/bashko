#[path = "../common/mod.rs"]
mod common;

mod attached_excludes;
#[cfg(unix)]
mod close_project;
mod data_dirs;
mod directory_sync;
mod external_log;
mod light_edit;
#[cfg(unix)] // Its fake tools are executable scripts.
mod light_edit_trust;
mod open_project;
mod properties;
mod replace_all;
mod search_encoding;
mod settings_file_watch;
mod shared_project;
mod trust;
#[cfg(unix)]
mod trust_git_binary;
mod trust_vcs_sweep;
mod vcs_blame_watch;
mod vcs_delete_added;
mod vcs_documents;
mod vcs_encoding;
mod vcs_flow;
mod vcs_mailmap_watch;
mod vcs_move;
mod vcs_revision_documents;
mod vcs_roots;
mod vcs_shelf_roots;
mod vcs_watcher_moved_repository;
mod vcs_worktrees;
mod workspaces;
