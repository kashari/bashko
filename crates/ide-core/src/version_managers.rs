//! Version managers that keep one install per tool version (mise, asdf): where their
//! installs and shims live. SDK detection lists the installs; child processes get the
//! shims on `PATH` when the manager's shell hook didn't run (an app started from the Dock,
//! `mise activate` only in an interactive rc file).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(crate) const MISE: &str = "mise";
pub(crate) const ASDF: &str = "asdf";

/// One version manager's data directory (`installs/`, `shims/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manager {
    pub name: &'static str,
    pub dir: PathBuf,
}

impl Manager {
    pub fn shims(&self) -> PathBuf {
        self.dir.join("shims")
    }
}

/// mise's and asdf's data directories that exist, as this process's environment (and the
/// login shell's) set them.
pub(crate) fn managers() -> Vec<Manager> {
    let lookup = |k: &str| {
        crate::process::host_var_os(k)
            .or_else(|| crate::process::login_env()?.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    };
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    managers_with(&lookup, home.as_deref()).into_iter().filter(|m| m.dir.is_dir()).collect()
}

/// mise: `MISE_DATA_DIR`, else `$XDG_DATA_HOME/mise`, else `~/.local/share/mise`
/// (`%LOCALAPPDATA%\mise` on Windows). asdf: `ASDF_DATA_DIR`, else `~/.asdf`.
pub(crate) fn managers_with(env: &dyn Fn(&str) -> Option<OsString>, home: Option<&Path>) -> Vec<Manager> {
    let var = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mise = var("MISE_DATA_DIR")
        .or_else(|| var("XDG_DATA_HOME").map(|d| d.join("mise")))
        .or_else(|| if cfg!(windows) { var("LOCALAPPDATA").map(|d| d.join("mise")) } else { None })
        .or_else(|| home.map(|h| h.join(".local/share/mise")));
    let asdf = var("ASDF_DATA_DIR").or_else(|| home.map(|h| h.join(".asdf")));
    let mut out = Vec::new();
    out.extend(mise.map(|dir| Manager { name: MISE, dir }));
    out.extend(asdf.map(|dir| Manager { name: ASDF, dir }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dirs_follow_the_environment() {
        let home = Path::new("/home/me");
        let none = |_: &str| None;
        let dirs: Vec<_> = managers_with(&none, Some(home)).into_iter().map(|m| (m.name, m.dir)).collect();
        if !cfg!(windows) {
            assert_eq!(dirs[0], (MISE, home.join(".local/share/mise")));
        }
        assert_eq!(dirs[1], (ASDF, home.join(".asdf")));

        let xdg = |k: &str| (k == "XDG_DATA_HOME").then(|| OsString::from("/xdg"));
        assert_eq!(managers_with(&xdg, Some(home))[0].dir, Path::new("/xdg/mise"));

        let custom = |k: &str| match k {
            "MISE_DATA_DIR" => Some(OsString::from("/opt/mise")),
            "XDG_DATA_HOME" => Some(OsString::from("/xdg")),
            "ASDF_DATA_DIR" => Some(OsString::from("/opt/asdf")),
            _ => None,
        };
        let dirs: Vec<_> = managers_with(&custom, Some(home)).into_iter().map(|m| m.dir).collect();
        assert_eq!(dirs, [PathBuf::from("/opt/mise"), PathBuf::from("/opt/asdf")]);
    }
}
