import { afterEach, describe, expect, it } from "vitest";
import { useContributions } from "@/workbench/contributions";
import { useVcs } from "../store";
import { registerVcsToolWindow } from "../vcsToolWindow";

const initial = useVcs.getState();
afterEach(() => useVcs.setState(initial, true));

describe("which version control system a root is", () => {
  // Issue #7433: the button sat above Terminal; IDEA keeps it last, below Terminal (10) and
  // Problems (30), and below the windows that appear there on use (TODO, Remote Ports: 40).
  it("puts its stripe button last in the bottom group", () => {
    const dispose = registerVcsToolWindow();
    try {
      const window = useContributions.getState().toolWindows.get("git")!;
      expect(window.anchor).toBe("bottom");
      expect(window.order).toBeGreaterThan(40);
    } finally {
      dispose();
    }
  });
});
