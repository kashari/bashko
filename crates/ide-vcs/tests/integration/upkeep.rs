//! Undoing operations, cleaning up branches, folding fixups in and copying commits elsewhere.

use crate::merge_workspace::Fixture;
use ide_vcs::*;

fn base() -> Fixture {
    Fixture::new(&[("a.txt", b"1\n2\n3\n4\n5\n6\n7\n8\n9\n"), ("b.txt", b"b\n")])
}

impl Fixture {
    /// A bare "origin" that has `main`.
    fn with_origin(self) -> Self {
        let origin = self.dir.with_file_name("origin.git");
        let origin = origin.to_str().unwrap();
        self.git(&["clone", "-q", "--bare", ".", origin]);
        self.git(&["remote", "add", "origin", origin]);
        self.git(&["fetch", "-q"]);
        self.git(&["branch", "-q", "--set-upstream-to=origin/main", "main"]);
        self
    }
    fn subjects(&self, branch: &str) -> Vec<String> {
        self.git(&["log", "--format=%s", branch]).lines().map(str::to_owned).collect()
    }
    fn show(&self, spec: &str) -> String {
        self.git(&["show", spec])
    }
}

#[test]
fn operations_are_listed_in_words_and_can_be_undone() {
    let fx = base().with_origin();
    let first = fx.git(&["rev-parse", "HEAD"]);
    let second = fx.commit("Second", &[("b.txt", b"b2\n")]);
    fx.git(&["push", "-q"]);
    let third = fx.commit("Third", &[("b.txt", b"b3\n")]);
    fx.git(&["commit", "-q", "--amend", "-m", "Third, better"]);
    let repo = fx.repo();
    let operations = repo.last_operations(10).unwrap();
    let words: Vec<_> = operations.iter().map(|o| o.what.as_str()).collect();
    assert_eq!(words, ["Amend of “Third, better”", "Commit “Third”", "Commit “Second”"]);
    assert!(operations[0].time_ms > 1.6e12);
    assert_eq!((&operations[2].before, &operations[2].after), (&first, &second));
    assert_eq!(repo.last_operations(1).unwrap(), operations[..1]);

    let amend = repo.undo_preview(&operations[0].before, &operations[0].after).unwrap();
    assert_eq!((amend.leaving_count, amend.returning_count, amend.pushed, amend.files), (1, 1, 0, 0));
    assert_eq!(amend.returning[0].commit, third);
    // Back to the first commit: one of the two commits in between is on the remote.
    let all = repo.undo_preview(&first, "HEAD").unwrap();
    assert_eq!((all.leaving_count, all.returning_count, all.pushed, all.files), (2, 0, 1, 1));
    assert_eq!(all.leaving.iter().map(|c| c.pushed).collect::<Vec<_>>(), [false, true]);

    // A commit can be undone without losing its changes.
    assert!(operations.iter().all(|o| o.keeps_files));
    repo.take_back(&first, &operations[0].after).unwrap();
    assert_eq!(fx.git(&["show", ":b.txt"]), "b3");
    assert!(repo.take_back(&first, &operations[0].after).is_err(), "it has moved");
    assert!(repo.last_operations(1).unwrap()[0].keeps_files);
    repo.take_back(&operations[0].after, &first).unwrap();
    assert_eq!(fx.git(&["status", "--porcelain"]), "");

    fx.write("a.txt", b"local\n");
    let last = operations[0].clone();
    repo.restore_head_on_branch(&last.before, &last.after, Some("main")).unwrap();
    assert_eq!(fx.git(&["rev-parse", "HEAD"]), third);
    assert_eq!(std::fs::read(fx.dir.join("a.txt")).unwrap(), b"local\n");
    // Undoing is an operation too, so it can be undone.
    let undo = &repo.last_operations(1).unwrap()[0];
    assert_eq!((undo.what.as_str(), &undo.before), ("Undo", &last.after));
}

#[test]
fn an_undone_merge_warns_about_nothing_and_a_detached_head_works() {
    let fx = base();
    fx.git(&["checkout", "-q", "-b", "side"]);
    fx.commit("Side", &[("c.txt", b"c\n")]);
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["merge", "-q", "--no-ff", "-m", "Merge it", "side"]);
    let repo = fx.repo();
    let merge = &repo.last_operations(5).unwrap()[0];
    assert_eq!(merge.what, "Merge of side");
    let preview = repo.undo_preview(&merge.before, &merge.after).unwrap();
    assert_eq!((preview.leaving_count, preview.files), (2, 1));

    fx.git(&["checkout", "-q", "--detach", "side"]);
    fx.commit("Detached", &[("d.txt", b"d\n")]);
    assert_eq!(repo.last_operations(1).unwrap()[0].what, "Commit “Detached”");
}

#[test]
fn stale_branches_say_why_they_can_go_and_which_stay() {
    let fx = base().with_origin();
    fx.git(&["checkout", "-q", "-b", "merged"]);
    fx.commit("Merged work", &[("m.txt", b"m\n")]);
    fx.git(&["checkout", "-q", "-b", "squashed", "main"]);
    fx.commit("One", &[("s.txt", b"s\n")]);
    fx.commit("Two", &[("s.txt", b"s\nt\n")]);
    fx.git(&["checkout", "-q", "-b", "gone", "main"]);
    fx.commit("Only here", &[("g.txt", b"g\n")]);
    fx.git(&["push", "-q", "-u", "origin", "gone"]);
    fx.git(&["push", "-q", "origin", ":gone"]);
    fx.git(&["checkout", "-q", "-b", "active", "main"]);
    fx.commit("Active", &[("x.txt", b"x\n")]);
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["merge", "-q", "--no-ff", "-m", "Merge", "merged"]);
    fx.git(&["merge", "-q", "--squash", "squashed"]);
    fx.git(&["commit", "-q", "-m", "Squashed work"]);
    fx.git(&["push", "-q"]);
    fx.git(&["branch", "held", "main"]);
    let elsewhere = fx.dir.with_file_name("elsewhere");
    fx.git(&["worktree", "add", "-q", elsewhere.to_str().unwrap(), "held"]);

    let repo = fx.repo();
    let cleanup = repo.stale_branches().unwrap();
    assert_eq!(cleanup.base, "origin/main");
    let mut seen: Vec<_> =
        cleanup.branches.iter().map(|b| (b.name.as_str(), b.reason, b.unmerged, b.upstream_gone, b.locked)).collect();
    seen.sort_by_key(|row| row.0);
    assert_eq!(
        seen,
        [
            ("gone", StaleReason::Gone, 1, true, None),
            ("held", StaleReason::Merged, 0, false, Some(BranchLock::Worktree)),
            ("merged", StaleReason::Merged, 0, false, None),
            ("squashed", StaleReason::Contained, 2, false, None),
        ]
    );
    let gone = cleanup.branches.iter().find(|b| b.name == "gone").unwrap();
    assert_eq!(gone.subject, "Only here");
    let deleted = repo.delete_branch_restorable("gone").unwrap();
    assert!(!repo.stale_branches().unwrap().branches.iter().any(|b| b.name == "gone"));
    repo.restore_branch(&deleted).unwrap();
    assert_eq!(fx.git(&["rev-parse", "gone"]), gone.tip);
}

#[test]
fn a_merge_into_the_local_main_branch_counts_before_it_is_pushed() {
    let fx = base().with_origin();
    fx.git(&["checkout", "-q", "-b", "done"]);
    fx.commit("Done", &[("m.txt", b"m\n")]);
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["merge", "-q", "done"]);
    let cleanup = fx.repo().stale_branches().unwrap();
    assert_eq!(
        cleanup.branches.iter().map(|b| (b.name.as_str(), b.reason)).collect::<Vec<_>>(),
        [("done", StaleReason::MergedLocally)]
    );
}

#[test]
fn commits_are_copied_to_a_branch_without_touching_files() {
    let fx = base();
    fx.git(&["branch", "release"]);
    let fix = fx.commit("Fix 2", &[("a.txt", b"1\ntwo\n3\n4\n5\n6\n7\n8\n9\n")]);
    let more = fx.commit("Fix 8", &[("a.txt", b"1\ntwo\n3\n4\n5\n6\n7\neight\n9\n")]);
    fx.write("a.txt", b"unsaved work\n");
    fx.git(&["add", "a.txt"]);
    fx.write("b.txt", b"more work\n");
    let status = fx.git(&["status", "--porcelain"]);
    let repo = fx.repo();
    let PickOntoOutcome::Done { change, picked, skipped } =
        repo.cherry_pick_onto(&[fix.clone(), more.clone()], "release").unwrap()
    else {
        panic!("conflicted")
    };
    assert_eq!((picked, skipped), (2, 0));
    assert_eq!(fx.subjects("release"), ["Fix 8", "Fix 2", "Base"]);
    assert_eq!(fx.show("release:a.txt"), "1\ntwo\n3\n4\n5\n6\n7\neight\n9");
    assert_eq!(
        fx.git(&["show", "-s", "--format=%an %at", "release"]),
        fx.git(&["show", "-s", "--format=%an %at", &more])
    );
    assert_eq!(fx.git(&["status", "--porcelain"]), status);
    assert_eq!(fx.git(&["symbolic-ref", "--short", "HEAD"]), "main");

    // Again: the branch has the changes already.
    let again = repo.cherry_pick_onto(std::slice::from_ref(&fix), "release").unwrap();
    assert!(matches!(again, PickOntoOutcome::Done { picked: 0, skipped: 1, .. }), "{again:?}");
    repo.restore_other_branch("release", &change).unwrap();
    assert_eq!(fx.subjects("release"), ["Base"]);
    assert!(repo.restore_other_branch("release", &change).is_err(), "it has moved since");
    assert!(repo.cherry_pick_onto(&[fix], "main").is_err(), "checked out");
}

#[test]
fn a_copy_that_conflicts_changes_nothing_and_names_the_files() {
    let fx = base();
    fx.git(&["checkout", "-q", "-b", "release"]);
    fx.commit("Release", &[("b.txt", b"release\n")]);
    fx.git(&["checkout", "-q", "main"]);
    let good = fx.commit("Good", &[("c.txt", b"c\n")]);
    let bad = fx.commit("Bad", &[("b.txt", b"main\n")]);
    let outcome = fx.repo().cherry_pick_onto(&[good, bad.clone()], "release").unwrap();
    assert_eq!(outcome, PickOntoOutcome::Conflicts { commit: bad, files: vec!["b.txt".into()] });
    assert_eq!(fx.subjects("release"), ["Release", "Base"]);
}

fn targets(plan: &FixupPlan) -> Vec<Option<&str>> {
    let subject = |id: &String| plan.commits.iter().find(|c| c.commit == *id).unwrap().subject.as_str();
    plan.changes.iter().map(|change| change.suggested.as_ref().map(subject)).collect()
}

#[test]
fn staged_changes_go_into_the_commits_that_wrote_the_lines() {
    let fx = base().with_origin();
    fx.commit("Line 2", &[("a.txt", b"1\ntwo\n3\n4\n5\n6\n7\n8\n9\n")]);
    fx.commit("Line 8", &[("a.txt", b"1\ntwo\n3\n4\n5\n6\n7\neight\n9\n")]);
    fx.commit("New file", &[("n.txt", b"n\n")]);
    // Two of the hunks fix line 2 and line 8, one is a line that was pushed long ago.
    fx.write("a.txt", b"1\nTWO\n3\n4\nfive\n6\n7\neight\nand a half\n9\n");
    fx.write("n.txt", b"N\n");
    fx.git(&["add", "-A"]);
    fx.write("b.txt", b"not staged\n");
    let repo = fx.repo();
    let plan = repo.fixup_plan().unwrap();
    assert_eq!(plan.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["New file", "Line 8", "Line 2"]);
    assert_eq!(targets(&plan), [Some("Line 2"), None, Some("Line 8"), Some("New file")]);
    assert_eq!(plan.changes[0].preview, ["-two", "+TWO"]);
    assert_eq!(plan.changes.iter().map(|c| c.line).collect::<Vec<_>>(), [Some(2), Some(5), Some(9), Some(1)]);

    let chosen: Vec<_> = plan.changes.iter().map(|c| c.suggested.clone()).collect();
    let change = repo.fixup(&plan.head, &plan.staged, &chosen).unwrap();
    assert_eq!(fx.subjects("main"), ["New file", "Line 8", "Line 2", "Base"]);
    assert_eq!(fx.show("HEAD~2:a.txt"), "1\nTWO\n3\n4\n5\n6\n7\n8\n9");
    assert_eq!(fx.show("HEAD~1:a.txt"), "1\nTWO\n3\n4\n5\n6\n7\neight\nand a half\n9");
    assert_eq!(fx.show("HEAD:n.txt"), "N");
    // The change without a commit is still staged, and nothing on disk moved.
    assert_eq!(fx.git(&["diff", "--cached", "--numstat"]), "1\t1\ta.txt");
    assert_eq!(fx.git(&["diff", "--name-only"]), "b.txt");
    assert!(fx.git(&["diff", "--cached"]).contains("+five"));

    // Undo: everything is staged as it was.
    repo.take_back(&change.before, &change.after).unwrap();
    assert_eq!(fx.git(&["rev-parse", "HEAD"]), plan.head);
    assert_eq!(repo.fixup_plan().unwrap(), plan);
    assert_eq!(fx.git(&["diff", "--name-only"]), "b.txt");
}

#[test]
fn a_fixup_that_conflicts_changes_nothing() {
    let fx = base().with_origin();
    let first = fx.commit("First", &[("b.txt", b"one\n")]);
    fx.commit("Second", &[("b.txt", b"two\n")]);
    fx.write("b.txt", b"three\n");
    fx.git(&["add", "-A"]);
    let repo = fx.repo();
    let plan = repo.fixup_plan().unwrap();
    assert_eq!(targets(&plan), [Some("Second")]);
    let error = repo.fixup(&plan.head, &plan.staged, &[Some(first)]).unwrap_err();
    assert!(error.message.contains("conflict with") && error.message.contains("“First”"), "{}", error.message);
    assert_eq!(fx.git(&["rev-parse", "HEAD"]), plan.head);
    assert_eq!(fx.git(&["diff", "--cached", "--name-only"]), "b.txt");
    // Something else was staged in the meantime.
    fx.write("c.txt", b"c\n");
    fx.git(&["add", "-A"]);
    assert!(repo.fixup(&plan.head, &plan.staged, &[plan.commits[0].commit.clone().into()]).is_err());
}

#[test]
fn deleted_binary_and_odd_files_fold_in_whole() {
    let fx = base().with_origin();
    let latin = b"caf\xe9\nx\n";
    fx.commit(
        "Files",
        &[("t\u{e4}xt \"q\".txt", latin), ("x.bin", b"\0\x01"), ("dead.txt", b"d\n"), ("end.txt", b"no end")],
    );
    fx.commit("Later", &[("b.txt", b"later\n")]);
    fx.write("t\u{e4}xt \"q\".txt", b"caf\xe9\nX\xe9\n");
    fx.write("x.bin", b"\0\x02\x03");
    fx.write("end.txt", b"still no end");
    std::fs::remove_file(fx.dir.join("dead.txt")).unwrap();
    fx.write("fresh.txt", b"fresh\n");
    fx.git(&["add", "-A"]);
    let repo = fx.repo();
    let plan = repo.fixup_plan().unwrap();
    let files = plan.commits.iter().find(|c| c.subject == "Files").unwrap().commit.clone();
    for change in &plan.changes {
        let expected = (change.path != "fresh.txt").then(|| files.clone());
        assert_eq!(change.suggested, expected, "{}", change.path);
    }
    repo.fixup(&plan.head, &plan.staged, &vec![Some(files); plan.changes.len()]).unwrap();
    assert_eq!(fx.subjects("main"), ["Later", "Files", "Base"]);
    assert_eq!(fx.git(&["status", "--porcelain"]), "");
    assert_eq!(fx.git(&["show", "--format=", "--name-only", "HEAD"]), "b.txt");
}

#[test]
fn merges_and_pushed_commits_are_not_offered() {
    let fx = base().with_origin();
    fx.commit("Before", &[("b.txt", b"b1\n")]);
    fx.git(&["checkout", "-q", "-b", "side", "HEAD~1"]);
    fx.commit("Side", &[("c.txt", b"c\n")]);
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
    fx.commit("After", &[("d.txt", b"d\n")]);
    fx.write("b.txt", b"b2\n");
    fx.git(&["add", "-A"]);
    let plan = fx.repo().fixup_plan().unwrap();
    assert_eq!(plan.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["After"]);
    assert_eq!(targets(&plan), [None]);
}
