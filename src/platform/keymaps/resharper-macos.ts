/**
 * ReSharper preset for macOS, matching IDEA's and Rider's "ReSharper OSX" keymap, which builds on
 * the Visual Studio OSX one.
 * Source: JetBrains `resharper-keymap/resources/keymaps/ReSharper OSX.xml` (plugins/keymaps in intellij-community).
 * IDEA action ids are translated by `IDEA_ACTIONS`; actions without an OpenIDEA counterpart keep
 * the parent's keys.
 */
import { visualStudioMacos } from "./visualstudio-macos";

export const resharperMacos: Record<string, string[]> = {
  "editor.copyPathWithLineNumber": [],
  "editor.copyAbsolutePathWithLineNumber": [],
  ...visualStudioMacos,
  "code.commentLine": ["Meta+/", "Meta+NumpadDivide"],
  "code.extendSelection": ["Alt+Up"],
  "code.quickDocumentation": ["Ctrl+Q"],
  "vcs.reformatCommitMessage": ["Alt+Meta+L"],
  "code.shrinkSelection": ["Alt+Down"],
  "editor.toggleLocalWhitespaces": [],
  "navigate.declaration": ["Meta+B"],
  "navigate.fileStructure": ["Meta+F12"],
  "navigate.gotoFile": ["Shift+Meta+N"],
  "navigate.gotoSymbol": ["Alt+Shift+Meta+N"],
  "navigate.lastEditLocation": ["Shift+Meta+Backspace"],
  "navigate.navigationBar": ["Ctrl+Alt+Left", "Alt+Home"],
  "navigate.nextBookmark": [],
  "navigate.prevBookmark": [],
  "navigate.prevError": ["Shift+F12"],
  "navigate.recentFiles": ["Meta+E"],
  "navigate.searchEverywhere": ["Meta+N"],
  "navigate.showBookmarks": ["Ctrl+`"],
  "navigate.toggleBookmark": [],
  "toolwindow.find": ["Meta+3", "Alt+Meta+U"],
  "toolwindow.project": ["Meta+1"],
  "vcs.commit": ["Meta+K"],
  "vcs.nextChange": [],
  "vcs.prevChange": [],
  // Inherited keys this keymap gives to other actions.
};
