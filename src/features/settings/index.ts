/**
 * Settings: the Settings window (⌘,, action `file.settings`) with built-in
 * pages (Appearance, System Settings, Keymap, Editor › General / Font / Code
 * Style / Files) plus pages contributed via `registerSettingsPage`, and the
 * runtime application of keymap / UI font size / high-contrast settings.
 *
 * On the desktop Settings open in a native child window (`activateSettingsWindow`
 * runs there) unless Appearance › "Open Settings in a separate window" is off;
 * then, and in the browser build, they open as an in-page dialog.
 *
 * `executeAction("file.settings", "keymap")` opens a specific page.
 */
import { registerActions } from "@/platform/actions";
import { call, commands, isTauri } from "@/platform/ipc";
import { lazyWhen } from "@/ui";
import { useProject } from "@/platform/project";
import { provideSettingsSearchIndex, registerOverlay } from "@/workbench/contributions";
import { windowBackgroundHex } from "@/workbench/theme";
import { settingsActions } from "./actions";
import { LazySettingsDialog, loadBuiltinPages, unloadBuiltinPages } from "./dialog/LazySettingsDialog";
import { openSettings, trackPageHistoryActions, useSettingsDialog } from "./model/staging";
import { appearanceToggleActions, navigationBarActions, zoomActions } from "./appearanceRuntime";
import { activateFileTypes } from "./fileTypesRuntime";
import { startSettingsWarnings } from "./loadWarnings";
import { trackRuntimeSettings } from "./runtime";
import { activateSettingsWindow, relaunchSettings } from "./settingsWindow";
import { installSettingsHost } from "./window/bridge";
import { showAssignShortcut, useAssignShortcut } from "./keymap/assignShortcutStore";
import { settingsSearchEntries } from "./searchIndex";

export { activateSettingsWindow };

const separateWindow = () => useProject.getState().settings?.appearance?.settingsInSeparateWindow !== false;

/** The native Settings window when it is enabled and the backend can make one, else the dialog. */
async function showSettings(page?: string) {
  if (isTauri() && separateWindow()) {
    try {
      await call(commands.windowOpenSettings(page ?? null, windowBackgroundHex()));
      return;
    } catch (e) {
      console.warn("settings window unavailable, using the dialog", e);
    }
  }
  const targetPage = page ?? useSettingsDialog.getState().pageId;
  await loadBuiltinPages({ pageId: targetPage });
  // Like a launch into the open window: go to the page, keep the edits not applied yet.
  if (useSettingsDialog.getState().open) relaunchSettings({ page });
  else openSettings(page);
}

const useAssignShortcutOpen = () => useAssignShortcut((s) => s.actionId !== null);

export function activate(): () => void {
  const disposers = [
    trackRuntimeSettings({ probeSystemHotkeys: true }),
    startSettingsWarnings(),
    unloadBuiltinPages,
    registerOverlay({ id: "settings.dialog", component: LazySettingsDialog }),
    activateFileTypes(),
    registerOverlay({
      id: "settings.assignShortcut",
      component: lazyWhen(useAssignShortcutOpen, () =>
        import("./keymap/AssignShortcut").then((m) => m.AssignShortcutOverlay),
      ),
    }),
    registerActions([
      ...zoomActions(),
      ...appearanceToggleActions(),
      ...navigationBarActions(),
      ...settingsActions(showSettings),
      {
        // Search Everywhere's ⌥↵ on an action (arg: the action id).
        id: "settings.assignShortcut",
        title: "Assign Shortcut…",
        category: "Settings",
        hidden: true,
        run: ({ arg }) => {
          if (typeof arg === "string") showAssignShortcut(arg);
        },
      },
    ]),
    provideSettingsSearchIndex(settingsSearchEntries),
    // navigate.back / forward drive the page history while Settings is open.
    trackPageHistoryActions(),
    isTauri() ? installSettingsHost() : () => {},
  ];
  return () => disposers.reverse().forEach((d) => d());
}
