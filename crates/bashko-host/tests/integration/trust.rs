use crate::common;

#[cfg(unix)]
use bashko_host::ops;
use bashko_host::{Host, catalogue::TrustClass, trust::TrustStore};
use std::path::Path;
use std::sync::Arc;
#[cfg(unix)]
use std::time::{Duration, Instant};

fn host(base: &Path) -> Arc<Host> {
    Arc::new(Host::new(common::host_config(base)))
}

/// Each class against each window state: a trusted project, a Restricted one, and no project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commands_trust_class_decides_where_it_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let restricted = tmp.path().join("restricted");
    let trusted = tmp.path().join("trusted");
    std::fs::create_dir(&restricted).unwrap();
    std::fs::create_dir(&trusted).unwrap();
    let host = host(&tmp.path().join("app"));
    assert!(host.project("welcome").is_err());
    assert!(bashko_host::ops::project::project_roots(&host, "welcome").is_err());
    assert!(!host.open_project("main", &restricted).unwrap().is_trusted());
    host.set_project_trust(&trusted, true, false).await.unwrap();
    assert!(host.open_project("other", &trusted).unwrap().is_trusted());
    let allowed = |window, class| host.authorize(window, class).is_ok();
    for (class, in_trusted, in_restricted, without_project) in [
        (TrustClass::Always, true, true, true),
        (TrustClass::OutsideRestricted, true, false, true),
        (TrustClass::TrustedFile, true, false, false),
        (TrustClass::Trusted, true, false, false),
    ] {
        assert_eq!(allowed("other", class), in_trusted, "{class:?} in a trusted project");
        assert_eq!(allowed("main", class), in_restricted, "{class:?} in Restricted Mode");
        assert_eq!(allowed("welcome", class), without_project, "{class:?} without a project");
    }
}

#[test]
fn persists_user_decisions_locations_revocation_and_one_time_migration() {
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("config");
    let data = tmp.path().join("data");
    let a = tmp.path().join("projects/a");
    let b = tmp.path().join("projects/b");
    std::fs::create_dir_all(a.join(".openidea")).unwrap();
    std::fs::create_dir_all(b.join(".openidea")).unwrap();
    std::fs::write(a.join(".openidea/project-trust.json"), r#"{"trusted":true}"#).unwrap();
    std::fs::write(b.join(".openidea/project-trust.json"), r#"{"trusted":true}"#).unwrap();
    let recent = ide_workspace::RecentProjects::load(&config);
    recent.touch(&a, None).unwrap();
    let trust = TrustStore::load(&config, &data);
    assert!(trust.trusted(&a).unwrap());
    assert!(!trust.status(&b).unwrap().decided);
    recent.touch(&b, None).unwrap();
    let trust = TrustStore::load(&config, &data);
    assert!(!trust.trusted(&b).unwrap(), "migration is not repeated");
    trust.decide(&a, true, true).unwrap();
    assert!(trust.trusted(&b).unwrap());
    trust.decide(&b, false, false).unwrap();
    assert!(!trust.trusted(&b).unwrap(), "revocation overrides a trusted location");
    let trust = TrustStore::load(&config, &data);
    assert!(!trust.trusted(&b).unwrap());
    trust.remove_location(&ide_core::canonicalize(a.parent().unwrap()).unwrap()).unwrap();
    assert!(trust.trusted(&a).unwrap());
    trust.decide(&a, false, false).unwrap();
    assert!(!TrustStore::load(&config, &data).trusted(&a).unwrap());
    std::fs::write(data.join("project-trust.json"), "broken").unwrap();
    assert!(TrustStore::load(&config, &data).trusted(&a).is_err(), "corruption fails closed");
}

#[test]
fn an_inherited_folder_is_trusted_for_this_process_only() {
    let tmp = tempfile::tempdir().unwrap();
    let (config, data) = (tmp.path().join("config"), tmp.path().join("data"));
    let root = tmp.path().join("workspaces/app");
    std::fs::create_dir_all(&root).unwrap();
    let trust = TrustStore::load(&config, &data);
    assert!(!trust.trusted(&root).unwrap());
    trust.inherit(&root).unwrap();
    assert!(trust.trusted(&root).unwrap());
    assert!(!trust.trusted(root.parent().unwrap()).unwrap(), "only that folder");
    assert!(trust.status(&root).unwrap().decided, "the trust prompt doesn't ask again");
    assert!(trust.decisions().unwrap().projects.is_empty(), "no decision is recorded");
    assert!(!TrustStore::load(&config, &data).trusted(&root).unwrap(), "not persisted");
    trust.decide(&root, false, false).unwrap();
    assert!(!trust.trusted(&root).unwrap(), "a decision to restrict it still wins");
}

#[cfg(unix)]
fn script(root: &Path, name: &str, marker: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(name);
    std::fs::write(&path, format!("#!/bin/sh\nprintf executed > '{marker}'\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn malicious_project_stays_editable_then_starts_in_place_after_trust() {
    let tmp = tempfile::tempdir().unwrap();
    let root = ide_core::canonicalize(tmp.path()).unwrap().join("malicious");
    std::fs::create_dir_all(root.join(".openidea")).unwrap();
    script(&root, "server", "lsp.marker");
    std::fs::write(root.join("main.go"), "package main\n").unwrap();
    std::fs::write(
        root.join(".openidea/settings.toml"),
        format!("[languageServers.gopls]\ncommand = {:?}\n", root.join("server").to_str().unwrap()),
    )
    .unwrap();
    let host = host(&tmp.path().join("app"));
    let project = host.open_project("main", &root).unwrap();
    assert!(!project.is_trusted());
    let doc = ops::doc::doc_open(&host, "main", root.join("main.go")).await.unwrap();
    ops::doc::doc_save(&host, "main", doc.id).await.unwrap();
    assert!(project.index.wait_idle(Duration::from_secs(10)));
    assert!(project.index.status().files > 0);
    assert!(host.authorize("main", TrustClass::Trusted).is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!root.join("lsp.marker").exists(), "a language server ran");
    host.set_project_trust(&root, true, false).await.unwrap();
    assert!(Arc::ptr_eq(&project, &host.project("main").unwrap()));
    assert_eq!(project.documents.snapshot(doc.id).unwrap().text, doc.text);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("lsp.marker").exists() {
        assert!(Instant::now() < deadline, "trusted services must start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    host.set_project_trust(&root, false, false).await.unwrap();
    assert!(!project.is_trusted());
    ops::doc::doc_save(&host, "main", doc.id).await.unwrap();
}

#[cfg(unix)]
#[test]
fn trusted_locations_use_canonical_directory_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("trusted/project");
    let other = tmp.path().join("trusted-other/project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink(other.parent().unwrap(), root.parent().unwrap().join("escape")).unwrap();
    let trust = TrustStore::load(&tmp.path().join("config"), &tmp.path().join("data"));
    trust.decide(&root, true, true).unwrap();
    assert!(!trust.trusted(&other).unwrap());
    let alias = root.parent().unwrap().join("escape/project");
    assert!(!trust.trusted(&alias).unwrap());
    assert_eq!(trust.status(&alias).unwrap().root.as_ref(), ide_core::canonicalize(&other).unwrap());
}

#[test]
fn add_location_trusts_every_project_under_it() {
    let tmp = tempfile::tempdir().unwrap();
    let location = tmp.path().join("projects");
    let inside = location.join("nested/deep/app");
    let outside = tmp.path().join("projects-other/app");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let file = tmp.path().join("not-a-dir");
    std::fs::write(&file, "x").unwrap();
    let trust = TrustStore::load(&tmp.path().join("config"), &tmp.path().join("data"));
    trust.add_location(&location).unwrap();
    assert!(trust.trusted(&inside).unwrap());
    assert!(!trust.trusted(&outside).unwrap());
    assert_eq!(trust.decisions().unwrap().locations.len(), 1);
    trust.add_location(&location).unwrap();
    assert_eq!(trust.decisions().unwrap().locations.len(), 1, "re-adding is a no-op");
    assert!(trust.add_location(&file).is_err(), "a file is not a location");
    assert!(trust.add_location(&tmp.path().join("missing")).is_err(), "a missing path is not a location");
    let reloaded = TrustStore::load(&tmp.path().join("config"), &tmp.path().join("data"));
    assert!(reloaded.trusted(&inside).unwrap());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restricted_git_views_ignore_project_executables_and_mutations_cannot_run_hooks() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = ide_core::canonicalize(tmp.path()).unwrap().join("project");
    std::fs::create_dir_all(root.join(".openidea")).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").current_dir(&root).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&["config", "core.hooksPath", ".git/hooks"]);
    let file = root.join("safe.txt");
    std::fs::write(&file, "safe\n").unwrap();
    script(&root, ".git/hooks/pre-commit", "git-hook.marker");
    let executable = root.join(".openidea/git-witness");
    std::fs::write(&executable, "#!/bin/sh\nprintf executed > git-executable.marker\nexec git \"$@\"\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        root.join(".openidea/settings.toml"),
        format!("[vcs.git]\nexecutable = {:?}\n", executable.to_str().unwrap()),
    )
    .unwrap();
    let host = host(&tmp.path().join("app"));
    let project = host.open_project("main", &root).unwrap();
    assert!(!project.with_repo(|repo| repo.status()).unwrap().is_empty());
    assert!(ops::vcs::vcs_stage(&host, "main", vec![file.clone()]).await.is_err());
    assert!(!root.join("git-hook.marker").exists());
    assert!(!root.join("git-executable.marker").exists());
    host.set_project_trust(&root, true, false).await.unwrap();
    ops::vcs::vcs_stage(&host, "main", vec![file]).await.unwrap();
    project.with_repo(|repo| repo.commit("trusted", false, false)).unwrap();
    assert!(root.join("git-executable.marker").exists());
    assert!(root.join("git-hook.marker").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revocation_still_applies_when_a_project_folder_was_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let host = host(&tmp.path().join("app"));
    host.trust.decide(&root, true, true).unwrap();
    let project = host.open_project("main", &root).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    host.set_project_trust(&project.root, false, false).await.unwrap();
    assert!(!project.is_trusted());
}

#[test]
fn attached_member_trust_is_required_after_restart_and_revocation() {
    let tmp = tempfile::tempdir().unwrap();
    let (config, data) = (tmp.path().join("config"), tmp.path().join("data"));
    let base = ide_core::canonicalize(tmp.path()).unwrap();
    let root = base.join("primary");
    let other = base.join("other");
    for path in [&root, &other] {
        std::fs::create_dir(path).unwrap();
    }
    ide_workspace::workspace::Workspace::attach(&root, "Primary", vec![root.clone(), other.clone()]).unwrap();
    let trust = TrustStore::load(&config, &data);
    trust.decide(&root, true, false).unwrap();
    trust.inherit(&other).unwrap();
    assert!(trust.window_trusted(&root).unwrap());
    let trust = TrustStore::load(&config, &data);
    assert!(trust.status(&root).unwrap().trusted);
    assert!(!trust.window_trusted(&root).unwrap());
    assert!(!trust.status(&other).unwrap().decided);
    trust.decide(&root, true, false).unwrap();
    assert!(!trust.window_trusted(&root).unwrap(), "trusting only the root does not recover the window");
    trust.decide(&other, true, false).unwrap();
    assert!(trust.window_trusted(&root).unwrap());
    trust.decide(&other, false, false).unwrap();
    assert!(trust.status(&other).unwrap().decided);
    assert!(!trust.window_trusted(&root).unwrap());
    trust.decide(&other, true, false).unwrap();
    assert!(trust.window_trusted(&root).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restricted_project_restricts_the_workspace_it_is_in() {
    let tmp = tempfile::tempdir().unwrap();
    let base = ide_core::canonicalize(tmp.path()).unwrap();
    let container = base.join("ws");
    let member_a = base.join("member-a");
    let member_b = base.join("member-b");
    for path in [&container, &member_a, &member_b] {
        std::fs::create_dir_all(path).unwrap();
    }
    ide_workspace::workspace::Workspace::save(&container, "WS", vec![member_a.clone(), member_b.clone()], true)
        .unwrap();

    let events = Arc::new(parking_lot::Mutex::new(Vec::<ide_core::IdeEvent>::new()));
    let captured = events.clone();
    let mut cfg = common::host_config(&base.join("app"));
    cfg.sink_for = Box::new(move |_window| {
        let captured = captured.clone();
        Arc::new(move |ev| captured.lock().push(ev))
    });
    let host = Arc::new(Host::new(cfg));

    // Projects without a decision of their own are covered by the workspace's.
    host.trust.decide(&container, true, false).unwrap();
    host.trust.decide(&member_a, true, false).unwrap();
    let window = host.open_project("main", &container).unwrap();
    assert!(window.is_trusted());
    host.set_project_trust(&member_b, true, false).await.unwrap();
    events.lock().clear();

    host.set_project_trust(&member_b, false, false).await.unwrap();
    assert!(!window.is_trusted());
    assert!(!host.trust.window_trusted(&container).unwrap());
    assert!(
        events.lock().iter().any(|ev| matches!(
            ev,
            ide_core::IdeEvent::ProjectTrustChanged { root, trusted: false } if root.0 == member_b
        )),
        "expected ProjectTrustChanged(member_b, false), got {:?}",
        *events.lock()
    );

    events.lock().clear();
    host.set_project_trust(&container, true, false).await.unwrap();
    assert!(!window.is_trusted(), "trusting the workspace again does not trust the restricted project");
    host.set_project_trust(&member_b, true, false).await.unwrap();
    assert!(window.is_trusted());
    assert!(
        events.lock().iter().any(|ev| matches!(
            ev,
            ide_core::IdeEvent::ProjectTrustChanged { root, trusted: true } if root.0 == member_b
        )),
        "expected ProjectTrustChanged(member_b, true), got {:?}",
        *events.lock()
    );
}
