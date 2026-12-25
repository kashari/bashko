import { describe, expect, it } from "vitest";
import { intellijMacos } from "./intellij-macos";
import { intellijWindows } from "./intellij-windows";
import { vscodeMacos } from "./vscode-macos";

/** IDEA's NewElement (⌘N / Alt+Insert, shared with Generate) and NewElementSamePlace (⌃⌥N / Ctrl+Alt+Insert). */
describe("New keymap", () => {
  it("binds New in This Directory like IDEA", () => {
    expect(intellijMacos["project.newInThisDirectory"]).toEqual(["Ctrl+Alt+N"]);
    expect(intellijWindows["project.newInThisDirectory"]).toEqual(["Ctrl+Alt+Insert"]);
    expect(vscodeMacos["project.newInThisDirectory"]).toEqual([]);
  });
});
