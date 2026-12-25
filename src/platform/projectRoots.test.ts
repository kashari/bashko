import { beforeEach, describe, expect, it } from "vitest";
import {
  effectiveRoots,
  isTestFileName,
  isTestPath,
  markFolder,
  rootFor,
  rootRole,
  validateProjectStructure,
  type RootFolder,
} from "./languageSettings";
import { useProject } from "./project";
import { currentRoots, inFileSet, isTestFile, projectModules, rootOfPath, useProjectRoots } from "./projectRoots";

const pom = (path: string, kind: RootFolder["kind"]): RootFolder => ({ path, kind, detectedFrom: "pom.xml" });
const DETECTED: RootFolder[] = [
  pom("src/main/java", "source"),
  pom("src/main/resources", "resources"),
  pom("src/test/java", "test"),
  pom("src/test/resources", "testResources"),
  pom("target", "excluded"),
];

describe("effective roots", () => {
  it("stores the content root as '.'", () => {
    const go: RootFolder[] = [{ path: "", kind: "source", detectedFrom: "go.mod" }];
    const ps = markFolder(validateProjectStructure({}), "", null, go);
    expect(ps.unmarked).toEqual(["."]);
    expect(effectiveRoots(go, ps)).toEqual([]);
    const marked = markFolder(validateProjectStructure({}), "", "test", []);
    expect(marked.testRoots).toEqual(["."]);
    expect(rootRole(effectiveRoots([], marked), "")).toBe("test");
  });

  it("finds the innermost root and recognises test files", () => {
    const roots = effectiveRoots(
      [...DETECTED, { path: "", kind: "source", detectedFrom: "go.mod" }],
      validateProjectStructure({}),
    );
    expect(rootFor(roots, "src/test/java/a/B.java")?.path).toBe("src/test/java");
    expect(rootFor(roots, "src/test/javax/B.java")?.path).toBe("");
    expect(isTestPath(roots, "src/test/java/a/B.java")).toBe(true);
    expect(isTestPath(roots, "src/test/resources/app.yml")).toBe(true);
    expect(isTestPath(roots, "src/main/java/a/B.java")).toBe(false);
    expect(isTestPath(roots, "pkg/math_test.go")).toBe(true);
    expect(isTestPath(roots, "target/x_test.go")).toBe(false);
    for (const n of ["a_test.go", "test_x.py", "x_test.py", "conftest.py", "a.test.ts", "b.spec.jsx"])
      expect(isTestFileName(n)).toBe(true);
    for (const n of ["test.ts", "latest.go", "contest.py", "a.test.rs"]) expect(isTestFileName(n)).toBe(false);
  });
});

describe("project roots store", () => {
  beforeEach(() => {
    useProject.setState({
      project: { name: "p", root: "/p", trusted: true, isGit: false, settings: {} } as never,
      settings: { projectStructure: { excluded: ["out"] } } as never,
    });
    useProjectRoots.setState({ root: "/p", detected: DETECTED });
  });

  it("merges detected roots with the current settings", () => {
    expect(currentRoots().map((r) => r.path)).toContain("out");
    expect(rootOfPath("/p/src/main/java/a/B.java")?.kind).toBe("source");
    expect(rootOfPath("/elsewhere/B.java")).toBeNull();
    expect(isTestFile("/p/src/test/java/a/BTest.java")).toBe(true);
  });

  it("answers IDEA's named scopes", () => {
    expect(inFileSet("production", "/p/src/main/java/A.java")).toBe(true);
    expect(inFileSet("production", "/p/src/test/java/ATest.java")).toBe(false);
    expect(inFileSet("test", "/p/src/test/java/ATest.java")).toBe(true);
    expect(inFileSet("all", "/p/README.md")).toBe(true);
    expect(inFileSet("all", "/p/target/x.txt")).toBe(false);
    expect(inFileSet("all", "/elsewhere/x.txt")).toBe(false);
  });

  it("ignores roots of another project", () => {
    useProjectRoots.setState({ root: "/other", detected: DETECTED });
    expect(currentRoots().map((r) => r.path)).toEqual(["out"]);
  });

  it("omits standalone excluded roots (linked worktrees, venvs) from projectModules", () => {
    const modules = projectModules(
      [
        { path: "openidea/src", kind: "source", detectedFrom: "openidea/Cargo.toml" },
        { path: "core/target", kind: "excluded", detectedFrom: "core/pom.xml" },
        { path: "kubernetes-services-style", kind: "excluded", detectedFrom: "kubernetes-services-style/.git" },
        { path: ".venv", kind: "excluded", detectedFrom: ".venv/pyvenv.cfg" },
      ],
      "openidea_all",
    );
    expect(modules).toEqual([
      { path: "", name: "openidea_all" },
      { path: "core", name: "core" },
      { path: "openidea", name: "openidea" },
    ]);
  });
});

it("lists workspace members as scopes and admits their files without admitting workspace state", async () => {
  const { renderHook } = await import("@testing-library/react");
  const { useProjectModules } = await import("./projectRoots");
  useProject.setState({
    project: {
      root: "/workspace",
      name: "Workspace",
      settings: {},
      trusted: true,
      isGit: false,
      workspace: { version: 1, name: "Workspace", projects: ["/z", "/a"] },
    },
    settings: {} as never,
  });
  const hook = renderHook(() => useProjectModules());
  expect(hook.result.current).toEqual([
    { name: "z", path: "/z" },
    { name: "a", path: "/a" },
  ]);
  expect(inFileSet("all", "/z/src/main.ts")).toBe(true);
  expect(inFileSet("all", "/workspace/.openidea/workspace.json")).toBe(false);
  hook.unmount();
  useProject.setState({ project: null });
});
