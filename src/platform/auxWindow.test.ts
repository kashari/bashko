import { describe, expect, it } from "vitest";
import { auxiliaryWindow } from "./auxWindow";
import capability from "../../src-tauri/capabilities/default.json";
import bridgeCapability from "../../src-tauri/capabilities/e2e.json";

describe("auxiliaryWindow", () => {
  it.each(["settings", "diff", "editor", "clone"])("grants %s windows permission to close", (kind) => {
    expect(capability.windows).toContain(`${kind}-*`);
    expect(bridgeCapability.windows).toContain(`${kind}-*`);
    expect(capability.permissions).toContain("core:window:allow-close");
    expect(capability.permissions).toContain("core:window:allow-destroy");
  });

  it("leaves project windows and malformed labels alone", () => {
    for (const label of ["", "main", "project-1", "settings-", "diff-main", "diff-main-x"]) {
      expect(auxiliaryWindow(label)).toBeNull();
    }
  });
});
