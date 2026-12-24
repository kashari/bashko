import type { ComponentType } from "react";
import { installLocaleSync } from "./features/app/locale";
import { activateSettingsPages as githubPages } from "./features/github/settingsPages";
import { activate as projectTrust } from "./features/project-trust";
import { activateSettingsWindow } from "./features/settings/settingsWindow";
import { SettingsWindow } from "./features/settings/window/SettingsWindow";
import { activateSettingsPages as vcsPages } from "./features/vcs/settingsPages";
import { activateSettingsPages as vimPages } from "./features/vim/settingsPages";
import { activateList } from "./windowBoot";

/**
 * Native Settings window of project window `parent`: only the settings pages
 * (no workbench, project services, CodeMirror editors or tool windows).
 */
export function bootSettingsWindow(parent: string): ComponentType {
  activateList("settings pages", [
    ["project-trust", projectTrust],
    ["locale", installLocaleSync],
    ["settings", () => activateSettingsWindow(parent)],
    ["vim", vimPages],
    ["vcs", vcsPages],
    ["github", githubPages],
  ]);
  return SettingsWindow;
}
