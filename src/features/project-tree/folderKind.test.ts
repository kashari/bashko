import { describe, expect, it } from "vitest";
import { folderKind } from "./folderKind";
import { type RootFolder } from "@/platform/languageSettings";
const roots: RootFolder[] = [
  { path: "src/main/java", kind: "source", detectedFrom: "pom.xml" },
  { path: "src/test/java", kind: "test", detectedFrom: "pom.xml" },
  { path: "src/main/resources", kind: "resources", detectedFrom: "pom.xml" },
  { path: "src/test/resources", kind: "testResources", detectedFrom: "pom.xml" },
];
const kind = (rel: string, excluded = false, rs = roots) => folderKind({ path: `/p/${rel}`, excluded }, rs, "/p");
describe("JVM folder presentation", () => {
  it.each([
    ["src/main/java", "source"],
    ["src/test/java", "test"],
    ["src/main/resources", "resources"],
    ["src/test/resources", "testResources"],
    ["src/main/java/com/example", "package"],
    ["src/test/java/com", "package"],
    ["src/main/resources/templates", "plain"],
    ["plain", "plain"],
  ])("%s: %s", (path, expected) => expect(kind(path)).toBe(expected));
  it("shows packages below source sets a Gradle sync or an Eclipse .classpath reported", () => {
    for (const detectedFrom of ["Gradle", "lib/Gradle", "lib/.classpath"]) {
      const rs: RootFolder[] = [{ path: "lib/src", kind: "source", detectedFrom }];
      expect(folderKind({ path: "/p/lib/src/com/example", excluded: false }, rs, "/p")).toBe("package");
    }
  });
  it("keeps marks ahead of output and exclusion", () => {
    expect(kind("target/classes", false, [{ path: "target/classes", kind: "test", detectedFrom: null }])).toBe("test");
    expect(
      kind("src/main/java/com", false, [...roots, { path: "src/main/java/com", kind: "excluded", detectedFrom: null }]),
    ).toBe("excluded");
  });
});
