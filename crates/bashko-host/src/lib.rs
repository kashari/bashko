//! Bashko's backend without a UI toolkit: the open project of each window, its documents, Git
//! repositories and language servers. The desktop shell (`src-tauri`) wraps one [`Host`] and adds
//! windows and menus.

pub mod askpass;
pub mod catalogue;
pub(crate) mod clone;
pub mod data_dirs;
pub mod diagnostics_store;
pub mod git_creds;
pub mod github_auth;
mod language_servers;
pub mod menu;
pub mod ops;
mod project;
mod requests;
mod secrets;
pub mod shell_env;
pub(crate) mod singleflight;
mod ssh_alias;
pub mod trust;
mod views;

pub use project::{OpenedProject, Project, history_retention};
pub use views::ProjectViews;

use ide_core::{CancellationToken, IdeError, IdeResult, RequestId, SharedSink};
use ide_language::{LanguageRegistry, Syntax};
use ide_workspace::SettingsStore;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// Event sink for one window (by label).
pub type SinkFactory = Box<dyn Fn(&str) -> SharedSink + Send + Sync>;

pub struct HostConfig {
    pub config_dir: PathBuf,
    /// Persistent user state, including credentials and recovery history.
    pub data_dir: PathBuf,
    /// Machine-local tools and rebuildable caches.
    pub local_data_dir: PathBuf,
    pub languages: Arc<LanguageRegistry>,
    /// Grammars, possibly still being built on another thread.
    pub syntax: Arc<OnceLock<Arc<Syntax>>>,
    pub sink_for: SinkFactory,
    /// The window that owns what `window` starts (e.g. a settings window's parent).
    pub owner: fn(&str) -> &str,
    pub runtime: tokio::runtime::Handle,
}

#[cfg(test)]
impl HostConfig {
    /// A host under `base` for unit tests: `config`, `data` and `data` again for the machine-local
    /// directory, built-in languages, no grammars, a sink that drops events, the window as its own
    /// owner and the current tokio runtime. Override fields with
    /// `HostConfig { sink_for: .., ..HostConfig::for_test(base) }`. Call it inside a runtime.
    pub(crate) fn for_test(base: &Path) -> Self {
        Self {
            config_dir: base.join("config"),
            data_dir: base.join("data"),
            local_data_dir: base.join("data"),
            languages: Arc::new(LanguageRegistry::load(None).unwrap()),
            syntax: Arc::default(),
            sink_for: Box::new(|_| Arc::new(ide_core::NullSink)),
            owner: |w| w,
            runtime: tokio::runtime::Handle::current(),
        }
    }
}

pub struct Host {
    /// This host, when it was made [`shared`](Self::shared): what project watchers reach it through.
    pub(crate) this: std::sync::Weak<Host>,
    /// Every `Diagnostics` event the host ever emitted, per file and producer.
    pub diagnostics: Arc<diagnostics_store::DiagnosticsStore>,
    pub trust: Arc<trust::TrustStore>,
    pub config_dir: PathBuf,
    /// Persistent user state, including credentials and recovery history.
    pub data_dir: PathBuf,
    /// Machine-local tools and rebuildable caches.
    pub local_data_dir: PathBuf,
    pub languages: Arc<LanguageRegistry>,
    syntax: Arc<OnceLock<Arc<Syntax>>>,
    pub global_settings: SettingsStore,
    warned_settings_files: Mutex<HashSet<ide_core::IpcPath>>,
    pub(crate) rebase_editors: Arc<ops::vcs::RebaseEditors>,
    pub(crate) sink_for: SinkFactory,
    /// A window's own sink, without the diagnostics recording [`Self::sink_for`] adds: a project
    /// records once for all its windows ([`ProjectViews`]).
    window_sink_for: Arc<dyn Fn(&str) -> SharedSink + Send + Sync>,
    owner: fn(&str) -> &str,
    pub runtime: tokio::runtime::Handle,
    /// The project of each window, keyed by window label. Windows that opened the same folder
    /// share one project ([`Project::views`]).
    projects: RwLock<HashMap<String, Arc<Project>>>,
    pub(crate) external_logs: RwLock<HashMap<String, Vec<Arc<ide_vcs::Repo>>>>,
    pub(crate) requests: Arc<requests::Requests>,
    pub(crate) clone_tasks: Arc<clone::CloneTasks>,
    project_requests: RwLock<HashMap<String, Vec<RequestId>>>,
    /// Shutdowns of projects closed with [`Host::close_project_detached`].
    closing: Mutex<Vec<DetachedClose>>,
    /// One open at a time per window (see [`Host::opening`]).
    open_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

struct DetachedClose {
    root: Option<PathBuf>,
    handle: std::thread::JoinHandle<()>,
}

/// `projects` without the repeats of a project shown in several windows.
pub(crate) fn unique(projects: impl Iterator<Item = Arc<Project>>) -> Vec<Arc<Project>> {
    let mut out: Vec<Arc<Project>> = Vec::new();
    for project in projects {
        if !out.iter().any(|p| Arc::ptr_eq(p, &project)) {
            out.push(project);
        }
    }
    out
}

fn roots_overlap(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

/// How long exit waits for project shutdown before giving up.
const EXIT_SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl Host {
    /// Windows whose current project has this root.
    pub(crate) fn windows_for_root(&self, root: &Path) -> Vec<String> {
        let mut windows: Vec<_> =
            self.projects.read().iter().filter(|(_, p)| p.root == root).map(|(w, _)| w.clone()).collect();
        windows.sort();
        windows
    }

    /// The host, shared. Its projects apply their settings file when it changes on disk
    /// (`ops::project::apply_project_settings_file`), which needs the host they belong to.
    pub fn shared(mut self) -> Arc<Self> {
        Arc::new_cyclic(|this| {
            self.this = this.clone();
            self
        })
    }

    /// Sets the global event sink used for app-wide background task updates.
    pub fn with_global_sink(self, sink: SharedSink) -> Self {
        self.clone_tasks.set_sink(sink);
        self
    }

    /// Snapshot of currently running host-level background tasks (clone / checkout).
    pub fn active_tasks(&self) -> Vec<clone::ActiveTask> {
        self.clone_tasks.active_tasks()
    }

    pub fn new(config: HostConfig) -> Self {
        let HostConfig { config_dir, data_dir, local_data_dir, languages, syntax, sink_for, owner, runtime } = config;
        // Every sink the host hands out records diagnostics into the shared store first.
        let diagnostics: Arc<diagnostics_store::DiagnosticsStore> = Arc::default();
        let window_sink_for: Arc<dyn Fn(&str) -> SharedSink + Send + Sync> = Arc::from(sink_for);
        let sink_for: SinkFactory = diagnostics_store::recording_sink_factory(diagnostics.clone(), {
            let window_sink_for = window_sink_for.clone();
            Box::new(move |window| window_sink_for(window))
        });
        let clone_tasks = Arc::new(clone::CloneTasks::new(sink_for("main")));
        let host = Self {
            this: std::sync::Weak::new(),
            diagnostics,
            trust: Arc::new(trust::TrustStore::load(&config_dir, &data_dir)),
            global_settings: SettingsStore::load(&config_dir, None),
            warned_settings_files: Mutex::default(),
            rebase_editors: Default::default(),
            languages,
            syntax,
            config_dir,
            data_dir,
            local_data_dir,
            sink_for,
            window_sink_for,
            owner,
            runtime,
            projects: RwLock::default(),
            external_logs: RwLock::default(),
            requests: Arc::default(),
            clone_tasks,
            project_requests: RwLock::default(),
            closing: Mutex::default(),
            open_locks: Mutex::default(),
        };
        host.apply_proxy();
        host.apply_git_executable();
        host
    }

    /// Makes the proxy in the global settings file the proxy of every later connection and Git command.
    pub fn apply_proxy(&self) {
        let proxy = self.global_settings.effective().proxy;
        if let Some(problem) = proxy.problem() {
            tracing::warn!("HTTP proxy: {problem}");
        }
        ide_core::proxy_settings::set_proxy(proxy);
    }

    /// The tree-sitter grammars (blocks only if start-up warm-up is still running).
    pub fn syntax(&self) -> Arc<Syntax> {
        self.syntax.get_or_init(|| Arc::new(Syntax::new())).clone()
    }

    /// Every open project (all windows), once each.
    pub fn projects(&self) -> Vec<Arc<Project>> {
        unique(self.projects.read().values().cloned())
    }

    /// The windows that have a project open.
    pub fn windows(&self) -> Vec<String> {
        self.projects.read().keys().cloned().collect()
    }

    /// The project of `window` (or of the window owning it).
    pub fn project(&self, window: &str) -> IdeResult<Arc<Project>> {
        self.projects
            .read()
            .get((self.owner)(window))
            .cloned()
            .ok_or_else(|| IdeError::not_found("no project is open in this window"))
    }

    pub fn require_trust(&self, window: &str) -> IdeResult<()> {
        self.project(window)?.require_trust()
    }

    /// [`Self::require_trust`] for IDE-wide toolchain work (SDK detection, tool installs) that
    /// also runs from a window without a project, such as Settings opened from the Welcome
    /// screen: there is no project there to trust.
    pub fn require_trust_if_project(&self, window: &str) -> IdeResult<()> {
        match self.project(window) {
            Ok(project) => project.require_trust(),
            Err(_) => Ok(()),
        }
    }

    /// The window that owns what `window` starts.
    pub fn owner_window<'a>(&self, window: &'a str) -> &'a str {
        (self.owner)(window)
    }

    /// Event sink for things `window` starts: its
    /// project's window-scoped sink, or a sink for that window when no project is open.
    pub fn window_sink(&self, window: &str) -> SharedSink {
        match self.project(window) {
            Ok(p) => p.sink.clone(),
            Err(_) => (self.sink_for)((self.owner)(window)),
        }
    }

    /// Closes `window`'s project and waits until its language servers have shut down. Never call
    /// this on the UI event-loop thread: the shutdown runs on the async runtime, whose workers may
    /// themselves be waiting for the event loop. Use [`Self::close_project_detached`] there.
    pub fn close_project(&self, window: &str) {
        if let Some(shutdown) = self.begin_close(window, None) {
            self.wait_blocking(shutdown.handle);
        }
    }

    /// Like [`Self::close_project`], but returns once the project is detached from the window; its
    /// workers finish shutting down in the background, and [`Self::wait_for_closes_on_exit`] waits
    /// for them before the process exits.
    pub fn close_project_detached(&self, window: &str) {
        self.close_project_in_background(window, None);
    }

    fn close_project_for_switch(&self, window: &str, carried: &mut project::UntitledBuffers) {
        self.close_project_in_background(window, Some(carried));
    }

    fn close_project_in_background(&self, window: &str, carried: Option<&mut project::UntitledBuffers>) {
        if let Some(shutdown) = self.begin_close(window, carried) {
            let mut closing = self.closing.lock();
            closing.retain(|entry| !entry.handle.is_finished());
            closing.push(shutdown);
        }
    }

    /// Detaches the project from `window` synchronously so the caller (including the UI
    /// event-loop thread) never blocks on disk I/O or process shutdown, and returns the
    /// background handle that stops its workers.
    fn begin_close(&self, window: &str, carried: Option<&mut project::UntitledBuffers>) -> Option<DetachedClose> {
        let owner = self.owner_window(window);
        self.external_logs.write().remove(owner);
        let (project, requests) = {
            // A request registering after the drain must not resolve the old project.
            let mut project_requests = self.project_requests.write();
            let mut projects = self.projects.write();
            (projects.remove(window), project_requests.remove(owner).unwrap_or_default())
        };
        for request in requests {
            self.cancel_request(request);
        }
        let project = project?;
        if project.views.detach(window) {
            tracing::info!(window, root = %project.root.display(), "window left a project open elsewhere");
            return None;
        }
        // Only the last view carries drafts out of this registry. Determine that
        // at detach, so simultaneous departures cannot both skip the transfer.
        if let Some(carried) = carried {
            *carried = project.documents.untitled_buffers();
        }
        project.closed.cancel();
        project.files_events_active.store(false, std::sync::atomic::Ordering::Release);
        // The producers will re-report when a project reopens; until then the snapshot
        // must not answer for files whose project is gone.
        self.diagnostics.forget_root(&project.root);
        if !project.light && self.windows_for_root(&project.root).is_empty() {
            crate::github_auth::clear_project_env(&project);
        }
        let root = (!project.light).then(|| project.root.clone());
        let runtime = self.runtime.clone();
        let handle = std::thread::spawn(move || {
            runtime.block_on(project.lsp.shutdown_all());
            // Dropping the project stops its file watcher and index worker, which first finish the
            // batch they are applying, so it isn't done on the closing caller's thread.
            #[cfg(windows)]
            project.stop_language_server_watches();
            drop(project);
            // The project's buffers, index and caches are dropped: hand their pages back.
            ide_core::memory::release_free_pages_soon();
        });
        Some(DetachedClose { root, handle })
    }

    /// Waits for every detached close to finish.
    #[cfg(test)]
    pub(crate) fn wait_detached_closes(&self) {
        let pending: Vec<_> = self.closing.lock().drain(..).collect();
        for shutdown in pending {
            self.wait_blocking(shutdown.handle);
        }
    }

    /// Waits only for detached closes whose root overlaps `root`, so opening an unrelated project
    /// never blocks on another project's background shutdown.
    pub(crate) fn wait_detached_closes_for(&self, root: &std::path::Path) {
        let matching = {
            let mut closing = self.closing.lock();
            closing.retain(|entry| !entry.handle.is_finished());
            let mut wait = Vec::new();
            let mut keep = Vec::new();
            for entry in closing.drain(..) {
                if entry.root.as_deref().is_some_and(|other| roots_overlap(other, root)) {
                    wait.push(entry.handle);
                } else {
                    keep.push(entry);
                }
            }
            *closing = keep;
            wait
        };
        for handle in matching {
            self.wait_blocking(handle);
        }
    }

    fn wait_blocking(&self, shutdown: std::thread::JoinHandle<()>) {
        Self::in_place(move || {
            if let Err(error) = shutdown.join() {
                tracing::error!("project shutdown thread failed: {error:?}");
            }
        });
    }

    /// Runs blocking work on this thread. On a worker of a multi-thread runtime the
    /// runtime is told first, so the worker's other tasks move to another thread.
    pub(crate) fn in_place<T>(work: impl FnOnce() -> T) -> T {
        if tokio::runtime::Handle::try_current()
            .is_ok_and(|handle| handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
        {
            tokio::task::block_in_place(work)
        } else {
            work()
        }
    }

    /// Called before the desktop runtime exits, on the event-loop thread: waits for the projects
    /// still closing, but no longer than [`EXIT_SHUTDOWN_WAIT`], so a runtime worker stuck on the
    /// event loop cannot keep the process from exiting.
    pub fn wait_for_closes_on_exit(&self) {
        let pending: Vec<_> = self.closing.lock().drain(..).map(|entry| entry.handle).collect();
        let deadline = std::time::Instant::now() + EXIT_SHUTDOWN_WAIT;
        while pending.iter().any(|handle| !handle.is_finished()) {
            if std::time::Instant::now() >= deadline {
                tracing::warn!("project shutdown did not finish within {EXIT_SHUTDOWN_WAIT:?}; exiting anyway");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Stops the language servers still running, for a quit that closes no windows.
    pub fn stop_processes_on_exit(&self) {
        for project in self.projects() {
            project.lsp.kill_all();
        }
    }

    // ---- cancellable requests: the UI allocates ids, `cancel_request` cancels ----

    pub fn begin_request(&self, id: RequestId) -> CancellationToken {
        self.requests.begin(id)
    }

    pub fn begin_project_request(&self, window: &str, id: RequestId) -> CancellationToken {
        let token = self.begin_project_read_request(window, id);
        if self.project(window).is_ok_and(|p| !p.is_trusted()) {
            token.cancel();
        }
        token
    }

    /// Read-only work remains cancellable/disposed with its window in restricted projects.
    pub fn begin_project_read_request(&self, window: &str, id: RequestId) -> CancellationToken {
        let token = self.begin_request(id);
        self.project_requests.write().entry(self.owner_window(window).to_owned()).or_default().push(id);
        token
    }

    pub fn end_request(&self, id: RequestId) {
        for ids in self.project_requests.write().values_mut() {
            ids.retain(|entry| *entry != id);
        }
        self.requests.end(id);
    }

    /// Cancels request `id`, also when it has not begun yet (it then starts out cancelled).
    pub fn cancel_request(&self, id: RequestId) {
        self.requests.cancel(id);
    }

    /// The lock an open of `window` holds from its check for the current project to its
    /// insert: two opens racing (a double click, a launch path and a restore) would each start
    /// an index, language servers and watchers, and the second would replace the first unclosed.
    pub(crate) fn opening(&self, window: &str) -> Arc<parking_lot::Mutex<()>> {
        self.open_locks.lock().entry(window.to_owned()).or_default().clone()
    }

    pub(crate) fn insert_project(&self, window: &str, project: Arc<Project>) {
        self.projects.write().insert(window.to_owned(), project);
    }
}

impl Host {
    /// Global Settings › Version Control › Git › Path to Git executable, for git started outside
    /// a project's repositories (clone, init, gh). A project's own value stays
    /// with its repositories ([`Project::repos`]).
    pub fn apply_git_executable(&self) {
        let exe = self.global_settings.read_effective(|s| s.vcs.git.executable.trim().to_owned());
        ide_vcs::set_default_git_executable((!exe.is_empty()).then(|| Path::new(&exe)));
    }

    /// Settings › Version Control › Git › Enable Git integration, as it applies to `window`
    /// (its project's effective value, the global one without a project).
    pub fn git_enabled(&self, window: &str) -> bool {
        match self.project(window) {
            Ok(project) => project.git_enabled(),
            Err(_) => self.global_settings.read_effective(|s| s.vcs.git.enabled),
        }
    }

    /// Fails while Git integration is switched off for `window`: commands that start git
    /// outside the project's repositories (clone, init, an external log) check it first.
    pub fn ensure_git_enabled(&self, window: &str) -> IdeResult<()> {
        if self.git_enabled(window) {
            Ok(())
        } else {
            Err(ide_core::IdeError::unavailable("Git integration is disabled in Settings › Version Control › Git"))
        }
    }
}

/// Where language servers' stderr is saved: `<dir>/<server>.log`.
pub fn set_language_server_log_dir(dir: std::path::PathBuf) {
    ide_lsp::set_server_log_dir(dir);
}
