//! How a language server starts: the program from `languages/*.toml`, what Settings › Language
//! Servers changes about it, and the JDK and workspace folder the Java server needs.

use ide_core::settings::Settings;
use ide_language::LanguageServerConfig;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// jdtls needs at least this Java to run.
const JDTLS_JAVA: u32 = 21;

/// The servers of `language` that Settings leaves on.
pub fn enabled(defined: &[LanguageServerConfig], settings: &Settings) -> Vec<LanguageServerConfig> {
    if !settings.editor.language_servers {
        return Vec::new();
    }
    defined.iter().filter(|cfg| settings.language_servers.get(&cfg.name).is_none_or(|s| s.enabled)).cloned().collect()
}

/// Completes `cfg` for the server of the project at `server_root`.
pub fn configure(cfg: &mut LanguageServerConfig, server_root: &Path, data_dir: &Path, settings: &Settings) {
    let own = settings.language_servers.get(&cfg.name);
    if let Some(own) = own {
        let command = own.command.trim();
        if !command.is_empty() {
            cfg.command = command.to_owned();
        }
        if let Some(args) = &own.args {
            cfg.args = args.clone();
        }
        cfg.env.extend(own.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    if cfg.name == "jdtls" {
        configure_jdtls(cfg, server_root, data_dir, jdks());
    }
    // Last, so what the user wrote wins.
    if let Some(own) = own {
        if let Some(options) = &own.initialization_options {
            merge_options(cfg, options.clone());
        }
        if let Some(settings) = &own.settings {
            let mut current = cfg.settings.take().filter(Value::is_object).unwrap_or_else(|| json!({}));
            merge(&mut current, settings.clone());
            cfg.settings = Some(current);
        }
    }
}

/// Lays `over` on `base`: objects key by key, anything else replaced.
fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (key, value) in over {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, over) => *base = over,
    }
}

fn merge_options(cfg: &mut LanguageServerConfig, over: Value) {
    let mut options =
        cfg.initialization_options.as_ref().and_then(|o| serde_json::to_value(o).ok()).unwrap_or_else(|| json!({}));
    merge(&mut options, over);
    match toml::Value::try_from(options) {
        Ok(options) => cfg.initialization_options = Some(options),
        Err(error) => tracing::warn!("options of {}: {error}", cfg.name),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Jdk {
    home: PathBuf,
    major: u32,
}

/// The major version in a JDK's `release` file: `JAVA_VERSION="21.0.4"`, `"1.8.0_402"`.
fn major_version(release: &str) -> Option<u32> {
    let version = release.lines().find_map(|l| l.strip_prefix("JAVA_VERSION="))?.trim().trim_matches('"');
    let mut parts = version.split(['.', '_', '-', '+']);
    match parts.next()?.parse().ok()? {
        1 => parts.next()?.parse().ok(),
        major => Some(major),
    }
}

fn jdk_at(home: &Path) -> Option<Jdk> {
    let javac = home.join("bin").join(if cfg!(windows) { "javac.exe" } else { "javac" });
    let major = major_version(&std::fs::read_to_string(home.join("release")).ok()?)?;
    javac.is_file().then(|| Jdk { home: home.to_path_buf(), major })
}

/// The JDKs in the usual places, looked up once.
fn jdks() -> &'static [Jdk] {
    static JDKS: OnceLock<Vec<Jdk>> = OnceLock::new();
    JDKS.get_or_init(|| {
        let mut homes: Vec<PathBuf> = std::env::var_os("JAVA_HOME").map(PathBuf::from).into_iter().collect();
        let mut parents: Vec<PathBuf> = Vec::new();
        if let Some(home) = dirs::home_dir() {
            parents.extend([home.join(".jdks"), home.join(".sdkman/candidates/java")]);
            if cfg!(target_os = "macos") {
                parents.push(home.join("Library/Java/JavaVirtualMachines"));
            }
        }
        if cfg!(target_os = "macos") {
            parents.push("/Library/Java/JavaVirtualMachines".into());
        } else if cfg!(windows) {
            for base in ["ProgramFiles", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).map(PathBuf::from) {
                parents.extend(["Java", "Eclipse Adoptium", "Microsoft", "Zulu"].map(|vendor| base.join(vendor)));
            }
        } else {
            parents.extend(["/usr/lib/jvm".into(), "/opt/java".into()]);
        }
        for parent in parents {
            homes.extend(std::fs::read_dir(parent).into_iter().flatten().flatten().map(|entry| entry.path()));
        }
        let mut found: Vec<Jdk> = Vec::new();
        for home in homes {
            let home = ide_core::canonicalize(&home).unwrap_or(home);
            if let Some(jdk) = jdk_at(&home).or_else(|| jdk_at(&home.join("Contents/Home")))
                && !found.contains(&jdk)
            {
                found.push(jdk);
            }
        }
        found
    })
}

/// Runs jdtls on a JDK new enough for it, gives it a workspace folder of its own for the project
/// and tells it which JDKs the project's modules can compile with.
fn configure_jdtls(cfg: &mut LanguageServerConfig, server_root: &Path, data_dir: &Path, jdks: &[Jdk]) {
    if !cfg.args.iter().any(|arg| arg == "-data") {
        let workspace = data_dir.join("lsp").join("jdtls").join(crate::project::project_key(server_root));
        cfg.args.extend(["-data".to_owned(), workspace.to_string_lossy().into_owned()]);
    }
    // Keeps Eclipse's `.project`, `.classpath` and `.settings` out of the user's project.
    const METADATA: &str = "java.import.generatesMetadataFilesAtProjectRoot";
    if !cfg.args.iter().any(|arg| arg.contains(METADATA)) {
        cfg.args.push(format!("--jvm-arg=-D{METADATA}=false"));
    }
    if !cfg.env.contains_key("JAVA_HOME") {
        match jdks.iter().filter(|jdk| jdk.major >= JDTLS_JAVA).min_by_key(|jdk| jdk.major) {
            Some(jdk) => {
                cfg.env.insert("JAVA_HOME".into(), jdk.home.to_string_lossy().into_owned());
            }
            None => cfg.launch_error = Some(format!("The Java language server needs JDK {JDTLS_JAVA} or newer")),
        }
    }
    let mut runtimes: Vec<Value> = Vec::new();
    for jdk in jdks {
        let name = if jdk.major == 8 { "JavaSE-1.8".to_owned() } else { format!("JavaSE-{}", jdk.major) };
        if !runtimes.iter().any(|r| r["name"] == name.as_str()) {
            runtimes.push(json!({ "name": name, "path": jdk.home.to_string_lossy() }));
        }
    }
    if !runtimes.is_empty() {
        merge_options(cfg, json!({ "settings": { "java": { "configuration": { "runtimes": runtimes } } } }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> LanguageServerConfig {
        serde_json::from_value(json!({ "name": name, "command": name })).unwrap()
    }

    #[test]
    fn reads_old_and_new_java_versions() {
        assert_eq!(major_version("IMPLEMENTOR=\"x\"\nJAVA_VERSION=\"21.0.4\"\n"), Some(21));
        assert_eq!(major_version("JAVA_VERSION=\"1.8.0_402\""), Some(8));
        assert_eq!(major_version("JAVA_VERSION=\"25\""), Some(25));
        assert_eq!(major_version("OTHER=1"), None);
    }

    #[test]
    fn settings_turn_servers_off_and_change_them() {
        let settings: Settings = serde_json::from_value(json!({ "languageServers": {
            "gopls": { "enabled": false },
            "vtsls": { "command": "/opt/vtsls", "args": ["--x"], "settings": { "a": { "b": 1 } } },
        } }))
        .unwrap();
        let on = enabled(&[server("gopls"), server("vtsls")], &settings);
        assert_eq!(on.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["vtsls"]);
        let none: Settings = serde_json::from_value(json!({ "editor": { "languageServers": false } })).unwrap();
        assert!(enabled(&[server("gopls"), server("vtsls")], &none).is_empty());
        let mut cfg = server("vtsls");
        cfg.settings = Some(json!({ "a": { "c": 2 } }));
        configure(&mut cfg, Path::new("/p"), Path::new("/d"), &settings);
        assert_eq!((cfg.command.as_str(), cfg.args.as_slice()), ("/opt/vtsls", &["--x".to_owned()][..]));
        assert_eq!(cfg.settings, Some(json!({ "a": { "b": 1, "c": 2 } })));
    }

    #[test]
    fn jdtls_runs_on_the_oldest_jdk_that_is_new_enough() {
        let jdk = |major| Jdk { home: format!("/jdk{major}").into(), major };
        let mut cfg = server("jdtls");
        configure_jdtls(&mut cfg, Path::new("/p"), Path::new("/d"), &[jdk(8), jdk(25), jdk(21)]);
        assert_eq!(cfg.env["JAVA_HOME"], "/jdk21");
        assert!(cfg.launch_error.is_none() && cfg.args.contains(&"-data".to_owned()));
        let mut cfg = server("jdtls");
        configure_jdtls(&mut cfg, Path::new("/p"), Path::new("/d"), &[jdk(17)]);
        assert!(cfg.launch_error.is_some());
    }
}
