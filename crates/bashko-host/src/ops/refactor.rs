//! Moving and renaming files in the project tree: one undoable step that keeps the Git index in
//! line with it.
use super::blocking;
use crate::Host;
use ide_command::command;
use ide_core::IdeResult;
use ide_workspace::{FileMove, UndoOutcome};
use std::collections::HashSet;
use std::path::PathBuf;

fn pairs(moves: &[FileMove]) -> Vec<(PathBuf, PathBuf)> {
    moves.iter().map(|m| (m.from.to_path_buf(), m.to.to_path_buf())).collect()
}

/// Moves the Git index entries of the moved files when both ends are in the same repository (a
/// nested one owns its files, not the enclosing one). With `only`, moves just the entries at those
/// paths. Returns where the entries went.
pub(crate) fn record_moves(
    project: &crate::Project,
    moves: &[(PathBuf, PathBuf)],
    only: Option<&HashSet<PathBuf>>,
) -> HashSet<PathBuf> {
    let mut moved = HashSet::new();
    for (from, to) in moves {
        let source = project.with_repo_of(from, |r| Ok(r.root().to_path_buf())).ok();
        let Ok(recorded) = project.with_repo_of(to, |r| {
            let same = project.is_trusted() && source.as_deref() == Some(r.root());
            Ok(if same { r.move_index_entries(from, to, only) } else { Ok(Vec::new()) })
        }) else {
            continue;
        };
        match recorded {
            Ok(paths) => moved.extend(paths),
            Err(e) => {
                tracing::warn!("vcs file_moved {} → {}: {e}", from.display(), to.display());
                project.sink.emit(ide_core::IdeEvent::Notify {
                    level: ide_core::event::NotifyLevel::Error,
                    title: "Could not update version control for the moved files".into(),
                    body: Some(e.message),
                });
            }
        }
    }
    moved
}

/// Moves the files, Local History included, and returns the id for [`refactor_undo_file_move`].
#[command(trust = always)]
pub async fn refactor_move_files(host: &Host, window: &str, moves: Vec<FileMove>) -> IdeResult<u32> {
    let project = host.project(window)?;
    let p = project.clone();
    let moved = moves.clone();
    let primary = pairs(&moves);
    let id = blocking(move || p.moves.perform(&moved)).await?;
    let p = project.clone();
    blocking(move || {
        let moved = record_moves(&p, &primary, None);
        let mut index_moves = p.index_moves.lock();
        index_moves.insert(id, moved);
        index_moves.retain(|id, _| p.moves.can_undo(*id));
        Ok(())
    })
    .await?;
    project.lsp.did_rename_files(&pairs(&moves));
    Ok(id)
}

/// Undoes a file move.
#[command(trust = always)]
pub async fn refactor_undo_file_move(host: &Host, window: &str, id: u32) -> IdeResult<UndoOutcome> {
    let project = host.project(window)?;
    let p = project.clone();
    let outcome = blocking(move || {
        let outcome = p.moves.undo(id)?;
        // The moves made to take them back (`from` is where the refactoring put the file). Only
        // the index entries the refactoring carried go back: one already at `from` stays.
        let carried = p.index_moves.lock().remove(&id).unwrap_or_default();
        record_moves(&p, &pairs(&outcome.moves), Some(&carried));
        Ok(outcome)
    })
    .await?;
    project.lsp.did_rename_files(&pairs(&outcome.moves));
    Ok(outcome)
}

ide_command::domain!(refactor: refactor_move_files, refactor_undo_file_move);
