//! One open project folder: documents, index, language servers, repositories,
//! watchers and the per-project services, opened by [`crate::Host::open_project`].

use crate::Host;
use ide_core::workflow_settings::VcsMappings;
use ide_core::{CancellationToken, IdeError, IdeEvent, IdeResult, LanguageId, SharedSink};
use ide_index::ProjectIndex;
use ide_language::{FileTypes, LanguageRegistry, SyntaxCache};
use ide_lsp::LspManager;
use ide_syntax::StructureService;
use ide_text::{AppliedChange, ByteEdit};
use ide_vcs::{FileStatus, Repo, Repos};
use ide_vfs::Watcher;
use ide_workspace::documents::DocumentObserver;
use ide_workspace::{DocumentInfo, Documents, FileMoves, LocalHistory, ProjectRoots, SettingsStore, SourceFolder};
use parking_lot::{Mutex, RwLock};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

type VcsStatusFlight = crate::singleflight::Singleflight<crate::ops::vcs::VcsStatusKey, IdeResult<Vec<FileStatus>>>;

pub struct Project {
    pub(crate) trusted: Arc<AtomicBool>,
    pub(crate) files_events_active: Arc<AtomicBool>,
    /// Cancelled synchronously when this project incarnation begins closing.
    pub(crate) closed: CancellationToken,
    /// Stops the background unwatched-document sync loop; cancelled with `closed`.
    unwatched_sync: CancellationToken,
    pub root: PathBuf,
    /// The project's event sink: every window it is open in ([`Self::views`]), recording
    /// diagnostics once.
    pub sink: SharedSink,
    /// The windows the project is open in.
    pub views: Arc<crate::ProjectViews>,
    /// The app's language definitions with this project's File Types applied.
    pub languages: Arc<LanguageRegistry>,
    pub settings: Arc<SettingsStore>,
    pub documents: Arc<Documents>,
    pub history: Arc<LocalHistory>,
    /// Undo stack of file move / rename refactorings.
    pub moves: FileMoves,
    /// Per refactoring in [`Self::moves`], where it put Git index entries: its undo moves only these back.
    pub(crate) index_moves: parking_lot::Mutex<std::collections::HashMap<u32, std::collections::HashSet<PathBuf>>>,
    pub index: Arc<ProjectIndex>,
    pub lsp: Arc<LspManager>,
    /// Git repositories: the one containing the project root and those nested below it.
    pub repos: Arc<RwLock<Repos>>,
    /// Set by a Retry that dropped repositories, until a scan updates the metadata watches.
    repos_retried: Arc<AtomicBool>,
    /// True once the initial background `scan_repositories` pass has completed so
    /// the interface can tell "no repository" from "not looked yet".
    repos_scanned: Arc<AtomicBool>,
    /// Explicitly opened external logs remain read-only and outside project indexing.
    pub(crate) external_log_repos: RwLock<Vec<Arc<Repo>>>,
    /// Incrementally maintained syntax trees of the open documents.
    pub syntax: Arc<SyntaxCache>,
    /// Tree-sitter structure queries (LSP fallback) over `syntax`.
    pub structure: Arc<StructureService>,
    /// Roots auto-detected from build files; see [`Project::roots`].
    pub detected_roots: Arc<RwLock<Vec<SourceFolder>>>,
    /// The excluded folders of the workspace's other projects; see [`member_excludes`].
    pub(crate) member_excludes: MemberExcludes,
    /// OpenIDEA's own runtime directories (`data_dir`, `local_data_dir`, and the server's
    /// `logs`/`run`/`server`), excluded whenever they sit inside a watched root so opening `~`
    /// or `/` cannot watch, index or snapshot the IDE's own state.
    internal_dirs: Vec<PathBuf>,
    /// The roots language servers serve besides the project folder (content roots, workspace
    /// projects); a file's framework UI mode looks for markers up to the one holding it.
    framework_roots: FrameworkRoots,
    /// Last reported trust state of attached workspace members, so trust changes on an
    /// attached-only root still emit `ProjectTrustChanged` for the workspace window.
    pub(crate) member_trust: RwLock<BTreeMap<PathBuf, bool>>,
    /// Per-project cache directory (build tool sync results…).
    pub cache_dir: PathBuf,
    pub(crate) watcher: Arc<Watcher>,
    /// Watchers of the Project Structure content roots outside the project folder.
    pub(crate) content_watchers: Mutex<Vec<(PathBuf, Watcher)>>,
    /// Watchers of folders outside the project that language servers registered file
    /// watchers for (a virtualenv elsewhere, a path dependency).
    #[cfg(not(windows))]
    lsp_watchers: Mutex<Vec<(PathBuf, Watcher)>>,
    #[cfg(windows)]
    lsp_watchers: Mutex<ide_vfs::RecursiveWatchSet>,
    pub(crate) _scratch_watcher: Option<Watcher>,
    /// Git metadata of repositories whose git directory lies outside the project folder.
    pub(crate) git_metadata: Option<Arc<ide_vcs::MetadataWatch>>,
    /// Coalesces overlapping full `vcs_status` walks for this project.
    pub(crate) vcs_status_flight: Arc<VcsStatusFlight>,
    /// Keeps open revision documents of a moving revision on what it names now.
    pub(crate) revision_documents: Arc<crate::ops::vcs::RevisionDocuments>,
    /// Bumped when an input of [`Self::exclude_globs`] on disk may have changed (a build or workspace file).
    exclusions_epoch: Arc<std::sync::atomic::AtomicU64>,
    /// A LightEdit window's loose files ([`Host::open_light`]): global settings only,
    /// nothing indexed, no repositories or project services, and language servers only for
    /// the files trusted on their own.
    pub light: bool,
    trust: Arc<crate::trust::TrustStore>,
}

/// What the language servers of a window serve.
enum ServerScope {
    Project {
        trusted: Arc<AtomicBool>,
    },
    /// Files without a project (LightEdit).
    LooseFiles,
}

pub(crate) type UntitledBuffers = Vec<(String, String, bool)>;

pub struct OpenedProject {
    pub project: Arc<Project>,
    /// The previous and new key of each carried draft. Absent when reusing the same project.
    pub carried_untitled: Option<BTreeMap<String, String>>,
}

/// The event that tells a window `index` is still indexing; none when it is idle.
fn indexing_state(index: &ProjectIndex) -> Option<IdeEvent> {
    let status = index.status();
    status.indexing.then_some(IdeEvent::IndexState {
        indexing: true,
        scan: status.scan,
        files: status.files,
        symbols: status.symbols,
    })
}

fn restore_untitled(project: &Project, carried: UntitledBuffers) -> BTreeMap<String, String> {
    carried
        .into_iter()
        .filter_map(|(key, text, dirty)| match project.documents.restore_untitled_buffer(&key, &text, dirty) {
            Ok(actual) => Some((key, actual)),
            Err(error) => {
                tracing::error!(%key, %error, "cannot restore carried untitled draft");
                None
            }
        })
        .collect()
}

impl Host {
    /// The project of folder `root` when a window has it open (not LightEdit).
    fn open_elsewhere(&self, root: &Path) -> Option<Arc<Project>> {
        self.projects.read().iter().find(|(_, p)| p.root == root && !p.light).map(|(_, p)| p.clone())
    }

    /// Gives `lsp` the servers, launch configuration and edit handling that `settings` choose for
    /// the window's folder `root`, or for each file's own folder when `scope` is loose files.
    fn configure_language_servers(
        &self,
        lsp: &Arc<LspManager>,
        root: &Path,
        settings: &Arc<SettingsStore>,
        documents: &Arc<Documents>,
        scope: ServerScope,
    ) {
        let window_trusted = match scope {
            ServerScope::Project { trusted } => Some(trusted),
            ServerScope::LooseFiles => None,
        };
        lsp.set_locale_hook(Box::new(|| "en".to_owned()));
        {
            let settings = settings.clone();
            let root = root.to_path_buf();
            let data_dir = self.local_data_dir.clone();
            let config_dir = self.config_dir.clone();
            let trust_store = self.trust.clone();
            lsp.set_config_hook(Box::new(move |cfg, server_root| {
                // A loose file's folder isn't a project: its workspace and settings files don't count.
                let effective = match &window_trusted {
                    None => settings.effective(),
                    Some(trusted) => {
                        let member = ide_workspace::workspace::Workspace::load(&root).ok().flatten().and_then(|w| {
                            w.projects
                                .into_iter()
                                .filter(|p| server_root.starts_with(p))
                                .max_by_key(|p| p.components().count())
                        });
                        resolve_lsp_server_context(
                            member.as_deref(),
                            trusted.load(Ordering::Acquire),
                            &trust_store,
                            &config_dir,
                            &settings,
                        )
                    }
                };
                crate::language_servers::configure(cfg, server_root, &data_dir, &effective);
            }));
        }
        {
            let settings = settings.clone();
            lsp.set_servers_hook(Box::new(move |_, defined| {
                crate::language_servers::enabled(defined, &settings.effective())
            }));
        }
        {
            // Weak: `documents` keeps `lsp` alive through its observers, so a strong handle here would be
            // a cycle that leaks every closed project's documents, registry and language manager.
            let documents = Arc::downgrade(documents);
            let replayed_documents = documents.clone();
            let recovered_documents = documents.clone();
            lsp.set_java_sources_replayed_hook(Box::new(move || {
                if let Some(documents) = replayed_documents.upgrade() {
                    documents.sync_after_disk_change();
                }
            }));
            lsp.set_jdt_recovery_hook(Box::new(move |doc, content, replace| {
                if let Some(documents) = recovered_documents.upgrade() {
                    let vd = content.document;
                    let _ = documents.replace_virtual_from_if(
                        doc,
                        &vd.text,
                        &vd.encoding,
                        vd.has_bom,
                        content.provider,
                        replace,
                    );
                }
            }));
        }
    }

    /// The windows of a project `window` opens, its sink, and the refresh of its revision
    /// documents that every repository change published through the sink asks for.
    fn project_sink(
        &self,
        window: &str,
    ) -> (Arc<crate::ProjectViews>, SharedSink, Arc<crate::ops::vcs::RevisionDocuments>) {
        let views = Arc::new(crate::ProjectViews::new(window, (self.window_sink_for)(window)));
        let revisions = crate::ops::vcs::RevisionDocuments::new(self.runtime.clone());
        let sink = revisions.observe(crate::diagnostics_store::recording(self.diagnostics.clone(), views.clone()));
        (views, sink, revisions)
    }

    pub fn open_project(&self, window: &str, root: &Path) -> IdeResult<Arc<Project>> {
        self.open_project_with_untitled(window, root).map(|result| result.project)
    }

    pub fn open_project_with_untitled(&self, window: &str, root: &Path) -> IdeResult<OpenedProject> {
        let started = std::time::Instant::now();
        let mut lap = started;
        let mut laps: Vec<(&str, u128)> = Vec::new();
        let mut mark = |name: &'static str| {
            laps.push((name, lap.elapsed().as_millis()));
            lap = std::time::Instant::now();
        };
        let root = ide_core::canonicalize(root)?;
        let opening = self.opening(window);
        let _opening = opening.lock();
        let mut carried = Vec::new();
        // Reject a damaged manifest before replacing the currently open project.
        ide_workspace::workspace::Workspace::load(&root)?;
        // The window reloaded (or asked again) for the project it already has: keep
        // it, with its warm index, language servers and unsaved documents.
        if let Ok(current) = self.project(window)
            && current.root == root
            && !current.light
        {
            current.views.replay(window, || indexing_state(&current.index));
            return Ok(OpenedProject { project: current, carried_untitled: None });
        }
        // One open of a folder at a time, whichever windows ask: the second joins the first.
        let opening_root = self.opening(&format!("root:{}", root.display()));
        let _opening_root = opening_root.lock();
        // A project whose last window is leaving meanwhile takes no new one: this opens anew.
        if let Some(shared) = self.open_elsewhere(&root)
            && shared.views.attach(window, (self.window_sink_for)(window))
        {
            self.close_project_for_switch(window, &mut carried);
            self.insert_project(window, shared.clone());
            let carried_untitled = Some(restore_untitled(&shared, carried));
            shared.views.replay(window, || indexing_state(&shared.index));
            tracing::info!(window, root = %root.display(), windows = ?shared.views.windows(), "joined an open project");
            return Ok(OpenedProject { project: shared, carried_untitled });
        }
        self.wait_detached_closes_for(&root);
        let (views, sink, revision_documents) = self.project_sink(window);
        let trusted = Arc::new(AtomicBool::new(self.trust.window_trusted(&root)?));
        let settings = SettingsStore::load(&self.config_dir, Some(&root));
        let detected_roots = Arc::new(RwLock::new(ide_workspace::roots::detect(&root)));
        let member_excludes: MemberExcludes = Arc::new(RwLock::new(member_excludes(&settings, &root)));
        let initial_member_trust: BTreeMap<PathBuf, bool> = ide_workspace::workspace::Workspace::load(&root)
            .ok()
            .flatten()
            .map(|ws| {
                ws.projects
                    .into_iter()
                    .filter(|p| p != &root)
                    .map(|p| {
                        let t = self.trust.trusted(&p).unwrap_or(false);
                        (p, t)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let internal_dirs = host_internal_dirs(&self.config_dir, &self.data_dir, &self.local_data_dir);
        let mut excludes = exclude_globs(&root, &settings.effective(), &detected_roots.read(), &member_excludes.read());
        excludes.extend(internal_exclude_globs(&root, &internal_dirs));
        let extra_roots = content_roots(&settings.effective(), &root, trusted.load(Ordering::Acquire));
        mark("roots");

        // The project's own registry: File Types associations may be project-scoped.
        let languages = Arc::new(self.languages.fork());
        languages.set_file_types(FileTypes::from_settings(&settings.effective().files, Some(&root)));
        let framework_roots: FrameworkRoots = Arc::new(RwLock::new(language_server_roots(&root, extra_roots.clone())));
        let documents = documents(&sink, &languages, Some(&root), &framework_roots);
        documents.set_file_defaults(ide_workspace::FileDefaults::from_settings(&settings.effective(), Some(&root)));
        let history = Arc::new(LocalHistory::open(&self.data_dir.join("history"), &root)?);
        {
            let history = history.clone();
            let retention = history_retention(&settings.effective());
            history.set_retention(retention);
            std::thread::Builder::new().name("openidea-history-prune".into()).spawn(move || {
                if let Err(e) = history.apply_retention(retention) {
                    tracing::warn!("local history: {e}");
                }
            })?;
        }
        let project_key = project_key(&root);
        let index = ProjectIndex::open(
            &root,
            &self.local_data_dir.join("index").join(&project_key),
            index_roots(&root, extra_roots.clone(), &settings.effective(), &member_excludes.read()),
            excludes.clone(),
            languages.clone(),
            self.syntax(),
            sink.clone(),
        )?;
        mark("index");
        let lsp = LspManager::new(root.clone(), languages.clone(), sink.clone());
        lsp.set_execution_allowed(trusted.load(Ordering::Acquire));
        lsp.set_content_roots(language_server_roots(&root, extra_roots.clone()));
        lsp.set_java_build_exclusions(&excludes);
        let settings = Arc::new(settings);
        self.configure_language_servers(
            &lsp,
            &root,
            &settings,
            &documents,
            ServerScope::Project { trusted: trusted.clone() },
        );
        let syntax = Arc::new(SyntaxCache::new(self.syntax()));
        documents.add_observer(Arc::new(SyntaxObserver(syntax.clone())));
        documents.add_observer(Arc::new(LspObserver(lsp.clone())));
        documents.add_observer(Arc::new(HistoryObserver::new(history.clone())));
        let closed = CancellationToken::new();
        let repos = Arc::new(RwLock::new(Repos::enclosing(&root)?));
        let repos_retried: Arc<AtomicBool> = Arc::default();
        let repos_scanned: Arc<AtomicBool> = Arc::default();
        for repo in repos.read().all() {
            repo.set_execution_allowed(trusted.load(Ordering::Acquire));
        }
        let git_metadata = git_metadata_watch(&root, &sink, &repos);
        if let Some(watch) = &git_metadata {
            watch.set_repos(repos.read().all(), &root);
        }
        // Shared handle: `unwatched_reason` is a live query on the watcher,
        // filled after `start` returns so the on-change callback can reach it.
        let watcher_weak = Arc::new(std::sync::OnceLock::<std::sync::Weak<Watcher>>::new());
        // One-shot latch for the post-start watch-limit warning (#1915): the
        // synchronous startup walk and a later batch can both observe it.
        let notify_watch_exhausted = Arc::new(AtomicBool::new(false));
        let files_events_active = Arc::new(AtomicBool::new(true));
        let vcs_status_flight: Arc<VcsStatusFlight> = Arc::default();
        let exclusions_epoch: Arc<std::sync::atomic::AtomicU64> = Arc::default();
        let watcher = {
            let vcs_status_flight = vcs_status_flight.clone();
            let exclusions_epoch = exclusions_epoch.clone();
            let repos = repos.clone();
            let git_metadata = git_metadata.clone();
            let settings = settings.clone();
            let index = index.clone();
            let documents = documents.clone();
            let languages = languages.clone();
            let sink = sink.clone();
            let root = root.clone();
            let detected_roots = detected_roots.clone();
            let member_excludes = member_excludes.clone();
            let internal_excludes = internal_exclude_globs(&root, &internal_dirs);
            let history = history.clone();
            let lsp = lsp.clone();
            let trusted = trusted.clone();
            let notify_watch_exhausted = notify_watch_exhausted.clone();
            let watcher_weak = watcher_weak.clone();
            let host = self.this.clone();
            let settings_file = settings.file(ide_workspace::settings::SettingsScope::Project).map(Path::to_path_buf);
            let repos_retried = repos_retried.clone();
            Watcher::start(
                &root.clone(),
                excludes.clone(),
                sink.clone(),
                Box::new(move |batch| {
                    let changed: Vec<PathBuf> = batch.created.iter().chain(&batch.modified).cloned().collect();
                    if !changed.is_empty()
                        || !batch.removed.is_empty()
                        || !batch.vcs.is_empty()
                        || !batch.ignore_rules.is_empty()
                        || !batch.excluded_dirs.is_empty()
                    {
                        vcs_status_flight.invalidate();
                    }
                    let (ignored, ignored_gone) = ignored_changes(batch);
                    index.ignore_rules_changed(&batch.ignore_rules);
                    index.update(&[&changed[..], &ignored].concat(), &[&batch.removed[..], &ignored_gone].concat());
                    lsp.project_files_changed(batch.created.iter().chain(&batch.removed));
                    watched_files_changed(&lsp, batch);
                    if ts_config_changed(changed.iter().chain(&batch.removed)) {
                        lsp.reconfigure_soon();
                    }
                    // Atomic saves by external tools surface as `created`.
                    documents.on_disk_changed(&[&changed[..], &ignored].concat());
                    // Dropped events: an open file's own may be among them.
                    if let Some(scope) = &batch.rescan {
                        documents.on_events_dropped(|path| scope.covers_file(path));
                    }
                    // A framework's root marker (`angular.json`) created or deleted: its
                    // templates gain or lose their mode. Markers in `node_modules` only
                    // count here when the folder isn't excluded (it is by default).
                    // Dependency files count when edited in place too.
                    if batch.created.iter().chain(&batch.removed).any(|p| languages.is_framework_marker(p))
                        || batch.modified.iter().any(|p| languages.is_content_marker(p))
                    {
                        documents.redetect_languages();
                    }
                    record_external_changes(&history, &changed, &batch.removed);
                    // The project's settings file, edited outside the Settings UI (it may be ignored).
                    if let Some(file) = &settings_file
                        && changed.iter().chain(&batch.removed).chain(&batch.ignored).any(|p| p == file)
                        && let Some(host) = host.upgrade()
                    {
                        crate::ops::project::project_settings_file_changed(&host, &root);
                    }
                    // A repository was cloned / initialised / removed below the project:
                    // its `.git/HEAD` appeared or went. A linked worktree's `.git` is a
                    // plain gitfile, and that file is the only marker written inside the
                    // worktree itself, so the `.git` path counts too.
                    let known = repos.read().roots();
                    let mut git_dirs = changed.iter().chain(&batch.removed).chain(&batch.vcs).any(|p| {
                        let dir = if p.ends_with(".git/HEAD") {
                            p.parent().and_then(Path::parent)
                        } else if p.ends_with(".git") {
                            p.parent()
                        } else {
                            None
                        };
                        let Some(dir) = dir else { return false };
                        known.iter().any(|r| r == dir) != p.exists()
                    });
                    // A linked worktree was registered or unregistered in the main
                    // gitdir: `git worktree add` / `remove` creates or deletes
                    // `.git/worktrees/<name>`. Its own gitfile is written before the
                    // watcher can watch the new directory, so this entry is what
                    // Linux per-directory watchers see.
                    git_dirs |= batch.vcs.iter().any(|p| {
                        let rest: Vec<_> = p
                            .components()
                            .skip_while(|c| c.as_os_str() != ".git")
                            .skip(1) // the `.git` component itself
                            .map(|c| c.as_os_str().to_string_lossy().into_owned())
                            .collect();
                        matches!(rest.as_slice(), [first, ..] if first == "worktrees" && rest.len() <= 2)
                    });
                    // `git worktree add` writes the worktree's gitfile before its gitdir's
                    // `HEAD`: a rescan in between finds no repository there yet, so that `HEAD`
                    // rescans too while its worktree is unknown and one a rescan would find.
                    git_dirs |= batch.vcs.iter().any(|p| {
                        let Some(gitdir) = p.parent().filter(|_| p.ends_with("HEAD")) else { return false };
                        if !gitdir.parent().is_some_and(|d| d.ends_with(".git/worktrees")) {
                            return false;
                        }
                        // `gitdir` may be relative to itself (`git worktree add --relative-paths`).
                        let worktree = std::fs::read_to_string(gitdir.join("gitdir"))
                            .and_then(|gitfile| ide_core::canonicalize(gitdir.join(gitfile.trim())));
                        worktree.ok().as_deref().and_then(Path::parent).is_some_and(|dir| {
                            !known.iter().any(|r| r == dir) && repository_searched(&root, dir, &settings.effective())
                        })
                    });
                    // A repository folder moved or restored into the project: no `.git` event is
                    // written inside it before the watcher sees the new directory, its creation is
                    // the signal. A `git clone` / `git init` inside the project already arrives
                    // through the `.git` paths above; this covers the whole tree being brought in.
                    git_dirs |= batch.created.iter().any(|p| p.join(".git").exists());
                    // A repository folder or symlink removed from the project: removing a symlink
                    // reports only the link path itself, not a `.git` entry inside it.
                    git_dirs |= batch.removed.iter().any(|p| known.iter().any(|r| r == p || r.starts_with(p)));
                    // Build files, conventional folders, or linked Git worktrees changed: re-detect roots.
                    let touched = changed.iter().chain(&batch.removed).filter_map(|p| p.strip_prefix(&root).ok());
                    let touched: Vec<&Path> = touched.collect();
                    let build_roots_changed = touched.iter().copied().any(ide_workspace::roots::affects_roots);
                    // The excluded folders also come from POMs (unlinked projects) and the workspace file.
                    if build_roots_changed
                        || touched.iter().any(|p| {
                            *p == Path::new(ide_workspace::workspace::FILE) || p.ends_with(".mvn/maven.config")
                        })
                    {
                        exclusions_epoch.fetch_add(1, Ordering::AcqRel);
                    }
                    let removed_worktree = !batch.removed.is_empty()
                        && detected_roots.read().iter().any(|r| {
                            r.is_detected_worktree() && batch.removed.iter().any(|p| *p == root.join(&r.path))
                        });
                    if build_roots_changed || git_dirs || removed_worktree {
                        let fresh = ide_workspace::roots::detect(&root);
                        if *detected_roots.read() != fresh {
                            // Detected excluded folders (`target`, `build`, linked worktrees)
                            // leave the index and watcher too.
                            let effective = settings.effective();
                            let members = member_excludes.read();
                            let mut fresh_excludes = exclude_globs(&root, &effective, &fresh, &members);
                            fresh_excludes.extend(internal_excludes.iter().cloned());
                            index.set_scope(
                                index_roots(
                                    &root,
                                    content_roots(&effective, &root, trusted.load(Ordering::Acquire)),
                                    &effective,
                                    &members,
                                ),
                                fresh_excludes.clone(),
                            );
                            if let Some(watcher) = watcher_weak.get().and_then(std::sync::Weak::upgrade) {
                                watcher.set_excludes(&fresh_excludes);
                            }
                            drop(members);
                            // After the write: the settings hook reads the detected roots.
                            *detected_roots.write() = fresh;
                            sink.emit(IdeEvent::ProjectRootsChanged { root: root.clone().into() });
                        }
                    }
                    if git_dirs {
                        scan_repositories(
                            &root,
                            &repos,
                            git_metadata.as_deref(),
                            &settings,
                            &sink,
                            trusted.load(Ordering::Acquire),
                            &repos_retried,
                        );
                    }
                    let vcs: Vec<PathBuf> = batch.vcs.iter().filter(|p| vcs_path_changed(p)).cloned().collect();
                    let touched = [&changed[..], &batch.removed, &batch.ignored, &vcs].concat();
                    forget_blames(repos.read().all(), &touched);
                    emit_mailmap_changed(&sink, repos.read().all(), &touched, git_metadata.as_deref(), &root);
                    if git_dirs {
                        sink.emit(IdeEvent::VcsChanged { root: root.clone().into() });
                    } else if !vcs.is_empty() {
                        emit_vcs_changed(&sink, &root, repos.read().all(), &vcs);
                    }
                    // A watch limit hit after startup (per-directory mode, Linux):
                    // folders past the limit never sync — surface it once, like
                    // the polling fallback below (#1915). The check itself is
                    // deferred to here, on a batch that already had events.
                    if !notify_watch_exhausted.load(Ordering::Relaxed)
                        && let Some(msg) =
                            watcher_weak.get().and_then(std::sync::Weak::upgrade).and_then(|w| w.unwatched_reason())
                    {
                        sink.emit(IdeEvent::Notify {
                            level: ide_core::event::NotifyLevel::Warning,
                            title: "External file changes sync may be slow".into(),
                            body: Some(msg),
                        });
                        notify_watch_exhausted.store(true, Ordering::Relaxed);
                    }
                }),
            )?
        };
        let watcher = Arc::new(watcher);
        let _ = watcher_weak.set(Arc::downgrade(&watcher));
        if let Some(reason) = watcher.polling() {
            sink.emit(IdeEvent::Notify {
                level: ide_core::event::NotifyLevel::Warning,
                title: "External file changes sync may be slow".into(),
                body: Some(reason.into()),
            });
        }
        // A watch can also be refused part-way through the synchronous startup
        // walk (large tree, SYNC_WATCH_BUDGET) — after start() returns, before
        // any batch. Emit the same warning so the limit isn't silent there either.
        if let Some(reason) = watcher.unwatched_reason() {
            sink.emit(IdeEvent::Notify {
                level: ide_core::event::NotifyLevel::Warning,
                title: "External file changes sync may be slow".into(),
                body: Some(reason),
            });
            notify_watch_exhausted.store(true, Ordering::Relaxed);
        }
        // Scratch files live outside the project; watch them too so the
        // Project view and open editors follow changes made there.
        let scratch_watcher = {
            let dir = self.data_dir.join("scratches");
            let documents = documents.clone();
            std::fs::create_dir_all(&dir).ok().and_then(|()| {
                Watcher::start(
                    &dir,
                    Vec::new(),
                    sink.clone(),
                    Box::new(move |batch| {
                        let changed: Vec<PathBuf> = batch.created.iter().chain(&batch.modified).cloned().collect();
                        documents.on_disk_changed(&changed);
                        if let Some(scope) = &batch.rescan {
                            documents.on_events_dropped(|path| scope.covers_file(path));
                        }
                    }),
                )
                .map_err(|e| tracing::warn!("scratches watcher: {e}"))
                .ok()
            })
        };

        let content_watchers = extra_roots
            .iter()
            .filter_map(|r| {
                let globs = root_globs(&settings.effective(), &member_excludes.read(), r);
                let w = content_root_watcher(
                    r,
                    globs.as_deref().unwrap_or(&excludes),
                    &sink,
                    &index,
                    &documents,
                    &history,
                    &lsp,
                    &repos,
                )?;
                Some((r.clone(), w))
            })
            .collect();
        mark("watcher");

        // The source keeps its documents until fallible destination setup finishes.
        self.close_project_for_switch(window, &mut carried);
        self.wait_detached_closes_for(&root);
        // Detaching the previous project may have cleared its indexing state in this window;
        // re-send the new project's state if its scan already started above.
        views.replay(window, || indexing_state(&index));
        {
            let (root, repos, settings, sink) = (root.clone(), repos.clone(), settings.clone(), sink.clone());
            let git_metadata = git_metadata.clone();
            let (retried, scanned) = (repos_retried.clone(), repos_scanned.clone());
            let trusted = trusted.load(Ordering::Acquire);
            if let Err(error) = std::thread::Builder::new().name("openidea-vcs-roots".into()).spawn(move || {
                scan_repositories(&root, &repos, git_metadata.as_deref(), &settings, &sink, trusted, &retried);
                scanned.store(true, Ordering::Release);
            }) {
                tracing::warn!(%error, "cannot start repository scan");
            }
        }
        mark("git");
        tracing::info!("opened {} in window {window} in {} ms {laps:?}", root.display(), started.elapsed().as_millis());

        let project = Arc::new(Project {
            trusted,
            unwatched_sync: closed.child_token(),
            closed,
            root,
            sink,
            views,
            languages,
            settings,
            documents,
            history,
            moves: FileMoves::new(),
            index_moves: Default::default(),
            index,
            lsp,
            repos,
            repos_retried,
            repos_scanned,
            external_log_repos: RwLock::default(),
            structure: Arc::new(StructureService::new(syntax.clone())),
            syntax,
            detected_roots,
            member_excludes,
            internal_dirs,
            framework_roots,
            member_trust: RwLock::new(initial_member_trust),
            cache_dir: self.local_data_dir.join("cache").join(&project_key),
            watcher,
            content_watchers: Mutex::new(content_watchers),
            lsp_watchers: Mutex::default(),
            _scratch_watcher: scratch_watcher,
            git_metadata,
            vcs_status_flight,
            exclusions_epoch,
            files_events_active,
            revision_documents,
            light: false,
            trust: self.trust.clone(),
        });
        project.revision_documents.bind(&project);
        {
            let weak = Arc::downgrade(&project);
            project.lsp.set_candidates_hook(Box::new(move |q, cancel| {
                weak.upgrade().map(|p| p.reference_candidates(q, cancel)).unwrap_or_default()
            }));
        }
        {
            let weak = Arc::downgrade(&project);
            project.lsp.set_file_watch_roots_hook(Box::new(move |roots| {
                if let Some(p) = weak.upgrade() {
                    p.watch_for_language_servers(roots);
                }
            }));
        }
        {
            let weak = Arc::downgrade(&project);
            project.lsp.set_project_excludes_hook(Box::new(move || {
                weak.upgrade().map(|p| p.exclude_globs()).unwrap_or_default()
            }));
        }
        self.insert_project(window, project.clone());
        let carried_untitled = Some(restore_untitled(&project, carried));
        project.start_unwatched_document_sync(&self.runtime);
        if project.is_trusted() {
            let p = project.clone();
            self.runtime.spawn_blocking(move || {
                crate::github_auth::apply_to_project(&p);
            });
        }
        Ok(OpenedProject { project, carried_untitled })
    }
}

impl Host {
    /// Opens `window` for editing loose files (LightEdit), `file` first: documents
    /// with syntax highlighting, saving and Local History over the global settings,
    /// without an index, repositories or project settings. The window is never
    /// trusted; language servers and formatters serve the files the user trusts
    /// one by one ([`Project::require_file_trust`]). A window already in LightEdit keeps its session; only its watchers grow.
    pub fn open_light(&self, window: &str, file: &Path) -> IdeResult<Arc<Project>> {
        self.open_light_with_untitled(window, Some(file)).map(|result| result.project)
    }

    /// LightEdit without a file (a welcome window's File › New File): rooted
    /// at the user's home folder, watching nothing until a buffer is saved
    /// into a real folder ([`Project::watch_light_dir`]).
    pub fn open_light_empty(&self, window: &str) -> IdeResult<Arc<Project>> {
        self.open_light_with_untitled(window, None).map(|result| result.project)
    }

    pub fn open_light_with_untitled(&self, window: &str, file: Option<&Path>) -> IdeResult<OpenedProject> {
        if let Some(file) = file {
            let file = ide_core::canonicalize(file)?;
            if file.is_dir() {
                return Err(IdeError::invalid(format!("{} is a folder", file.display())));
            }
            let dir = file.parent().ok_or_else(|| IdeError::invalid("no parent folder"))?;
            return self.open_light_in(window, dir.to_path_buf(), Some(dir));
        }
        let dir = dirs::home_dir().unwrap_or_else(std::env::temp_dir);
        self.open_light_in(window, dir, None)
    }

    fn open_light_in(&self, window: &str, dir: PathBuf, watch_dir: Option<&Path>) -> IdeResult<OpenedProject> {
        let opening = self.opening(window);
        let _opening = opening.lock();
        if let Ok(current) = self.project(window)
            && current.light
        {
            if let Some(dir) = watch_dir {
                current.watch_light_dir(dir);
            }
            return Ok(OpenedProject { project: current, carried_untitled: None });
        }
        if let Some(dir) = watch_dir {
            self.wait_detached_closes_for(dir);
        }
        let (views, sink, revision_documents) = self.project_sink(window);
        let settings = Arc::new(SettingsStore::load(&self.config_dir, None));
        let effective = settings.effective();
        let languages = Arc::new(self.languages.fork());
        languages.set_file_types(FileTypes::from_settings(&effective.files, None));
        let documents = documents(&sink, &languages, None, &FrameworkRoots::default());
        documents.set_file_defaults(ide_workspace::FileDefaults::from_settings(&effective, None));
        let history = Arc::new(LocalHistory::open(&self.data_dir.join("history"), &dir)?);
        history.set_retention(history_retention(&effective));
        let index = ProjectIndex::unindexed(&dir, languages.clone(), self.syntax(), sink.clone())?;
        let lsp = LspManager::new(dir.clone(), languages.clone(), sink.clone());
        let trust = self.trust.clone();
        lsp.set_loose_files(Box::new(move |file| trust.file_trusted(file)));
        self.configure_language_servers(&lsp, &dir, &settings, &documents, ServerScope::LooseFiles);
        let syntax = Arc::new(SyntaxCache::new(self.syntax()));
        documents.add_observer(Arc::new(SyntaxObserver(syntax.clone())));
        documents.add_observer(Arc::new(LspObserver(lsp.clone())));
        documents.add_observer(Arc::new(HistoryObserver::new(history.clone())));
        let watcher = match watch_dir {
            Some(dir) => light_watcher(dir, &sink, &documents, &history)?,
            // A quiet private folder stands in until the first save brings a
            // real folder in.
            None => {
                let idle = self.local_data_dir.join("light-edit");
                std::fs::create_dir_all(&idle)?;
                light_watcher(&idle, &sink, &documents, &history)?
            }
        };
        let project_key = project_key(&dir);
        let closed = CancellationToken::new();
        let trusted = Arc::new(AtomicBool::new(false));
        let project = Arc::new(Project {
            trusted,
            unwatched_sync: closed.child_token(),
            closed,
            sink,
            views,
            languages,
            settings,
            documents,
            history,
            moves: FileMoves::new(),
            index_moves: Default::default(),
            index,
            lsp,
            repos: Arc::default(),
            repos_retried: Arc::default(),
            repos_scanned: Arc::default(),
            external_log_repos: RwLock::default(),
            structure: Arc::new(StructureService::new(syntax.clone())),
            syntax,
            detected_roots: Arc::default(),
            member_excludes: Arc::default(),
            internal_dirs: host_internal_dirs(&self.config_dir, &self.data_dir, &self.local_data_dir),
            framework_roots: Arc::default(),
            member_trust: RwLock::default(),
            cache_dir: self.local_data_dir.join("cache").join(&project_key),
            watcher: Arc::new(watcher),
            content_watchers: Mutex::new(Vec::new()),
            lsp_watchers: Mutex::default(),
            _scratch_watcher: None,
            git_metadata: None,
            vcs_status_flight: Arc::default(),
            exclusions_epoch: Arc::default(),
            files_events_active: Arc::new(AtomicBool::new(false)),
            revision_documents,
            light: true,
            trust: self.trust.clone(),
            root: dir,
        });
        project.revision_documents.bind(&project);
        tracing::info!("window {window} edits {} without a project", project.root.display());
        let mut carried = Vec::new();
        self.close_project_for_switch(window, &mut carried);
        if let Some(dir) = watch_dir {
            self.wait_detached_closes_for(dir);
        }
        self.insert_project(window, project.clone());
        let carried_untitled = Some(restore_untitled(&project, carried));
        Ok(OpenedProject { project, carried_untitled })
    }
}

/// Why a tool that writes or runs refuses a project the user hasn't trusted.
pub(crate) const RESTRICTED_MODE: &str = "Project is in Restricted Mode. Trust the project to enable execution.";

/// The same for a window editing loose files, which has no project to trust.
const RESTRICTED_WINDOW: &str =
    "A file opened on its own is in Restricted Mode. Open its folder as a project to enable execution.";
/// The same for what a loose file gets once it is trusted. The UI shows it as it is (`unavailableText`).
const RESTRICTED_FILE: &str = "This file is in Restricted Mode. Trust the file or open its folder as a project.";

impl Project {
    pub fn is_trusted(&self) -> bool {
        self.trusted.load(Ordering::Acquire)
    }

    pub fn require_trust(&self) -> IdeResult<()> {
        if self.is_trusted() {
            Ok(())
        } else {
            Err(IdeError::unavailable(if self.light { RESTRICTED_WINDOW } else { RESTRICTED_MODE }))
        }
    }

    /// [`Self::require_trust`] for language features and formatting of the file at `path`: without a
    /// project, the file itself has to be trusted.
    pub fn require_file_trust(&self, path: &Path) -> IdeResult<()> {
        if !self.light {
            return self.require_trust();
        }
        if self.trust.file_trusted(path) { Ok(()) } else { Err(IdeError::unavailable(RESTRICTED_FILE)) }
    }

    fn is_covered_by_watchers(&self, path: &Path) -> bool {
        self.watcher.covers_file(path)
            || self.content_watchers.lock().iter().any(|(_, w)| w.covers_file(path))
            || self._scratch_watcher.as_ref().is_some_and(|w| w.covers_file(path))
    }

    /// Reports `changes` through the watcher covering each path, as if it had seen them: the
    /// index, the language servers and open editors catch up with changes whose events the OS
    /// dropped. Paths no watcher covers are left out.
    pub(crate) fn report_disk_changes(&self, changes: &ide_index::DiskChanges) {
        let content = self.content_watchers.lock();
        let watchers: Vec<&Watcher> = std::iter::once(&*self.watcher).chain(content.iter().map(|(_, w)| w)).collect();
        let owner = |path: &PathBuf| watchers.iter().position(|w| w.covers_file(path));
        for (i, watcher) in watchers.iter().enumerate() {
            let own =
                |paths: &[PathBuf]| -> Vec<PathBuf> { paths.iter().filter(|p| owner(p) == Some(i)).cloned().collect() };
            let (created, modified, removed) = (own(&changes.created), own(&changes.modified), own(&changes.removed));
            if !(created.is_empty() && modified.is_empty() && removed.is_empty()) {
                watcher.report(&created, &modified, &removed);
            }
        }
    }

    fn is_covered_by_watchers_nonblocking(&self, path: &Path) -> bool {
        self.watcher.covers_file(path)
            || self.content_watchers.try_lock().is_some_and(|w| w.iter().any(|(_, w)| w.covers_file(path)))
            || self._scratch_watcher.as_ref().is_some_and(|w| w.covers_file(path))
    }

    #[cfg(test)]
    pub(crate) fn stop_unwatched_document_sync(&self) {
        self.unwatched_sync.cancel();
    }

    /// The project watcher cannot see every open file (for example, dependency sources
    /// outside its roots or generated sources in excluded build folders). Check only
    /// those open documents on a blocking worker, rather than scanning those directories.
    fn start_unwatched_document_sync(self: &Arc<Self>, runtime: &tokio::runtime::Handle) {
        let project = Arc::downgrade(self);
        let stop = self.unwatched_sync.clone();
        runtime.spawn(async move {
            let mut pause = Duration::from_secs(1);
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tokio::time::sleep(pause) => {}
                }
                let Some(project_arc) = project.upgrade() else { break };
                if stop.is_cancelled() {
                    break;
                }
                if !project_arc
                    .documents
                    .has_unwatched_documents(|path| project_arc.is_covered_by_watchers_nonblocking(path))
                {
                    pause = Duration::from_secs(5);
                    continue;
                }
                pause = Duration::from_secs(1);
                let stop_blocking = stop.clone();
                if tokio::task::spawn_blocking(move || {
                    if stop_blocking.is_cancelled() {
                        return false;
                    }
                    project_arc.documents.sync_unwatched_from_disk(|path| project_arc.is_covered_by_watchers(path));
                    true
                })
                .await
                .ok()
                    != Some(true)
                {
                    break;
                }
            }
        });
    }

    /// Bumps per-project scan singleflight epochs so subsequent calls do not join an older
    /// in-flight scan started before a settings, workspace, or repository change.
    pub(crate) fn invalidate_scans(&self) {
        self.exclusions_epoch.fetch_add(1, Ordering::AcqRel);
        self.vcs_status_flight.invalidate();
    }

    /// LightEdit: follow external changes to the files of `dir` (its own entries only).
    pub fn watch_light_dir(&self, dir: &Path) {
        if !self.light {
            return;
        }
        let dir = ide_core::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let mut watchers = self.content_watchers.lock();
        if dir == self.root || watchers.iter().any(|(p, _)| *p == dir) {
            return;
        }
        match light_watcher(&dir, &self.sink, &self.documents, &self.history) {
            Ok(w) => watchers.push((dir, w)),
            Err(e) => tracing::warn!("watching {}: {e}", dir.display()),
        }
    }
}

/// The documents of a project whose languages and UI modes `languages` detects,
/// looking for frameworks' root markers up to the root holding the file, as language
/// servers do: `root` or the deepest of `roots` (anywhere for loose files).
fn documents(
    sink: &SharedSink,
    languages: &Arc<LanguageRegistry>,
    root: Option<&Path>,
    roots: &FrameworkRoots,
) -> Arc<Documents> {
    let (detect, modes, root, roots) =
        (languages.clone(), languages.clone(), root.map(Path::to_path_buf), roots.clone());
    Arc::new(
        Documents::new(sink.clone(), Box::new(move |p: &Path, first: Option<&str>| detect.detect(p, first)))
            .with_ui_mode_detection(Box::new(move |p: &Path, lang: &LanguageId| {
                let root = root.as_deref().map(|root| framework_root(root, &roots.read(), p));
                modes.framework_ui_mode(lang, p, root.as_deref())
            })),
    )
}

type FrameworkRoots = Arc<RwLock<Vec<PathBuf>>>;

/// The root whose frameworks `path` belongs to: the project folder when it holds the file, else
/// the outermost of `roots` holding it (a workspace project beside the project folder), so the
/// marker search never stops below a marker it found before (a content root inside an Angular
/// folder keeps `angular.json` above it in reach).
fn framework_root(root: &Path, roots: &[PathBuf], path: &Path) -> PathBuf {
    if path.starts_with(root) {
        return root.to_path_buf();
    }
    roots
        .iter()
        .filter(|r| path.starts_with(r))
        .min_by_key(|r| r.components().count())
        .map_or_else(|| root.to_path_buf(), PathBuf::clone)
}

fn light_watcher(
    dir: &Path,
    sink: &SharedSink,
    documents: &Arc<Documents>,
    history: &Arc<LocalHistory>,
) -> IdeResult<Watcher> {
    let (documents, history) = (documents.clone(), history.clone());
    Watcher::start_with(
        dir,
        Vec::new(),
        sink.clone(),
        Box::new(move |batch| {
            let changed: Vec<PathBuf> = batch.created.iter().chain(&batch.modified).cloned().collect();
            documents.on_disk_changed(&changed);
            if let Some(scope) = &batch.rescan {
                documents.on_events_dropped(|path| scope.covers_file(path));
            }
            record_external_changes(&history, &changed, &batch.removed);
        }),
        ide_vfs::WatchMode::Flat,
    )
}

/// Looks for repositories nested below the project (and the one containing it);
/// emits `VcsChanged` when the set of roots changed, or once after `retried` was set.
#[allow(clippy::too_many_arguments)]
fn scan_repositories(
    root: &Path,
    repos: &RwLock<Repos>,
    git_metadata: Option<&ide_vcs::MetadataWatch>,
    settings: &SettingsStore,
    sink: &SharedSink,
    trusted: bool,
    retried: &AtomicBool,
) {
    match discover_repositories(root, settings, trusted) {
        Ok(found) => {
            // A Retry dropped repositories without updating the metadata watches.
            let retried = retried.swap(false, Ordering::AcqRel);
            if retried || found.roots() != repos.read().roots() {
                if let Some(watch) = git_metadata {
                    // Restricted Mode decides which mailmaps the watch follows.
                    for repo in found.all() {
                        repo.set_execution_allowed(trusted);
                    }
                    watch.set_repos(found.all(), root);
                }
                *repos.write() = found;
                sink.emit(IdeEvent::VcsChanged { root: root.to_path_buf().into() });
            }
        }
        Err(e) => tracing::warn!("looking for git repositories: {e}"),
    }
}

/// The repository containing `root` and those nested below it or below a content root,
/// with the project's Directory Mappings applied.
/// The project-open scan and the watcher's rescan share these skip rules.
fn discover_repositories(root: &Path, settings: &SettingsStore, trusted: bool) -> IdeResult<Repos> {
    let settings = settings.effective();
    // Git integration off: the project has no repositories, so nothing runs git for it.
    if !settings.vcs.git.enabled {
        return Ok(Repos::default());
    }
    let found = detect_repositories(root, &settings, trusted)?;
    let mappings = &settings.vcs.mappings;
    if mappings.is_empty() {
        return Ok(found);
    }
    let resolve = |list: &[String]| -> Vec<PathBuf> { list.iter().map(|p| VcsMappings::resolve(root, p)).collect() };
    Ok(found.mapped(&resolve(&mappings.excluded), &resolve(&mappings.added), root))
}

fn detect_repositories(root: &Path, settings: &ide_core::settings::Settings, trusted: bool) -> IdeResult<Repos> {
    let mut roots = vec![root.to_path_buf()];
    roots.extend(content_roots(settings, root, trusted));
    Repos::discover_roots(&roots, &repository_scan_skips(root, settings))
}

/// Folders the search for nested repositories leaves out, besides hidden and dependency ones:
/// the ignored names and the folders marked Excluded in the project
/// at `root` (like IDEA's `VcsRootScanner`, which doesn't visit excluded folders).
fn repository_scan_skips(root: &Path, settings: &ide_core::settings::Settings) -> impl Fn(&Path) -> bool {
    let ignored = settings.ignored_names();
    let excluded: Vec<PathBuf> = ProjectRoots::compute(Vec::new(), &settings.project_structure)
        .roots
        .into_iter()
        .filter(|r| r.kind == ide_workspace::RootKind::Excluded && !r.path.is_empty())
        .map(|r| root.join(r.path))
        .collect();
    move |p: &Path| {
        excluded.iter().any(|e| e == p)
            || p.file_name().is_some_and(|n| {
                let name = n.to_string_lossy();
                ignored.is_ignored_name(&name)
            })
    }
}

/// Whether a scan of the project at `root` would look for a repository at `dir` and keep it.
fn repository_searched(root: &Path, dir: &Path, settings: &ide_core::settings::Settings) -> bool {
    settings.vcs.git.enabled
        && !repository_excluded(root, dir, &settings.vcs.mappings)
        && Repos::searched(root, dir, &repository_scan_skips(root, settings))
}

fn repository_excluded(project_root: &Path, repo_root: &Path, mappings: &VcsMappings) -> bool {
    let repo_canon = ide_core::canonicalize(repo_root).ok();
    mappings.excluded.iter().any(|entry| {
        let excluded = VcsMappings::resolve(project_root, entry);
        excluded == repo_root
            || ide_core::canonicalize(&excluded)
                .ok()
                .is_some_and(|path| path == repo_root || repo_canon.as_deref() == Some(path.as_path()))
    })
}

impl Project {
    /// The repository roots detection finds, before Directory Mappings exclude or add any.
    pub fn detected_repository_roots(&self) -> IdeResult<Vec<PathBuf>> {
        let settings = self.settings.effective();
        Ok(detect_repositories(&self.root, &settings, self.is_trusted())?.roots())
    }

    /// Whether the search for repositories that starts with the project has ended.
    pub fn repositories_searched(&self) -> bool {
        self.repos_scanned.load(Ordering::Acquire)
    }

    pub fn refresh_repositories(&self) {
        scan_repositories(
            &self.root,
            &self.repos,
            self.git_metadata.as_deref(),
            &self.settings,
            &self.sink,
            self.is_trusted(),
            &self.repos_retried,
        );
        self.repos_scanned.store(true, Ordering::Release);
    }

    /// Retry for unavailable repositories: drops the linked worktrees Git removed and keeps every
    /// other known repository (one that is only unreachable comes back by itself). The roots dropped.
    pub fn retry_repositories(&self) -> Vec<PathBuf> {
        // Bound first: the read lock must not last through the disk checks.
        let snapshot = self.repos.read().clone();
        let removed = snapshot.unregistered_worktrees();
        if removed.is_empty() {
            return Vec::new();
        }
        // As in `discover_repositories`: a set with Directory Mappings went through `Repos::mapped`.
        let mapped = !self.settings.effective().vcs.mappings.is_empty();
        // Removed from the current set, so a set a scan published meanwhile only loses these.
        let mut repos = self.repos.write();
        let Some(kept) = repos.without(&removed, mapped.then_some(self.root.as_path())) else {
            return Vec::new();
        };
        let roots = kept.roots();
        let dropped = repos.roots().into_iter().filter(|r| !roots.contains(r)).collect();
        *repos = kept;
        drop(repos);
        // The metadata watches stay until the next scan (a kept repository that is away can't
        // list its git directories now); that scan publishes even though the roots are the same.
        self.repos_retried.store(true, Ordering::Release);
        self.sink.emit(IdeEvent::VcsChanged { root: self.root.clone().into() });
        dropped
    }

    /// Tells the UI that what version control reports changed without a file event (a file
    /// was opened for edit).
    pub fn vcs_changed(&self) {
        self.sink.emit(IdeEvent::VcsChanged { root: self.root.clone().into() });
    }

    /// Settings › Version Control › Git › Enable Git integration (effective value).
    pub fn git_enabled(&self) -> bool {
        self.settings.read_effective(|s| s.vcs.git.enabled)
    }

    /// Settings › Version Control › Git › Path to Git executable, this project's value (its own
    /// layer over the global one); `None` when it is empty or the project is not trusted.
    /// Every git started for the project runs it: the project's repositories carry it, and work
    /// that opens repositories of its own (agent worktrees, gh, plugins) passes it to
    /// [`ide_vcs::with_git_executable`].
    pub fn git_executable(&self) -> Option<PathBuf> {
        let git = self.settings.read_effective(|s| s.vcs.git.executable.trim().to_owned());
        (self.is_trusted() && !git.is_empty()).then(|| PathBuf::from(git))
    }

    /// The project's git repositories.
    pub fn repos(&self) -> Repos {
        let repos = self.repos.read().clone();
        let trusted = self.is_trusted();
        let git = self.git_executable();
        for repo in repos.all() {
            repo.set_execution_allowed(trusted);
            repo.set_git_executable(git.as_deref());
        }
        repos
    }

    /// Runs `f` with the repository whose root is `at`, the project's primary repository
    /// when `None`; fails when there is none (a repository-scoped command never falls back
    /// to another repository).
    pub fn with_repo_at<T>(&self, at: Option<&Path>, f: impl FnOnce(&Repo) -> IdeResult<T>) -> IdeResult<T> {
        let repos = self.repos();
        match at {
            Some(root) => match repos.at_root(root) {
                Some(repo) => self.run_in(repo, f),
                None => {
                    Err(IdeError::unavailable(format!("{} is not a git repository of the project", root.display())))
                }
            },
            None => match repos.primary() {
                Some(repo) => self.run_in(repo, f),
                None => Err(IdeError::unavailable("project is not a git repository")),
            },
        }
    }

    pub fn open_external_log(&self, path: &Path) -> IdeResult<PathBuf> {
        let root = ide_core::canonicalize(path)?;
        let repo = Repo::discover(&root)?.ok_or_else(|| IdeError::unavailable("folder is not a Git worktree"))?;
        let root = repo.root().to_path_buf();
        repo.set_execution_allowed(false);
        let mut external = self.external_log_repos.write();
        if !external.iter().any(|r| r.root() == root) {
            external.push(Arc::new(repo));
        }
        Ok(root)
    }

    /// Log read operations may also use an explicitly opened external worktree.
    /// Mutations continue to use `with_repo_at` and cannot reach these repositories.
    pub fn with_log_repo_at<T>(&self, at: Option<&Path>, f: impl FnOnce(&Repo) -> IdeResult<T>) -> IdeResult<T> {
        if let Some(path) = at
            && self.repos().at_root(path).is_none()
        {
            let repo = self
                .external_log_repos
                .read()
                .iter()
                .find(|r| r.root() == path)
                .cloned()
                .ok_or_else(|| IdeError::unavailable("external Git log is not open"))?;
            return f(&repo);
        }
        self.with_repo_at(at, f)
    }

    pub fn with_log_repo_of<T>(&self, path: &Path, f: impl FnOnce(&Repo) -> IdeResult<T>) -> IdeResult<T> {
        if self.repos().for_path(path).is_some() {
            return self.with_repo_of(path, f);
        }
        let repo = self
            .external_log_repos
            .read()
            .iter()
            .filter(|r| path.starts_with(r.root()))
            .max_by_key(|r| r.root().components().count())
            .cloned()
            .ok_or_else(|| IdeError::unavailable("path is not in an open Git log"))?;
        f(&repo)
    }

    /// Runs `f` with the repository `path` (a file or folder) belongs to.
    pub fn with_repo_of<T>(&self, path: &Path, f: impl FnOnce(&Repo) -> IdeResult<T>) -> IdeResult<T> {
        match self.repos().for_path(path) {
            Some(repo) => self.run_in(repo, f),
            None => Err(IdeError::unavailable(format!("{} is not in a git repository", path.display()))),
        }
    }

    /// Read-only editor commands can use the worktree reached through a project symlink
    /// without registering it for status, staging or other repository operations.
    pub(crate) fn with_editor_repo_of<T>(
        &self,
        path: &Path,
        f: impl FnOnce(&Repo, &Path) -> IdeResult<T>,
    ) -> IdeResult<T> {
        let Some(target) = self.linked_file_target(path) else {
            return self.with_repo_of(path, |repo| f(repo, path));
        };
        let unavailable = || IdeError::unavailable(format!("{} is not in a git repository", path.display()));
        if !self.git_enabled() {
            return Err(unavailable());
        }
        let Some(repo) = self.linked_editor_repo(path, &target)? else {
            return self.with_repo_of(path, |repo| f(repo, path));
        };
        f(repo.as_ref(), &target)
    }

    pub(crate) fn linked_file_has_history(&self, path: &Path) -> IdeResult<bool> {
        if !self.git_enabled() {
            return Ok(false);
        }
        let Some(target) = self.linked_file_target(path) else {
            return Ok(false);
        };
        let Some(repo) = self.linked_editor_repo(path, &target)? else {
            return Ok(false);
        };
        Ok(repo.file_mode_at(&target, None)?.is_some_and(|mode| mode.starts_with("100")))
    }

    fn linked_editor_repo(&self, path: &Path, target: &Path) -> IdeResult<Option<Arc<Repo>>> {
        let Some(repo) = Repo::discover(target)? else {
            return Ok(None);
        };
        let mappings = self.settings.read_effective(|settings| settings.vcs.mappings.clone());
        if repository_excluded(&self.root, repo.root(), &mappings) {
            return Err(IdeError::unavailable(format!("{} is not in a git repository", path.display())));
        }
        // An unregistered target may have its own Git filters and executable settings.
        // Use the restricted read policy even when the editor's project is trusted.
        Ok(Some(self.repos().at_root(repo.root()).cloned().unwrap_or_else(|| Arc::new(repo))))
    }

    /// Resolves a file reached through a symlink that is not already directly owned by a
    /// registered Git repository under one of the workspace project folders.
    pub(crate) fn linked_file_target(&self, path: &Path) -> Option<PathBuf> {
        let project_root = self.root_of(path);
        let relative = path.strip_prefix(&project_root).ok()?;
        if relative.components().any(|component| !matches!(component, std::path::Component::Normal(_))) {
            return None;
        }
        let target = ide_core::canonicalize(path).ok()?;
        if target == path || !target.is_file() {
            return None;
        }
        // When a registered repository (such as a symlinked repository root) already owns `path`,
        // only symlinks strictly below that repository's root need the unregistered fallback.
        let stop = self
            .repos()
            .for_path(path)
            .filter(|repo| path.starts_with(repo.root()))
            .map(|repo| repo.root().to_path_buf())
            .unwrap_or(project_root);
        // A different spelling of the same path is not by itself evidence of a symlink.
        path.ancestors()
            .take_while(|ancestor| *ancestor != stop.as_path())
            .any(|ancestor| ancestor.symlink_metadata().is_ok_and(|metadata| metadata.is_symlink()))
            .then_some(target)
    }

    fn run_in<T>(&self, repo: &Repo, f: impl FnOnce(&Repo) -> IdeResult<T>) -> IdeResult<T> {
        let settings = self.settings.effective();
        repo.set_ignored_names(settings.ignored_names());
        repo.set_cli_status(settings.vcs.git.cli_status);
        repo.set_automatic_shelf(
            (settings.vcs.git.save_changes_policy == ide_core::workflow_settings::GitSaveChangesPolicy::Shelve)
                .then(|| ide_core::project_dir::path(&self.root, "shelf")),
            (!settings.vcs.git.staging_area).then(|| self.root.clone()),
        );
        f(repo)
    }

    /// Runs `f` with the project's primary git repository, or fails when the project is not under git.
    pub fn with_repo<T>(&self, f: impl FnOnce(&Repo) -> IdeResult<T>) -> IdeResult<T> {
        self.with_repo_at(None, f)
    }

    pub(crate) fn with_disk_sync<T>(&self, f: impl FnOnce() -> IdeResult<T>) -> IdeResult<T> {
        let result = f();
        // Failed operations can also leave changed files (for example merge conflicts).
        self.vcs_status_flight.invalidate();
        self.documents.sync_after_disk_change();
        result
    }

    /// Runs a VCS operation that rewrites the working tree (checkout, merge,
    /// rebase, pull, reset, stash, rollback): Local History gets a label and a
    /// snapshot of every locally changed file before, and a label after.
    /// Clean buffers follow the resulting files before returning, and rust-analyzer hears of them
    /// once it ends; `None` omits the history labels and doesn't hold it back.
    pub fn with_repo_recorded<T>(
        &self,
        at: Option<&Path>,
        operation: Option<&str>,
        f: impl FnOnce(&Repo) -> IdeResult<T>,
    ) -> IdeResult<T> {
        self.recorded(operation, || self.with_repo_at(at, Repo::status), || self.with_repo_at(at, f))
    }

    /// [`Self::with_repo_recorded`] for an operation that rewrites nothing but `paths`: only those
    /// are looked at and kept, however many files a merge in progress has changed.
    pub fn with_repo_paths_recorded<T>(
        &self,
        at: Option<&Path>,
        paths: &[PathBuf],
        operation: Option<&str>,
        f: impl FnOnce(&Repo) -> IdeResult<T>,
    ) -> IdeResult<T> {
        self.recorded(operation, || self.with_repo_at(at, |r| r.status_paths(paths)), || self.with_repo_at(at, f))
    }

    /// Runs `run` with the Local History labels and snapshots of [`Self::with_repo_recorded`]:
    /// `changed` lists the files to snapshot.
    fn recorded<T>(
        &self,
        operation: Option<&str>,
        changed: impl FnOnce() -> IdeResult<Vec<FileStatus>>,
        run: impl FnOnce() -> IdeResult<T>,
    ) -> IdeResult<T> {
        let Some(name) = operation else { return self.with_disk_sync(run) };
        let _held = self.lsp.hold_watched_files();
        self.history_label(&format!("Before {name}"));
        if let Ok(changed) = changed() {
            for file in changed.iter().take(HISTORY_BATCH_LIMIT) {
                if let Err(e) = self.history.record_file(&file.path, &format!("Before {name}"), false) {
                    tracing::debug!("local history: {e}");
                }
            }
        }
        let result = self.with_disk_sync(run);
        self.history_label(&format!("After {name}"));
        result
    }

    fn history_label(&self, label: &str) {
        if let Err(e) = self.history.put_label(&self.root, label) {
            tracing::warn!("local history: {e}");
        }
    }

    /// Local History snapshots of `paths` before a refactoring changes them.
    pub fn record_before_refactoring(&self, paths: &[&Path], name: &str) {
        let label = format!("Before refactoring: {name}");
        for path in paths {
            let result = match self.documents.text_of(path) {
                Some(text) => self.history.record_event(path, &text, &label),
                None => self.history.record_file(path, &label, true).map(|_| ()),
            };
            if let Err(e) = result {
                tracing::debug!("local history: {e}");
            }
        }
    }

    /// Effective source / test / resource / excluded roots (detected + Project Structure marks).
    pub fn roots(&self) -> ProjectRoots {
        let settings = self.settings.effective();
        linked_roots(&self.root, &settings, &self.detected_roots.read())
    }

    /// File masks (`ide_search::FileMask`) for Find in Files and inspections: the
    /// excluded roots, the ignored names and the "Exclude files" patterns (files,
    /// and everything under such folders).
    pub fn search_excludes(&self) -> Vec<String> {
        self.search_excludes_in(&self.root)
    }

    /// [`Self::search_excludes`] for paths below `dir` (the project folder or a content root),
    /// relative to it: an attached project's own excluded folders apply there, not this project's.
    pub fn search_excludes_in(&self, dir: &Path) -> Vec<String> {
        self.search_excludes_for(dir, &ide_search::SearchScope::Project)
    }

    pub(crate) fn search_excludes_for(&self, dir: &Path, scope: &ide_search::SearchScope) -> Vec<String> {
        let own = self.member_excludes.read().get(dir).cloned();
        let mut out = if let Some(own) = own {
            scope.project_path_masks(dir, &own)
        } else {
            let mut scope = scope;
            if let ide_search::SearchScope::Directory { path } = scope {
                let selected = self.root.join(path);
                let members = self.member_excludes.read();
                if let Some(owner) =
                    members.keys().filter(|r| selected.starts_with(r)).max_by_key(|r| r.components().count())
                {
                    if !owner.starts_with(&self.root) {
                        // The external member contributes its own masks, not main-project paths
                        // which happen to begin with the member's display name.
                        return Vec::new();
                    }
                    // A nested member may be covered by the main walk, but a selected link
                    // still cannot use the exception to leave that member.
                    if !ide_core::canonicalize(&selected).is_ok_and(|target| target.starts_with(owner)) {
                        scope = &ide_search::SearchScope::Project;
                    }
                }
            }
            let mut folders = self.roots().excluded_globs();
            folders.extend(nested_member_globs(&self.root, &self.member_excludes.read()));
            scope.project_path_masks(&self.root, &folders)
        };
        let settings = self.settings.effective();
        let names =
            settings.files.ignored_names.iter().cloned().chain(settings.project_structure.exclude_file_patterns());
        for name in names {
            let name = name.trim();
            if !name.is_empty() && !name.contains(['/', ',']) {
                out.push(name.to_owned());
                out.push(format!("**/{name}/**"));
            }
        }
        out
    }

    /// Project files of `q.languages` under `q.root` containing `q.word` as a whole
    /// word (unsaved buffers included; excluded roots, ignored names and
    /// `.gitignore`d folders skipped, while `.gitignore`d files elsewhere count, as
    /// in IDEA's project scope): the files a references search opens on its server.
    pub fn reference_candidates(
        &self,
        q: &ide_lsp::CandidateQuery,
        cancel: &CancellationToken,
    ) -> ide_lsp::CandidateFiles {
        let root = self
            .content_roots()
            .into_iter()
            .chain(std::iter::once(self.root.clone()))
            .filter(|root| q.root.starts_with(root))
            .max_by_key(|root| root.components().count());
        let Some(root) = root else {
            return ide_lsp::CandidateFiles::default();
        };
        let mut exclude = self.search_excludes_in(&root);
        // Directories the server analyses fully: their files are never read.
        exclude.extend(q.skip.iter().filter_map(|dir| {
            let rel = dir.strip_prefix(&root).ok()?.to_str()?.replace('\\', "/");
            (!rel.is_empty() && !rel.contains(['*', '?', '[', ']', '{', '}', '!', ','])).then(|| format!("{rel}/**"))
        }));
        let query = ide_search::WordQuery { word: q.word.clone(), dir: q.root.clone(), exclude, limit: q.limit };
        let filter = |rel: &str| q.languages.contains(&self.languages.detect(&root.join(rel), None));
        match ide_search::files_with_word(&root, &query, Some(&filter), &|p| self.documents.search_text_of(p), cancel) {
            Ok(found) => ide_lsp::CandidateFiles { files: found.files, limit_hit: found.limit_hit },
            Err(e) => {
                tracing::debug!("reference candidates: {}", e.message);
                ide_lsp::CandidateFiles::default()
            }
        }
    }

    /// `files.exclude`, the ignored names and the effective excluded roots (user-marked and detected).
    pub fn exclude_globs(&self) -> Vec<String> {
        let mut globs = project_exclude_globs(
            &self.root,
            &self.settings.effective(),
            &self.detected_roots.read(),
            &self.member_excludes.read(),
        );
        globs.extend(internal_exclude_globs(&self.root, &self.internal_dirs));
        globs
    }

    /// The exclude globs below `dir` (the project folder or a content root), relative to it: a
    /// project attached to this one has its own excluded folders, the other roots share these.
    pub fn exclude_globs_in(&self, dir: &Path) -> Vec<String> {
        let mut globs = root_globs(&self.settings.effective(), &self.member_excludes.read(), dir)
            .unwrap_or_else(|| self.exclude_globs());
        for g in internal_exclude_globs(dir, &self.internal_dirs) {
            if !globs.contains(&g) {
                globs.push(g);
            }
        }
        globs
    }

    /// The workspace projects outside this one's folder, which have exclusions of their own.
    pub fn attached_roots(&self) -> Vec<PathBuf> {
        self.member_excludes.read().keys().filter(|r| !r.starts_with(&self.root)).cloned().collect()
    }

    /// Where `path`'s exclusions are matched from: the workspace project outside this one holding
    /// it, else the project folder (whose globs cover the projects inside it, anchored there).
    pub fn root_of(&self, path: &Path) -> PathBuf {
        let members = self.member_excludes.read();
        let outside = members.keys().filter(|r| !r.starts_with(&self.root) && path.starts_with(r));
        let member = outside.max_by_key(|r| r.components().count());
        member.cloned().unwrap_or_else(|| self.root.clone())
    }

    /// Project Structure content roots besides the project folder (existing directories).
    pub fn content_roots(&self) -> Vec<PathBuf> {
        content_roots(&self.settings.effective(), &self.root, self.is_trusted())
    }

    /// Applies Settings › File Types; open documents whose language changed are
    /// re-detected (language servers and syntax trees follow) and the index
    /// re-parses the files whose language changed.
    pub fn apply_file_types(&self, settings: &ide_core::settings::Settings) {
        let before = Arc::new(self.languages.snapshot());
        if self.languages.set_file_types(FileTypes::from_settings(&settings.files, Some(&self.root))) {
            self.documents.redetect_languages();
            self.index.languages_changed(before);
        }
    }

    /// Re-detects project roots (build files, environments, linked worktrees) and refreshes
    /// index and watcher scopes when they changed.
    pub fn refresh_detected_roots(&self) {
        if self.light {
            return;
        }
        let fresh = ide_workspace::roots::detect(&self.root);
        if *self.detected_roots.read() == fresh {
            return;
        }
        *self.detected_roots.write() = fresh;
        self.refresh_index_scope();
        self.sink.emit(IdeEvent::ProjectRootsChanged { root: self.root.clone().into() });
    }

    /// Applies changed content roots and exclude settings to the index (which
    /// rescans in the background) and the file watchers, without reopening the project.
    pub fn refresh_index_scope(&self) {
        if self.light {
            return;
        }
        *self.member_excludes.write() = member_excludes(&self.settings, &self.root);
        let (roots, excludes) = (self.content_roots(), self.exclude_globs());
        let server_roots = language_server_roots(&self.root, roots.clone());
        if *self.framework_roots.read() != server_roots {
            *self.framework_roots.write() = server_roots.clone();
            // A template of a workspace project added or removed changes its framework mode.
            self.documents.redetect_languages();
        }
        self.lsp.set_content_roots(server_roots);
        self.index.set_scope(
            index_roots(&self.root, roots.clone(), &self.settings.effective(), &self.member_excludes.read()),
            excludes.clone(),
        );
        self.watcher.set_excludes(&excludes);
        let mut watchers = self.content_watchers.lock();
        watchers.retain(|(p, _)| roots.contains(p));
        for (p, w) in watchers.iter() {
            w.set_excludes(&self.exclude_globs_in(p));
        }
        for r in roots {
            if watchers.iter().any(|(p, _)| *p == r) {
                continue;
            }
            if let Some(w) = content_root_watcher(
                &r,
                &self.exclude_globs_in(&r),
                &self.sink,
                &self.index,
                &self.documents,
                &self.history,
                &self.lsp,
                &self.repos,
            ) {
                watchers.push((r, w));
            }
        }
    }

    /// Use the open document's selected encoding, or the same detection/settings as opening it.
    pub fn vcs_encoding(&self, path: &Path, rev: Option<&str>) -> IdeResult<ide_vcs::TextEncoding> {
        let charset = self.file_encoding(path, rev)?;
        Ok(self.vcs_text_encoding(path, charset))
    }

    pub fn staged_file_encoding(&self, path: &Path, bytes: &[u8]) -> ide_vcs::TextEncoding {
        let charset = self.documents.detect_encoding(path, bytes);
        self.vcs_text_encoding(path, charset)
    }

    fn vcs_text_encoding(&self, path: &Path, charset: &'static encoding_rs::Encoding) -> ide_vcs::TextEncoding {
        let encoding = ide_vcs::TextEncoding::from(charset);
        if self.documents.native_to_ascii_for(path) {
            encoding.with_ascii_conversion(ide_vfs::decode_properties_escapes, ide_vfs::encode_properties_ascii)
        } else {
            encoding
        }
    }

    fn file_encoding(&self, path: &Path, rev: Option<&str>) -> IdeResult<&'static encoding_rs::Encoding> {
        if let Some(id) = self.documents.by_path(path) {
            let info = self.documents.snapshot(id)?;
            return encoding_rs::Encoding::for_label(info.encoding.as_bytes())
                .ok_or_else(|| ide_core::IdeError::invalid("unknown document encoding"));
        }
        // The working file only when it is a regular file: a path that is a directory there
        // (a committed symlink to a folder, a file replaced by a folder) has only its blob.
        if path.is_file() {
            let loaded = self.documents.load_file(path)?;
            return encoding_rs::Encoding::for_label(loaded.encoding.as_bytes())
                .ok_or_else(|| ide_core::IdeError::invalid("unknown file encoding"));
        }
        let bytes = self.with_log_repo_of(path, |b| b.file_bytes_at(path, rev))?.unwrap_or_default();
        Ok(self.documents.detect_encoding(path, &bytes))
    }

    /// Current text of `path`: the open buffer when available, else the file on disk.
    pub fn text_of(&self, path: &Path) -> IdeResult<String> {
        match self.documents.text_of(path) {
            Some(text) => Ok(text),
            None => Ok(ide_text::normalize_line_endings(&self.documents.load_file(path)?.text).into_owned()),
        }
    }
}

/// Files the watcher reports per batch that Local History snapshots.
const HISTORY_BATCH_LIMIT: usize = 500;

/// Local History for changes made outside the IDE (other tools, VCS, deletions).
/// Contents equal to the last snapshot (e.g. the IDE's own saves) are skipped.
/// The batch's ignored files (`.env`), split into those still on disk and those removed.
fn ignored_changes(batch: &ide_vfs::FsBatch) -> (Vec<PathBuf>, Vec<PathBuf>) {
    batch.ignored.iter().cloned().partition(|p| p.symlink_metadata().is_ok())
}

fn record_external_changes(history: &LocalHistory, changed: &[PathBuf], removed: &[PathBuf]) {
    for path in changed.iter().take(HISTORY_BATCH_LIMIT) {
        if let Err(e) = history.record_external(path) {
            tracing::debug!("local history: {e}");
        }
    }
    if !removed.is_empty()
        && let Err(e) = history.note_removed(removed)
    {
        tracing::debug!("local history: {e}");
    }
}

pub fn history_retention(settings: &ide_core::settings::Settings) -> ide_workspace::Retention {
    ide_workspace::Retention {
        working_days: settings.files.local_history_days,
        max_bytes: u64::from(settings.files.local_history_max_mb.max(1)) * 1024 * 1024,
    }
}

/// Only explicit workspace containers exclude their root from indexed content.
fn index_roots(
    root: &Path,
    folders: Vec<PathBuf>,
    settings: &ide_core::settings::Settings,
    members: &BTreeMap<PathBuf, Vec<String>>,
) -> ide_index::IndexRoots {
    let container =
        ide_workspace::workspace::Workspace::load(root).ok().flatten().is_some_and(|w| w.is_container(root));
    let folders: Vec<PathBuf> = folders.into_iter().filter(|p| p != root).collect();
    let excludes = folders.iter().filter_map(|f| Some((f.clone(), root_globs(settings, members, f)?))).collect();
    ide_index::IndexRoots { include_root: !container, folders, excludes }
}

/// Excluded folders (as `/`-anchored globs) by workspace project.
type MemberExcludes = Arc<RwLock<BTreeMap<PathBuf, Vec<String>>>>;

/// The excluded folders of the workspace's projects besides `root`, each from its own Project
/// Structure settings and build files (as when it is opened alone), relative to its folder.
fn member_excludes(settings: &SettingsStore, root: &Path) -> BTreeMap<PathBuf, Vec<String>> {
    let Ok(Some(workspace)) = ide_workspace::workspace::Workspace::load(root) else { return BTreeMap::new() };
    // A workspace folder is no project of its own: its excluded folders apply in every member.
    let shared = match workspace.is_container(root) {
        true => linked_roots(root, &settings.effective(), &[]).excluded_globs(),
        false => Vec::new(),
    };
    let mut reader = settings.reader();
    workspace
        .projects
        .into_iter()
        .filter(|p| p != root && p.is_dir())
        .map(|p| {
            let own = reader.effective(&p);
            let mut globs = shared.clone();
            globs.extend(linked_roots(&p, &own, &ide_workspace::roots::detect(&p)).excluded_globs());
            (p, globs)
        })
        .collect()
}

/// The exclude globs below the workspace project `dir`: the ignored names and "Exclude files"
/// patterns apply everywhere, excluded folders only in the project that marked them.
fn root_globs(
    settings: &ide_core::settings::Settings,
    members: &BTreeMap<PathBuf, Vec<String>>,
    dir: &Path,
) -> Option<Vec<String>> {
    let own = members.get(dir)?;
    let mut globs = settings.file_excludes();
    globs.extend(agent_worktree_globs());
    globs.extend(own.iter().cloned());
    Some(globs)
}

/// The excluded folders of the workspace projects inside `root` (those its walk covers),
/// anchored at `root`.
fn nested_member_globs(root: &Path, members: &BTreeMap<PathBuf, Vec<String>>) -> Vec<String> {
    let mut out = Vec::new();
    for (dir, own) in members {
        if let Ok(rel) = dir.strip_prefix(root) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            out.extend(own.iter().map(|g| format!("/{rel}{g}")));
        }
    }
    out
}

/// Workspace members in manifest order, or the attached projects outside the project and
/// those inside it that its walk skips as ignored (a git worktree under an ignored folder),
/// and, when `trusted`, the extra Project Structure directories outside it that its settings name.
fn content_roots(settings: &ide_core::settings::Settings, root: &Path, trusted: bool) -> Vec<PathBuf> {
    if let Ok(Some(workspace)) = ide_workspace::workspace::Workspace::load(root) {
        if workspace.is_container(root) {
            return workspace.projects;
        }
        let mut roots = workspace
            .projects
            .into_iter()
            .filter(|p| !p.starts_with(root) || ide_index::walk_skips(root, p))
            .collect::<Vec<_>>();
        for path in extra_content_roots(settings, root, trusted) {
            if !roots.contains(&path) {
                roots.push(path);
            }
        }
        return roots;
    }
    extra_content_roots(settings, root, trusted)
}

/// The content roots plus the projects attached inside this one. The index covers those
/// already, but each is a project of its own (a git worktree under the project, a nested
/// Cargo workspace), so its files get a language server rooted there, not at this root.
fn language_server_roots(root: &Path, mut roots: Vec<PathBuf>) -> Vec<PathBuf> {
    if let Ok(Some(workspace)) = ide_workspace::workspace::Workspace::load(root)
        && !workspace.is_container(root)
    {
        for path in workspace.projects {
            if path != root && path.starts_with(root) && !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    roots
}

/// The roots a file may navigate into: its own root (the workspace member containing it, or
/// the project root) plus that root's configured dependencies. A workspace member depends
/// only on the roots picked per member in Project Structure › Dependencies —
/// being attached to the workspace never makes its code navigable by itself.
/// Cached navigation roots per (project, file), with the instant they were computed.
type NavigationRootsCache = HashMap<(PathBuf, PathBuf), (Instant, Vec<PathBuf>)>;

pub(crate) fn navigation_roots(project: &Project, from: &Path) -> Vec<PathBuf> {
    // Hover probes and import-segment clicks repeat these lookups for the same file,
    // and each uncached call re-reads the workspace file: memoize briefly. The short
    // TTL keeps settings and workspace edits near-immediate.
    static CACHE: Mutex<Option<NavigationRootsCache>> = Mutex::new(None);
    const TTL: Duration = Duration::from_secs(1);
    const CAP: usize = 256;
    let key = (project.root.clone(), from.to_path_buf());
    if let Some((at, roots)) = CACHE.lock().as_ref().and_then(|m| m.get(&key))
        && at.elapsed() < TTL
    {
        return roots.clone();
    }
    let roots = navigation_roots_uncached(project, from);
    if let Some(map) = CACHE.lock().as_mut() {
        if map.len() >= CAP {
            map.retain(|_, (at, _)| at.elapsed() < TTL);
        }
        map.insert(key, (Instant::now(), roots.clone()));
    }
    roots
}

fn navigation_roots_uncached(project: &Project, from: &Path) -> Vec<PathBuf> {
    let settings = project.settings.effective();
    let workspace = ide_workspace::workspace::Workspace::load(&project.root).ok().flatten();
    let own = workspace
        .as_ref()
        .and_then(|w| w.projects.iter().filter(|p| from.starts_with(p)).max_by_key(|p| p.components().count()).cloned())
        .unwrap_or_else(|| project.root.clone());
    let mut roots = vec![own.clone()];
    let own_key = ide_core::ipc_path::to_ipc(&own);
    if project.is_trusted()
        && let Some(deps) = member_dependencies_for(&settings.project_structure.member_dependencies, &own_key)
    {
        for dep in deps {
            let dep = PathBuf::from(dep.trim());
            if dep.is_absolute() && dep.is_dir() && !roots.contains(&dep) {
                roots.push(dep);
            }
        }
    }
    if workspace.is_none() {
        for root in content_roots(&settings, &project.root, project.is_trusted()) {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    roots
}

/// The dependency roots configured for `own`, keyed by IPC path. The settings UI writes
/// keys as it received the member paths (IPC form); a hand-edited settings.toml may not,
/// so compare normalized rather than only by exact match.
fn member_dependencies_for<'a>(map: &'a BTreeMap<String, Vec<String>>, own_key: &str) -> Option<&'a Vec<String>> {
    if let Some(deps) = map.get(own_key) {
        return Some(deps);
    }
    map.iter().find(|(key, _)| ide_core::ipc_path::to_ipc(&PathBuf::from(key)) == own_key).map(|(_, deps)| deps)
}

fn extra_content_roots(settings: &ide_core::settings::Settings, root: &Path, trusted: bool) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    // Restricted Mode reads nothing outside the project because a file in it says so.
    if !trusted {
        return out;
    }
    let user = settings
        .project_structure
        .content_roots
        .iter()
        .chain(settings.project_structure.dependencies.iter())
        .map(|r| PathBuf::from(r.trim()));
    for p in user {
        if p.is_absolute() && p.is_dir() && !p.starts_with(root) && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Watches a content root outside the project: the index, open documents and
/// Local History follow its changes like the project folder's.
impl Project {
    /// Watches `roots` (outside the project) for the language servers that asked to.
    #[cfg(not(windows))]
    fn watch_for_language_servers(&self, roots: Vec<PathBuf>) {
        let mut watchers = self.lsp_watchers.lock();
        watchers.retain(|(r, _)| roots.contains(r));
        for root in roots {
            if watchers.iter().any(|(r, _)| *r == root) || !root.is_dir() {
                continue;
            }
            let lsp = Arc::downgrade(&self.lsp);
            let on_change = Box::new(move |batch: &ide_vfs::FsBatch| {
                if let Some(lsp) = lsp.upgrade() {
                    watched_files_changed(&lsp, batch);
                }
            });
            // Not project files: nothing else hears of them.
            match Watcher::start(&root, Vec::new(), Arc::new(ide_core::NullSink), on_change) {
                Ok(w) => watchers.push((root, w)),
                Err(e) => tracing::warn!("language server watcher {}: {e}", root.display()),
            }
        }
    }

    #[cfg(windows)]
    fn watch_for_language_servers(&self, roots: Vec<PathBuf>) {
        let lsp = Arc::downgrade(&self.lsp);
        let closed = self.closed.clone();
        let mut watchers = self.lsp_watchers.lock();
        let roots = if closed.is_cancelled() { Vec::new() } else { roots };
        watchers.replace(roots, move |batch| {
            if !closed.is_cancelled()
                && let Some(lsp) = lsp.upgrade()
            {
                watched_files_changed(&lsp, batch);
            }
        });
    }

    #[cfg(windows)]
    pub(crate) fn stop_language_server_watches(&self) {
        let watches = std::mem::take(&mut *self.lsp_watchers.lock());
        drop(watches);
    }
}

#[allow(clippy::too_many_arguments)]
fn content_root_watcher(
    dir: &Path,
    excludes: &[String],
    sink: &SharedSink,
    index: &Arc<ProjectIndex>,
    documents: &Arc<Documents>,
    history: &Arc<LocalHistory>,
    lsp: &Arc<LspManager>,
    repos: &Arc<RwLock<Repos>>,
) -> Option<Watcher> {
    let repos = Arc::downgrade(repos);
    let (index, documents, history, lsp) = (index.clone(), documents.clone(), history.clone(), lsp.clone());
    let (root, events) = (dir.to_path_buf(), sink.clone());
    Watcher::start(
        dir,
        excludes.to_vec(),
        sink.clone(),
        Box::new(move |batch| {
            let changed: Vec<PathBuf> = batch.created.iter().chain(&batch.modified).cloned().collect();
            let (ignored, ignored_gone) = ignored_changes(batch);
            index.ignore_rules_changed(&batch.ignore_rules);
            index.update(&[&changed[..], &ignored].concat(), &[&batch.removed[..], &ignored_gone].concat());
            if ts_config_changed(changed.iter().chain(&batch.removed)) {
                lsp.reconfigure_soon();
            }
            documents.on_disk_changed(&[&changed[..], &ignored].concat());
            if let Some(scope) = &batch.rescan {
                documents.on_events_dropped(|path| scope.covers_file(path));
            }
            record_external_changes(&history, &changed, &batch.removed);
            let vcs: Vec<PathBuf> = batch.vcs.iter().filter(|p| vcs_path_changed(p)).cloned().collect();
            if let Some(repos) = repos.upgrade() {
                forget_blames(repos.read().all(), &[&changed[..], &batch.removed, &batch.ignored, &vcs].concat());
            }
            // A member outside the project folder: its repository changes (commit, checkout,
            // fetch, pull) reach the UI only through this watcher.
            if !vcs.is_empty() {
                events.emit(IdeEvent::VcsChanged { root: root.clone().into() });
            }
        }),
    )
    .map_err(|e| tracing::warn!("content root watcher {}: {e}", dir.display()))
    .ok()
}

/// A tsconfig.json / jsconfig.json (or a `tsconfig.*.json` one extends) changed: the tsserver
/// plugins it declares are part of vtsls' configuration.
fn ts_config_changed<'a>(mut paths: impl Iterator<Item = &'a PathBuf>) -> bool {
    paths.any(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        !p.components().any(|c| c.as_os_str() == "node_modules")
            && (name.starts_with("tsconfig") || name.starts_with("jsconfig"))
            && name.ends_with(".json")
    })
}

/// Project-relative paths of explicitly attached workspace projects or content roots inside `root`.
fn attached_in_root(root: &Path, settings: &ide_core::settings::Settings) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |p: &Path| {
        if p != root
            && let Ok(rel) = p.strip_prefix(root)
        {
            let rel = ide_workspace::roots::normalize(&rel.to_string_lossy());
            if !rel.is_empty() && !out.contains(&rel) {
                out.push(rel);
            }
        }
    };
    if let Ok(Some(ws)) = ide_workspace::workspace::Workspace::load(root)
        && !ws.is_container(root)
    {
        for p in &ws.projects {
            push(p);
        }
    }
    for raw in &settings.project_structure.content_roots {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = Path::new(trimmed);
        let abs = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
        // Looking at a path on another share would contact its server.
        if ide_vfs::content_path_allowed(&abs, &[root]) {
            push(&ide_core::canonicalize(&abs).unwrap_or(abs));
        }
    }
    out
}

fn linked_roots(root: &Path, settings: &ide_core::settings::Settings, detected: &[SourceFolder]) -> ProjectRoots {
    let attached = attached_in_root(root, settings);
    let detected = detected
        .iter()
        .filter(|folder| {
            !(folder.is_detected_worktree()
                && attached.iter().any(|a| {
                    a == &folder.path || a.strip_prefix(&folder.path).is_some_and(|rest| rest.starts_with('/'))
                }))
        })
        .cloned()
        .collect();
    ProjectRoots::compute(detected, &settings.project_structure)
}

/// Folders below a project or content root where agents put their git worktrees: copies of
/// the project, excluded so search, indexing and navigation don't return them twice.
const AGENT_WORKTREE_DIRS: &[&str] = &[".worktrees", ".claude/worktrees"];

fn agent_worktree_globs() -> impl Iterator<Item = String> {
    AGENT_WORKTREE_DIRS.iter().map(|dir| format!("/{dir}"))
}

/// Tells the language servers of `batch`, generated sources in excluded build output and
/// git-ignored files included (`target/generated-sources/…`, `.svelte-kit/**`): a server
/// that watches those globs picks up what a generator wrote without a restart.
fn watched_files_changed(lsp: &ide_lsp::LspManager, batch: &ide_vfs::FsBatch) {
    let generated = &batch.generated;
    let ignored = &batch.ignored_changes;
    let ignored = [&ignored.created[..], &ignored.modified, &ignored.removed];
    if generated.is_empty() {
        lsp.watched_files_changed_with_ignored(
            &batch.created,
            &batch.modified,
            &batch.removed,
            &batch.excluded_dirs,
            ignored,
        );
        return;
    }
    lsp.watched_files_changed_with_ignored(
        &[&batch.created[..], &generated.created].concat(),
        &[&batch.modified[..], &generated.modified].concat(),
        &[&batch.removed[..], &generated.removed].concat(),
        &batch.excluded_dirs,
        ignored,
    );
}

/// [`Project::exclude_globs`] from its parts, for code that holds them without the project.
fn project_exclude_globs(
    root: &Path,
    settings: &ide_core::settings::Settings,
    detected: &[SourceFolder],
    members: &BTreeMap<PathBuf, Vec<String>>,
) -> Vec<String> {
    exclude_globs(root, settings, detected, members)
}

fn exclude_globs(
    root: &Path,
    settings: &ide_core::settings::Settings,
    detected: &[SourceFolder],
    members: &BTreeMap<PathBuf, Vec<String>>,
) -> Vec<String> {
    let mut globs = settings.file_excludes();
    globs.extend(agent_worktree_globs());
    globs.extend(linked_roots(root, settings, detected).excluded_globs());
    globs.extend(nested_member_globs(root, members));
    globs
}

fn canonicalize_existing(path: &Path) -> PathBuf {
    if let Ok(canon) = ide_core::canonicalize(path) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(mut canon) = ide_core::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cur = parent;
    }
    path.to_path_buf()
}

fn escape_glob_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '*' | '?' | '[' | ']' | '{' | '}' => {
                out.push('[');
                out.push(ch);
                out.push(']');
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Host-owned runtime directories that must not be watched or indexed if a user opens an
/// ancestor directory (such as `~` or `/` over SSH). The config directory stays visible: it
/// holds the user's settings, which a dotfiles project may track.
fn host_internal_dirs(config_dir: &Path, data_dir: &Path, local_data_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![data_dir.to_path_buf(), local_data_dir.to_path_buf()];
    // `openidea-server` lays out `<base>/{config,data,logs,run,server}` under `~/.openidea`.
    // Exclude its runtime siblings too without hiding a project's own `.openidea/settings.toml`.
    if data_dir.file_name().is_some_and(|n| n == "data")
        && config_dir.file_name().is_some_and(|n| n == "config")
        && let (Some(dp), Some(cp)) = (data_dir.parent(), config_dir.parent())
        && dp == cp
    {
        for name in ["logs", "run", "server"] {
            dirs.push(dp.join(name));
        }
    }
    let mut out = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let canonical = canonicalize_existing(&dir);
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    out
}

/// Anchored exclude globs for any host internal directories nested under `root`.
fn internal_exclude_globs(root: &Path, internal_dirs: &[PathBuf]) -> Vec<String> {
    let canonical_root = canonicalize_existing(root);
    let mut globs = Vec::new();
    for dir in internal_dirs {
        let rel = dir.strip_prefix(&canonical_root).or_else(|_| dir.strip_prefix(root));
        if let Ok(rel) = rel
            && !rel.as_os_str().is_empty()
        {
            let text = rel.to_string_lossy().replace('\\', "/");
            globs.push(format!("/{}", escape_glob_literal(&text)));
        }
    }
    globs
}

pub(crate) fn project_key(root: &Path) -> String {
    // Stable FNV-1a directory name per project for caches.
    let s = root.to_string_lossy();
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

struct LspObserver(Arc<LspManager>);

impl DocumentObserver for LspObserver {
    fn opened(&self, info: &DocumentInfo) {
        // Language servers choke on huge files (IDEA disables code insight too);
        // changes to documents never opened on a server are ignored.
        if info.large {
            return;
        }
        match &info.uri {
            // A revision blob is served by swapping the working document's text
            // (see `revision_targets`), never opened as a document: its
            // `git-revision:` URI names no file the server could analyse.
            Some(uri) if uri.starts_with("git-revision:") => {}
            Some(uri) => self.0.did_open_virtual(info.id, uri, &info.language, info.version, &info.text),
            None => self.0.did_open(info.id, &info.path, &info.language, info.version, &info.text),
        }
    }
    fn virtual_opened(&self, info: &DocumentInfo, provider: ide_core::ServerId) {
        if !info.large
            && let Some(uri) = &info.uri
        {
            self.0.did_open_virtual_from(info.id, uri, &info.language, info.version, &info.text, Some(provider));
        }
    }
    fn changed(
        &self,
        doc: ide_core::DocId,
        _path: &Path,
        version: u32,
        changes: &[AppliedChange],
        full_text: &dyn Fn() -> String,
    ) {
        self.0.did_change(doc, version, changes, full_text);
    }
    fn virtual_reloaded(
        &self,
        doc: ide_core::DocId,
        _: &Path,
        version: u32,
        changes: &[AppliedChange],
        full_text: &dyn Fn() -> String,
        provider: ide_core::ServerId,
    ) {
        self.0.did_reload_virtual(doc, version, changes, full_text, provider);
    }
    fn saved(&self, doc: ide_core::DocId, _path: &Path, text: &str, _bytes: &[u8]) {
        self.0.did_save(doc, text);
    }
    fn closed(&self, doc: ide_core::DocId, _path: &Path) {
        self.0.did_close(doc);
    }
}

/// Feeds document edits into the per-project syntax tree cache.
struct SyntaxObserver(Arc<SyntaxCache>);

impl DocumentObserver for SyntaxObserver {
    fn opened(&self, info: &DocumentInfo) {
        if !info.large {
            self.0.open(info.id, &info.language, info.version);
        }
    }
    fn edited(&self, doc: ide_core::DocId, version: u32, edits: &[ByteEdit]) {
        self.0.edit(doc, version, edits);
    }
    fn closed(&self, doc: ide_core::DocId, _path: &Path) {
        self.0.close(doc);
    }
}

struct HistoryObserver {
    history: Arc<LocalHistory>,
    /// Documents edited since they were opened: only the first edit looks for a missing original.
    edited: Mutex<HashSet<ide_core::DocId>>,
}

impl HistoryObserver {
    fn new(history: Arc<LocalHistory>) -> Self {
        Self { history, edited: Mutex::default() }
    }
}

impl DocumentObserver for HistoryObserver {
    fn changed(
        &self,
        doc: ide_core::DocId,
        path: &Path,
        _version: u32,
        _changes: &[AppliedChange],
        _full_text: &dyn Fn() -> String,
    ) {
        // The file on disk still has its content from before the edit.
        if self.edited.lock().insert(doc)
            && let Err(e) = self.history.record_original(path)
        {
            tracing::warn!("local history: {e}");
        }
    }
    fn saved(&self, _doc: ide_core::DocId, path: &Path, text: &str, bytes: &[u8]) {
        if let Err(e) = self.history.record_saved(path, text, "Saved", bytes) {
            tracing::warn!("local history: {e}");
        }
    }
    fn closed(&self, doc: ide_core::DocId, _path: &Path) {
        self.edited.lock().remove(&doc);
    }
}

/// Commits, checkouts and resets made outside the IDE in a git directory the project
/// watcher doesn't see (the project is a subfolder of its repository, or a linked worktree).
fn git_metadata_watch(
    root: &Path,
    sink: &SharedSink,
    repos: &Arc<RwLock<Repos>>,
) -> Option<Arc<ide_vcs::MetadataWatch>> {
    let (root, sink, repos) = (root.to_path_buf(), sink.clone(), Arc::downgrade(repos));
    let this = Arc::new(std::sync::OnceLock::<std::sync::Weak<ide_vcs::MetadataWatch>>::new());
    let watch = {
        let this = this.clone();
        ide_vcs::MetadataWatch::new(move |paths| {
            let changed: Vec<PathBuf> = paths.iter().filter(|p| vcs_path_changed(p)).cloned().collect();
            if changed.is_empty() {
                return;
            }
            if let Some(repos) = repos.upgrade() {
                let guard = repos.read();
                forget_blames(guard.all(), &changed);
                let watch = this.get().and_then(std::sync::Weak::upgrade);
                emit_mailmap_changed(&sink, guard.all(), &changed, watch.as_deref(), &root);
                emit_vcs_changed(&sink, &root, guard.all(), &changed);
            } else {
                sink.emit(IdeEvent::VcsChanged { root: root.clone().into() });
            }
        })
        .map(Arc::new)
        .map_err(|e| tracing::warn!("{}", e.message))
        .ok()?
    };
    let _ = this.set(Arc::downgrade(&watch));
    Some(watch)
}

/// Emits one `VcsChanged` per repository affected by `paths`, falling back to `project_root`
/// when a changed path cannot be attributed to a known repository.
fn emit_vcs_changed(sink: &SharedSink, project_root: &Path, repos: &[Arc<Repo>], paths: &[PathBuf]) {
    match affected_repo_roots(repos, paths) {
        Some(roots) if !roots.is_empty() => {
            for repo_root in roots {
                sink.emit(IdeEvent::VcsChanged { root: repo_root.into() });
            }
        }
        _ => sink.emit(IdeEvent::VcsChanged { root: project_root.to_path_buf().into() }),
    }
}

/// Resolves VCS metadata paths to the affected repository root(s). A path inside a linked
/// worktree's own `git_dir` (e.g. `.git/worktrees/<id>/index`) attributes only to that worktree,
/// whereas a path in a shared `common_dir` (e.g. `refs/`, `packed-refs`) attributes to every
/// repository sharing that `common_dir`. Returns `None` if any path matches no known repository.
fn affected_repo_roots(repos: &[Arc<Repo>], paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    if repos.is_empty() || paths.is_empty() {
        return None;
    }
    let canonical = |p: &Path| ide_core::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let matches_dir = |path: &Path, raw: &Path, canon: &Path| {
        path.starts_with(raw)
            .then_some(raw.as_os_str().len())
            .or_else(|| path.starts_with(canon).then_some(canon.as_os_str().len()))
    };
    let meta: Vec<_> = repos
        .iter()
        .map(|r| {
            let dirs = r.metadata_dirs().ok().map(|[git_dir, common_dir]| {
                let canon = [canonical(&git_dir), canonical(&common_dir)];
                ([git_dir, common_dir], canon)
            });
            (r.root(), dirs)
        })
        .collect();
    let mut matched: Vec<PathBuf> = Vec::new();
    let mut push_unique = |root: &Path| {
        if !matched.iter().any(|r| r == root) {
            matched.push(root.to_path_buf());
        }
    };
    for path in paths {
        // Prefer the most specific `git_dir` match first so `.git/worktrees/<id>/...` maps only
        // to that linked worktree rather than the main repository whose `git_dir` is `.git`.
        let best_git_dir = meta
            .iter()
            .filter_map(|(root, dirs)| {
                let (raw, canon) = dirs.as_ref()?;
                matches_dir(path, &raw[0], &canon[0]).map(|len| (*root, len))
            })
            .max_by_key(|(_, len)| *len);
        // Check whether `path` sits inside any repository's shared `common_dir` outside another
        // worktree's private `git_dir` (e.g. `refs/heads/*`, `packed-refs`, `config`).
        let specific_worktree = meta.iter().any(|(_, dirs)| {
            let Some((raw, canon)) = dirs else { return false };
            canon[0] != canon[1] && matches_dir(path, &raw[0], &canon[0]).is_some()
        });
        let mut hit = false;
        if specific_worktree {
            if let Some((root, _)) = best_git_dir {
                push_unique(root);
                hit = true;
            }
        } else {
            // Check shared `common_dir` matches first (e.g. refs updated for main + linked worktrees).
            let common_len = meta
                .iter()
                .filter_map(|(_, dirs)| {
                    let (raw, canon) = dirs.as_ref()?;
                    matches_dir(path, &raw[1], &canon[1])
                })
                .max();
            if let Some(best_len) = common_len {
                // Only treat as shared common_dir when it is at least as specific as best_git_dir
                // and not a repo-local file (like main's own `index` or `HEAD`).
                let local_only = matches!(
                    path.file_name().and_then(|n| n.to_str()),
                    Some(
                        "index"
                            | "HEAD"
                            | "MERGE_HEAD"
                            | "CHERRY_PICK_HEAD"
                            | "REVERT_HEAD"
                            | "ORIG_HEAD"
                            | "FETCH_HEAD"
                    )
                );
                if local_only {
                    if let Some((root, _)) = best_git_dir {
                        push_unique(root);
                        hit = true;
                    }
                } else {
                    for (root, dirs) in &meta {
                        if let Some((raw, canon)) = dirs
                            && matches_dir(path, &raw[1], &canon[1]) == Some(best_len)
                        {
                            push_unique(root);
                            hit = true;
                        }
                    }
                }
            } else if let Some((root, _)) = best_git_dir {
                push_unique(root);
                hit = true;
            }
        }
        if !hit {
            let innermost =
                repos.iter().map(|r| r.root()).filter(|r| path.starts_with(r)).max_by_key(|r| r.as_os_str().len());
            push_unique(innermost?);
        }
    }
    Some(matched)
}

/// Drops the kept revision blames (Annotate, inline blame) that `changed` makes stale; the IDE's
/// own index refreshes are left out, as for `VcsChanged`.
fn forget_blames(repos: &[Arc<Repo>], changed: &[PathBuf]) {
    if changed.is_empty() {
        return;
    }
    for repo in repos {
        repo.forget_blames_on_change(changed);
    }
}

/// Tells the Log which repositories' commits show other authors now.
fn emit_mailmap_changed(
    sink: &SharedSink,
    repos: &[Arc<Repo>],
    changed: &[PathBuf],
    watch: Option<&ide_vcs::MetadataWatch>,
    covered: &Path,
) {
    let roots: Vec<_> = repos.iter().filter(|repo| repo.mailmap_changed(changed)).map(|repo| repo.root()).collect();
    if roots.is_empty() {
        return;
    }
    // A config edit or a replaced symlink can redirect mailmap.file. Watch the new target
    // before the Log rereads it so a subsequent edit cannot be missed.
    if let Some(watch) = watch {
        watch.set_repos(repos, covered);
    }
    for root in roots {
        sink.emit(IdeEvent::MailmapChanged { root: root.to_path_buf().into() });
    }
}

/// Whether a VCS metadata path changed for a reason other than our own status run
/// refreshing an index: the main repository's `.git/index` or a linked worktree's
/// `.git/worktrees/<id>/index`.
fn vcs_path_changed(path: &Path) -> bool {
    path.file_name().is_none_or(|n| n != "index") || !ide_vcs::is_own_index_write(path)
}

/// Resolves the TypeScript workspace trust boundary, trust decision, and settings layer for an
/// LSP server launched at `server_root` inside a window opened on `window_root`.
///
/// - For an attached workspace member (`member = Some(p)`), trust and settings belong to `p`;
///   an untrusted member never merges `p/.openidea/settings.toml` or loads `p/node_modules`.
/// - For an external content root of a trusted non-workspace window (`member = None`,
///   `!server_root.starts_with(window_root)`), `window_settings` belong to the trusted
///   `window_root` and stay active, while TypeScript auto-discovery is allowed only if
///   `server_root` sits inside a trusted root (`trusted_enclosing_root`) and is bounded to that
///   external root so it never bleeds into `window_root/node_modules`.
fn resolve_lsp_server_context(
    member: Option<&Path>,
    window_trusted: bool,
    trust_store: &crate::trust::TrustStore,
    config_dir: &Path,
    window_settings: &SettingsStore,
) -> ide_core::settings::Settings {
    if !window_trusted {
        return SettingsStore::load(config_dir, None).effective();
    }
    match member {
        Some(p) if trust_store.trusted(p).unwrap_or(false) => SettingsStore::load(config_dir, Some(p)).effective(),
        Some(_) => SettingsStore::load(config_dir, None).effective(),
        None => window_settings.effective(),
    }
}

#[cfg(test)]
mod index_event_tests {
    use super::vcs_path_changed;

    #[test]
    fn status_write_is_suppressed_but_external_index_and_refs_refresh() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "-q"]);
        let file = dir.join("file.txt");
        std::fs::write(&file, "original\n").unwrap();
        git(&["add", "file.txt"]);
        // Same contents, different stat data: status must refresh the index.
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        let index = dir.join(".git/index");
        let before = std::fs::read(&index).unwrap();
        let repo = ide_vcs::Repo::discover(dir).unwrap().unwrap();
        repo.status().unwrap();
        assert_ne!(before, std::fs::read(&index).unwrap(), "status must actually write the index");
        assert!(!vcs_path_changed(&index));
        assert!(!vcs_path_changed(&index), "duplicate notifications for the same identity");
        for path in [".git/HEAD", ".git/refs/heads/main", ".git/packed-refs"] {
            assert!(vcs_path_changed(&dir.join(path)));
        }
        std::fs::write(&file, "external staged change\n").unwrap();
        git(&["add", "file.txt"]);
        assert!(vcs_path_changed(&index));
        assert!(vcs_path_changed(&index));
        std::fs::remove_file(&index).unwrap();
        assert!(vcs_path_changed(&index));
    }

    #[test]
    fn status_write_in_a_linked_worktree_is_suppressed() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        std::fs::create_dir(&main).unwrap();
        let git = |dir: &std::path::Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&main, &["init", "-q"]);
        std::fs::write(main.join("file.txt"), "original\n").unwrap();
        git(&main, &["add", "file.txt"]);
        git(&main, &["commit", "-qm", "init"]);
        let linked = tmp.path().join("linked");
        git(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
        std::fs::File::options()
            .write(true)
            .open(linked.join("file.txt"))
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        let index = main.join(".git/worktrees/linked/index");
        let before = std::fs::read(&index).unwrap();
        ide_vcs::Repo::discover(&linked).unwrap().unwrap().status().unwrap();
        assert_ne!(before, std::fs::read(&index).unwrap(), "status must actually write the index");
        assert!(!vcs_path_changed(&index));
        assert!(vcs_path_changed(&main.join(".git/worktrees/linked/HEAD")));
    }
}

#[cfg(test)]
mod external_git_metadata_tests {
    use crate::{Host, HostConfig};
    use ide_core::{IdeEvent, SharedSink};
    use parking_lot::Mutex;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// A commit made in a terminal refreshes the project's VCS state when the project folder
    /// is the repository root, a subfolder of it, or a linked worktree, and for a submodule.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_commits_refresh_vcs_wherever_the_git_dir_lives() {
        let temp = tempfile::tempdir().unwrap();
        let base = ide_core::canonicalize(temp.path()).unwrap();
        let main = base.join("main");
        std::fs::create_dir_all(main.join("sub")).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&main, &["worktree", "add", "-q", "-b", "topic", base.join("wt").to_str().unwrap()]);
        let lib = base.join("lib");
        std::fs::create_dir(&lib).unwrap();
        git(&lib, &["init", "-q", "-b", "main"]);
        git(&lib, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let sup = base.join("super");
        std::fs::create_dir(&sup).unwrap();
        git(&sup, &["init", "-q", "-b", "main"]);
        git(&sup, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", lib.to_str().unwrap(), "lib"]);
        git(&sup, &["commit", "-q", "-m", "submodule"]);
        let seen = Arc::new(Mutex::new(0usize));
        let counted = seen.clone();
        let sink: SharedSink = Arc::new(move |e: IdeEvent| {
            if matches!(e, IdeEvent::VcsChanged { .. }) {
                *counted.lock() += 1;
            }
        });
        let host = Host::new(HostConfig {
            sink_for: Box::new(move |_| sink.clone()),
            local_data_dir: base.join("local"),
            ..HostConfig::for_test(&base)
        });
        let cases = [
            (main.clone(), main.clone()),
            (main.join("sub"), main.join("sub")),
            (base.join("wt"), base.join("wt")),
            (sup.clone(), sup.join("lib")),
        ];
        for (project, repo) in cases {
            host.open_project("main", &project).unwrap();
            std::thread::sleep(Duration::from_millis(1500));
            *seen.lock() = 0;
            std::fs::write(repo.join("a.txt"), repo.to_string_lossy().as_bytes()).unwrap();
            git(&repo, &["add", "a.txt"]);
            git(&repo, &["commit", "-q", "-m", "change"]);
            let deadline = Instant::now() + Duration::from_secs(10);
            while *seen.lock() == 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(*seen.lock() > 0, "no VcsChanged for a commit in {}", repo.display());
            host.close_project("main");
        }
    }

    /// Retry drops a worktree Git removed without unwatching another mapped repository that is
    /// away (nothing would watch it again once back); the next scan stops watching the dropped
    /// worktree's main repository though the roots are the same.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retry_keeps_watching_a_repository_that_is_away() {
        let temp = tempfile::tempdir().unwrap();
        let base = ide_core::canonicalize(temp.path()).unwrap();
        let project_dir = base.join("project");
        std::fs::create_dir(&project_dir).unwrap();
        git(&project_dir, &["init", "-q", "-b", "main"]);
        git(&project_dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let mut worktrees = Vec::new();
        for name in ["a", "b"] {
            let main = base.join(format!("main-{name}"));
            std::fs::create_dir(&main).unwrap();
            git(&main, &["init", "-q", "-b", "main"]);
            git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
            let wt = base.join(format!("wt-{name}"));
            git(&main, &["worktree", "add", "-q", "-b", name, wt.to_str().unwrap()]);
            worktrees.push((main, wt));
        }
        let host = Host::new(HostConfig { local_data_dir: base.join("local"), ..HostConfig::for_test(&base) });
        host.open_project("main", &project_dir).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let project = host.project("main").unwrap();
        let [(main_a, wt_a), (main_b, wt_b)] = &worktrees[..] else { unreachable!() };
        project
            .settings
            .set(ide_workspace::settings::SettingsScope::Project, "vcs.mappings.added", serde_json::json!([wt_a, wt_b]))
            .unwrap();
        project.refresh_repositories();
        let watch = project.git_metadata.clone().unwrap();
        let b_git_dir = ide_core::canonicalize(main_b.join(".git/worktrees/wt-b")).unwrap();
        let a_common = ide_core::canonicalize(main_a.join(".git")).unwrap();
        assert!(watch.watched_dirs().contains(&b_git_dir));
        assert!(watch.watched_dirs().contains(&a_common));

        git(main_a, &["worktree", "remove", wt_a.to_str().unwrap()]);
        std::fs::rename(wt_b, base.join("away")).unwrap();
        assert_eq!(project.retry_repositories(), std::slice::from_ref(wt_a));
        assert_eq!(project.repos().roots(), [project_dir.clone(), wt_b.clone()]);
        assert!(watch.watched_dirs().contains(&b_git_dir));

        // The next scan (a Directory Mappings change, say) stops watching A's main repository.
        std::fs::rename(base.join("away"), wt_b).unwrap();
        project.refresh_repositories();
        assert!(!watch.watched_dirs().iter().any(|d| d.starts_with(&a_common)));
        assert!(watch.watched_dirs().contains(&b_git_dir));
        host.close_project("main");
    }

    #[test]
    fn affected_repo_roots_scopes_multi_repo_and_worktree_metadata_changes() {
        let temp = tempfile::tempdir().unwrap();
        let base = ide_core::canonicalize(temp.path()).unwrap();
        let repo_a = base.join("repo-a");
        let repo_b = base.join("repo-b");
        let wt_a = base.join("wt-a");
        for dir in [&repo_a, &repo_b] {
            std::fs::create_dir_all(dir).unwrap();
            git(dir, &["init", "-q", "-b", "main"]);
            git(dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
        }
        git(&repo_a, &["worktree", "add", "-q", "-b", "topic", wt_a.to_str().unwrap()]);

        let repos: Vec<Arc<ide_vcs::Repo>> = [&repo_a, &repo_b, &wt_a]
            .into_iter()
            .map(|p| Arc::new(ide_vcs::Repo::discover(p).unwrap().unwrap()))
            .collect();
        let [a_git, a_common] = repos[0].metadata_dirs().unwrap();
        let [b_git, _] = repos[1].metadata_dirs().unwrap();
        let [wt_git, _] = repos[2].metadata_dirs().unwrap();

        // A change in repo-b's index attributes only to repo-b.
        assert_eq!(super::affected_repo_roots(&repos, &[b_git.join("index")]), Some(vec![repo_b.clone()]));
        // A change in wt-a's own git_dir attributes only to wt-a, not repo-a.
        assert_eq!(super::affected_repo_roots(&repos, &[wt_git.join("index")]), Some(vec![wt_a.clone()]));
        // A change in repo-a's own HEAD attributes only to repo-a, not wt-a.
        assert_eq!(super::affected_repo_roots(&repos, &[a_git.join("HEAD")]), Some(vec![repo_a.clone()]));
        // A shared ref update in common_dir attributes to both repo-a and wt-a, not repo-b.
        let mut shared = super::affected_repo_roots(&repos, &[a_common.join("refs/heads/main")]).unwrap();
        shared.sort();
        let mut expected = vec![repo_a.clone(), wt_a.clone()];
        expected.sort();
        assert_eq!(shared, expected);
        // An unmatched path falls back to None (project-wide refresh).
        assert_eq!(super::affected_repo_roots(&repos, &[base.join("unrelated/.git/index")]), None);

        #[cfg(unix)]
        {
            let link = base.join("workspace/linked-b");
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&repo_b, &link).unwrap();
            let linked = vec![Arc::new(ide_vcs::Repo::discover(&link).unwrap().unwrap())];
            // MetadataWatch reports canonical paths from the target's `.git` directory.
            assert_eq!(super::affected_repo_roots(&linked, &[b_git.join("index")]), Some(vec![link.clone()]));
            assert_eq!(super::affected_repo_roots(&linked, &[b_git.join("refs/heads/main")]), Some(vec![link]));
        }
    }
}

#[cfg(test)]
mod repository_scan_tests {
    use super::{detect_repositories, repository_searched};
    use ide_core::settings::Settings;
    use std::path::Path;

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }

    fn init(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
    }

    #[test]
    fn folders_marked_excluded_are_not_searched_for_repositories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = ide_core::canonicalize(tmp.path()).unwrap().join("project");
        let (clone, sibling, lib) =
            (root.join("research/clones/x"), root.join("research/notes"), root.join("research/clones/lib"));
        init(&root);
        init(&clone);
        init(&sibling);
        // A submodule the project declares stays a root inside an excluded folder.
        init(&lib);
        git(
            &root,
            &["-c", "protocol.file.allow=always", "submodule", "add", "-q", lib.to_str().unwrap(), "vendored/lib"],
        );
        let submodule = root.join("vendored/lib");
        let mut settings = Settings::default();
        settings.project_structure.excluded = vec!["research/clones/".into(), "vendored".into()];

        let found = detect_repositories(&root, &settings, true).unwrap().roots();
        assert!(found.contains(&root) && found.contains(&sibling), "{found:?}");
        assert!(found.contains(&submodule), "declared submodule: {found:?}");
        assert!(!found.contains(&clone) && !found.contains(&lib), "repositories in an excluded folder: {found:?}");
        assert!(!repository_searched(&root, &clone, &settings), "the watcher's rescan looks in excluded folders");
        assert!(repository_searched(&root, &sibling, &settings));
    }
}

#[cfg(test)]
mod framework_root_tests {
    use super::framework_root;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_file_in_the_project_folder_searches_up_to_it_past_deeper_content_roots() {
        let roots = [PathBuf::from("/p/web/src"), PathBuf::from("/side/app")];
        let found = framework_root(Path::new("/p"), &roots, Path::new("/p/web/src/app/a.html"));
        assert_eq!(found, PathBuf::from("/p"));
    }

    #[test]
    fn a_file_beside_the_project_folder_searches_up_to_the_outermost_workspace_root() {
        let roots = [PathBuf::from("/side/app/src"), PathBuf::from("/side/app"), PathBuf::from("/other")];
        let found = framework_root(Path::new("/p"), &roots, Path::new("/side/app/src/a.html"));
        assert_eq!(found, PathBuf::from("/side/app"));
        let loose = framework_root(Path::new("/p"), &roots, Path::new("/elsewhere/a.html"));
        assert_eq!(loose, PathBuf::from("/p"));
    }
}

#[cfg(test)]
mod internal_exclude_tests {
    use super::{host_internal_dirs, internal_exclude_globs};
    use ide_vfs::ExcludeMatcher;
    use std::path::Path;

    #[test]
    fn opening_home_excludes_server_runtime_dirs_but_keeps_project_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("root");
        let server_home = home.join(".openidea");
        let config_dir = server_home.join("config");
        let data_dir = server_home.join("data");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let internal_dirs = host_internal_dirs(&config_dir, &data_dir, &data_dir);
        let globs = internal_exclude_globs(&home, &internal_dirs);
        let matcher = ExcludeMatcher::new(&globs);

        assert!(matcher.is_excluded(Path::new(".openidea/data/history/abc/index.jsonl")));
        assert!(matcher.is_excluded(Path::new(".openidea/data/index/xyz/segments")));
        assert!(matcher.is_excluded(Path::new(".openidea/logs/server.log")));
        assert!(matcher.is_excluded(Path::new(".openidea/run/h-123.sock")));
        assert!(matcher.is_excluded(Path::new(".openidea/server/0.1.59/openidea-server")));

        // The user's settings, project-level `.openidea/settings.toml` and source files remain visible.
        assert!(!matcher.is_excluded(Path::new(".openidea/config/settings.toml")));
        assert!(!matcher.is_excluded(Path::new(".openidea/settings.toml")));
        assert!(!matcher.is_excluded(Path::new("src/main.rs")));

        // Opening a normal subdirectory adds no internal excludes.
        let subproject = home.join("repo");
        std::fs::create_dir_all(&subproject).unwrap();
        assert!(internal_exclude_globs(&subproject, &internal_dirs).is_empty());
    }

    #[test]
    fn language_server_settings_come_only_from_trusted_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg_dir, data_dir) = (tmp.path().join("cfg"), tmp.path().join("data"));
        let project = |name: &str, command: &str| {
            let root = tmp.path().join(name);
            std::fs::create_dir_all(root.join(".openidea")).unwrap();
            std::fs::write(
                root.join(".openidea/settings.toml"),
                format!("[languageServers.gopls]\ncommand = \"{command}\"\n"),
            )
            .unwrap();
            root
        };
        let (window, trusted, untrusted) =
            (project("ws", "from-window"), project("a", "from-trusted"), project("b", "from-untrusted"));
        let trust = crate::trust::TrustStore::load(&cfg_dir, &data_dir);
        trust.decide(&window, true, false).unwrap();
        trust.decide(&trusted, true, false).unwrap();
        trust.decide(&untrusted, false, false).unwrap();
        let settings = ide_workspace::SettingsStore::load(&cfg_dir, Some(&window));
        let command = |member: Option<&Path>, window_trusted: bool| {
            super::resolve_lsp_server_context(member, window_trusted, &trust, &cfg_dir, &settings)
                .language_servers
                .get("gopls")
                .map(|s| s.command.clone())
        };

        assert_eq!(command(None, true).as_deref(), Some("from-window"));
        assert_eq!(command(Some(&trusted), true).as_deref(), Some("from-trusted"));
        // An untrusted folder never chooses the program that runs.
        assert_eq!(command(Some(&untrusted), true), None);
        assert_eq!(command(None, false), None);
        assert_eq!(command(Some(&trusted), false), None);
    }
}

#[cfg(test)]
mod content_roots_tests {
    use super::{SettingsStore, content_roots, exclude_globs, member_excludes, root_globs};
    use std::path::Path;

    #[test]
    #[cfg(windows)]
    fn member_dependencies_match_hand_written_keys() {
        let mut map = std::collections::BTreeMap::new();
        map.insert("B:\\proj\\member".to_string(), vec!["B:/dep".to_string()]);
        let deps = super::member_dependencies_for(&map, "B:/proj/member");
        assert_eq!(deps.map(Vec::as_slice), Some(["B:/dep".to_string()].as_slice()));
    }

    #[test]
    fn dependency_projects_join_the_content_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let shared = tmp.path().join("shared");
        let dep = tmp.path().join("lib");
        for dir in [&root, &shared, &dep] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut settings = ide_core::settings::Settings::default();
        settings.project_structure.content_roots = vec![shared.to_string_lossy().into_owned()];
        settings.project_structure.dependencies =
            vec![dep.to_string_lossy().into_owned(), root.to_string_lossy().into_owned()];
        assert!(content_roots(&settings, &root, false).is_empty());
        let roots = content_roots(&settings, &root, true);
        assert_eq!(roots, vec![shared, dep]);
    }

    #[test]
    fn projects_attached_inside_the_root_get_their_own_language_server_root() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = ide_core::canonicalize(tmp.path()).unwrap();
        let (root, nested, other) = (ws.join("app"), ws.join("app/.wt/feature"), ws.join("other"));
        for dir in [&nested, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let settings = ide_core::settings::Settings::default();
        assert!(super::language_server_roots(&root, content_roots(&settings, &root, true)).is_empty());

        ide_workspace::workspace::Workspace::attach(&root, "app", vec![root.clone(), nested.clone(), other.clone()])
            .unwrap();
        // The index walks the nested project as part of the root ...
        let roots = content_roots(&settings, &root, true);
        assert_eq!(roots, vec![other.clone()]);
        // ... while its files go to a language server of its own.
        assert_eq!(super::language_server_roots(&root, roots), vec![other, nested]);
    }

    #[test]
    fn each_workspace_project_excludes_its_own_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let base = ide_core::canonicalize(tmp.path()).unwrap();
        let (config, root, nested, other) =
            (base.join("config"), base.join("app"), base.join("app/mod"), base.join("lib"));
        for dir in [&nested, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let store = |dir: &Path| SettingsStore::load(&config, Some(dir));
        let exclude = |dir: &Path, folders: serde_json::Value| {
            store(dir)
                .set(ide_workspace::settings::SettingsScope::Project, "projectStructure.excluded", folders)
                .unwrap();
        };
        exclude(&root, serde_json::json!(["target"]));
        exclude(&nested, serde_json::json!(["out"]));
        exclude(&other, serde_json::json!(["gen/"]));
        assert!(member_excludes(&store(&root), &root).is_empty(), "a plain project has no members");

        ide_workspace::workspace::Workspace::attach(&root, "app", vec![root.clone(), nested.clone(), other.clone()])
            .unwrap();
        let members = member_excludes(&store(&root), &root);
        assert_eq!(members[&other], ["/gen"]);
        let settings = store(&root).effective();
        let globs = exclude_globs(&root, &settings, &[], &members);
        // The project's own folders, and those of the project its walk covers, anchored there.
        assert!(globs.contains(&"/target".to_owned()) && globs.contains(&"/mod/out".to_owned()));
        assert!(!globs.contains(&"/gen".to_owned()));
        let own = root_globs(&settings, &members, &other).unwrap();
        assert!(own.contains(&"/gen".to_owned()) && !own.contains(&"/target".to_owned()));
        assert_eq!(root_globs(&settings, &members, &root), None, "the project folder has the project's");
        // Agent worktree folders are excluded in each project, at its root only.
        for globs in [&globs, &own] {
            let matcher = ide_vfs::ExcludeMatcher::new(globs);
            assert!(matcher.is_excluded(Path::new(".worktrees/topic/src/A.java")));
            assert!(matcher.is_excluded(Path::new(".claude/worktrees/topic")));
            assert!(!matcher.is_excluded(Path::new(".claude/settings.json")));
            assert!(!matcher.is_excluded(Path::new("src/.worktrees")));
        }

        // A workspace folder's own excluded folders apply in every member, as before.
        let ws = base.join("ws");
        ide_workspace::workspace::Workspace::save(&ws, "ws", vec![root.clone(), other.clone()], true).unwrap();
        exclude(&ws, serde_json::json!(["dist"]));
        let members = member_excludes(&store(&ws), &ws);
        assert_eq!(members[&other], ["/dist", "/gen"]);
        assert_eq!(members[&root], ["/dist", "/target"]);
    }
}
