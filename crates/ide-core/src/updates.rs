/// Whether version `latest` is newer than `current`: `1.10.0` > `1.9.2`, `1.0.1` > `1.0`, and a
/// release is newer than its pre-releases. Versions that don't start with a number can't be
/// ordered, so any difference counts as newer.
pub fn is_newer(latest: &str, current: &str) -> bool {
    use std::cmp::Ordering;
    fn parts(v: &str) -> Vec<&str> {
        v.trim().trim_start_matches('v').split(['.', '-', '+']).collect()
    }
    let (a, b) = (parts(latest), parts(current));
    let numeric = |p: &[&str]| p.first().is_some_and(|x| x.parse::<u64>().is_ok());
    if !numeric(&a) || !numeric(&b) {
        return latest.trim() != current.trim();
    }
    for (x, y) in a.iter().zip(&b) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Greater,
            (Err(_), Ok(_)) => Ordering::Less,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord == Ordering::Greater;
        }
    }
    // One is the other plus more parts: a number (`1.0.1` vs `1.0`) makes it newer, a
    // pre-release tag (`1.0.0-beta` vs `1.0.0`) older.
    match (a.get(b.len()), b.get(a.len())) {
        (Some(extra), None) => extra.parse::<u64>().is_ok(),
        (None, Some(extra)) => extra.parse::<u64>().is_err(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn newer_versions() {
        assert!(is_newer("0.10.0", "0.9.2"));
        assert!(is_newer("v0.3.22", "0.3.21"));
        assert!(!is_newer("0.3.21", "0.3.22"));
        assert!(!is_newer("2.3.0", "v2.3.0"));
        assert!(is_newer("1.0.1", "1.0"));
        assert!(!is_newer("1.0", "1.0.1"));
        assert!(is_newer("1.0.0", "1.0.0-beta.1"));
        assert!(!is_newer("1.0.0-beta.1", "1.0.0"));
        assert!(is_newer("1.0.0-beta.2", "1.0.0-beta.1"));
        assert!(is_newer("1.40.0-202410011450", "1.40.0-202409261450"));
        assert!(is_newer("2026.10.22", "2026.9.30"));
        // Unordered formats: any difference is an update.
        assert!(is_newer("release-b", "release-a"));
        assert!(!is_newer("nightly", "nightly"));
    }
}
