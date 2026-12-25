use crate::events::{TauriSink, coalescing_sink};
use bashko_host::OpenedProject;
use ide_core::{EventSink, IdeEvent, IdeResult, SharedSink};
use ide_language::{LanguageRegistry, Syntax};
use ide_workspace::RecentProjects;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::AppHandle;

pub use bashko_host::{Host, Project};

/// Process-wide state shared by all windows: the backend [`Host`] (reachable
/// through `Deref`) plus what only the desktop shell has.
pub struct AppState {
    pub app: AppHandle,
    pub host: Arc<Host>,
    pub startup: Startup,
    pub recent: RecentProjects,
    /// Credential prompts of `ssh` / `git` child processes (`None` if it failed to start).
    pub askpass: Option<bashko_host::askpass::AskpassServer>,
    /// Broadcasts to every window.
    pub sink: SharedSink,
}

impl std::ops::Deref for AppState {
    type Target = Host;
    fn deref(&self) -> &Host {
        &self.host
    }
}

/// Start-up timings (`app_metrics`).
#[derive(Debug)]
pub struct Startup {
    /// Process start → `main` (exec, code-signature scan, dynamic loading).
    pub process_to_main: Option<Duration>,
    /// Process start → `AppState::new` (Tauri / WebView boot before our code).
    pub process_to_setup: Option<Duration>,
    /// Time spent in `AppState::new`.
    pub setup: Duration,
    /// Process start → first IPC call that reached [`AppState::note_ipc`].
    pub first_ipc: OnceLock<Duration>,
}

impl AppState {
    pub fn new(app: AppHandle, local_data_dir: std::path::PathBuf) -> Result<Self, Box<dyn std::error::Error>> {
        ide_workspace::process::mark_start();
        let process_to_main = ide_workspace::process::before_main();
        let process_to_setup = ide_workspace::process::process_age();
        let started = std::time::Instant::now();
        // Grammar set-up is not needed for the first paint: build it off the main thread.
        let syntax: Arc<OnceLock<Arc<Syntax>>> = Arc::default();
        {
            let syntax = syntax.clone();
            std::thread::Builder::new().name("openidea-syntax-init".into()).spawn(move || {
                syntax.get_or_init(|| Arc::new(Syntax::new()));
            })?;
        }
        // `OPENIDEA_CONFIG_DIR` / `OPENIDEA_DATA_DIR` move these; an unusable value fails the start.
        let config_dir = bashko_host::data_dirs::config_dir(&app.config().identifier)?;
        let data_dir = bashko_host::data_dirs::data_dir(&app.config().identifier)?;
        std::fs::create_dir_all(&config_dir)?;
        std::fs::create_dir_all(&data_dir)?;
        if let Err(error) = std::fs::create_dir_all(&local_data_dir) {
            tracing::warn!(?local_data_dir, %error, "cannot create local data directory");
        }
        tracing::info!(?data_dir, ?local_data_dir, "application data directories");
        // Saved git HTTPS credentials (askpass answers them silently).
        bashko_host::git_creds::init(data_dir.join("git-credentials.json"));
        // File › Invalidate Caches… requested at the last run.
        let removed = ide_workspace::caches::apply_pending(&data_dir, &local_data_dir);
        if !removed.is_empty() {
            tracing::info!("invalidated caches: {removed:?}");
        }
        let runtime = tauri::async_runtime::handle().inner().clone();
        let global_sink = coalescing_sink(Arc::new(TauriSink { app: app.clone(), window: None }), runtime.clone());
        let languages = Arc::new(LanguageRegistry::load(Some(&config_dir.join("languages")))?);
        let sink_app = app.clone();
        let sink_runtime = runtime.clone();
        let host = Host::new(bashko_host::HostConfig {
            config_dir: config_dir.clone(),
            data_dir: data_dir.clone(),
            local_data_dir,
            languages: languages.clone(),
            syntax,
            sink_for: Box::new(move |window| {
                coalescing_sink(
                    Arc::new(TauriSink { app: sink_app.clone(), window: Some(window.to_owned()) }),
                    sink_runtime.clone(),
                )
            }),
            owner: Self::owner_window,
            runtime,
        })
        .with_global_sink(global_sink.clone())
        .shared();
        let askpass = start_askpass(&app);
        Ok(Self {
            recent: RecentProjects::load(&config_dir),
            askpass,
            sink: global_sink,
            host,
            startup: Startup {
                process_to_main,
                process_to_setup,
                setup: started.elapsed(),
                first_ipc: OnceLock::new(),
            },
            app,
        })
    }

    /// Records the first IPC call for the start-up metric.
    pub fn note_ipc(&self) {
        self.startup.first_ipc.get_or_init(|| {
            let age = ide_workspace::process::process_age().unwrap_or_else(ide_workspace::process::uptime);
            let ms = |d: Option<Duration>| d.map_or(f64::NAN, |d| d.as_secs_f64() * 1000.0);
            tracing::info!(
                "startup: first IPC {:.0} ms after process start (main {:.0} ms, setup at {:.0} ms, took {:.1} ms)",
                age.as_secs_f64() * 1000.0,
                ms(self.startup.process_to_main),
                ms(self.startup.process_to_setup),
                self.startup.setup.as_secs_f64() * 1000.0
            );
            age
        });
    }

    /// The window that owns what `window` starts: a settings window's parent, else `window`.
    pub fn owner_window(window: &str) -> &str {
        crate::windows::auxiliary_parent(window).unwrap_or(window)
    }

    /// Opens `root` in `window` and records it in the recent projects.
    pub fn open_project(&self, window: &str, root: &Path) -> IdeResult<OpenedProject> {
        let opened = self.host.open_project_with_untitled(window, root)?;
        if let Err(error) = self.record_project(&opened.project) {
            tracing::warn!(%error, "cannot record the opened project in recent projects");
        }
        Ok(opened)
    }

    /// Applies Settings › General › Project › recent projects limit (0 = the default cap),
    /// trimming the stored list when the cap went down.
    pub fn sync_recent_limit(&self) -> IdeResult<()> {
        let limit = self.host.global_settings.effective().general.recent_projects_limit;
        self.recent.set_max(if limit == 0 { ide_workspace::recent::MAX_RECENT_PROJECTS } else { limit as usize })
    }

    pub fn record_project(&self, project: &Project) -> IdeResult<()> {
        self.sync_recent_limit()?;
        bashko_host::ops::project::record_recent(&self.recent, project)?;
        crate::jump_list::refresh(&self.app, self.recent.list());
        Ok(())
    }

    /// Opens `window` in LightEdit, optionally with a loose file.
    pub fn open_light(&self, window: &str, file: Option<&Path>) -> IdeResult<OpenedProject> {
        let opened = self.host.open_light_with_untitled(window, file)?;
        Ok(opened)
    }

    /// Called on the event-loop thread (window destruction, the `close_project`
    /// command), so it must not wait for the project's workers to shut down.
    pub fn close_project(&self, window: &str) {
        crate::system_notifications::clear_window(window);
        self.host.close_project_detached(window);
    }
}

/// The window that shows a credential prompt asked while `focused` has focus. Settings (Test
/// Connection asks for a key's passphrase) and Get from VCS (a clone asks for a password) show it
/// themselves: they stay above their project window, which would hide the prompt. Other
/// auxiliary windows hand it to their project window.
fn askpass_window(focused: &str) -> String {
    use crate::windows::AuxKind;
    match crate::windows::auxiliary(focused) {
        Some((AuxKind::Settings | AuxKind::Clone, _)) => focused.to_owned(),
        _ => AppState::owner_window(focused).to_owned(),
    }
}

/// Serves askpass prompts to the focused window and routes `git`'s prompts there.
fn start_askpass(app: &AppHandle) -> Option<bashko_host::askpass::AskpassServer> {
    let exe = std::env::current_exe().ok()?;
    let handle = app.clone();
    let on_prompt = Arc::new(move |p: bashko_host::askpass::AskpassPrompt| {
        let window = crate::windows::target_window(&handle).map(|w| askpass_window(w.label()));
        TauriSink { app: handle.clone(), window }.emit(IdeEvent::Askpass {
            id: p.id,
            prompt: p.prompt,
            kind: p.kind,
            remember: p.remember,
        });
    });
    match bashko_host::askpass::AskpassServer::start(exe, on_prompt) {
        Ok(server) => {
            ide_vcs::set_git_command_observer(
                bashko_host::askpass::COMMAND_ENV,
                Arc::new(|id, success, stderr| {
                    if let Some(store) = bashko_host::git_creds::get() {
                        store.command_finished(id, success, stderr);
                    }
                }),
            );
            ide_vcs::set_askpass_env(server.env());
            Some(server)
        }
        Err(e) => {
            tracing::warn!("askpass unavailable: {}", e.message);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn credential_prompts_show_in_settings_and_get_from_vcs_windows() {
        assert_eq!(super::askpass_window("main"), "main");
        assert_eq!(super::askpass_window("settings-main"), "settings-main");
        assert_eq!(super::askpass_window("clone-project-2"), "clone-project-2");
        assert_eq!(super::askpass_window("diff-main-0"), "main");
    }
}
