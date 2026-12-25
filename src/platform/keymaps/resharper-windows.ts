/**
 * ReSharper preset for Windows and Linux, matching IDEA's and Rider's "ReSharper" keymap, which
 * builds on the Visual Studio one.
 * Source: JetBrains `resharper-keymap/resources/keymaps/ReSharper.xml` (plugins/keymaps in intellij-community).
 * IDEA action ids are translated by `IDEA_ACTIONS`; actions without an OpenIDEA counterpart keep
 * the parent's keys.
 */
import { visualStudioWindows } from "./visualstudio-windows";

export const resharperWindows: Record<string, string[]> = {
  "editor.copyPathWithLineNumber": [],
  "editor.copyAbsolutePathWithLineNumber": [],
  ...visualStudioWindows,
  "code.commentBlock": ["Ctrl+Shift+/", "Ctrl+Shift+NumpadDivide"],
  "code.commentLine": ["Ctrl+/", "Ctrl+NumpadDivide"],
  "code.extendSelection": ["Ctrl+W"],
  "code.quickDocumentation": ["Ctrl+Q"],
  "vcs.reformatCommitMessage": ["Ctrl+Alt+L"],
  "code.shrinkSelection": ["Ctrl+Shift+W"],
  "code.startNewLine": ["Shift+Enter"],
  "editor.toggleLocalWhitespaces": [],
  "navigate.declaration": ["Ctrl+B"],
  "navigate.fileStructure": ["Ctrl+F12"],
  "navigate.gotoFile": ["Ctrl+Shift+N"],
  "navigate.gotoSymbol": ["Ctrl+Alt+Shift+N"],
  // Rider adds Ctrl+Alt+Shift+B (ReSharperGotoImplementation) on top of ReSharper.xml (#8624).
  "navigate.navigationBar": ["Alt+Home"],
  "navigate.nextBookmark": [],
  "navigate.nextError": ["F12"],
  "navigate.prevBookmark": [],
  "navigate.prevError": ["Shift+F12"],
  "navigate.recentFiles": ["Ctrl+E"],
  "navigate.recentLocations": [],
  "navigate.searchEverywhere": ["Ctrl+N"],
  "navigate.showBookmarks": ["Ctrl+`"],
  "navigate.toggleBookmark": [],
  "toolwindow.find": ["Alt+3", "Ctrl+Alt+U"],
  "toolwindow.jumpToLast": ["Ctrl+Alt+Backspace", "Alt+Shift+F6"],
  "toolwindow.project": ["Alt+1"],
  "vcs.commit": ["Ctrl+K"],
  "vcs.nextChange": [],
  "vcs.operations": ["Alt+`"],
  "vcs.prevChange": [],
  // Rider adds Alt+Shift+L (LocateInSolutionView) (#8624).
  "project.selectOpenedFile": ["Alt+Shift+L"],
  // Inherited keys this keymap gives to other actions.
  "navigate.toggleBookmarkWithMnemonic": [],
  "vcs.newBranch": [],
  "vcs.unshelveSilently": [],
};
