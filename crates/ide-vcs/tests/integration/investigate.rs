//! Bisecting, finding lost commits, comparing a branch before and after a rebase, code search.

use crate::merge_workspace::Fixture;
use ide_core::CancellationToken;
use ide_vcs::*;

fn numbered(count: usize) -> (Fixture, Vec<String>) {
    let fx = Fixture::new(&[("n.txt", b"0\n")]);
    let ids =
        (1..=count).map(|n| fx.commit(&format!("Commit {n}"), &[("n.txt", format!("{n}\n").as_bytes())])).collect();
    (fx, ids)
}

#[test]
fn a_bisect_finds_the_first_bad_commit_and_goes_back() {
    let (fx, ids) = numbered(12);
    let repo = fx.repo();
    let cancel = CancellationToken::default();
    assert_eq!(repo.bisect_state().unwrap(), None);
    assert!(repo.bisect_start(&ids[0], "HEAD", &cancel).is_err(), "the good one is newer");
    repo.bisect_start("HEAD", &ids[0], &cancel).unwrap();
    let start = repo.bisect_state().unwrap().unwrap();
    assert_eq!((start.remaining, start.steps, &start.good), (Some(11), Some(3), &vec![ids[0].clone()]));
    let mut tests = 0;
    let found = loop {
        let state = repo.bisect_state().unwrap().unwrap();
        if let Some(culprit) = state.culprit {
            break culprit;
        }
        tests += 1;
        // Broken since commit 7.
        let number: u32 = fx.git(&["show", "HEAD:n.txt"]).parse().unwrap();
        assert_eq!(state.current.unwrap().subject, format!("Commit {number}"));
        let mark = if number >= 7 { BisectMark::Bad } else { BisectMark::Good };
        repo.bisect_mark(mark, &cancel).unwrap();
    };
    assert_eq!(found.subject, "Commit 7");
    assert!(tests <= 4, "{tests}");
    repo.bisect_reset(&cancel).unwrap();
    assert_eq!(repo.bisect_state().unwrap(), None);
    assert_eq!(fx.git(&["symbolic-ref", "--short", "HEAD"]), "main");
}

#[test]
fn skipping_and_local_changes_in_the_way_are_reported() {
    let (fx, ids) = numbered(3);
    let repo = fx.repo();
    let cancel = CancellationToken::default();
    fx.write("n.txt", b"local\n");
    assert!(repo.bisect_start("HEAD", &ids[0], &cancel).is_err());
    assert_eq!(repo.bisect_state().unwrap(), None, "nothing is left behind");
    assert_eq!(std::fs::read(fx.dir.join("n.txt")).unwrap(), b"local\n");
    fx.git(&["checkout", "-q", "n.txt"]);
    repo.bisect_start("HEAD", &ids[0], &cancel).unwrap();
    let error = repo.bisect_mark(BisectMark::Skip, &cancel).unwrap_err();
    assert!(error.message.contains("only skipped commits"), "{}", error.message);
    let state = repo.bisect_state().unwrap().unwrap();
    assert_eq!((state.skipped.len(), state.culprit), (1, None));
}

#[test]
fn lost_commits_are_the_ones_only_the_reflog_has() {
    let (fx, ids) = numbered(3);
    assert_eq!(fx.repo().lost_commits().unwrap(), []);
    fx.git(&["reset", "-q", "--hard", &ids[0]]);
    fx.write("n.txt", b"stash one\n");
    fx.git(&["stash"]);
    fx.write("n.txt", b"stash two\n");
    fx.git(&["stash"]);
    let lost = fx.repo().lost_commits().unwrap();
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert_eq!((lost[0].subject.as_str(), &lost[0].commit, lost[0].commits), ("Commit 3", &ids[2], 2));
    fx.git(&["branch", "found", &ids[1]]);
    assert_eq!(fx.repo().lost_commits().unwrap()[0].commits, 1);
    fx.git(&["branch", "-f", "found", &ids[2]]);
    assert_eq!(fx.repo().lost_commits().unwrap(), []);
}

#[test]
fn a_rebase_is_compared_commit_by_commit_without_the_ones_it_moved_onto() {
    let fx = Fixture::new(&[("a.txt", b"1\n2\n3\n"), ("b.txt", b"b\n")]);
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.commit("Stays: the same", &[("c.txt", b"c\n")]);
    fx.commit("Changes", &[("d.txt", b"one\ntwo\nthree\nfour\n")]);
    let before = fx.commit("Goes", &[("b.txt", b"b2\n")]);
    fx.git(&["checkout", "-q", "main"]);
    fx.commit("New on main", &[("a.txt", b"1\n2\nTHREE\n")]);
    fx.git(&["checkout", "-q", "topic"]);
    fx.git(&["rebase", "-q", "main"]);
    let onto = fx.repo().last_operations(1).unwrap().remove(0).onto;
    assert_eq!(onto.as_deref(), Some(fx.git(&["rev-parse", "main"]).as_str()));
    fx.git(&["reset", "-q", "--hard", "HEAD~1"]);
    fx.write("d.txt", b"one\ntwo\nthree\nFOUR\n");
    fx.git(&["commit", "-q", "-a", "--amend", "--no-edit"]);
    fx.commit("Comes", &[("e.txt", b"e\n")]);
    let rows = fx.repo().range_diff(&before, "HEAD", onto.as_deref()).unwrap();
    let mut seen: Vec<_> = rows.iter().map(|r| (r.subject.as_str(), r.change)).collect();
    seen.sort_by_key(|row| row.0);
    assert_eq!(
        seen,
        [
            ("Changes", RangeChange::Changed),
            ("Comes", RangeChange::Added),
            ("Goes", RangeChange::Removed),
            ("Stays: the same", RangeChange::Same),
        ]
    );
    let all = fx.repo().range_diff(&before, "HEAD", None).unwrap();
    assert!(all.iter().any(|r| r.subject == "New on main" && r.change == RangeChange::Added));
    let changed = rows.iter().find(|r| r.change == RangeChange::Changed).unwrap();
    assert!(changed.diff.contains("-+four") && changed.diff.contains("++FOUR"), "{}", changed.diff);
    assert_eq!(changed.after.as_deref(), Some(fx.git(&["rev-parse", "HEAD~1"]).as_str()));
    let gone = rows.iter().find(|r| r.change == RangeChange::Removed).unwrap();
    assert_eq!((gone.before.as_deref(), gone.after.as_deref()), (Some(before.as_str()), None));
}

#[test]
fn code_search_finds_the_commits_that_added_or_removed_a_line() {
    let fx = Fixture::new(&[("a.txt", b"let total = 1;\n"), ("b.txt", b"b\n")]);
    fx.commit("Unrelated", &[("b.txt", b"b2\n")]);
    fx.commit("Adds", &[("a.txt", b"let total = 1;\nlet Total_tax = 2;\n")]);
    fx.commit("Removes", &[("a.txt", b"let Total_tax = 2;\n")]);
    let find = |code: &str, case: bool, path: Option<&str>| -> Vec<String> {
        let query = LogQuery {
            code: Some(code.into()),
            text_match_case: case,
            path: path.map(|path| ide_core::IpcPath(fx.dir.join(path))),
            limit: 50,
            ..Default::default()
        };
        fx.repo().log(&query).unwrap().into_iter().map(|commit| commit.summary).collect()
    };
    assert_eq!(find("total", true, None), ["Removes", "Base"]);
    assert_eq!(find("total", false, None), ["Removes", "Adds", "Base"]);
    assert_eq!(find(r"^b[0-9]$", true, None), ["Unrelated"]);
    assert_eq!(find("total", false, Some("b.txt")), [""; 0]);
}
