import { describe, expect, it } from "vitest";
import { validateVcs } from "@/platform/workflowSettings";

describe("Directory Mappings", () => {
  it("reads the mappings from settings, dropping malformed entries", () => {
    expect(validateVcs({}).mappings).toEqual({ excluded: [], added: [] });
    expect(validateVcs({ mappings: { excluded: ["sdk", 3, ""], added: "x" } }).mappings).toEqual({
      excluded: ["sdk"],
      added: [],
    });
  });
});
