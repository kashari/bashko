import { describe, expect, it } from "vitest";
import { hasIcon } from "@/ui/icons";
import { PROJECT_TYPES, projectTypeFolderBadge } from "@/ui/projectType";

describe("project types", () => {
  it("has an existing SVG for every project type", () => {
    for (const { icon } of Object.values(PROJECT_TYPES)) expect(hasIcon(icon), icon).toBe(true);
  });
  it("uses file-type logos as folder badges and keeps dedicated project icons", () => {
    const badges = (Object.keys(PROJECT_TYPES) as (keyof typeof PROJECT_TYPES)[]).filter((id) =>
      projectTypeFolderBadge(id),
    );
    const replacements = (Object.keys(PROJECT_TYPES) as (keyof typeof PROJECT_TYPES)[]).filter(
      (id) => !projectTypeFolderBadge(id),
    );
    expect(replacements).toEqual(["flutter", "vite", "android", "gradle", "maven"]);
    expect(badges).toContain("python");
    for (const id of badges) expect(PROJECT_TYPES[id].icon.startsWith("file-")).toBe(true);
    for (const id of replacements) expect(PROJECT_TYPES[id].icon.startsWith("file-")).toBe(false);
    expect(projectTypeFolderBadge("python")).toBe("file-python");
  });
});
