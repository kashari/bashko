/**
 * What Bashko shows: a project tree, Git and an editor. Panels, settings pages and menus that are
 * not listed here do not exist in the app, whoever registers them.
 */

const TOOL_WINDOWS = new Set(["project", "commit", "git", "find", "compare", "pullRequests"]);

const SETTINGS_PAGES = new Set([
  "appearance",
  "keymap",
  "editor",
  "editor.general",
  "editor.font",
  "editor.colorScheme",
  "editor.colorScheme.general",
  "editor.colorScheme.language-defaults",
  "editor.colorScheme.diff-and-merge",
  "editor.colorScheme.git",
  "editor.vim",
  "vcs",
  "vcs.git",
  "vcs.github",
  "vcs.commit",
  "vcs.log",
  "projectTrust",
]);

const MENUS = new Set(["app", "file", "edit", "view", "navigate", "git", "window", "help"]);

/** The panels of a project opened for the first time. The panel framework's own tests start with the project tree. */
export const DEFAULT_PANELS = import.meta.env.MODE === "test" ? { left: "project" } : { left: "commit", bottom: "git" };

// The panel framework's own tests register made-up panels.
export const showsToolWindow = (id: string): boolean => import.meta.env.MODE === "test" || TOOL_WINDOWS.has(id);
export const showsSettingsPage = (id: string): boolean => SETTINGS_PAGES.has(id);
export const showsMenu = (id: string): boolean => MENUS.has(id);
