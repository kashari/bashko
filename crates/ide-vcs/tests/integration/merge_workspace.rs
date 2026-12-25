//! The merge tab's Git side on real repositories: every operation that can conflict.

use ide_vcs::*;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) struct Fixture {
    _tmp: tempfile::TempDir,
    pub(crate) dir: PathBuf,
}

fn git_raw(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .args(["-c", "init.defaultBranch=main", "-c", "protocol.file.allow=always"])
        .args(args)
        .env("GIT_EDITOR", "true")
        .output()
        .expect("git runs")
}

impl Fixture {
    /// `main` with one commit holding `files`.
    pub(crate) fn new(files: &[(&str, &[u8])]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap().join("work");
        std::fs::create_dir(&dir).unwrap();
        let fx = Self { _tmp: tmp, dir };
        fx.git(&["init", "-q"]);
        for (key, value) in [
            ("user.name", "Ana"),
            ("user.email", "ana@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            fx.git(&["config", key, value]);
        }
        fx.commit("Base", files);
        fx
    }
    pub(crate) fn git(&self, args: &[&str]) -> String {
        let out = git_raw(&self.dir, args);
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }
    /// Runs a command that has to stop on a conflict.
    fn conflict(&self, args: &[&str]) {
        assert!(!git_raw(&self.dir, args).status.success(), "git {args:?} did not conflict");
    }
    pub(crate) fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.dir.join(name), bytes).unwrap();
    }
    pub(crate) fn commit(&self, message: &str, files: &[(&str, &[u8])]) -> String {
        for (name, bytes) in files {
            self.write(name, bytes);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }
    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    fn ipc(&self, name: &str) -> ide_core::IpcPath {
        self.path(name).into()
    }
    pub(crate) fn repo(&self) -> Repo {
        let repo = Repo::discover(&self.dir).unwrap().unwrap();
        repo.set_execution_allowed(true);
        repo
    }
    fn file(&self, overview: &MergeOverview, name: &str) -> ConflictFile {
        let path = ide_core::IpcPath::from(self.path(name));
        overview.conflicts.iter().find(|file| file.path == path).unwrap_or_else(|| panic!("{name} missing")).clone()
    }
    fn why(&self, side: ConflictSide, lines: Option<(u32, u32)>) -> Vec<String> {
        let found = self.repo().merge_reasons(&self.path("a.txt"), side, lines).unwrap();
        found.into_iter().map(|reason| reason.subject).collect()
    }
    /// main and `other` change the same line of a.txt.
    fn two_branches() -> Self {
        let fx = Self::new(&[("a.txt", b"one\ntwo\nthree\nfour\n")]);
        fx.git(&["checkout", "-q", "-b", "other"]);
        fx.commit("Their edit", &[("a.txt", b"one\ntheirs\nthree\nfour\n")]);
        fx.git(&["checkout", "-q", "main"]);
        fx.commit("Unrelated end", &[("a.txt", b"one\ntwo\nthree\nFOUR\n")]);
        fx.commit("My edit", &[("a.txt", b"one\nmine\nthree\nFOUR\n")]);
        fx
    }
}

const OURS: ConflictSide = ConflictSide::Ours;
const THEIRS: ConflictSide = ConflictSide::Theirs;

#[test]
fn a_merge_explains_each_side_by_the_commits_that_touched_the_lines() {
    let fx = Fixture::two_branches();
    fx.conflict(&["merge", "other"]);
    let overview = fx.repo().merge_overview().unwrap();
    assert_eq!(overview.sides.operation.as_deref(), Some("merge"));
    assert_eq!(overview.sides.other_branch.as_deref(), Some("other"));
    assert_eq!(fx.file(&overview, "a.txt").shape, ConflictShape::BothChanged);
    assert_eq!(fx.why(OURS, Some((1, 2))), ["My edit"]);
    assert_eq!(fx.why(THEIRS, Some((1, 2))), ["Their edit"]);
    // Nothing was changed there, so the whole file has to explain it.
    assert_eq!(fx.why(OURS, Some((0, 1))), ["My edit", "Unrelated end"]);
    assert_eq!(fx.why(OURS, None), ["My edit", "Unrelated end"]);
    // Past the end, and lines that are gone.
    assert_eq!(fx.why(OURS, Some((4, 4))), ["Unrelated end"]);
}

#[test]
fn a_rebase_calls_the_replayed_commit_yours_and_names_it() {
    let fx = Fixture::two_branches();
    fx.conflict(&["rebase", "other"]);
    let sides = fx.repo().merge_overview().unwrap().sides;
    assert!(sides.reversed);
    assert_eq!(sides.branch.as_deref(), Some("main"));
    assert_eq!(sides.other_branch.as_deref(), Some("other"));
    assert_eq!(sides.subject.as_deref(), Some("My edit"));
    assert_eq!(fx.why(OURS, Some((1, 2))), ["My edit"]);
    assert_eq!(fx.why(THEIRS, Some((1, 2))), ["Unrelated end", "Their edit"].split_at(1).1);
    let versions = fx.repo().merge_versions(&fx.path("a.txt"), encoding_rs::UTF_8).unwrap();
    assert_eq!(versions.ours.as_deref(), Some("one\nmine\nthree\nFOUR\n"));
}

#[test]
fn cherry_pick_revert_and_stash_explain_what_they_can() {
    let fx = Fixture::two_branches();
    fx.conflict(&["cherry-pick", "other"]);
    assert_eq!(fx.why(OURS, Some((1, 2))), ["My edit"]);
    assert_eq!(fx.why(THEIRS, Some((1, 2))), ["Their edit"]);
    fx.git(&["cherry-pick", "--abort"]);

    let mine = fx.git(&["rev-parse", "HEAD"]);
    fx.commit("Later edit", &[("a.txt", b"one\nlater\nthree\nFOUR\n")]);
    fx.conflict(&["revert", "--no-edit", &mine]);
    let overview = fx.repo().merge_overview().unwrap();
    assert_eq!(overview.sides.operation.as_deref(), Some("revert"));
    assert_eq!(fx.why(OURS, Some((1, 2))), ["Later edit"]);
    assert_eq!(fx.why(THEIRS, Some((1, 2))), ["My edit"], "the commit being undone");
    fx.git(&["revert", "--abort"]);

    fx.write("a.txt", b"one\nstashed\nthree\nFOUR\n");
    fx.git(&["stash"]);
    fx.commit("Even later", &[("a.txt", b"one\neven later\nthree\nFOUR\n")]);
    fx.conflict(&["stash", "pop"]);
    let overview = fx.repo().merge_overview().unwrap();
    assert_eq!(overview.conflicts.len(), 1);
    assert_eq!(fx.why(OURS, Some((1, 2))), [""; 0]);
}

#[test]
fn deleted_renamed_added_and_linked_files_say_what_happened() {
    let long = b"1\n2\n3\n4\n5\n6\n7\n8\n9\n".as_slice();
    let fx = Fixture::new(&[
        ("gone-here.txt", b"x\n"),
        ("gone-there.txt", b"y\n"),
        ("old.txt", long),
        ("moved.txt", b"a\nb\nc\nd\ne\nf\ng\nh\n"),
    ]);
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.git(&["rm", "-q", "gone-there.txt"]);
    fx.git(&["mv", "old.txt", "their-name.txt"]);
    fx.git(&["mv", "moved.txt", "moved-to.txt"]);
    fx.commit(
        "Theirs",
        &[("gone-here.txt", b"x2\n"), ("new.txt", b"their new\n"), ("moved-to.txt", b"a\nTHEIRS\nc\nd\ne\nf\ng\nh\n")],
    );
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["rm", "-q", "gone-here.txt"]);
    fx.git(&["mv", "old.txt", "my-name.txt"]);
    fx.commit(
        "Mine",
        &[("gone-there.txt", b"y2\n"), ("new.txt", b"my new\n"), ("moved.txt", b"a\nMINE\nc\nd\ne\nf\ng\nh\n")],
    );
    fx.conflict(&["merge", "other"]);
    let repo = fx.repo();
    let overview = repo.merge_overview().unwrap();
    assert_eq!(fx.file(&overview, "gone-here.txt").shape, ConflictShape::DeletedByYou);
    assert_eq!(fx.file(&overview, "gone-there.txt").shape, ConflictShape::DeletedByThem);
    assert_eq!(fx.file(&overview, "new.txt").shape, ConflictShape::BothAdded);
    let moved = fx.file(&overview, "moved-to.txt");
    assert_eq!(moved.shape, ConflictShape::BothChanged, "a rename on one side merges like any file");
    let names = ["old.txt", "my-name.txt", "their-name.txt"];
    for name in names {
        let file = fx.file(&overview, name);
        assert_eq!(file.shape, ConflictShape::Renamed, "{name}");
        let rename = file.rename.unwrap();
        assert_eq!(rename.from, fx.ipc("old.txt"));
        assert_eq!(rename.yours, Some(fx.ipc("my-name.txt")));
        assert_eq!(rename.theirs, Some(fx.ipc("their-name.txt")));
    }
    // Taking one side of all three names keeps that name only.
    repo.accept_conflict_side(&names.map(|name| fx.path(name)), OURS).unwrap();
    assert!(fx.path("my-name.txt").exists());
    assert!(!fx.path("their-name.txt").exists());
    assert_eq!(fx.git(&["ls-files", "old.txt", "my-name.txt", "their-name.txt"]), "my-name.txt");
}

#[test]
fn both_names_of_a_twice_renamed_file_can_stay() {
    let fx = Fixture::new(&[("old.txt", b"1\n2\n3\n4\n5\n6\n")]);
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.git(&["mv", "old.txt", "b.txt"]);
    fx.commit("Theirs", &[]);
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["mv", "old.txt", "a.txt"]);
    fx.commit("Mine", &[]);
    fx.conflict(&["merge", "other"]);
    let repo = fx.repo();
    repo.accept_conflict_side(&[fx.path("old.txt"), fx.path("a.txt")], OURS).unwrap();
    repo.accept_conflict_side(&[fx.path("b.txt")], THEIRS).unwrap();
    assert_eq!(fx.git(&["ls-files", "-s"]).lines().count(), 2);
    assert!(fx.path("a.txt").exists() && fx.path("b.txt").exists());
}

#[test]
fn a_submodule_conflict_shows_its_commits_and_takes_one() {
    let fx = Fixture::new(&[("a.txt", b"a\n")]);
    let lib = Fixture::new(&[("lib.txt", b"1\n")]);
    fx.git(&["submodule", "add", "-q", lib.dir.to_str().unwrap(), "lib"]);
    fx.commit("Add library", &[]);
    let start = lib.git(&["rev-parse", "HEAD"]);
    let theirs = lib.commit("Library theirs", &[("lib.txt", b"2\n")]);
    lib.git(&["checkout", "-q", "-b", "side", &start]);
    let mine = lib.commit("Library mine", &[("lib.txt", b"3\n")]);
    let sub = fx.path("lib");
    git_raw(&sub, &["fetch", "-q", "origin", "main", "side"]);
    let point = |commit: &str, message: &str| {
        assert!(git_raw(&sub, &["checkout", "-q", commit]).status.success());
        fx.commit(message, &[]);
    };
    fx.git(&["checkout", "-q", "-b", "other"]);
    point(&theirs, "Their library");
    fx.git(&["checkout", "-q", "main"]);
    point(&mine, "My library");
    fx.conflict(&["merge", "other"]);
    let repo = fx.repo();
    let file = fx.file(&repo.merge_overview().unwrap(), "lib");
    assert_eq!(file.shape, ConflictShape::Submodule);
    assert_eq!((file.yours.as_deref(), file.theirs.as_deref()), (Some(mine.as_str()), Some(theirs.as_str())));
    repo.accept_conflict_side(&[sub], THEIRS).unwrap();
    assert!(fx.git(&["ls-files", "-s", "lib"]).contains(&theirs));
    assert!(repo.merge_overview().unwrap().conflicts.is_empty());
}

#[test]
fn files_git_merged_by_itself_are_listed() {
    let fx = Fixture::new(&[("a.txt", b"1\n2\n3\n4\n5\n6\n7\n"), ("b.txt", b"x\n"), ("same.txt", b"s\n")]);
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.commit("Theirs", &[("a.txt", b"1\n2\n3\n4\n5\n6\nT\n"), ("b.txt", b"t\n"), ("same.txt", b"z\n")]);
    fx.git(&["checkout", "-q", "main"]);
    fx.commit("Mine", &[("a.txt", b"M\n2\n3\n4\n5\n6\n7\n"), ("b.txt", b"m\n"), ("same.txt", b"z\n")]);

    let repo = fx.repo();
    let before = fx.git(&["status", "--porcelain"]);
    let preview = repo.merge_preview("other").unwrap();
    assert_eq!(preview.conflicts, [fx.ipc("b.txt")]);
    assert_eq!(preview.changed, 2);
    assert_eq!(fx.git(&["status", "--porcelain"]), before);
    assert!(!fx.path(".git/MERGE_HEAD").exists());
    assert!(repo.merge_preview("no-such-branch").is_err());

    fx.conflict(&["merge", "other"]);
    let overview = repo.merge_overview().unwrap();
    assert_eq!(overview.auto_merged, [fx.ipc("a.txt")]);
    repo.accept_conflict_side(&[fx.path("b.txt")], OURS).unwrap();
    let overview = repo.merge_overview().unwrap();
    assert_eq!(overview.auto_merged, [fx.ipc("a.txt")]);
    assert_eq!(overview.resolved, [fx.ipc("b.txt")]);
}

#[test]
fn a_draft_lives_as_long_as_the_versions_it_belongs_to() {
    let fx = Fixture::two_branches();
    fx.conflict(&["merge", "other"]);
    let repo = fx.repo();
    let path = fx.path("a.txt");
    let empty = repo.merge_draft(&path).unwrap();
    assert_eq!(empty.content, None);
    let draft = MergeDraft { content: Some("{\"é\":1}".into()), ..empty.clone() };
    repo.save_merge_draft(&path, &draft).unwrap();
    assert_eq!(fx.repo().merge_draft(&path).unwrap(), draft);
    assert!(fx.path(".git/bashko/merge").is_dir());
    assert!(!fx.git(&["status", "--porcelain"]).contains("bashko"));

    // The same file conflicts again, with another version on their side.
    fx.git(&["merge", "--abort"]);
    fx.git(&["checkout", "-q", "other"]);
    fx.commit("Their second edit", &[("a.txt", b"one\ntheirs 2\nthree\nfour\n")]);
    fx.git(&["checkout", "-q", "main"]);
    fx.conflict(&["merge", "other"]);
    let fresh = fx.repo().merge_draft(&path).unwrap();
    assert_eq!(fresh.content, None);
    assert_ne!(fresh.key, draft.key);
    // A draft that was still on its way when the versions changed is not kept.
    repo.save_merge_draft(&path, &draft).unwrap();
    assert_eq!(fx.repo().merge_draft(&path).unwrap().content, None);

    // Resolving the file leaves nothing behind.
    repo.save_merge_draft(&path, &MergeDraft { content: Some("x".into()), ..fresh }).unwrap();
    repo.accept_conflict_side(&[path], OURS).unwrap();
    repo.merge_overview().unwrap();
    assert_eq!(std::fs::read_dir(fx.path(".git/bashko/merge")).unwrap().count(), 0);
}

#[test]
fn a_remembered_resolution_waits_to_be_looked_at() {
    let fx = Fixture::two_branches();
    fx.git(&["config", "rerere.enabled", "true"]);
    // Even for someone who lets Git stage these by itself.
    fx.git(&["config", "rerere.autoUpdate", "true"]);
    let before = fx.git(&["rev-parse", "HEAD"]);
    fx.conflict(&["merge", "other"]);
    let path = fx.path("a.txt");
    let repo = fx.repo();
    assert!(!fx.file(&repo.merge_overview().unwrap(), "a.txt").reused, "nothing to reuse yet");
    fx.commit("Merge", &[("a.txt", b"one\nboth of us\nthree\nFOUR\n")]);
    fx.git(&["reset", "-q", "--hard", &before]);

    let _ = repo.merge("other");
    let overview = repo.merge_overview().unwrap();
    assert!(fx.file(&overview, "a.txt").reused);
    let versions = repo.merge_versions(&path, encoding_rs::UTF_8).unwrap();
    assert_eq!(versions.reused.as_deref(), Some("one\nboth of us\nthree\nFOUR\n"));
}

#[test]
fn markers_left_in_a_file_are_found() {
    let fx = Fixture::two_branches();
    fx.conflict(&["merge", "other"]);
    let repo = fx.repo();
    let paths = [fx.path("a.txt"), fx.path("missing.txt")];
    let lines: Vec<u32> = repo.leftover_markers(&paths).unwrap().iter().map(|found| found.line).collect();
    assert_eq!(lines, [1, 3, 5]);
    fx.write("a.txt", b"one\ndone\n");
    assert!(repo.leftover_markers(&paths).unwrap().is_empty());
}

#[test]
fn line_ends_missing_newlines_and_other_encodings_keep_their_bytes() {
    type Case<'a> = (&'a str, &'a [u8], &'a [u8], &'a [u8], &'static encoding_rs::Encoding);
    let cases: [Case; 3] = [
        ("crlf.txt", b"a\r\nb\r\n", b"a\r\nmine\r\n", b"a\r\ntheirs\r\n", encoding_rs::UTF_8),
        ("open.txt", b"a\nb", b"a\nmine", b"a\ntheirs", encoding_rs::UTF_8),
        ("latin.txt", b"a\n\xe9\n", b"a\nmine \xe9\n", b"a\ntheirs \xe8\n", encoding_rs::WINDOWS_1252),
    ];
    let pick = |n: usize| cases.iter().map(|case| (case.0, [case.1, case.2, case.3][n])).collect::<Vec<_>>();
    let fx = Fixture::new(&pick(0));
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.commit("Theirs", &pick(2));
    fx.git(&["checkout", "-q", "main"]);
    fx.commit("Mine", &pick(1));
    fx.conflict(&["merge", "other"]);
    let repo = fx.repo();
    for (name, base, mine, theirs, encoding) in cases {
        let versions = repo.merge_versions(&fx.path(name), encoding).unwrap();
        let text = |bytes: &[u8]| Some(encoding.decode(bytes).0.into_owned());
        assert!(!versions.binary, "{name}");
        assert_eq!((versions.base, versions.ours, versions.theirs), (text(base), text(mine), text(theirs)), "{name}");
        repo.accept_conflict_side(&[fx.path(name)], THEIRS).unwrap();
        assert_eq!(std::fs::read(fx.path(name)).unwrap(), theirs, "{name}");
    }
}
