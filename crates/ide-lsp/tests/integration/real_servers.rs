//! Integration tests against real language servers. The server tests are
//! `#[ignore]`d; run with `cargo test -p ide-lsp --test real_servers -- --ignored`.

use ide_core::event::ServerStatus;
use ide_core::{DocId, IdeEvent, LanguageId, Pos, Range};
use ide_language::LanguageRegistry;
use ide_lsp::LspManager;
use parking_lot::Mutex;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

type Events = Arc<Mutex<Vec<IdeEvent>>>;

fn manager(root: &Path, registry: LanguageRegistry) -> (Arc<LspManager>, Events) {
    let events: Events = Arc::default();
    let sink = {
        let events = events.clone();
        Arc::new(move |e: IdeEvent| events.lock().push(e))
    };
    (LspManager::new(root.to_path_buf(), Arc::new(registry), sink), events)
}

fn last_status(events: &Events, name: &str) -> Option<(ServerStatus, Option<String>)> {
    events.lock().iter().rev().find_map(|e| match e {
        IdeEvent::LanguageServer { name: n, status, message, .. } if n == name => Some((*status, message.clone())),
        _ => None,
    })
}

/// Retries `f` until it yields `Some` (servers answer emptily while indexing).
async fn retry<T, F: Future<Output = Option<T>>>(what: &str, timeout: Duration, mut f: impl FnMut() -> F) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(v) = f().await {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires jdtls on PATH and a compatible JDK"]
async fn lombok_generated_members_appear_in_document_symbols() {
    let dir = tempfile::tempdir().unwrap();
    let root = ide_core::canonicalize(dir.path()).unwrap();
    let source = include_str!("../fixtures/LombokSymbols.java");
    let path = root.join("src/demo/LombokSymbols.java");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, source).unwrap();
    let agent = ide_core::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../java/lombok/lombok-1.18.48-openidea.4.jar"),
    )
    .unwrap();
    std::fs::write(
        root.join(".project"),
        "<projectDescription><name>lombok-symbols</name><buildSpec><buildCommand>\
         <name>org.eclipse.jdt.core.javabuilder</name></buildCommand></buildSpec><natures>\
         <nature>org.eclipse.jdt.core.javanature</nature></natures></projectDescription>",
    )
    .unwrap();
    let library = agent.to_string_lossy().replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    std::fs::write(
        root.join(".classpath"),
        format!(
            "<classpath><classpathentry kind=\"src\" path=\"src\"/>\
             <classpathentry kind=\"con\" path=\"org.eclipse.jdt.launching.JRE_CONTAINER\"/>\
             <classpathentry kind=\"lib\" path=\"{library}\"/>\
             <classpathentry kind=\"output\" path=\"bin\"/></classpath>"
        ),
    )
    .unwrap();
    let mut java = LanguageRegistry::load(None).unwrap().get(&LanguageId::new("java")).unwrap();
    java.language_servers.retain(|s| s.name == "jdtls");
    let server = &mut java.language_servers[0];
    if let Ok(bin) = std::env::var("OPENIDEA_TEST_JDTLS") {
        server.command = bin;
    }
    server.args.extend([
        "-data".into(),
        root.join("workspace").to_string_lossy().into_owned(),
        format!("--jvm-arg=-javaagent:{}", agent.display()),
    ]);
    let (mgr, _) = manager(&root, LanguageRegistry::from_configs(vec![java]));
    let doc = DocId::next();
    mgr.did_open(doc, &path, &LanguageId::new("java"), 1, source);
    let expected: &[(&str, &[&str])] = &[
        ("User", &["getName()", "setName(String)", "getAge()", "setAge(int)", "User(String, int)", "builder()"]),
        ("UserBuilder", &["name(String)", "age(int)", "build()"]),
        ("Profile", &["Profile(String)", "getId()", "getName()", "setName(String)"]),
        ("Logged", &["log", "write()"]),
        ("PlainUser", &["PlainUser(String)", "getName()", "setName(String)"]),
    ];
    fn has_members(items: &[ide_core::OutlineItem], owner: &str, names: &[&str]) -> bool {
        items.iter().any(|item| {
            (item.name == owner && names.iter().all(|n| item.children.iter().any(|c| c.name == *n)))
                || has_members(&item.children, owner, names)
        })
    }
    retry("Lombok document symbols", Duration::from_secs(120), || async {
        let items = mgr.document_symbols(doc).await.ok().flatten()?;
        expected.iter().all(|(owner, names)| has_members(&items, owner, names)).then_some(())
    })
    .await;
    tokio::time::timeout(Duration::from_secs(10), mgr.shutdown_all()).await.unwrap();
}

/// gopls refuses whole-file semantic tokens over 100 KB (`maxFullFileSize`): the document is
/// answered by range instead, and a range of it has the tokens a small file gets in full.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires gopls"]
async fn gopls_large_file_semantic_tokens_by_range() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("go.mod"), "module demo\n\ngo 1.21\n").unwrap();
    let mut text = String::from("package main\n\ntype Point struct{ X, Y int }\n\n");
    let mut n = 0;
    while text.len() <= 110_000 {
        text.push_str(&format!("func f{n}(p Point) int {{\n\treturn p.X + p.Y\n}}\n\n"));
        n += 1;
    }
    let path = root.join("main.go");
    std::fs::write(&path, &text).unwrap();
    let go = LanguageRegistry::load(None).unwrap().get(&LanguageId::new("go")).unwrap();
    let (mgr, events) = manager(&root, LanguageRegistry::from_configs(vec![go]));
    let doc = DocId::next();
    mgr.did_open(doc, &path, &LanguageId::new("go"), 1, &text);
    retry("gopls ready", Duration::from_secs(60), || {
        let s = last_status(&events, "gopls");
        if let Some((ServerStatus::Crashed | ServerStatus::Missing | ServerStatus::Misconfigured, msg)) = &s {
            panic!("gopls failed: {msg:?}");
        }
        async move { matches!(s, Some((ServerStatus::Ready | ServerStatus::Busy, _))).then_some(()) }
    })
    .await;

    let whole = retry("semantic tokens", Duration::from_secs(60), || {
        let mgr = mgr.clone();
        async move { mgr.semantic_tokens(doc).await.ok().flatten() }
    })
    .await;
    assert!(whole.by_range && whole.data.is_empty());

    // Lines 4–6 of the middle function: `func fK(p Point) int { return p.X + p.Y }`.
    let first = (n / 2 * 4 + 4) as u32;
    let range = Range::new(Pos::new(first, 0), Pos::new(first + 2, 1));
    let tokens = mgr.semantic_tokens_range(doc, range, Default::default()).await.unwrap().unwrap();
    let types: Vec<&str> = tokens.data.chunks(5).map(|t| tokens.token_types[t[3] as usize].as_str()).collect();
    assert!(tokens.data.chunks(5).all(|t| (first..=first + 2).contains(&t[0])), "{:?}", tokens.data);
    for kind in ["function", "parameter", "type", "variable"] {
        assert!(types.contains(&kind), "{kind} missing from {types:?}");
    }
    tokio::time::timeout(Duration::from_secs(10), mgr.shutdown_all()).await.unwrap();
}
