//! Folding staged changes into the unpushed commits that last changed the same lines.
//!
//! The new history is built from Git objects alone and must end in the text that was staged, so
//! neither the files on disk nor the index are touched, and a conflict changes nothing.

use crate::block_history::unquote_path;
use crate::cli::{TempIndex, failure, run, run_env, run_raw};
use crate::commit_rewrite::{Commit, History, merge_onto};
use crate::upkeep::full_commit;
use crate::{HeadChange, Repo};
use ide_core::{IdeError, IdeResult};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::{BTreeMap, BTreeSet};

/// Commits offered; older unpushed ones are rare, and blame would slow the dialog down.
const COMMITS: &str = "--max-count=100";
const PREVIEW_LINES: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FixupCommit {
    pub commit: String,
    pub short: String,
    pub subject: String,
    pub time_ms: f64,
}

/// A staged change: lines of a file, or the whole file when Git can't split it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FixupChange {
    pub path: String,
    /// First changed line in the staged text, from 1; `None` for a whole file.
    pub line: Option<u32>,
    /// Its first lines, with `-` and `+`.
    pub preview: Vec<String>,
    pub more_lines: u32,
    /// The commit that last changed these lines, when it is one of the plan's.
    pub suggested: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FixupPlan {
    pub head: String,
    /// What was staged when the plan was made.
    pub staged: String,
    /// Commits of the current branch no remote has, newest first.
    pub commits: Vec<FixupCommit>,
    pub changes: Vec<FixupChange>,
}

/// One change of the staged diff.
struct Piece {
    path: String,
    /// The hunk, or everything after the header for a whole file.
    body: String,
    /// The lines it replaces: start and length. `None` for a whole file.
    old: Option<(u32, u32)>,
    new_start: u32,
}

/// Cuts `git diff -U0` into changes that can be applied alone.
fn pieces(diff: &[u8]) -> Vec<Piece> {
    let text = |range: Bytes| String::from_utf8_lossy(&diff[range]).into_owned();
    let piece = |(header, body): (Bytes, Bytes)| {
        let path = path_of(&diff[header.clone()]);
        let (header, body) = (text(header), text(body));
        let whole = body.is_empty() || is_whole(&header);
        let mut ranges = body.split(' ').skip(1).map(range);
        let (old, new) = (ranges.next().flatten(), ranges.next().flatten());
        Piece {
            path,
            old: if whole { None } else { old.or(Some((0, 0))) },
            new_start: new.map_or(1, |(start, _)| start),
            body,
        }
    };
    byte_pieces(diff).into_iter().map(piece).collect()
}

/// Whether a file is added or deleted, which Git does not split.
fn is_whole(header: &str) -> bool {
    header.lines().any(|line| line.starts_with("new file") || line.starts_with("deleted file"))
}

/// `-12,3` or `+7` as start and length.
fn range(text: &str) -> Option<(u32, u32)> {
    let text = text.strip_prefix(['-', '+'])?;
    let (start, length) = text.split_once(',').unwrap_or((text, "1"));
    Some((start.parse().ok()?, length.parse().ok()?))
}

/// The file a header is about. Both sides have the prefix `b/`, as there are no renames.
fn path_of(header: &[u8]) -> String {
    let mut lines = header.split(|byte| *byte == b'\n');
    let both = lines.next().and_then(|line| line.strip_prefix(b"diff --git ")).unwrap_or_default();
    let named: Vec<&[u8]> = lines.collect();
    let name = |prefix: &[u8]| named.iter().find_map(|line| unquote_path(line.strip_prefix(prefix)?));
    // Binary and mode changes only have the first line, with the same name twice.
    let same = || unquote_path(both.get(..both.len().checked_sub(1)? / 2)?);
    name(b"+++ ").or_else(|| name(b"--- ")).or_else(same).unwrap_or_default()
}

fn staged_diff(repo: &Repo, head: &str) -> IdeResult<Vec<u8>> {
    let args = [
        "-c",
        "core.quotePath=false",
        "diff",
        "--cached",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--full-index",
        "--binary",
        "--unified=0",
        "--src-prefix=b/",
        "--dst-prefix=b/",
        head,
        "--",
    ];
    Ok(run(repo.root(), &args, None)?.stdout)
}

fn staged_tree(repo: &Repo) -> IdeResult<String> {
    Ok(run(repo.root(), &["write-tree"], None)?.stdout_str().trim().to_owned())
}

pub(crate) fn plan(repo: &Repo) -> IdeResult<FixupPlan> {
    if repo.operation()?.is_some() {
        return Err(IdeError::invalid("finish or abort the merge, rebase or cherry-pick in progress first"));
    }
    let head = full_commit(repo, "HEAD")?;
    let staged = staged_tree(repo)?;
    let listed = run(
        repo.root(),
        &["log", COMMITS, "--first-parent", "--format=%H%x1f%h%x1f%at%x1f%P%x1f%s", &head, "--not", "--remotes"],
        None,
    )?;
    let mut commits = Vec::new();
    for line in listed.stdout_str().lines() {
        let fields: Vec<&str> = line.splitn(5, '\x1f').collect();
        let [commit, short, seconds, parents, subject] = fields[..] else { continue };
        // Nothing at or below a merge can be rewritten in a straight line.
        if parents.contains(' ') {
            break;
        }
        commits.push(FixupCommit {
            commit: commit.into(),
            short: short.into(),
            subject: subject.into(),
            time_ms: seconds.parse::<f64>().unwrap_or(0.0) * 1000.0,
        });
    }
    let order: BTreeMap<&str, usize> = commits.iter().enumerate().map(|(i, c)| (c.commit.as_str(), i)).collect();
    let diff = staged_diff(repo, &head)?;
    let mut changes = Vec::new();
    for piece in pieces(&diff) {
        let suggested = suggestion(repo, &head, &piece, &order)?;
        let text: Vec<&str> = piece.body.lines().filter(|line| !line.starts_with("@@ ")).collect();
        let more = text.len().saturating_sub(PREVIEW_LINES);
        changes.push(FixupChange {
            line: piece.old.map(|_| piece.new_start.max(1)),
            preview: if text.iter().any(|line| line.starts_with("GIT binary")) {
                Vec::new()
            } else {
                text.iter().take(PREVIEW_LINES).map(|line| (*line).to_owned()).collect()
            },
            more_lines: u32::try_from(more).unwrap_or(u32::MAX),
            path: piece.path,
            suggested,
        });
    }
    Ok(FixupPlan { head, staged, commits, changes })
}

/// The newest of the plan's commits that wrote one of the lines the change touches.
fn suggestion(repo: &Repo, head: &str, piece: &Piece, order: &BTreeMap<&str, usize>) -> IdeResult<Option<String>> {
    let newest = |ids: &mut dyn Iterator<Item = &str>| {
        ids.filter_map(|id| order.get_key_value(id)).min_by_key(|(_, at)| **at).map(|(id, _)| (*id).to_owned())
    };
    let Some((start, length)) = piece.old else {
        let args = ["log", "--max-count=1", "--format=%H", head, "--", &format!(":(literal,top){}", piece.path)];
        let last = run(repo.root(), &args, None)?.stdout_str().trim().to_owned();
        return Ok(newest(&mut std::iter::once(last.as_str())));
    };
    // An insertion touches no line: the ones around it say where it belongs. The one below may
    // not exist, which `git blame` refuses, so they are asked for one at a time.
    let ranges = if length > 0 { vec![(start, length)] } else { vec![(start, 1), (start + 1, 1)] };
    let path = format!("./{}", piece.path);
    let mut authors = BTreeSet::new();
    for (start, length) in ranges.into_iter().filter(|(start, _)| *start > 0) {
        let lines = format!("-L{start},+{length}");
        let out = run_raw(repo.root(), &["blame", "--porcelain", &lines, head, "--", &path], None)?;
        if out.code != Some(0) {
            continue;
        }
        authors.extend(out.stdout_str().lines().filter_map(|line| {
            let id = line.split(' ').next()?;
            (id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_owned())
        }));
    }
    Ok(newest(&mut authors.iter().map(String::as_str)))
}

/// Folds each change with a commit in `targets` (in the plan's order) into it. The others stay staged.
pub(crate) fn apply(repo: &Repo, head: &str, staged: &str, targets: &[Option<String>]) -> IdeResult<HeadChange> {
    let plan = plan(repo)?;
    if plan.head != head || plan.staged != staged || plan.changes.len() != targets.len() {
        return Err(IdeError::invalid("the branch or the staged changes have changed; open the dialog again"));
    }
    let chosen: BTreeSet<&str> = targets.iter().flatten().map(String::as_str).collect();
    if let Some(unknown) = chosen.iter().find(|id| !plan.commits.iter().any(|commit| commit.commit == **id)) {
        return Err(IdeError::invalid(format!("{unknown} is not an unpushed commit of this branch")));
    }
    let oldest = plan
        .commits
        .iter()
        .rfind(|commit| chosen.contains(commit.commit.as_str()))
        .ok_or_else(|| IdeError::invalid("choose a commit for at least one change"))?;
    let history = History::load(repo, &oldest.commit, None)?;
    let diff = staged_diff(repo, head)?;
    let ranges = byte_pieces(&diff);
    let patch = |wanted: &dyn Fn(&str) -> bool| -> Vec<u8> {
        let mut out = Vec::new();
        let mut last_header = None;
        for ((header, body), target) in ranges.iter().zip(targets) {
            if target.as_deref().is_some_and(wanted) {
                if last_header != Some(header) {
                    out.extend_from_slice(&diff[header.clone()]);
                    last_header = Some(header);
                }
                out.extend_from_slice(&diff[body.clone()]);
            }
        }
        out
    };
    let mut rewritten: Option<String> = None;
    let mut tree = String::new();
    for id in &history.commits {
        let commit = Commit::read(repo, id)?;
        let parent = commit.parents.first().cloned();
        let mut next = match (&rewritten, &parent) {
            (Some(onto), Some(parent)) => merge_onto(repo, parent, onto, id)?.ok_or_else(|| conflict(&plan, id))?,
            _ => commit.tree.clone(),
        };
        let parents: Vec<&str> = rewritten.as_deref().or(parent.as_deref()).into_iter().collect();
        if chosen.contains(id.as_str()) {
            let with_change = tree_with(repo, head, &patch(&|target| target == id))?;
            let scratch = |tree: &str| commit.write(repo, tree, &[], None);
            next = merge_onto(repo, head, &scratch(&next)?, &scratch(&with_change)?)?
                .ok_or_else(|| conflict(&plan, id))?;
        }
        rewritten = Some(commit.write(repo, &next, &parents, None)?);
        tree = next;
    }
    // The user's files stay as they are, so the new history has to end in exactly this text.
    if tree != tree_with(repo, head, &patch(&|_| true))? {
        return Err(conflict(&plan, &oldest.commit));
    }
    let after = rewritten.ok_or_else(|| IdeError::invalid("nothing to fold in"))?;
    history.ensure_current(repo)?;
    if staged_tree(repo)? != staged {
        return Err(IdeError::invalid("the staged changes have changed; open the dialog again"));
    }
    history.move_tip(repo, head, &after, "fixup: staged changes folded into earlier commits")?;
    Ok(HeadChange { before: head.into(), after })
}

fn conflict(plan: &FixupPlan, id: &str) -> IdeError {
    let commit = plan.commits.iter().find(|commit| commit.commit == id);
    let name = commit.map_or_else(|| id.to_owned(), |commit| format!("{} “{}”", commit.short, commit.subject));
    IdeError::invalid(format!(
        "The changes conflict with {name}, so nothing was changed. Choose another commit for them, or leave them staged."
    ))
}

type Bytes = std::ops::Range<usize>;

/// The header and body of each change, as places in the diff: one for each hunk, or for the
/// whole file when it has none. Places, because the bytes of a file need not be UTF-8.
fn byte_pieces(diff: &[u8]) -> Vec<(Bytes, Bytes)> {
    let mut out: Vec<(Bytes, Bytes)> = Vec::new();
    let mut at = 0;
    let mut header = 0..0;
    let mut whole = true;
    let mut in_header = false;
    for line in diff.split_inclusive(|byte| *byte == b'\n') {
        let end = at + line.len();
        if line.starts_with(b"diff --git ") {
            if in_header {
                out.push((header.clone(), header.end..header.end));
            }
            header = at..end;
            (whole, in_header) = (false, true);
        } else if in_header && !line.starts_with(b"@@ ") {
            whole |= line.starts_with(b"new file") || line.starts_with(b"deleted file");
            header.end = end;
        } else if line.starts_with(b"@@ ") && (in_header || !whole) {
            in_header = false;
            out.push((header.clone(), at..end));
        } else if let Some((_, body)) = out.last_mut() {
            body.end = end;
        }
        at = end;
    }
    if in_header {
        out.push((header.clone(), header.end..header.end));
    }
    out
}

/// The tree of `head` with `patch` applied.
fn tree_with(repo: &Repo, head: &str, patch: &[u8]) -> IdeResult<String> {
    let index = TempIndex::new(repo);
    run_env(repo.root(), &["read-tree", head], None, &index.env())?;
    let args = ["apply", "--cached", "--unidiff-zero", "--whitespace=nowarn", "-"];
    run_env(repo.root(), &args, Some(patch), &index.env()).map_err(|error| {
        let mut wrapped = failure(&args, error.message.as_bytes(), &[], Some(1));
        wrapped.message = format!("could not take the staged changes apart: {}", error.message);
        wrapped
    })?;
    Ok(run_env(repo.root(), &["write-tree"], None, &index.env())?.stdout_str().trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git b/a b.txt b/a b.txt\nindex 1..2 100644\n--- b/a b.txt\t\n+++ b/a b.txt\t\n@@ -2 +2 @@ fn\n-two\n+TWO\n@@ -4,0 +5,2 @@\n+x\n+@@ y\ndiff --git b/new.txt b/new.txt\nnew file mode 100644\nindex 0..3\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+n\ndiff --git b/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n";

    #[test]
    fn a_diff_is_cut_into_changes_that_can_be_applied_alone() {
        let cut = pieces(DIFF.as_bytes());
        let seen: Vec<_> = cut.iter().map(|p| (p.path.as_str(), p.old, p.new_start)).collect();
        assert_eq!(
            seen,
            [("a b.txt", Some((2, 1)), 2), ("a b.txt", Some((4, 0)), 5), ("new.txt", None, 1), ("run.sh", None, 1)]
        );
        assert_eq!(cut[1].body, "@@ -4,0 +5,2 @@\n+x\n+@@ y\n");
        assert!(pieces(b"").is_empty());
    }
}
