//! `git@work:org/repo.git` → `git@github.com:org/repo.git`: the real host behind an alias in
//! `~/.ssh/config`, as `ssh` itself reads it.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// How long an answer is kept: long enough for the views that ask again on every refresh.
const KEEP: Duration = Duration::from_secs(60);

type Cache = HashMap<String, (Instant, Option<String>)>;
static HOSTS: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

/// `url` with its SSH host replaced by the one `~/.ssh/config` names; any other URL as it is.
pub fn resolve_remote_url(url: &str) -> String {
    resolve_with(url, host_name)
}

fn resolve_with(url: &str, host_name: impl Fn(&str) -> Option<String>) -> String {
    let Some((before, host, after)) = split_host(url) else { return url.to_owned() };
    match host_name(host) {
        Some(real) if real != host => format!("{before}{}{after}", forge_host(&real)),
        _ => format!("{before}{}{after}", forge_host(host)),
    }
}

/// The hosts that serve SSH on port 443 belong to the forge itself.
fn forge_host(host: &str) -> &str {
    match host {
        "ssh.github.com" => "github.com",
        "altssh.gitlab.com" => "gitlab.com",
        host => host,
    }
}

/// An SSH URL (`ssh://user@host:22/path` or `user@host:path`) around its host.
fn split_host(url: &str) -> Option<(&str, &str, &str)> {
    let start = match url.strip_prefix("ssh://") {
        Some(rest) => {
            let end = rest.find('/').unwrap_or(rest.len());
            "ssh://".len() + rest[..end].rfind('@').map_or(0, |at| at + 1)
        }
        None => {
            let colon = url.find(':')?;
            // A path, another scheme or a Windows drive.
            if url[..colon].contains(['/', '\\']) || url[colon..].starts_with("://") || colon == 1 {
                return None;
            }
            url[..colon].rfind('@').map_or(0, |at| at + 1)
        }
    };
    let rest = &url[start..];
    let host = &rest[..rest.find([':', '/'])?];
    let valid = !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    valid.then(|| (&url[..start], host, &rest[host.len()..]))
}

fn host_name(host: &str) -> Option<String> {
    if matches!(host, "github.com" | "gitlab.com" | "bitbucket.org") {
        return None;
    }
    if let Some((at, answer)) = HOSTS.lock().get(host)
        && at.elapsed() < KEEP
    {
        return answer.clone();
    }
    let mut command = Command::new("ssh");
    ide_core::process::prepare(&mut command);
    let answer = command
        .args(["-G", "--", host])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.lines().find_map(|line| line.strip_prefix("hostname ")).map(|name| name.trim().to_owned())
        });
    HOSTS.lock().insert(host.to_owned(), (Instant::now(), answer.clone()));
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_host_of_an_ssh_url_changes() {
        let work = |host: &str| (host == "work").then(|| "github.com".to_owned());
        for (url, expected) in [
            ("git@work:org/repo.git", "git@github.com:org/repo.git"),
            ("work:org/repo.git", "github.com:org/repo.git"),
            ("ssh://git@work:22/org/repo.git", "ssh://git@github.com:22/org/repo.git"),
            ("ssh://git@ssh.github.com:443/org/repo.git", "ssh://git@github.com:443/org/repo.git"),
            ("git@other:org/repo.git", "git@other:org/repo.git"),
            ("https://work/org/repo.git", "https://work/org/repo.git"),
            ("file:///work/repo.git", "file:///work/repo.git"),
            ("./work:repo.git", "./work:repo.git"),
            ("C:\\work\\repo.git", "C:\\work\\repo.git"),
            ("C:/work/repo.git", "C:/work/repo.git"),
            ("git@-oProxyCommand=x:org/repo.git", "git@-oProxyCommand=x:org/repo.git"),
        ] {
            assert_eq!(resolve_with(url, work), expected);
        }
    }
}
