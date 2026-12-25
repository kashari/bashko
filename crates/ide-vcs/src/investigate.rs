//! Finding things out: which commit broke something (`git bisect`), commits no branch has any
//! more, and what a rebase did to each commit.

use crate::cli::{failure, run, run_raw, run_streaming};
use crate::upkeep::full_commit;
use crate::{ListedCommit, Repo};
use ide_core::{CancellationToken, IdeError, IdeResult};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::{BTreeMap, BTreeSet};

/// Commits looked at when searching for lost ones.
const LOST_WALK: &str = "--max-count=5000";
const LOST_LIMIT: usize = 200;

/// A `git bisect` in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BisectState {
    pub bad: Option<String>,
    pub good: Vec<String>,
    pub skipped: Vec<String>,
    /// The commit checked out for testing.
    pub current: Option<ListedCommit>,
    /// Commits that may still be the one, and about how many tests that takes.
    pub remaining: Option<u32>,
    pub steps: Option<u32>,
    /// The first bad commit, once it is known.
    pub culprit: Option<ListedCommit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BisectMark {
    Good,
    Bad,
    Skip,
}

/// The newest of a line of commits that only the reflog still knows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LostCommit {
    pub commit: String,
    pub short: String,
    pub subject: String,
    pub author: String,
    pub time_ms: f64,
    /// Lost commits below it, itself included.
    pub commits: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RangeChange {
    Same,
    Changed,
    Removed,
    Added,
}

/// A commit before and after a rebase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RangeDiffRow {
    pub change: RangeChange,
    pub before: Option<String>,
    pub after: Option<String>,
    pub subject: String,
    /// A diff of the two versions' diffs, empty unless they changed.
    pub diff: String,
}

fn commit_row(repo: &Repo, revision: &str) -> IdeResult<Option<ListedCommit>> {
    let out = run_raw(repo.root(), &["log", "--max-count=1", "--format=%H%x1f%h%x1f%s", revision, "--"], None)?;
    let text = out.stdout_str();
    let mut fields = text.trim_end().splitn(3, '\x1f');
    Ok(match (fields.next(), fields.next(), fields.next()) {
        (Some(commit), Some(short), Some(subject)) if out.code == Some(0) => {
            Some(ListedCommit { commit: commit.into(), short: short.into(), subject: subject.into(), pushed: false })
        }
        _ => None,
    })
}

/// The bisect of this work tree, or `None` when there is none.
pub(crate) fn bisect_state(repo: &Repo) -> IdeResult<Option<BisectState>> {
    if !repo.git_dir.join("BISECT_LOG").is_file() {
        return Ok(None);
    }
    let refs = run(repo.root(), &["for-each-ref", "--format=%(refname) %(objectname)", "refs/bisect"], None)?;
    let (mut bad, mut good, mut skipped) = (None, Vec::new(), Vec::new());
    for line in refs.stdout_str().lines() {
        let Some((name, id)) = line.split_once(' ') else { continue };
        match name.strip_prefix("refs/bisect/") {
            Some("bad") => bad = Some(id.to_owned()),
            Some(name) if name.starts_with("good-") => good.push(id.to_owned()),
            Some(name) if name.starts_with("skip-") => skipped.push(id.to_owned()),
            _ => {}
        }
    }
    let (mut remaining, mut steps, mut culprit) = (None, None, None);
    if let Some(bad) = bad.as_deref().filter(|_| !good.is_empty()) {
        let mut args = vec!["rev-list", "--bisect-vars", bad, "--not"];
        args.extend(good.iter().map(String::as_str));
        let vars = run(repo.root(), &args, None)?.stdout_str();
        let value = |name: &str| {
            vars.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')?.trim_matches('\'').parse().ok())
        };
        remaining = value("bisect_all");
        steps = value("bisect_steps");
        if remaining == Some(1) {
            culprit = commit_row(repo, bad)?;
        }
    }
    Ok(Some(BisectState { bad, good, skipped, current: commit_row(repo, "HEAD")?, remaining, steps, culprit }))
}

/// Starts between a commit that has the problem and one that does not have it.
pub(crate) fn bisect_start(repo: &Repo, bad: &str, good: &str, cancel: &CancellationToken) -> IdeResult<()> {
    if repo.operation()?.is_some() {
        return Err(IdeError::invalid("finish or abort the operation in progress first"));
    }
    let (bad, good) = (full_commit(repo, bad)?, full_commit(repo, good)?);
    if run_raw(repo.root(), &["merge-base", "--is-ancestor", &good, &bad], None)?.code != Some(0) || good == bad {
        return Err(IdeError::invalid("the good commit has to be older than the bad one, on the same branch"));
    }
    run_streaming(repo.root(), &["bisect", "start", &bad, &good, "--"], cancel, &|_| {}).inspect_err(|_| {
        // Local changes in the way of the checkout: don't leave a bisect behind that tests nothing.
        let _ = run_raw(repo.root(), &["bisect", "reset"], None);
    })
}

pub(crate) fn bisect_mark(repo: &Repo, mark: BisectMark, cancel: &CancellationToken) -> IdeResult<()> {
    let word = match mark {
        BisectMark::Good => "good",
        BisectMark::Bad => "bad",
        BisectMark::Skip => "skip",
    };
    if cancel.is_cancelled() {
        return Err(IdeError::cancelled());
    }
    let args = ["bisect", word];
    let out = run_raw(repo.root(), &args, None)?;
    // 2: only skipped commits are left, so Git cannot say which one it is.
    match out.code {
        Some(0) => Ok(()),
        Some(2) if mark == BisectMark::Skip || out.stdout_str().contains("skip") => {
            Err(IdeError::invalid("only skipped commits are left, so the first bad one can't be narrowed down further"))
        }
        code => Err(failure(&args, &out.stderr, &out.stdout, code)),
    }
}

/// Ends the bisect and goes back to where it started.
pub(crate) fn bisect_reset(repo: &Repo, cancel: &CancellationToken) -> IdeResult<()> {
    run_streaming(repo.root(), &["bisect", "reset"], cancel, &|_| {})
}

/// Commits the reflog remembers that no branch, tag, remote branch or stash has.
pub(crate) fn lost_commits(repo: &Repo) -> IdeResult<Vec<LostCommit>> {
    let stashes = run_raw(repo.root(), &["stash", "list", "--format=%H"], None)?.stdout_str();
    let mut args = vec![
        "log",
        "--reflog",
        LOST_WALK,
        "--format=%H%x1f%P%x1f%h%x1f%an%x1f%ct%x1f%s",
        "--not",
        "--branches",
        "--tags",
        "--remotes",
        "HEAD",
    ];
    args.extend(stashes.lines());
    let out = run(repo.root(), &args, None)?.stdout_str();
    let rows: Vec<Vec<&str>> =
        out.lines().map(|line| line.splitn(6, '\x1f').collect::<Vec<_>>()).filter(|row| row.len() == 6).collect();
    let parents: BTreeMap<&str, Vec<&str>> = rows.iter().map(|row| (row[0], row[1].split(' ').collect())).collect();
    let below: BTreeSet<&str> = parents.values().flatten().copied().collect();
    let size = |tip: &str| {
        let (mut seen, mut stack) = (BTreeSet::new(), vec![tip]);
        while let Some(id) = stack.pop() {
            if let Some(next) = parents.get(id)
                && seen.insert(id)
            {
                stack.extend(next);
            }
        }
        u32::try_from(seen.len()).unwrap_or(u32::MAX)
    };
    Ok(rows
        .iter()
        .filter(|row| !below.contains(row[0]))
        .take(LOST_LIMIT)
        .map(|row| LostCommit {
            commit: row[0].into(),
            short: row[2].into(),
            subject: row[5].into(),
            author: row[3].into(),
            time_ms: row[4].parse::<f64>().unwrap_or(0.0) * 1000.0,
            commits: size(row[0]),
        })
        .collect())
}

/// The commits of a branch before and after a rebase, side by side. Without the commit it went
/// `onto`, everything since the two tips parted counts as the branch's.
pub(crate) fn range_diff(repo: &Repo, before: &str, after: &str, onto: Option<&str>) -> IdeResult<Vec<RangeDiffRow>> {
    let (before, after) = (full_commit(repo, before)?, full_commit(repo, after)?);
    let base = |onto: &str| {
        let out = run_raw(repo.root(), &["merge-base", onto, &before], None)?;
        IdeResult::Ok(Some(out.stdout_str().trim().to_owned()).filter(|base| !base.is_empty()))
    };
    let onto = onto.map(|onto| full_commit(repo, onto)).transpose()?;
    let ranges = match onto.as_deref().map(|onto| IdeResult::Ok((onto, base(onto)?))).transpose()? {
        Some((onto, Some(base))) => vec![format!("{base}..{before}"), format!("{onto}..{after}")],
        _ => vec![format!("{before}...{after}")],
    };
    let mut args = vec!["range-diff", "--no-color", "--abbrev=40", "--creation-factor=90"];
    args.extend(ranges.iter().map(String::as_str));
    Ok(parse_range_diff(&run(repo.root(), &args, None)?.stdout_str()))
}

fn parse_range_diff(text: &str) -> Vec<RangeDiffRow> {
    let mut rows: Vec<RangeDiffRow> = Vec::new();
    for line in text.lines() {
        if let Some(row) = range_row(line) {
            rows.push(row);
        } else if let Some(row) = rows.last_mut() {
            row.diff.push_str(line.strip_prefix("    ").unwrap_or(line));
            row.diff.push('\n');
        }
    }
    rows
}

/// `1:  <id> ! 2:  <id> Subject`; a side without the commit has dashes.
fn range_row(line: &str) -> Option<RangeDiffRow> {
    if line.starts_with("    ") {
        return None;
    }
    let mut rest = line;
    let mut word = || {
        rest = rest.trim_start();
        let (first, tail) = rest.split_once(' ').unwrap_or((rest, ""));
        rest = tail;
        first
    };
    let number = |text: &str| text.strip_suffix(':').is_some_and(|n| n == "-" || n.parse::<u32>().is_ok());
    let id = |text: &str| (!text.starts_with('-')).then(|| text.to_owned());
    if !number(word()) {
        return None;
    }
    let before = id(word());
    let change = match word() {
        "=" => RangeChange::Same,
        "!" => RangeChange::Changed,
        "<" => RangeChange::Removed,
        ">" => RangeChange::Added,
        _ => return None,
    };
    if !number(word()) {
        return None;
    }
    let after = id(word());
    Some(RangeDiffRow { change, before, after, subject: rest.to_owned(), diff: String::new() })
}
