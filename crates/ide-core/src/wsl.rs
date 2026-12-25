//! Projects that live inside a WSL distro are reached from Windows through the
//! `\\wsl.localhost\<distro>` (or legacy `\\wsl$\<distro>`) share.

use std::path::Path;

/// The WSL launcher on Windows.
pub const EXE: &str = "wsl.exe";

/// A location inside a WSL distro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslPath {
    pub distro: String,
    /// Absolute Linux path, e.g. `/home/me/app`.
    pub path: String,
}

/// Splits a WSL share path into distro and Linux path. Pure string work, so it
/// accepts every spelling the UI and the OS produce: `\\wsl.localhost\X\a`,
/// `//wsl$/X/a` and the verbatim `\\?\UNC\wsl.localhost\X\a`.
pub fn parse(path: &Path) -> Option<WslPath> {
    let s = path.to_string_lossy().replace('\\', "/");
    let s = match s.strip_prefix("//?/UNC/") {
        Some(rest) => format!("//{rest}"),
        None => s,
    };
    let rest = s.strip_prefix("//")?;
    let (host, rest) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distro, tail) = rest.split_once('/').unwrap_or((rest, ""));
    if distro.is_empty() {
        return None;
    }
    Some(WslPath { distro: distro.to_owned(), path: format!("/{}", tail.trim_end_matches('/')) })
}

/// A distro name `wsl.exe -d` can be given safely: Windows creates them from letters, digits,
/// `.`, `_` and `-`. A leading `-` would be read as an option, so it is refused too.
pub fn is_valid_distro(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Where this machine reads `distro`'s file system.
pub(crate) fn share_root(distro: &str) -> std::path::PathBuf {
    format!(r"\\wsl.localhost\{distro}").into()
}

/// The names of a Linux path, `.` dropped and `..` taking the name before it.
pub(crate) fn path_parts(linux: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    for c in linux.split('/').filter(|c| !c.is_empty() && *c != ".") {
        if c == ".." {
            parts.pop();
        } else {
            parts.push(c);
        }
    }
    parts
}

/// Where this machine reads the absolute path `linux` of `distro`: a drive mounted at
/// `/mnt/<drive>` is read directly, anything else through [`share_root`]. `..` goes up
/// within `linux`, never above the drive or the share.
pub fn windows_path(linux: &str, distro: &str) -> std::path::PathBuf {
    let parts = path_parts(linux);
    let base = match parts.as_slice() {
        ["mnt", drive, ..] if drive.len() == 1 && drive.chars().all(|c| c.is_ascii_alphabetic()) => {
            let base = std::path::PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
            return parts[2..].iter().fold(base, |p, c| p.join(c));
        }
        _ => share_root(distro),
    };
    parts.iter().fold(base, |p, c| p.join(c))
}

/// Runs `args` in `distro` without its shell and returns the standard output; a failed
/// run is an error with its output. `wsl.exe`'s own messages are UTF-16: their NULs go.
pub fn exec(distro: &str, args: &[&str], timeout: std::time::Duration) -> crate::IdeResult<String> {
    use crate::cli_process::{CliTool, Decoding};
    if !is_valid_distro(distro) {
        return Err(crate::IdeError::invalid(format!("'{distro}' is not a WSL distribution name")));
    }
    let mut cmd = std::process::Command::new(EXE);
    cmd.args(["-d", distro, "--exec"]).args(args);
    let out = CliTool::new(EXE, Decoding::Utf8Lossy).run(cmd, timeout, None)?;
    let (stdout, stderr) = (out.stdout.replace('\0', ""), out.stderr.replace('\0', ""));
    if out.success {
        return Ok(stdout);
    }
    let detail = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
    Err(crate::IdeError::internal(format!("{EXE} -d {distro} --exec {}: {detail}", args.first().unwrap_or(&""))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<(String, String)> {
        parse(Path::new(s)).map(|w| (w.distro, w.path))
    }

    #[test]
    fn every_spelling_of_the_share_is_recognised() {
        let want = Some(("Ubuntu-24.04".to_owned(), "/home/me/app".to_owned()));
        assert_eq!(p(r"\\wsl.localhost\Ubuntu-24.04\home\me\app"), want);
        assert_eq!(p("//wsl.localhost/Ubuntu-24.04/home/me/app"), want);
        assert_eq!(p(r"\\wsl$\Ubuntu-24.04\home\me\app\"), want);
        assert_eq!(p(r"\\?\UNC\WSL.LOCALHOST\Ubuntu-24.04\home\me\app"), want);
    }

    #[test]
    fn distro_root_and_foreign_paths() {
        assert_eq!(p(r"\\wsl.localhost\Debian"), Some(("Debian".to_owned(), "/".to_owned())));
        assert_eq!(p(r"\\server\share\a"), None);
        assert_eq!(p(r"\\wsl.localhost\"), None);
        assert_eq!(p("C:/Users/me"), None);
        assert_eq!(p("/home/me"), None);
    }

    #[test]
    fn linux_paths_are_read_on_their_drive_or_through_the_share() {
        use std::path::PathBuf;
        assert_eq!(windows_path("/mnt/d/lib/../x.py", "U"), PathBuf::from("D:\\").join("x.py"));
        assert_eq!(windows_path("/usr/lib/a.py", "U"), share_root("U").join("usr").join("lib").join("a.py"));
        assert_eq!(windows_path("/mnt/wsl/x", "U"), share_root("U").join("mnt").join("wsl").join("x"));
    }

    #[test]
    fn distro_names_cannot_smuggle_options_or_paths() {
        for bad in ["", "-d", "--exec", "a b", "a/b", r"a\b", "a;b", "a$(x)", "a\"b"] {
            assert!(!is_valid_distro(bad), "{bad}");
        }
        assert!(is_valid_distro("Ubuntu-22.04") && is_valid_distro("docker_desktop"));
    }
}
