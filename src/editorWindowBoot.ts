import type { ComponentType } from "react";
import { activate as editor } from "./editor/core";
import { activateEditorWindow, EditorWindow } from "./editor/core/EditorWindow";
import { installMenuBridge } from "./features/app/menuBridge";
import { trackRuntimeSettings } from "./features/settings/runtime";
import { installKeyboardDispatcher } from "./platform/keymap";
import { activateList } from "./windowBoot";

/**
 * Lightweight editor window of project window `parent`: one file or agent conversation, sharing
 * the parent's documents, language servers and agents, with no workbench chrome.
 */
export function bootEditorWindow(parent: string): ComponentType {
  activateList("editor window", [
    ["settings", trackRuntimeSettings],
    ["menu", installMenuBridge],
    ["editor", editor],
    ["editorWindow", () => activateEditorWindow(parent)],
  ]);
  installKeyboardDispatcher();
  return EditorWindow;
}
