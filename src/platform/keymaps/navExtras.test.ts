import { describe, expect, it } from "vitest";
import { intellijMacos } from "./intellij-macos";
import { vscodeMacos } from "./vscode-macos";

describe("IDEA macOS bindings for navigation and editor extras", () => {
  it.each([
    ["navigate.lastEditLocation", "Meta+Shift+Backspace"],
    ["navigate.navigationBar", "Meta+Up"],
    ["code.pasteFromHistory", "Meta+Shift+V"],
    ["code.unwrap", "Meta+Shift+Delete"],
    ["code.foldSelection", "Meta+."],
    ["editor.toggleColumnSelection", "Meta+Shift+8"],
  ])("%s → %s", (id, key) => {
    expect(intellijMacos[id]).toContain(key);
    expect(vscodeMacos[id]).toBeDefined();
  });
});
