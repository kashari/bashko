//! File › Invalidate Caches… and restarting the IDE.

use crate::windows::WindowsState;
use bashko_host::data_dirs;
use ide_command::desktop_command;
use ide_core::IdeResult;
use ide_workspace::caches::{self, InvalidateCachesOptions};
use tauri::{AppHandle, State};

/// Schedules the invalidation for the next start (`None` cancels a pending one).
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn caches_schedule_invalidation(app: AppHandle, options: Option<InvalidateCachesOptions>) -> IdeResult<()> {
    let data_dir = data_dirs::data_dir(&app.config().identifier).map_err(ide_core::IdeError::internal)?;
    match options {
        Some(o) => caches::schedule(&data_dir, &o),
        None => {
            caches::cancel(&data_dir);
            Ok(())
        }
    }
}

/// Quits through every window's unsaved-changes check, then starts again.
#[desktop_command(trust = always)]
#[tauri::command]
#[specta::specta]
pub fn app_restart(app: AppHandle, windows: State<'_, WindowsState>) {
    windows.set_restart();
    super::window::app_quit(app, windows);
}

ide_command::desktop_domain!(app_restart, caches_schedule_invalidation,);
