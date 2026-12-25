//! What the merge tab shows around the merge editor: the state of every conflicted file,
//! unfinished decisions, the commits behind a conflict, leftover markers, resolutions Git
//! reused, and which files a merge would conflict in.

use crate::cli::{failure, run, run_raw};
use crate::repo::gx;
use crate::{MergeSides, Repo};
use ide_core::{IdeError, IdeResult, IpcPath};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const SUBMODULE: &str = "160000";
const SYMLINK: &str = "120000";
const FIELDS: &str = "--format=%x1e%H%x1f%h%x1f%an%x1f%at%x1f%s";
/// Enough to explain a conflict; a longer list is history, which the log shows better.
const WHY_LIMIT: &str = "--max-count=20";

/// What happened to a file on the two sides. "You" is the user's work, also during a rebase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ConflictShape {
    BothChanged,
    BothAdded,
    DeletedByYou,
    DeletedByThem,
    /// A symbolic link on a side: Git can't merge what it points at.
    Link,
    Submodule,
    Renamed,
}

/// The names a file got on each side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConflictRename {
    pub from: IpcPath,
    /// `None` when that side kept the name.
    pub yours: Option<IpcPath>,
    pub theirs: Option<IpcPath>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConflictFile {
    pub path: IpcPath,
    pub shape: ConflictShape,
    /// Object ids of the versions; for a submodule its commits.
    pub base: Option<String>,
    pub yours: Option<String>,
    pub theirs: Option<String>,
    pub rename: Option<ConflictRename>,
    /// Git put an earlier resolution of the same conflict into the file (`rerere`).
    pub reused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MergeOverview {
    pub sides: MergeSides,
    pub conflicts: Vec<ConflictFile>,
    pub resolved: Vec<IpcPath>,
    /// Files both sides changed that Git merged by itself.
    pub auto_merged: Vec<IpcPath>,
}

/// Unfinished decisions of a file. `key` stands for the versions they belong to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MergeDraft {
    pub key: String,
    pub content: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MergeReason {
    pub commit: String,
    pub short: String,
    pub author: String,
    pub time_ms: f64,
    pub subject: String,
}

/// A conflict marker still in a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverMarker {
    pub path: IpcPath,
    /// 0-based.
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MergePreview {
    pub conflicts: Vec<IpcPath>,
    /// How many files the merge would change, the conflicted ones included.
    pub changed: u32,
}

#[derive(Clone, PartialEq, Eq)]
struct StageEntry {
    mode: String,
    id: String,
}
/// Base, Git's ours, Git's theirs.
type Stages = [Option<StageEntry>; 3];

fn stages(repo: &Repo) -> IdeResult<BTreeMap<String, Stages>> {
    let out = run(repo.root(), &["ls-files", "--unmerged", "-z"], None)?.stdout_str();
    let mut files = BTreeMap::<String, Stages>::new();
    for entry in out.split('\0').filter(|entry| !entry.is_empty()) {
        let Some((meta, path)) = entry.split_once('\t') else { continue };
        let mut meta = meta.split(' ');
        let (Some(mode), Some(id), Some(stage)) = (meta.next(), meta.next(), meta.next()) else { continue };
        let Some(stage) = stage.parse::<usize>().ok().filter(|stage| (1..=3).contains(stage)) else { continue };
        files.entry(path.to_owned()).or_default()[stage - 1] = Some(StageEntry { mode: mode.into(), id: id.into() });
    }
    Ok(files)
}

fn rev(repo: &Repo, name: &str) -> Option<String> {
    let name = format!("{name}^{{commit}}");
    let out = run_raw(repo.root(), &["rev-parse", "--verify", "--quiet", "--end-of-options", &name], None).ok()?;
    let id = out.stdout_str().trim().to_owned();
    (out.code == Some(0) && !id.is_empty()).then_some(id)
}

/// The commits whose merge conflicted, with Git's "ours" first. `None` when a side isn't a
/// commit (a stash or a patch).
struct Commits {
    base: String,
    ours: String,
    theirs: String,
    /// Where the history of each side starts.
    ours_since: String,
    theirs_since: String,
}

fn commits(repo: &Repo, sides: &MergeSides) -> Option<Commits> {
    let ours = rev(repo, "HEAD")?;
    let picked = match sides.operation.as_deref()? {
        "merge" => {
            let theirs = rev(repo, "MERGE_HEAD")?;
            let base = merge_base(repo, &ours, &theirs)?;
            return Some(Commits { ours_since: base.clone(), theirs_since: base.clone(), base, ours, theirs });
        }
        "revert" => {
            let base = rev(repo, "REVERT_HEAD")?;
            let theirs = rev(repo, "REVERT_HEAD^")?;
            return Some(Commits { ours_since: base.clone(), theirs_since: theirs.clone(), base, ours, theirs });
        }
        "rebase" => "REBASE_HEAD",
        "cherry-pick" => "CHERRY_PICK_HEAD",
        _ => return None,
    };
    let theirs = rev(repo, picked)?;
    let base = rev(repo, &format!("{picked}^"))?;
    let ours_since = merge_base(repo, &ours, &base)?;
    Some(Commits { theirs_since: base.clone(), base, ours, theirs, ours_since })
}

fn merge_base(repo: &Repo, a: &str, b: &str) -> Option<String> {
    let out = run_raw(repo.root(), &["merge-base", a, b], None).ok()?;
    let id = out.stdout_str().trim().to_owned();
    (out.code == Some(0) && !id.is_empty()).then_some(id)
}

/// Path → the blob it has in `to`, for the files that differ from `from`.
fn changed(repo: &Repo, from: &str, to: &str) -> IdeResult<BTreeMap<String, String>> {
    let out = run(repo.root(), &["diff-tree", "-r", "--raw", "--no-abbrev", "--no-renames", "-z", from, to], None)?;
    let out = out.stdout_str();
    let mut fields = out.split('\0');
    let mut files = BTreeMap::new();
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        files.insert(path.to_owned(), meta.split(' ').nth(3).unwrap_or_default().to_owned());
    }
    Ok(files)
}

/// Old name → new name.
fn renames(repo: &Repo, from: &str, to: &str) -> IdeResult<BTreeMap<String, String>> {
    let args = ["diff-tree", "-r", "-M", "--diff-filter=R", "--name-status", "-z", from, to];
    let out = run(repo.root(), &args, None)?.stdout_str();
    let mut fields = out.split('\0');
    let mut names = BTreeMap::new();
    while let (Some(_), Some(old), Some(new)) = (fields.next(), fields.next(), fields.next()) {
        names.insert(old.to_owned(), new.to_owned());
    }
    Ok(names)
}

fn shape(base: &Option<StageEntry>, yours: &Option<StageEntry>, theirs: &Option<StageEntry>) -> ConflictShape {
    let has = |mode: &str| [base, yours, theirs].into_iter().flatten().any(|entry| entry.mode == mode);
    if has(SUBMODULE) {
        return ConflictShape::Submodule;
    }
    match (base, yours, theirs) {
        (Some(_), None, _) => ConflictShape::DeletedByYou,
        (Some(_), _, None) => ConflictShape::DeletedByThem,
        _ if has(SYMLINK) => ConflictShape::Link,
        (None, Some(_), Some(_)) => ConflictShape::BothAdded,
        (None, _, _) => ConflictShape::Renamed,
        _ => ConflictShape::BothChanged,
    }
}

/// Files in which Git replayed a resolution it remembered. They have no markers left, but
/// stay unmerged until the user has looked at them.
fn reused(repo: &Repo, files: &BTreeMap<String, Stages>) -> BTreeSet<String> {
    let active = matches!(repo.config_get_bool("rerere.enabled"), Ok(Some(true)))
        || repo.metadata_dirs().is_ok_and(|[_, common]| {
            std::fs::read_dir(common.join("rr-cache")).is_ok_and(|mut dir| dir.next().is_some())
        });
    if !active {
        return BTreeSet::new();
    }
    let Ok(out) = run(repo.root(), &["rerere", "remaining"], None) else { return BTreeSet::new() };
    let out = out.stdout_str();
    let remaining: BTreeSet<&str> = out.lines().collect();
    files
        .iter()
        .filter(|(path, stages)| {
            let file = |entry: &Option<StageEntry>| entry.as_ref().is_some_and(|entry| entry.mode.starts_with("100"));
            file(&stages[1])
                && file(&stages[2])
                && !remaining.contains(path.as_str())
                && std::fs::read(repo.abs_path(path)).is_ok_and(|bytes| markers(&bytes).is_empty())
        })
        .map(|(path, _)| path.clone())
        .collect()
}

pub(crate) fn reused_text(repo: &Repo, rel: &str) -> IdeResult<Option<Vec<u8>>> {
    let mut files = stages(repo)?;
    files.retain(|path, _| path == rel);
    if files.is_empty() || !reused(repo, &files).contains(rel) {
        return Ok(None);
    }
    Ok(Some(std::fs::read(repo.abs_path(rel))?))
}

pub(crate) fn overview(repo: &Repo) -> IdeResult<MergeOverview> {
    let sides = crate::ops::merge_sides(repo)?;
    let files = stages(repo)?;
    prune_drafts(repo, &files);
    let commits = commits(repo, &sides);
    let abs = |path: &str| IpcPath::from(repo.abs_path(path));
    let one_sided = files.values().any(|[base, ours, theirs]| [base, ours, theirs].into_iter().flatten().count() < 3);
    let (mut ours_names, mut theirs_names) = (BTreeMap::new(), BTreeMap::new());
    if let Some(commits) = commits.as_ref().filter(|_| one_sided) {
        ours_names = renames(repo, &commits.base, &commits.ours)?;
        theirs_names = renames(repo, &commits.base, &commits.theirs)?;
    }
    if sides.reversed {
        std::mem::swap(&mut ours_names, &mut theirs_names);
    }
    let rename_of = |path: &str| {
        let old = |names: &BTreeMap<String, String>| {
            names.iter().find(|(old, new)| *old == path || *new == path).map(|(old, _)| old.clone())
        };
        let from = old(&ours_names).or_else(|| old(&theirs_names))?;
        let (yours, theirs) = (ours_names.get(&from), theirs_names.get(&from));
        Some(ConflictRename { yours: yours.map(|p| abs(p)), theirs: theirs.map(|p| abs(p)), from: abs(&from) })
    };
    let reused = reused(repo, &files);
    let conflicts = files
        .iter()
        .map(|(path, [base, ours, theirs])| {
            let (yours, theirs) = if sides.reversed { (theirs, ours) } else { (ours, theirs) };
            let rename = rename_of(path);
            // Both sides gave the file another name: each name has one version at most.
            let both = rename.as_ref().is_some_and(|r| r.yours.is_some() && r.theirs.is_some() && r.yours != r.theirs);
            let id = |entry: &Option<StageEntry>| entry.as_ref().map(|entry| entry.id.clone());
            ConflictFile {
                path: abs(path),
                shape: if both { ConflictShape::Renamed } else { shape(base, yours, theirs) },
                base: id(base),
                yours: id(yours),
                theirs: id(theirs),
                rename,
                reused: reused.contains(path),
            }
        })
        .collect();
    let resolved = crate::conflict_resolution::resolved_paths(repo)?;
    let mut auto_merged = Vec::new();
    if let Some(commits) = &commits {
        let theirs = changed(repo, &commits.base, &commits.theirs)?;
        for (path, id) in changed(repo, &commits.base, &commits.ours)? {
            let path_abs = repo.abs_path(&path);
            if theirs.get(&path).is_some_and(|other| *other != id)
                && !files.contains_key(&path)
                && !resolved.contains(&path_abs)
            {
                auto_merged.push(path_abs.into());
            }
        }
    }
    Ok(MergeOverview { sides, conflicts, resolved: resolved.into_iter().map(Into::into).collect(), auto_merged })
}

fn drafts_dir(repo: &Repo) -> PathBuf {
    repo.git_dir.join("bashko").join("merge")
}

fn draft_name(rel: &str) -> String {
    format!("{}.json", &blake3::hash(rel.as_bytes()).to_hex()[..32])
}

/// Drafts of files that have no conflict any more.
fn prune_drafts(repo: &Repo, files: &BTreeMap<String, Stages>) {
    let Ok(dir) = std::fs::read_dir(drafts_dir(repo)) else { return };
    let kept: BTreeSet<String> = files.keys().map(|path| draft_name(path)).collect();
    for entry in dir.flatten() {
        if entry.file_name().to_str().is_none_or(|name| !kept.contains(name)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn draft_key(repo: &Repo, rel: &str) -> IdeResult<String> {
    let files = stages(repo)?;
    let versions = files.get(rel).ok_or_else(|| IdeError::invalid(format!("{rel} has no conflict to resolve")))?;
    let mut hash = blake3::Hasher::new();
    for entry in versions {
        let id = entry.as_ref().map_or("-", |entry| entry.id.as_str());
        hash.update(id.as_bytes());
        hash.update(b" ");
    }
    // The same versions can meet again with the sides swapped.
    hash.update(&[u8::from(crate::ops::merge_sides(repo)?.reversed)]);
    Ok(hash.finalize().to_hex().to_string())
}

pub(crate) fn read_draft(repo: &Repo, path: &Path) -> IdeResult<MergeDraft> {
    let rel = repo.rel_path(path)?;
    let key = draft_key(repo, &rel)?;
    let file = drafts_dir(repo).join(draft_name(&rel));
    let saved = std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice::<MergeDraft>(&bytes).ok());
    let content = match saved {
        Some(saved) if saved.key == key => saved.content,
        _ => {
            let _ = std::fs::remove_file(&file);
            None
        }
    };
    Ok(MergeDraft { key, content })
}

/// Keeps `draft`, unless the file's versions are no longer those it was made for.
/// Without content it forgets the draft.
pub(crate) fn write_draft(repo: &Repo, path: &Path, draft: &MergeDraft) -> IdeResult<()> {
    let rel = repo.rel_path(path)?;
    let dir = drafts_dir(repo);
    let target = dir.join(draft_name(&rel));
    if draft.content.is_none() {
        return match std::fs::remove_file(&target) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    if draft_key(repo, &rel).ok().as_ref() != Some(&draft.key) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer(&mut file, draft).map_err(|error| IdeError::internal(error.to_string()))?;
    ide_core::replace::persist(file, &target)?;
    Ok(())
}

fn reasons(out: &str) -> Vec<MergeReason> {
    out.split('\u{1e}')
        .filter_map(|record| {
            let mut fields = record.trim_end().splitn(5, '\u{1f}');
            Some(MergeReason {
                commit: fields.next().filter(|id| !id.is_empty())?.to_owned(),
                short: fields.next()?.to_owned(),
                author: fields.next()?.to_owned(),
                time_ms: fields.next()?.parse::<f64>().ok()? * 1000.0,
                subject: fields.next().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

/// The commits of one side that touched `lines` (0-based, end excluded) of its version of the
/// file; without lines, those that touched the file.
pub(crate) fn why(
    repo: &Repo,
    path: &Path,
    side: crate::ConflictSide,
    lines: Option<(u32, u32)>,
) -> IdeResult<Vec<MergeReason>> {
    let sides = crate::ops::merge_sides(repo)?;
    let Some(commits) = commits(repo, &sides) else { return Ok(Vec::new()) };
    let ours = (side == crate::ConflictSide::Ours) != sides.reversed;
    let [c, utf8] = crate::cli::UTF8_LOG_OUTPUT;
    if !ours && sides.operation.as_deref() == Some("revert") {
        // That side is the undoing of one commit.
        let args = [c, utf8, "log", "--no-color", "--no-patch", "--max-count=1", FIELDS, &commits.base, "--"];
        return Ok(reasons(&run(repo.root(), &args, None)?.stdout_str()));
    }
    let (tip, since) =
        if ours { (&commits.ours, &commits.ours_since) } else { (&commits.theirs, &commits.theirs_since) };
    let rel = repo.rel_path(path)?;
    let range = format!("{since}..{tip}");
    let blob = crate::repo::blob_at(&repo.gix()?, &rel, tip)?;
    if let (Some(blob), Some((start, end))) = (blob, lines) {
        let count = String::from_utf8_lossy(&blob).lines().count() as u32;
        // Lines this side removed are nowhere in its version: their neighbours stand in.
        let (first, last) = if start < end { (start + 1, end) } else { (start.max(1), start + 1) };
        let (first, last) = (first.min(count), last.min(count));
        if first > 0 {
            let spot = format!("-L{first},{last}:{rel}");
            let args = [c, utf8, "log", "--no-color", "--no-patch", WHY_LIMIT, FIELDS, &spot, &range];
            let found = reasons(&run(repo.root(), &args, None)?.stdout_str());
            if !found.is_empty() {
                return Ok(found);
            }
        }
    }
    let rel = format!(":(top,literal){rel}");
    let args = [c, utf8, "log", "--no-color", "--no-patch", WHY_LIMIT, FIELDS, &range, "--", &rel];
    Ok(reasons(&run(repo.root(), &args, None)?.stdout_str()))
}

/// The 0-based lines of a file that are conflict markers.
fn markers(bytes: &[u8]) -> Vec<u32> {
    let is = |line: &[u8], mark: u8| {
        line.len() >= 7
            && line[..7].iter().all(|byte| *byte == mark)
            && matches!(line.get(7), None | Some(b' ' | b'\r'))
    };
    let lines = || (0u32..).zip(bytes.split(|byte| *byte == b'\n'));
    let mut found: Vec<u32> =
        lines().filter(|(_, line)| b"<|>".iter().any(|mark| is(line, *mark))).map(|(at, _)| at).collect();
    // A row of equals signs alone is a heading in several text formats.
    if !found.is_empty() {
        found.extend(lines().filter(|(_, line)| is(line, b'=')).map(|(at, _)| at));
        found.sort_unstable();
    }
    found
}

pub(crate) fn leftover_markers(repo: &Repo, paths: &[PathBuf]) -> IdeResult<Vec<LeftoverMarker>> {
    let mut found = Vec::new();
    for path in paths {
        let file = repo.abs_path(&repo.rel_path(path)?);
        // A resolution can be to delete the file, and a submodule is a folder.
        if !std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        found.extend(
            markers(&std::fs::read(&file)?).into_iter().map(|line| LeftoverMarker { path: file.clone().into(), line }),
        );
    }
    Ok(found)
}

/// Merges `revision` into the current commit without touching the work tree or the index.
pub(crate) fn preview(repo: &Repo, revision: &str) -> IdeResult<MergePreview> {
    let theirs = rev(repo, revision).ok_or_else(|| IdeError::invalid(format!("{revision} is not a commit")))?;
    let head = repo.gix()?.head_id().map_err(gx)?.to_string();
    let args = ["merge-tree", "--write-tree", "--name-only", "--no-messages", "-z", &head, &theirs];
    let out = run_raw(repo.root(), &args, None)?;
    if !matches!(out.code, Some(0 | 1)) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("usage:") || stderr.contains("unknown option") {
            return Err(IdeError::unavailable("Previewing a merge needs Git 2.38 or later"));
        }
        return Err(failure(&args, &out.stderr, &out.stdout, out.code));
    }
    let text = out.stdout_str();
    let mut fields = text.split('\0');
    let tree = fields.next().unwrap_or_default().trim().to_owned();
    let conflicts: Vec<IpcPath> =
        fields.take_while(|path| !path.is_empty()).map(|path| repo.abs_path(path).into()).collect();
    let changed = changed(repo, &head, &tree)?.len().max(conflicts.len()) as u32;
    Ok(MergePreview { conflicts, changed })
}

#[cfg(test)]
mod tests {
    use super::markers;

    #[test]
    fn markers_are_whole_rows_and_equals_signs_need_company() {
        assert_eq!(markers(b"a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n"), [1, 3, 5]);
        assert_eq!(markers(b"a\r\n<<<<<<<\r\n=======\r\n>>>>>>> b\r\n"), [1, 2, 3]);
        assert!(markers(b"Title\n=======\ntext <<<<<<< here\n<<<<<<<<< nine\n").is_empty());
    }
}
