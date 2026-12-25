import { describe, expect, it } from "vitest";
import { PRESETS, PRESET_TITLES } from "../keymap";

describe("IntelliJ IDEA Classic (macOS)", () => {
  const classic = PRESETS["intellij-classic-macos"]!;

  it("is offered as IDEA names it", () => {
    expect(PRESET_TITLES["intellij-classic-macos"]).toBe("IntelliJ IDEA Classic");
  });

  it("keeps the macOS keys of everything else", () => {
    expect(classic["navigate.searchEverywhere"]).toEqual(PRESETS["intellij-macos"]!["navigate.searchEverywhere"]);
    expect(Object.keys(classic).sort()).toEqual(Object.keys(PRESETS["intellij-macos"]!).sort());
  });
});
