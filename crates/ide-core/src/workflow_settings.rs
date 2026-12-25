//! Settings of IDEA's Version Control, Build, Execution, Deployment and Tools
//! groups. The fields hang off `Settings` in `settings.rs`.

use serde::{Deserialize, Serialize};
use specta::Type;

/// Version Control (main page) and its sub-pages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct VcsSettings {
    /// Colour folders that contain changed files (project tree, tabs).
    pub show_dirty_directories: bool,
    pub create_changelists_automatically: bool,
    /// Diffs the user opens show in an editor tab; off, in a separate window.
    pub diff_as_editor_tab: bool,
    /// Stop file history (Show History) after `history_limit` commits.
    pub limit_history: bool,
    pub history_limit: u32,
    pub git: GitSettings,
    pub commit: CommitSettings,
    pub confirmation: VcsConfirmationSettings,
    pub shelf: ShelfSettings,
    /// Issue Navigation: commit-message patterns turned into links.
    pub issue_navigation: Vec<IssueLink>,
    /// Directory Mappings: repository roots added to or excluded from the detected ones.
    pub mappings: VcsMappings,
    /// Settings › Version Control › GitHub: per-project GitHub CLI account selection.
    pub github: GithubSettings,
}

/// Settings › Version Control › GitHub (`vcs.github`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct GithubSettings {
    /// GitHub CLI (`gh`) account login on `github.com` explicitly chosen for this project.
    /// Empty means automatic (`gh`'s own active account, with no `GH_TOKEN` injected).
    pub account: String,
}

/// Directory Mappings on top of repository detection. Paths are relative to the project
/// root (`.` for the root itself) or absolute outside it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct VcsMappings {
    /// Detected repositories the IDE leaves alone: no Git or Commit integration, files stay.
    pub excluded: Vec<String>,
    /// Repository roots detection does not reach (outside the project, or deeper).
    pub added: Vec<String>,
}

impl VcsMappings {
    pub fn is_empty(&self) -> bool {
        self.excluded.is_empty() && self.added.is_empty()
    }

    /// `path` resolved against `project_root`.
    pub fn resolve(project_root: &std::path::Path, path: &str) -> std::path::PathBuf {
        match path {
            "" | "." => project_root.to_path_buf(),
            p if std::path::Path::new(p).is_absolute() => p.into(),
            p => project_root.join(p),
        }
    }
}

impl Default for VcsSettings {
    fn default() -> Self {
        Self {
            // IDEA's VcsConfiguration.SHOW_DIRTY_RECURSIVELY is off by default.
            show_dirty_directories: false,
            create_changelists_automatically: false,
            diff_as_editor_tab: true,
            limit_history: true,
            history_limit: 1000,
            git: GitSettings::default(),
            commit: CommitSettings::default(),
            confirmation: VcsConfirmationSettings::default(),
            shelf: ShelfSettings::default(),
            issue_navigation: Vec::new(),
            mappings: VcsMappings::default(),
            github: GithubSettings::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum EmptyCherryPickAction {
    #[default]
    Skip,
    CreateEmpty,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum StashDiffTarget {
    #[default]
    Local,
    Parent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum GitSaveChangesPolicy {
    #[default]
    Shelve,
    Stash,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum FetchTagsMode {
    #[default]
    Auto,
    Sync,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum GitAnnotateMovement {
    #[default]
    None,
    WithinFile,
    AcrossFiles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct GitAnnotateSettings {
    pub ignore_whitespace: bool,
    pub movement: GitAnnotateMovement,
}

impl Default for GitAnnotateSettings {
    fn default() -> Self {
        Self { ignore_whitespace: true, movement: GitAnnotateMovement::None }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct GitSettings {
    /// Git integration on: off, the IDE finds no repositories and runs no git at all
    /// (no status, log, blame, fetch, clone or agent worktrees), and hides its Git UI.
    pub enabled: bool,
    pub annotate: GitAnnotateSettings,
    /// Show blame after the current editor line.
    pub inline_blame: bool,
    /// A click (or Enter / Space) on the inline blame label opens its commit; off, the
    /// label is plain text and a click on it places the caret as past the line end.
    pub inline_blame_clickable: bool,
    pub show_branch_in_project_view: bool,
    /// Also show incoming/outgoing commit counts and the working-tree marker beside the branch.
    pub show_sync_details_in_project_view: bool,
    /// Branch operations from the branches popup act on every repository of the project.
    pub sync_branch_operations: bool,
    /// Path to the git executable; empty = auto-detect.
    pub executable: String,
    /// Clone all submodules along with the root repository.
    pub clone_submodules: bool,
    /// Default of Update Project: `merge` | `rebase`.
    pub update_method: String,
    /// Where Git operations keep local changes temporarily.
    pub save_changes_policy: GitSaveChangesPolicy,
    /// Push rejected (non-fast-forward): update the branch and push again.
    pub auto_update_on_push_rejected: bool,
    pub warn_crlf: bool,
    pub warn_detached_head: bool,
    /// Background check for incoming commits: `auto` | `always` | `check` | `never`.
    pub incoming_check: String,
    /// Minutes between background checks for incoming commits.
    pub incoming_check_interval: u32,
    /// How an explicit fetch or project update handles remote tags.
    pub fetch_tags_mode: FetchTagsMode,
    /// Branch name globs, `;`/`,`-separated; force push to them is prohibited.
    pub protected_branches: String,
    /// Initial state of Commit Options › Sign-off Commit.
    pub sign_off: bool,
    /// Add Git's origin line when cherry-picking commits from protected remote branches.
    pub add_cherry_pick_origin: bool,
    pub empty_cherry_pick: EmptyCherryPickAction,
    /// Ask before committing files larger than `large_file_mb`.
    pub warn_large_files: bool,
    pub large_file_mb: u32,
    /// Ask before committing names that are invalid on Windows or differ only in case.
    pub warn_bad_file_names: bool,
    /// Commit and Push opens the Push dialog; otherwise it pushes right away.
    pub show_push_dialog: bool,
    /// With `show_push_dialog`: only for commits to protected branches.
    pub push_dialog_only_protected: bool,
    /// Stashes and shelves share one tab.
    pub combine_stash_and_shelf: bool,
    /// What the stash browser compares its saved files against.
    pub stash_diff_target: StashDiffTarget,
    /// The non-modal Commit tool window works on the index: Staged / Unstaged groups,
    /// stage and unstage instead of inclusion checkboxes, and no change lists.
    pub staging_area: bool,
    /// Scan the working tree with `git status` (for file systems whose metadata only
    /// the system git reads correctly) instead of in process.
    pub cli_status: bool,
}

impl Default for GitSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            annotate: GitAnnotateSettings::default(),
            inline_blame: false,
            inline_blame_clickable: true,
            show_branch_in_project_view: true,
            show_sync_details_in_project_view: false,
            sync_branch_operations: true,
            executable: String::new(),
            clone_submodules: true,
            update_method: "merge".into(),
            save_changes_policy: GitSaveChangesPolicy::default(),
            auto_update_on_push_rejected: false,
            warn_crlf: true,
            warn_detached_head: true,
            incoming_check: "auto".into(),
            incoming_check_interval: 15,
            fetch_tags_mode: FetchTagsMode::Auto,
            protected_branches: "master; main".into(),
            sign_off: false,
            add_cherry_pick_origin: true,
            empty_cherry_pick: EmptyCherryPickAction::Skip,
            warn_large_files: true,
            large_file_mb: 50,
            warn_bad_file_names: true,
            show_push_dialog: true,
            push_dialog_only_protected: false,
            combine_stash_and_shelf: false,
            stash_diff_target: StashDiffTarget::default(),
            staging_area: false,
            cli_status: false,
        }
    }
}

/// Version Control › Commit: commit checks and commit-message inspections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct CommitSettings {
    /// Commit from the Commit tool window; off = Local Changes in the Git tool
    /// window and a Commit dialog.
    pub non_modal: bool,
    pub include_changes_by_default: bool,
    pub commit_all_when_nothing_staged: bool,
    /// Start with an empty message instead of the last one / the changelist's.
    pub clear_initial_message: bool,
    pub analyze_code: bool,
    pub postpone_slow_checks: bool,
    pub check_todo: bool,
    pub reformat: bool,
    pub optimize_imports: bool,
    pub cleanup: bool,
    /// Apply Ruff's safe lint fixes before composing the commit, independently of formatting.
    pub fix_on_commit: bool,
    pub blank_line_after_subject: bool,
    pub limit_subject: bool,
    pub subject_limit: u32,
    pub limit_body: bool,
    pub body_limit: u32,
    pub show_right_margin: bool,
    pub wrap_at_margin: bool,
    /// Plugin before-commit checks turned off (`<plugin id>/<check id>`); the rest run.
    pub disabled_plugin_checks: Vec<String>,
    /// Double-click / Enter in the changes view: `None` follows the interface (the
    /// Commit tool window opens the diff, Local Changes the source file).
    ///
    /// No `skip_serializing_if`: an unset value must still appear in
    /// `Settings::default()`, or `SettingsStore::set` rejects the key as unknown.
    #[specta(optional)]
    pub double_click_opens_diff: Option<bool>,
    /// Team conventions for Generate Commit Message with Agent, added to its prompt.
    pub agent_instructions: String,
    /// The coding agent Generate Commit Message with Agent uses; empty follows the latest task's agent.
    pub agent: String,
    /// That agent's model for commit messages; empty keeps the model the agent would use.
    pub agent_model: String,
    /// That model's thinking level for commit messages; empty keeps the agent's.
    pub agent_effort: String,
    /// Show the Generate Commit Message with Agent button above the commit message.
    pub agent_button: bool,
}

impl Default for CommitSettings {
    fn default() -> Self {
        Self {
            non_modal: true,
            include_changes_by_default: true,
            commit_all_when_nothing_staged: true,
            clear_initial_message: false,
            analyze_code: false,
            postpone_slow_checks: true,
            check_todo: true,
            reformat: false,
            optimize_imports: false,
            cleanup: false,
            fix_on_commit: false,
            blank_line_after_subject: true,
            limit_subject: true,
            subject_limit: 72,
            limit_body: false,
            body_limit: 72,
            show_right_margin: true,
            wrap_at_margin: false,
            disabled_plugin_checks: Vec::new(),
            double_click_opens_diff: None,
            agent_instructions: String::new(),
            agent: String::new(),
            agent_model: String::new(),
            agent_effort: String::new(),
            agent_button: true,
        }
    }
}

/// Version Control › Confirmation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct VcsConfirmationSettings {
    /// `ask` | `silently` | `never`.
    pub on_create: String,
    pub on_delete: String,
    /// Update Project opens its options dialog first.
    pub show_update_options: bool,
    pub confirm_drop_commits: bool,
    /// After a patch is saved: `ask` | `no` | `reveal` (show it in the file manager).
    pub on_patch_created: String,
}

impl Default for VcsConfirmationSettings {
    fn default() -> Self {
        Self {
            on_create: "ask".into(),
            on_delete: "ask".into(),
            show_update_options: true,
            confirm_drop_commits: true,
            on_patch_created: "ask".into(),
        }
    }
}

/// Tools › Diff & Merge › External Diff Tools: a program that shows two files' differences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct ExternalDiffSettings {
    /// Offer Show Diff in External Tool in diff viewers.
    pub enabled: bool,
    /// The program to start.
    pub path: String,
    /// Its arguments: `%1` the left file, `%2` the right file, `%3` the diff's title.
    pub parameters: String,
}

impl Default for ExternalDiffSettings {
    fn default() -> Self {
        Self { enabled: false, path: String::new(), parameters: "%1 %2 %3".into() }
    }
}

/// Version Control › Shelf.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct ShelfSettings {
    /// Initial state of Unshelve's "Remove successfully applied files from the shelf".
    pub remove_applied: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct IssueLink {
    /// Regular expression matched in commit messages.
    pub pattern: String,
    /// Link with `$0` (whole match) / `$1`… (groups) placeholders.
    pub link: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruff_safe_fixes_on_commit_default_off_and_round_trip() {
        let old: CommitSettings = serde_json::from_str(r#"{"reformat":true}"#).unwrap();
        assert!(old.reformat);
        assert!(!old.fix_on_commit);
        let on: CommitSettings = serde_json::from_str(r#"{"fixOnCommit":true}"#).unwrap();
        assert!(on.fix_on_commit);
        assert_eq!(serde_json::to_value(&on).unwrap()["fixOnCommit"], true);
    }

    #[test]
    fn git_defaults_enabled_and_can_be_disabled() {
        let missing: GitSettings = serde_json::from_str("{}").unwrap();
        let off: GitSettings = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert!(missing.enabled);
        assert!(!off.enabled);
    }

    #[test]
    fn clone_submodules_defaults_on_and_can_be_disabled() {
        let missing: GitSettings = serde_json::from_str("{}").unwrap();
        let off: GitSettings = serde_json::from_str(r#"{"cloneSubmodules":false}"#).unwrap();
        assert!(missing.clone_submodules);
        assert!(!off.clone_submodules);
    }

    #[test]
    fn project_view_branches_default_on_and_keep_an_explicit_opt_out() {
        let missing: GitSettings = serde_json::from_str("{}").unwrap();
        let off: GitSettings = serde_json::from_str(r#"{"showBranchInProjectView":false}"#).unwrap();
        assert!(missing.show_branch_in_project_view);
        assert!(!off.show_branch_in_project_view);
    }

    #[test]
    fn project_view_sync_details_default_off_and_can_be_enabled() {
        let missing: GitSettings = serde_json::from_str("{}").unwrap();
        let on: GitSettings = serde_json::from_str(r#"{"showSyncDetailsInProjectView":true}"#).unwrap();
        assert!(!missing.show_sync_details_in_project_view);
        assert!(on.show_sync_details_in_project_view);
    }

    #[test]
    fn git_settings_without_sync_key_execute_on_all_repositories() {
        let missing: GitSettings = serde_json::from_str("{}").unwrap();
        assert!(missing.sync_branch_operations);
        let off: GitSettings = serde_json::from_str(r#"{"syncBranchOperations":false}"#).unwrap();
        assert!(!off.sync_branch_operations);
    }
}
