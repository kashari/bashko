//! Housekeeping on branches: what the last operations were, so one can be undone; branches that
//! can go; and commits copied onto a branch that is not checked out.

use crate::cli::{run, run_raw};
use crate::commit_rewrite::{Commit, merge_conflicts, merge_onto};
use crate::{HeadChange, Repo};
use ide_core::{IdeError, IdeResult};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::{BTreeMap, BTreeSet};

/// Commits listed in a preview; the count says how many there are.
const LISTED: usize = 50;

/// An operation that moved the current branch (or a detached HEAD).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BranchOperation {
    pub before: String,
    pub after: String,
    /// In plain words, e.g. `Merge of feature`.
    pub what: String,
    pub time_ms: f64,
    /// It only recorded changes, so undoing it leaves the files alone: see [`take_back`].
    pub keeps_files: bool,
    /// The commit a rebase moved the branch onto.
    pub onto: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ListedCommit {
    pub commit: String,
    pub short: String,
    pub subject: String,
    /// A remote branch has it already.
    pub pushed: bool,
}

/// What going from `after` back to `before` does to the branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UndoPreview {
    /// Commits that leave the branch, newest first.
    pub leaving: Vec<ListedCommit>,
    pub leaving_count: u32,
    /// Those of them a remote branch has.
    pub pushed: u32,
    /// Commits that come back, e.g. the ones from before an amend or a rebase.
    pub returning: Vec<ListedCommit>,
    pub returning_count: u32,
    /// Files whose text changes.
    pub files: u32,
}

/// Why a branch can probably go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum StaleReason {
    Merged,
    /// Merged into the local main branch only; that merge is not on the remote yet.
    MergedLocally,
    /// Its commits are not in the main branch, but merging it would change nothing.
    Contained,
    /// Its remote branch was deleted; its own commits are nowhere else.
    Gone,
}

/// Why a branch stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BranchLock {
    Current,
    Main,
    Worktree,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StaleBranch {
    pub name: String,
    pub tip: String,
    pub subject: String,
    pub last_commit_ms: f64,
    pub reason: StaleReason,
    /// Its remote branch was deleted.
    pub upstream_gone: bool,
    /// Commits only this branch has.
    pub unmerged: u32,
    pub locked: Option<BranchLock>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BranchCleanup {
    /// The branch the others are compared with, e.g. `origin/main`.
    pub base: String,
    pub branches: Vec<StaleBranch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PickOntoOutcome {
    #[serde(rename_all = "camelCase")]
    Done {
        /// The branch before and after, for Undo.
        change: HeadChange,
        picked: u32,
        /// Commits whose changes the branch already had.
        skipped: u32,
    },
    /// Nothing was changed.
    #[serde(rename_all = "camelCase")]
    Conflicts { commit: String, files: Vec<String> },
}

fn lines(repo: &Repo, args: &[&str]) -> IdeResult<Vec<String>> {
    Ok(run(repo.root(), args, None)?.stdout_str().lines().map(str::to_owned).collect())
}

fn count(repo: &Repo, args: &[&str]) -> IdeResult<u32> {
    let mut all = vec!["rev-list", "--count"];
    all.extend(args);
    Ok(run(repo.root(), &all, None)?.stdout_str().trim().parse().unwrap_or(0))
}

/// `refs/heads/main`, or `HEAD` when no branch is checked out.
fn current_ref(repo: &Repo) -> IdeResult<String> {
    let out = run_raw(repo.root(), &["symbolic-ref", "-q", "HEAD"], None)?;
    let name = out.stdout_str().trim().to_owned();
    Ok(if out.code == Some(0) && !name.is_empty() { name } else { "HEAD".into() })
}

/// Words a reflog entry for people: `merge feature: Fast-forward` → `Merge of feature`.
fn in_words(subject: &str) -> String {
    let (operation, rest) = subject.split_once(':').unwrap_or((subject, ""));
    let (operation, rest) = (operation.trim(), rest.trim());
    match operation {
        "commit" | "commit (initial)" => format!("Commit “{rest}”"),
        "commit (amend)" => format!("Amend of “{rest}”"),
        "commit (merge)" => format!("Merge commit “{rest}”"),
        "commit (cherry-pick)" | "cherry-pick" => format!("Cherry-pick of “{rest}”"),
        "revert" => format!("Revert “{rest}”"),
        "reword" => format!("New message “{rest}”"),
        "reset" => format!("Reset {rest}"),
        "undo" => "Undo".into(),
        _ if operation.starts_with("merge ") => format!("Merge of {}", &operation["merge ".len()..]),
        _ if operation.starts_with("pull") => "Pull".into(),
        _ if operation.starts_with("rebase") => "Rebase".into(),
        _ if operation.starts_with("fetch") => "Update".into(),
        _ if operation.starts_with("branch") => format!("Branch {}", rest.to_lowercase()),
        _ => {
            let mut chars = subject.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    }
}

/// The reflog entry of [`take_back`].
const TAKEN_BACK: &str = "undo: files kept";

fn only_records(subject: &str) -> bool {
    subject == TAKEN_BACK || ["commit:", "commit (amend):", "fixup:"].iter().any(|start| subject.starts_with(start))
}

/// `rebase (finish): refs/heads/topic onto <id>`, also after `pull --rebase`.
fn rebased_onto(subject: &str) -> Option<String> {
    let (start, id) = subject.rsplit_once(" onto ")?;
    let whole = matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    (whole && start.contains("(finish)")).then(|| id.to_owned())
}

/// Moves the current branch from `from` back to `to` and leaves the index and all files as they
/// are, so what was committed in between is a staged change again.
pub(crate) fn take_back(repo: &Repo, to: &str, from: &str) -> IdeResult<()> {
    if repo.operation()?.is_some() {
        return Err(IdeError::invalid("finish or abort the operation in progress first"));
    }
    let (to, from) = (full_commit(repo, to)?, full_commit(repo, from)?);
    if full_commit(repo, "HEAD")? != from {
        return Err(IdeError::invalid("the branch has moved since"));
    }
    run(repo.root(), &["update-ref", "--create-reflog", "-m", TAKEN_BACK, "HEAD", &to, &from], None)?;
    Ok(())
}

/// The last operations that moved the current branch, newest first.
pub(crate) fn last_operations(repo: &Repo, limit: usize) -> IdeResult<Vec<BranchOperation>> {
    let reference = current_ref(repo)?;
    // One more: the commit before an operation is the one the entry below it names.
    let max = format!("--max-count={}", limit * 2 + 1);
    let args =
        ["log", "--walk-reflogs", &max, "--date=unix", "--format=%H%x1f%gs%x1f%gd", "--end-of-options", &reference];
    let mut entries = Vec::new();
    for line in lines(repo, &args)? {
        let mut fields = line.split('\x1f');
        let (Some(id), Some(subject), Some(selector)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let seconds = selector.rsplit_once("@{").and_then(|(_, at)| at.trim_end_matches('}').parse::<f64>().ok());
        entries.push((id.to_owned(), subject.to_owned(), seconds.unwrap_or(0.0)));
    }
    let mut operations: Vec<BranchOperation> = entries
        .windows(2)
        .filter(|pair| pair[0].0 != pair[1].0)
        .map(|pair| BranchOperation {
            before: pair[1].0.clone(),
            after: pair[0].0.clone(),
            what: in_words(&pair[0].1),
            keeps_files: only_records(&pair[0].1),
            onto: rebased_onto(&pair[0].1),
            time_ms: pair[0].2 * 1000.0,
        })
        .collect();
    operations.truncate(limit);
    Ok(operations)
}

fn listed(repo: &Repo, from: &str, to: &str) -> IdeResult<(Vec<ListedCommit>, u32, u32)> {
    let exclude = format!("^{from}");
    let total = count(repo, &[to, &exclude])?;
    let local: BTreeSet<String> = lines(repo, &["rev-list", to, &exclude, "--not", "--remotes"])?.into_iter().collect();
    let max = format!("--max-count={LISTED}");
    let commits = lines(repo, &["log", &max, "--format=%H%x1f%h%x1f%s", to, &exclude])?
        .iter()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\x1f');
            let commit = fields.next()?.to_owned();
            Some(ListedCommit {
                pushed: !local.contains(&commit),
                commit,
                short: fields.next()?.into(),
                subject: fields.next()?.into(),
            })
        })
        .collect();
    Ok((commits, total, total - u32::try_from(local.len()).unwrap_or(total).min(total)))
}

pub(crate) fn undo_preview(repo: &Repo, before: &str, after: &str) -> IdeResult<UndoPreview> {
    let (before, after) = (full_commit(repo, before)?, full_commit(repo, after)?);
    let (leaving, leaving_count, pushed) = listed(repo, &before, &after)?;
    let (returning, returning_count, _) = listed(repo, &after, &before)?;
    let files = lines(repo, &["diff-tree", "-r", "--no-commit-id", "--name-only", &after, &before])?.len();
    Ok(UndoPreview {
        leaving,
        leaving_count,
        pushed,
        returning,
        returning_count,
        files: u32::try_from(files).unwrap_or(u32::MAX),
    })
}

pub(crate) fn full_commit(repo: &Repo, revision: &str) -> IdeResult<String> {
    let commit = format!("{revision}^{{commit}}");
    let args = ["rev-parse", "--verify", "--quiet", "--end-of-options", &commit];
    let id = run_raw(repo.root(), &args, None)?.stdout_str().trim().to_owned();
    if id.is_empty() { Err(IdeError::invalid(format!("'{revision}' is not a commit"))) } else { Ok(id) }
}

/// The branch others are merged into: what a remote calls its HEAD, else `main` or `master`.
fn main_branch(repo: &Repo) -> IdeResult<Option<String>> {
    let exists = |name: &str| {
        run_raw(repo.root(), &["show-ref", "--verify", "--quiet", name], None).is_ok_and(|out| out.code == Some(0))
    };
    for remote in lines(repo, &["remote"])? {
        let head = format!("refs/remotes/{remote}/HEAD");
        let out = run_raw(repo.root(), &["symbolic-ref", "-q", &head], None)?.stdout_str().trim().to_owned();
        if !out.is_empty() && exists(&out) {
            return Ok(Some(out));
        }
    }
    let remotes = lines(repo, &["remote"])?;
    let named = ["main", "master"].iter().flat_map(|name| {
        remotes
            .iter()
            .map(move |remote| format!("refs/remotes/{remote}/{name}"))
            .chain(std::iter::once(format!("refs/heads/{name}")))
    });
    Ok(named.into_iter().find(|name| exists(name)))
}

/// Local branches that are merged into the main branch or whose remote branch is gone.
pub(crate) fn stale_branches(repo: &Repo) -> IdeResult<BranchCleanup> {
    let base = main_branch(repo)?
        .ok_or_else(|| IdeError::invalid("cannot tell which branch is the main one: there is no main or master"))?;
    let main = match base.strip_prefix("refs/remotes/") {
        Some(tracked) => tracked.split_once('/').map_or(tracked, |(_, name)| name),
        None => base.trim_start_matches("refs/heads/"),
    }
    .to_owned();
    // Merged on the remote, or into the local main branch by a merge that is not pushed yet.
    let local_main = format!("refs/heads/{main}");
    let mut merged = BTreeMap::new();
    let mut into = vec![base.clone()];
    if base != local_main && run_raw(repo.root(), &["rev-parse", "-q", "--verify", &local_main], None)?.code == Some(0)
    {
        into.push(local_main);
    }
    for target in &into {
        let reason = if *target == base { StaleReason::Merged } else { StaleReason::MergedLocally };
        for branch in lines(repo, &["for-each-ref", "--format=%(refname)", "--merged", target, "refs/heads"])? {
            merged.entry(branch).or_insert(reason);
        }
    }
    let held: BTreeMap<String, bool> =
        repo.worktrees()?.into_iter().filter_map(|tree| Some((tree.branch?, tree.path.0 == repo.root()))).collect();
    let head = current_ref(repo)?;
    let format = "--format=%(refname)%1f%(objectname)%1f%(committerdate:unix)%1f%(upstream:track)%1f%(subject)";
    let mut branches = Vec::new();
    for line in lines(repo, &["for-each-ref", format, "--sort=-committerdate", "refs/heads"])? {
        let mut fields = line.splitn(5, '\x1f');
        let (Some(reference), Some(tip), Some(seconds), Some(track), Some(subject)) =
            (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let name = reference.trim_start_matches("refs/heads/");
        let upstream_gone = track == "[gone]";
        let locked = if reference == head {
            Some(BranchLock::Current)
        } else if name == main || matches!(name, "main" | "master") {
            Some(BranchLock::Main)
        } else if held.contains_key(name) {
            Some(BranchLock::Worktree)
        } else {
            None
        };
        let merged_into = merged.get(reference).copied();
        let unmerged = if merged_into.is_some() {
            0
        } else {
            let mut args = vec![reference, "--not"];
            args.extend(into.iter().map(String::as_str));
            count(repo, &args)?
        };
        let reason = if let Some(reason) = merged_into {
            // The main branch is merged into itself, which says nothing.
            if name == main {
                continue;
            }
            reason
        } else if locked.is_none() && adds_nothing(repo, &base, reference) {
            StaleReason::Contained
        } else if upstream_gone {
            StaleReason::Gone
        } else {
            continue;
        };
        branches.push(StaleBranch {
            name: name.into(),
            tip: tip.into(),
            subject: subject.into(),
            last_commit_ms: seconds.parse::<f64>().unwrap_or(0.0) * 1000.0,
            reason,
            upstream_gone,
            unmerged,
            locked,
        });
    }
    let base = base.trim_start_matches("refs/remotes/").trim_start_matches("refs/heads/").to_owned();
    Ok(BranchCleanup { base, branches })
}

/// Whether merging `branch` into `base` would leave `base` as it is: a squash merge, usually.
fn adds_nothing(repo: &Repo, base: &str, branch: &str) -> bool {
    let tree = |args: &[&str]| {
        run_raw(repo.root(), args, None)
            .ok()
            .filter(|out| out.code == Some(0))
            .map(|out| out.stdout_str().trim().to_owned())
    };
    let merged = tree(&["merge-tree", "--write-tree", "--no-messages", base, branch]);
    merged.is_some() && merged == tree(&["rev-parse", &format!("{base}^{{tree}}")])
}

/// Copies `commits` (oldest first) onto a local branch that is not checked out anywhere. Built
/// from Git objects alone: no file of the user's is touched, and a conflict changes nothing.
pub(crate) fn cherry_pick_onto(repo: &Repo, commits: &[String], branch: &str) -> IdeResult<PickOntoOutcome> {
    if commits.is_empty() {
        return Err(IdeError::invalid("no commits to copy"));
    }
    let reference = format!("refs/heads/{branch}");
    let before =
        full_commit(repo, &reference).map_err(|_| IdeError::invalid(format!("'{branch}' is not a local branch")))?;
    if repo.worktrees()?.iter().any(|tree| tree.branch.as_deref() == Some(branch)) {
        return Err(IdeError::invalid(format!("Branch '{branch}' is checked out: cherry-pick there instead")));
    }
    let mut tip = before.clone();
    let mut tree = Commit::read(repo, &tip)?.tree;
    let (mut picked, mut skipped) = (0, 0);
    for id in commits {
        let id = full_commit(repo, id)?;
        let commit = Commit::read(repo, &id)?;
        let parent = match commit.parents.as_slice() {
            [parent] => parent.clone(),
            [] => return Err(IdeError::invalid("the first commit of a repository cannot be copied this way")),
            _ => return Err(IdeError::invalid("merge commits cannot be copied to another branch this way")),
        };
        let Some(next) = merge_onto(repo, &parent, &tip, &id)? else {
            return Ok(PickOntoOutcome::Conflicts { files: merge_conflicts(repo, &parent, &tip, &id)?, commit: id });
        };
        if next == tree {
            skipped += 1;
            continue;
        }
        tip = commit.write(repo, &next, &[tip.as_str()], None)?;
        tree = next;
        picked += 1;
    }
    if picked > 0 {
        run(repo.root(), &["update-ref", "-m", "cherry-pick: copied here", &reference, &tip, &before], None)?;
    }
    Ok(PickOntoOutcome::Done { change: HeadChange { before, after: tip }, picked, skipped })
}

/// Undo of a change to a branch that is not checked out: moves it from `after` back to `before`.
pub(crate) fn restore_other_branch(repo: &Repo, branch: &str, change: &HeadChange) -> IdeResult<()> {
    let reference = format!("refs/heads/{branch}");
    if repo.worktrees()?.iter().any(|tree| tree.branch.as_deref() == Some(branch)) {
        return Err(IdeError::invalid(format!("Branch '{branch}' has been checked out since")));
    }
    let before = full_commit(repo, &change.before)?;
    run(repo.root(), &["update-ref", "-m", "undo", &reference, &before, &change.after], None)
        .map(|_| ())
        .map_err(|_| IdeError::invalid(format!("Branch '{branch}' has changed since; undo is no longer possible")))
}

#[cfg(test)]
mod tests {
    use super::in_words;

    #[test]
    fn reflog_entries_read_like_words() {
        for (entry, words) in [
            ("commit: Fix login", "Commit “Fix login”"),
            ("commit (amend): Fix: login", "Amend of “Fix: login”"),
            ("merge feature/x: Fast-forward", "Merge of feature/x"),
            ("pull --rebase (finish): refs/heads/main onto abc", "Pull"),
            ("rebase (finish): refs/heads/main onto abc", "Rebase"),
            ("reset: moving to HEAD~1", "Reset moving to HEAD~1"),
            ("branch: Created from HEAD", "Branch created from head"),
            ("amend earlier commit", "Amend earlier commit"),
            ("", ""),
        ] {
            assert_eq!(in_words(entry), words);
        }
    }
}
