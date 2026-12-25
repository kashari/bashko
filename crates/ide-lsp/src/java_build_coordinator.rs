//! One background JDT builder per overlapping physical workspace on a host.
//! Windows keep their own documents and language-service settings. An explicit
//! build borrows the output directories from the background builder instead of
//! letting two Eclipse workspaces write them at the same time.

use crate::server::Server;
use ide_core::{CancellationToken, IdeResult, ServerId};
use parking_lot::Mutex;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use tokio::sync::Notify;

#[derive(Default)]
pub(crate) struct JavaBuildCoordinator {
    state: Mutex<State>,
    changed: Notify,
}

type Instance = (ServerId, u64);

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    builds: Vec<Build>,
}

struct Entry {
    instance: Instance,
    server: Weak<Server>,
    roots: Vec<PathBuf>,
}

struct Build {
    instance: Instance,
    roots: Vec<PathBuf>,
}

fn intersections<'a>(a: &'a [PathBuf], b: &'a [PathBuf]) -> impl Iterator<Item = &'a Path> {
    a.iter().flat_map(move |a| {
        b.iter().filter_map(move |b| {
            if a.starts_with(b) {
                Some(a.as_path())
            } else if b.starts_with(a) {
                Some(b.as_path())
            } else {
                None
            }
        })
    })
}

impl State {
    /// Keep the first live writer. A broader, later workspace is still useful for
    /// analysis; an explicit build in it can borrow the overlapping writer's turn.
    fn update_owners(&self) -> Vec<(Arc<Server>, u64, Vec<PathBuf>)> {
        let mut writers: Vec<&Entry> = Vec::new();
        let mut paused = Vec::new();
        for entry in &self.entries {
            let Some(server) = entry.server.upgrade() else { continue };
            let shadowed = writers.iter().any(|writer| intersections(&writer.roots, &entry.roots).next().is_some());
            if !shadowed {
                writers.push(entry);
            }
            let borrowed = self.builds.iter().find(|build| {
                build.instance != entry.instance && intersections(&build.roots, &entry.roots).next().is_some()
            });
            let suspended = shadowed || borrowed.is_some();
            let previous = server.java_coordinated_autobuild_suspended.swap(suspended, Ordering::SeqCst);
            if previous != suspended {
                if let Some(run) = server.initialized_gen(entry.instance.1) {
                    let settings = crate::handler::all_settings(&server.effective_config());
                    if let Err(error) =
                        run.peer.notify("workspace/didChangeConfiguration", json!({ "settings": settings }))
                    {
                        tracing::debug!(%error, "jdtls: updating coordinated autobuild");
                    }
                }
                if suspended && let Some(build) = borrowed {
                    let roots = intersections(&build.roots, &entry.roots).map(Path::to_path_buf).collect();
                    paused.push((server, entry.instance.1, roots));
                }
            }
        }
        paused
    }
}

impl JavaBuildCoordinator {
    pub(crate) async fn register(
        self: &Arc<Self>,
        server: &Arc<Server>,
        generation: u64,
        roots: Vec<PathBuf>,
        cancel: &CancellationToken,
    ) -> IdeResult<Registration> {
        let roots = roots.into_iter().map(|p| ide_core::canonicalize(&p).unwrap_or(p)).collect::<Vec<_>>();
        let instance = (server.id, generation);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut state = self.state.lock();
                if !state.builds.iter().any(|build| intersections(&build.roots, &roots).next().is_some()) {
                    state.entries.retain(|entry| entry.instance.0 != server.id && entry.server.strong_count() != 0);
                    state.entries.push(Entry { instance, server: Arc::downgrade(server), roots });
                    state.update_owners();
                    return Ok(Registration { coordinator: self.clone(), instance });
                }
            }
            crate::jdtls::cancellable_wait(cancel, changed).await?;
        }
    }
}

/// Owned by the actual server instance until its JVM exits, not by the window.
/// Closing the first window promotes the next compatible background writer.
pub(crate) struct Registration {
    coordinator: Arc<JavaBuildCoordinator>,
    instance: Instance,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.coordinator.retire(self.instance.0, self.instance.1);
    }
}

impl JavaBuildCoordinator {
    pub(crate) fn retire(&self, server: ServerId, generation: u64) {
        let mut state = self.state.lock();
        state.entries.retain(|entry| entry.instance != (server, generation));
        state.update_owners();
        self.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_core::LanguageId;
    use ide_language::LanguageServerConfig;

    fn server(root: &Path) -> Arc<Server> {
        let cfg: LanguageServerConfig = serde_json::from_value(json!({"name": "jdtls", "command": "jdtls"})).unwrap();
        Arc::new(Server::new(cfg, root.to_path_buf(), LanguageId::new("java")))
    }

    fn suspended(server: &Server) -> bool {
        server.java_coordinated_autobuild_suspended.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn overlapping_windows_have_one_background_writer_and_promote_on_close() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("parent");
        let child = parent.join("child");
        let independent = tmp.path().join("independent");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&independent).unwrap();
        let (a, b, c) = (server(&parent), server(&child), server(&independent));
        let coordinator = Arc::new(JavaBuildCoordinator::default());
        let cancel = CancellationToken::new();
        let a_reg = coordinator.register(&a, 1, vec![parent], &cancel).await.unwrap();
        let _b_reg = coordinator.register(&b, 1, vec![child], &cancel).await.unwrap();
        let _c_reg = coordinator.register(&c, 1, vec![independent], &cancel).await.unwrap();
        assert!(!suspended(&a));
        assert!(suspended(&b));
        assert!(!suspended(&c));
        drop(a_reg);
        assert!(!suspended(&b));
    }
}
