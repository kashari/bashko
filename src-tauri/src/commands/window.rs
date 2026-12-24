//! Desktop shell: project windows, native menu, quit flow, logs.

use crate::menu::{self, MenuConfig, MenuState};
use crate::state::AppState;
use crate::windows::{self, Launch, OpenOutcome, WindowsState};
use ide_command::desktop_command;
use ide_core::{IdeError, IdeResult};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;
use tauri::{AppHandle, State, WebviewWindow, Window};

/// Opens `path` in a new window (`new_window`) or tells the caller to open it
/// itself (`current`). A project already open in some window is focused instead.
/// `files` then open in that project's editor. When `in_tab` is true, the opened
/// or focused window joins this window's tab group directly without flashing as
/// a separate window.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_project(
    app: AppHandle,
    window: WebviewWindow,
    path: PathBuf,
    new_window: bool,
    files: Vec<PathBuf>,
    in_tab: bool,
) -> IdeResult<OpenOutcome> {
    let tab_anchor = in_tab.then(|| window.label());
    let outcome = windows::open_project_window(&app, &path, new_window, files, tab_anchor)?;
    if (tab_anchor.is_some() || crate::window_groups::open_in_tab_enabled(&app))
        && !matches!(outcome, OpenOutcome::Current)
    {
        crate::window_groups::persist(&app).await?;
    }
    Ok(outcome)
}

/// Loose `files` opened from a window without a local project: a file inside a local project
/// open in some window goes to that window, the others to the LightEdit window (this one,
/// another, or a new one from a remote project window). Returns the files this window opens
/// itself, in LightEdit.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_files(
    app: AppHandle,
    window: WebviewWindow,
    files: Vec<PathBuf>,
) -> IdeResult<Vec<ide_core::IpcPath>> {
    Ok(windows::open_files_window(&app, window.label(), files))
}

/// Detaches an editor tab: opens `file` in a forced new window (`project`, None
/// for LightEdit, decided by the caller), bypassing the focus-an-existing-window
/// routing of [`window_open_project`] / [`window_open_files`].
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_file_in_new_window(
    app: AppHandle,
    project: Option<PathBuf>,
    file: PathBuf,
) -> IdeResult<OpenOutcome> {
    windows::open_file_in_new_window(&app, project, file)
}

/// [`window_open_project`] for folder `path` of `target` (an SSH host or a WSL distribution;
/// Remote Development); a new window connects itself.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_remote(
    app: AppHandle,
    window: WebviewWindow,
    target: crate::remote_dev::RemoteTarget,
    path: String,
    new_window: bool,
    in_tab: bool,
) -> IdeResult<OpenOutcome> {
    let tab_anchor = in_tab.then(|| window.label());
    let outcome = windows::open_remote_window(&app, &target, &path, new_window, tab_anchor)?;
    if (tab_anchor.is_some() || crate::window_groups::open_in_tab_enabled(&app))
        && !matches!(outcome, OpenOutcome::Current)
    {
        crate::window_groups::persist(&app).await?;
    }
    Ok(outcome)
}

/// Opens an empty (welcome) window; returns its label.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_new(app: AppHandle) -> IdeResult<String> {
    windows::create_window(&app, None).map(|w| w.label().to_owned())
}

/// Opens this window's Settings window on `page` (or focuses it and navigates);
/// `new_projects` edits the global layer only ("Settings for New Projects").
/// `background` (`#rrggbb`) paints a new window until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_settings(
    app: AppHandle,
    window: WebviewWindow,
    page: Option<String>,
    new_projects: bool,
    background: Option<String>,
) -> IdeResult<()> {
    windows::open_settings_window(&app, &window, page, new_projects, background)
}

/// Opens a window listing the files that differ between two revisions of this window's project.
/// `background` (`#rrggbb`) paints it until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_comparison(
    app: AppHandle,
    window: WebviewWindow,
    comparison: windows::ComparisonLaunch,
    background: Option<String>,
) -> IdeResult<()> {
    windows::open_comparison_window(&app, &window, comparison, background)
}

/// Opens a window showing `diff` next to this window ("Show Diff in New Window").
/// `background` (`#rrggbb`) paints it until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_diff(
    app: AppHandle,
    window: WebviewWindow,
    diff: windows::DiffLaunch,
    background: Option<String>,
) -> IdeResult<()> {
    windows::open_diff_window(&app, &window, diff, background)
}

/// Opens a lightweight editor window for `editor` next to this project window ("Open in New Window").
/// `background` (`#rrggbb`) paints it until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_editor(
    app: AppHandle,
    window: WebviewWindow,
    editor: windows::EditorLaunch,
    background: Option<String>,
) -> IdeResult<()> {
    windows::open_editor_window(&app, &window, editor, background)
}

/// Opens this window's Sync with Deployed window comparing `paths` with `server` (or hands them
/// to the open one). `background` (`#rrggbb`) paints a new window until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_deployment(
    app: AppHandle,
    window: WebviewWindow,
    server: String,
    paths: Vec<PathBuf>,
    background: Option<String>,
) -> IdeResult<()> {
    windows::open_deployment_window(&app, &window, server, paths, background)
}

/// Opens this window's New Project window (or focuses it). `background` (`#rrggbb`) paints a new
/// window until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_new_project(
    app: AppHandle,
    window: WebviewWindow,
    background: Option<String>,
) -> IdeResult<()> {
    windows::open_new_project_window(&app, &window, background)
}

/// Opens this window's Get from VCS window (or focuses it), filling in `url` when given.
/// `background` (`#rrggbb`) paints a new window until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_clone(
    app: AppHandle,
    window: WebviewWindow,
    url: Option<String>,
    background: Option<String>,
) -> IdeResult<()> {
    windows::open_clone_window(&app, &window, url, background)
}

/// Opens this window's Remote Development window (or focuses it). `background` (`#rrggbb`)
/// paints a new window until its page has loaded.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_open_connect(app: AppHandle, window: WebviewWindow, background: Option<String>) -> IdeResult<()> {
    windows::open_connect_window(&app, &window, background)
}

/// Focuses the next / previous window (⌘` / ⇧⌘`).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_cycle(app: AppHandle, window: WebviewWindow, forward: bool) {
    windows::cycle(&app, window.label(), forward);
}

#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_toggle_fullscreen(window: WebviewWindow) -> IdeResult<bool> {
    crate::window_groups::toggle_fullscreen(&window)
}

/// Starts the system's dictation in this window's focused text field (macOS Dictation, Windows
/// voice typing). Unavailable on other systems.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_start_dictation(window: WebviewWindow) -> IdeResult<()> {
    crate::dictation::start(&window)
}

/// Fills the work area without the platform zoom animation. Returns whether it is filled now.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_toggle_zoom(window: WebviewWindow) -> IdeResult<bool> {
    crate::window_zoom::toggle(&window)
}

/// Flash (`true`) or stop flashing (`false`) this window's taskbar button, like IDEA when a
/// breakpoint is hit while the window is in the background (macOS bounces the dock icon,
/// Linux sets the urgency hint). A focused window is never flashed: the user is already
/// looking at it, and re-flashing it would steal attention for nothing.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_flash_taskbar(window: WebviewWindow, flash: bool) -> IdeResult<()> {
    if flash && window.is_focused().unwrap_or(false) {
        return Ok(());
    }
    window
        .request_user_attention(flash.then_some(tauri::UserAttentionType::Critical))
        .map_err(|e| IdeError::internal(e.to_string()))
}

/// Asks for attention on this window's taskbar button (macOS: one bounce of the Dock icon) unless
/// an OpenIDEA window is focused. `window_flash_taskbar(false)` stops it.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_request_attention(app: AppHandle, window: WebviewWindow) -> IdeResult<()> {
    crate::events::flash_taskbar_unless_focused(&app, Some(window.label()));
    Ok(())
}

/// Appearance › Smooth scrolling for this window's web view (Linux only)
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_set_smooth_scrolling(window: WebviewWindow, enabled: bool) -> IdeResult<()> {
    #[cfg(target_os = "linux")]
    window
        .with_webview(move |platform| crate::linux_webkit::set_smooth_scrolling(&platform, enabled))
        .map_err(|e| IdeError::internal(e.to_string()))?;
    #[cfg(not(target_os = "linux"))]
    let _ = (window, enabled);
    Ok(())
}

/// Height of the web title bar in native logical pixels (CSS height × IDE zoom).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_set_titlebar_height(window: WebviewWindow, height: f64) -> IdeResult<()> {
    if !height.is_finite() || !(1.0..=1000.0).contains(&height) {
        return Err(IdeError::invalid("invalid title bar height"));
    }
    #[cfg(target_os = "macos")]
    crate::titlebar::set_height(&window, height).map_err(|e| IdeError::internal(e.to_string()))?;
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    Ok(())
}

/// What this window was opened for (taken once).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_take_launch(window: WebviewWindow, windows: State<'_, WindowsState>) -> Option<Launch> {
    windows.take_launch(window.label())
}

#[derive(Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsWindowInit {
    pub launch: Option<Launch>,
    pub remote: Option<crate::remote_dev::RemoteSession>,
    pub project: Option<ide_host::ops::project::ProjectInfo>,
    pub global_settings: ide_core::settings::Settings,
}

/// Local bootstrap snapshot for a `settings-<parent>` window, avoiding a sequential
/// startup IPC waterfall and any blocking SSH `project_current` round-trip before first paint.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_take_settings_init(
    window: WebviewWindow,
    windows: State<'_, WindowsState>,
    state: State<'_, AppState>,
) -> SettingsWindowInit {
    let owner = AppState::owner_window(window.label());
    let launch = windows.take_launch(window.label());
    let (remote, project) = if let Some(c) = state.remote_dev.get(owner) {
        // Leave `project` empty on remote sessions: the Settings page tree renders immediately
        // from local client settings, and `projectCurrent()` fills in project-scoped settings
        // right after first paint without keeping a shadow cache in sync.
        (Some(c.snapshot()), None)
    } else {
        let project = state.project(owner).ok().filter(|p| !p.light).map(|p| ide_host::ops::project::info(&p));
        (None, project)
    };
    SettingsWindowInit {
        launch,
        remote,
        project,
        global_settings: state
            .host
            .with_settings_sync_password(state.host.with_proxy_password(state.global_settings.effective())),
    }
}

/// Release the opening window's reservation after navigation or cancellation.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_complete_launch(window: WebviewWindow, windows: State<'_, WindowsState>) -> IdeResult<()> {
    windows.complete_launch(window.label());
    Ok(())
}

#[derive(Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenProject {
    pub name: String,
    pub root: PathBuf,
    /// Open in the calling window.
    pub current: bool,
    /// Where the project lives when the window is connected to a remote host (`root` is then a path there).
    pub remote: Option<crate::remote_dev::RemoteTarget>,
}

/// Projects open in project windows, in window order (title bar project widget).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_open_projects(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> IdeResult<Vec<OpenProject>> {
    Ok(windows::project_window_labels(&app)
        .into_iter()
        .filter_map(|label| {
            let current = label == window.label();
            // A remote window's project lives on the server: it has no local project here.
            if let Some(c) = state.remote_dev.get(&label) {
                let root = PathBuf::from(&c.root);
                let name = c.root.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned();
                return Some(OpenProject { name, root, current, remote: Some(c.target.clone()) });
            }
            let project = state.project(&label).ok().filter(|p| !p.light)?;
            Some(OpenProject {
                name: project.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                root: project.root.clone(),
                current,
                remote: None,
            })
        })
        .collect())
}

/// Whether this window is in native full screen (on macOS, also a tab of a fullscreen group).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_is_fullscreen(window: WebviewWindow) -> bool {
    window.is_fullscreen().unwrap_or(false)
}

#[derive(Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CloseContext {
    /// Quit is in progress (exit was already confirmed).
    pub quitting: bool,
    /// Number of open project windows (settings windows excluded), including the caller.
    pub windows: u32,
    /// Whether this window currently has auxiliary document windows that must settle first.
    pub has_document_windows: bool,
    /// Whether this close runs alongside other windows or on a background tab (prompts serialize and raise).
    pub batch: bool,
}

#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_close_context(app: AppHandle, window: Window, windows: State<'_, WindowsState>) -> CloseContext {
    let all = windows::project_window_labels(&app);
    let pending: Vec<String> = windows::sorted_labels(
        windows.pending_closes().iter().map(String::as_str).filter(|l| all.iter().any(|a| a == l)),
    );
    // Members of a tab group asking to close together are one window closing: the first of them
    // is the last window left (the frontend may return it to the welcome screen); the others just close.
    let dormant = if windows.is_whole_window_close(window.label()) {
        windows.dormant_count_outside_group(window.label())
    } else {
        windows.dormant_count()
    };
    let count = match pending.first() {
        Some(keeper) if pending.len() > 1 && keeper == window.label() => all.len() - pending.len() + 1 + dormant,
        _ => all.len() + dormant,
    };
    let quitting = windows.quitting();
    let has_document_windows = !windows::document_windows(&app, window.label()).is_empty();
    // AppKit can deliver the selected tab's close before its siblings have registered theirs.
    let grouped = windows.groups.lock().group(window.label()).is_some();
    let batch = quitting || pending.len() > 1 || windows.in_tab_close_batch(window.label()) || grouped;
    CloseContext { quitting, windows: count as u32, has_document_windows, batch }
}

/// Acquires the interactive prompt turn for a batch close and brings this window forward.
/// Returns `false` if the batch was cancelled while waiting.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_begin_prompt(app: AppHandle, window: WebviewWindow) -> bool {
    crate::window_groups::begin_prompt(&app, &window).await
}

/// Releases the interactive prompt turn held by this window.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn window_end_prompt(app: AppHandle, window: Window) {
    crate::window_groups::end_prompt(&app, window.label());
}

/// Signals that this window passed its close checks and waits for peers closing in the same
/// batch/tab group so they hide together in one frame. Returns `false` if the batch was cancelled.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn window_ready_to_close(app: AppHandle, window: WebviewWindow) -> bool {
    crate::window_groups::ready_to_close(&app, &window).await
}

/// Quits: closes every window in parallel, each of which runs its own unsaved-changes check.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn app_quit(app: AppHandle, windows: State<'_, WindowsState>) {
    if windows.quitting() {
        return;
    }
    windows.set_quitting(true);
    windows::start_quit(&app);
}

/// A window vetoed the quit (user cancelled its unsaved-changes prompt).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn app_cancel_quit(app: AppHandle, window: Window, windows: State<'_, WindowsState>) {
    windows.set_quitting(false);
    windows.abort_all_closing(Some(window.label()));
    windows.close_settled(window.label());
    tauri::async_runtime::spawn(async move {
        let _ = crate::window_groups::persist(&app).await;
    });
}

/// Sets the menu's labels / accelerators and updates the menu when the visible
/// items changed. Accelerators of actions that are not on the menu must not call
/// `set_menu`, which redraws the macOS menu bar.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn menu_configure(
    window: WebviewWindow,
    app: AppHandle,
    menu_state: State<'_, MenuState>,
    state: State<'_, AppState>,
    config: MenuConfig,
) {
    if menu::native_menu_bar()
        && windows::target_window(&app).is_some_and(|target| !owns_menu_config(window.label(), target.label()))
    {
        return;
    }
    if menu::store_config(&menu_state, config) {
        menu::install(&app, &menu_state, &state.recent.list());
    }
}

fn owns_menu_config(source: &str, target: &str) -> bool {
    let owner = match windows::auxiliary(target) {
        Some((kind, parent)) if kind.runs_menu_in_parent() => parent,
        _ => target,
    };
    source == owner
}

/// Updates the menu after the recent-projects list changed. Only the Open Recent
/// submenu is rewritten when the rest of the menu is unchanged.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn menu_refresh(app: AppHandle, menu_state: State<'_, MenuState>, state: State<'_, AppState>) {
    menu::install(&app, &menu_state, &state.recent.list());
}

/// The menu bar for a title bar drawn by the frontend (Windows).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn menu_model(state: State<'_, AppState>, menu_state: State<'_, MenuState>) -> Vec<menu::MenuNode> {
    let home = dirs::home_dir();
    let config = menu_state.config.lock().clone();
    let spec = menu::without_hidden(menu::spec(menu::Os::current()), &config);
    let remote = menu_state.remote_recent.lock().clone();
    menu::model(&spec, &menu::recent_items(&state.recent.list(), &remote, home.as_deref()), &config)
}

/// The Remote Development projects of the frontend's recent list, for Open Recent.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn menu_set_remote_recent(
    app: AppHandle,
    menu_state: State<'_, MenuState>,
    state: State<'_, AppState>,
    projects: Vec<menu::RemoteRecent>,
) {
    if menu::store_remote_recent(&menu_state, projects) {
        state.mobile.projects_changed();
        menu::install(&app, &menu_state, &state.recent.list());
    }
}

/// Action ids the focused window cannot run now: their native menu items are
/// disabled in place (no rebuild).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn menu_set_disabled(window: WebviewWindow, app: AppHandle, menu_state: State<'_, MenuState>, ids: Vec<String>) {
    let source = window.label().to_owned();
    let focused = windows::target_window(&app).map(|w| w.label().to_owned()).unwrap_or_else(|| source.clone());
    let disabled = {
        let mut by_window = menu_state.disabled_by_window.lock();
        by_window.insert(source, ids.into_iter().collect());
        windows::effective_menu_disabled(&focused, &by_window)
    };
    if *menu_state.disabled.lock() == disabled {
        return;
    }
    *menu_state.disabled.lock() = disabled.clone();
    if menu::native_menu_bar() {
        menu::apply_disabled(&app, &disabled);
    }
}

#[derive(Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LogLocation {
    pub dir: ide_core::IpcPath,
    /// Current log file, if one was written yet.
    pub file: Option<ide_core::IpcPath>,
}

#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn app_log_location() -> IdeResult<LogLocation> {
    let dir = crate::logging::log_dir().ok_or_else(|| IdeError::unavailable("file logging is not active"))?;
    Ok(LogLocation { dir: dir.into(), file: crate::logging::latest_log(dir).map(Into::into) })
}

#[derive(Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CliInstallation {
    pub path: ide_core::IpcPath,
    pub path_directory: Option<ide_core::IpcPath>,
}

/// Installs the `openidea` command for this user.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn app_cli_install() -> IdeResult<CliInstallation> {
    tauri::async_runtime::spawn_blocking(crate::cli::install).await.map_err(|e| IdeError::internal(e.to_string()))?
}

/// Removes the installed `openidea` command; returns the links removed.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub async fn app_cli_uninstall() -> IdeResult<Vec<ide_core::IpcPath>> {
    tauri::async_runtime::spawn_blocking(crate::cli::uninstall).await.map_err(|e| IdeError::internal(e.to_string()))?
}

#[derive(Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildInfo {
    pub version: String,
    /// Build id from CI (`OPENIDEA_BUILD` at compile time), else `dev`.
    pub build: String,
    pub profile: String,
    pub os: String,
    pub arch: String,
    pub tauri: String,
}

#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn app_build_info() -> BuildInfo {
    BuildInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        build: option_env!("OPENIDEA_BUILD").unwrap_or("dev").into(),
        profile: if cfg!(debug_assertions) { "debug" } else { "release" }.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        tauri: tauri::VERSION.into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn menu_configuration_follows_the_active_window_or_its_settings_parent() {
        for (source, target, allowed) in [
            ("main", "main", true),
            ("project-1", "main", false),
            ("main", "settings-main", true),
            ("project-1", "settings-main", false),
            ("project-1", "settings-project-1", true),
            ("comparison-main-1", "comparison-main-1", true),
            ("main", "comparison-main-1", false),
        ] {
            assert_eq!(super::owns_menu_config(source, target), allowed, "{source} → {target}");
        }
    }
}

ide_command::desktop_domain!(
    app_build_info,
    app_cancel_quit,
    app_cli_install,
    app_cli_uninstall,
    app_log_location,
    app_quit,
    menu_configure,
    menu_model,
    menu_refresh,
    menu_set_disabled,
    menu_set_remote_recent,
    window_begin_prompt,
    window_close_context,
    window_complete_launch,
    window_cycle,
    window_end_prompt,
    window_flash_taskbar,
    window_is_fullscreen,
    window_new,
    window_open_clone,
    window_open_comparison,
    window_open_connect,
    window_open_deployment,
    window_open_diff,
    window_open_editor,
    window_open_file_in_new_window,
    window_open_new_project,
    window_open_files,
    window_open_project,
    window_open_projects,
    window_open_remote,
    window_open_settings,
    window_ready_to_close,
    window_request_attention,
    window_set_smooth_scrolling,
    window_set_titlebar_height,
    window_start_dictation,
    window_take_launch,
    window_take_settings_init,
    window_toggle_fullscreen,
    window_toggle_zoom,
);
