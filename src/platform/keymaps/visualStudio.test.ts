import { describe, expect, it } from "vitest";
import { parseIdeaKeymap } from "../ideaKeymap";
import { PRESETS, PRESET_TITLES } from "../keymap";
import { resharperMacos } from "./resharper-macos";
import { resharperWindows } from "./resharper-windows";
import { visualStudioMacos } from "./visualstudio-macos";
import { visualStudioWindows } from "./visualstudio-windows";

describe("Visual Studio and ReSharper keymaps", () => {
  it("are available as presets", () => {
    expect(PRESETS["visualstudio-windows"]).toBe(visualStudioWindows);
    expect(PRESETS["resharper-windows"]).toBe(resharperWindows);
    expect(PRESETS["visualstudio-macos"]).toBe(visualStudioMacos);
    expect(PRESETS["resharper-macos"]).toBe(resharperMacos);
    expect(PRESET_TITLES["visualstudio-windows"]).toBe("Visual Studio");
    expect(PRESET_TITLES["resharper-windows"]).toBe("ReSharper");
  });

  it("keep the trackpad swipes for history on macOS", () => {
    expect(visualStudioMacos["navigate.back"]).toContain("SwipeRight");
    expect(resharperMacos["navigate.forward"]).toContain("SwipeLeft");
  });

  it("are the parents of imported IDEA keymaps based on them", () => {
    const parent = (name: string) => parseIdeaKeymap(`<keymap name="Mine" parent="${name}"></keymap>`).parent;
    expect(parent("Visual Studio")).toBe("visualstudio-windows");
    expect(parent("Visual Studio OSX")).toBe("visualstudio-macos");
    expect(parent("ReSharper")).toBe("resharper-windows");
    expect(parent("ReSharper OSX")).toBe("resharper-macos");
    expect(parent("NetBeans 6.5")).toBe("netbeans-windows");
  });
});
