import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup } from "@testing-library/react";

const mocks = vi.hoisted(() => ({
  buildModel: vi.fn(),
}));

vi.mock("@/platform/ipc", async (importOriginal) => {
  const real = await importOriginal<typeof import("@/platform/ipc")>();
  return {
    ...real,
    isTauri: () => true,
    commands: {
      ...real.commands,
      buildModel: mocks.buildModel,
    },
  };
});

vi.mock("@/ui", async (original) => ({
  ...(await original<typeof import("@/ui")>()),
  Icon: ({ name, className }: { name: string; className?: string }) => (
    <span data-testid={`icon-${name}`} className={className} />
  ),
}));

vi.mock("../DiffEditor", () => ({ DiffEditor: () => <div /> }));

import { useProject } from "@/platform/project";
import { useProjectRoots } from "@/platform/projectRoots";
import { resolveChangeModules } from "../changeModules";
import { setGroupByModule, useCommit } from "../commitStore";
import { useVcs } from "../store";

const change = (path: string) => ({
  path,
  relPath: path.split("/").slice(3).join("/"),
  staged: null,
  unstaged: "modified" as const,
  renamedFrom: null,
});

describe("resolveChangeModules", () => {
  it("omits standalone excluded roots (linked worktrees, venvs) from change modules", () => {
    const modules = resolveChangeModules({
      projectRoot: "/w",
      projectName: "workspace",
      detected: [
        { path: "app/src", kind: "source", detectedFrom: "app/Cargo.toml" },
        { path: "kubernetes-services-style", kind: "excluded", detectedFrom: "kubernetes-services-style/.git" },
        { path: ".venv", kind: "excluded", detectedFrom: ".venv/pyvenv.cfg" },
      ],
    });
    expect(modules).toEqual([{ path: "/w/app", name: "app", tool: undefined }]);
  });
});

describe("Group By › Module in ChangesTree", () => {
  beforeEach(() => {
    localStorage.clear();
    mocks.buildModel.mockReset().mockResolvedValue({
      status: "ok",
      data: {
        maven: {
          projects: [
            {
              dir: "/w/base",
              pom: "/w/base/pom.xml",
              groupId: "com.acme",
              artifactId: "base",
              displayName: "base",
              version: "1.0",
              packaging: "jar",
              parent: null,
              modules: [],
              aggregated: false,
              plugins: [],
              dependencies: [],
              profiles: [],
              javaVersion: 21,
              sourceEncoding: null,
              projectRoot: "/w/base",
            },
            {
              dir: "/w/basemdm",
              pom: "/w/basemdm/pom.xml",
              groupId: "com.acme",
              artifactId: "BASEMDM",
              displayName: "BASEMDM",
              version: "1.0",
              packaging: "jar",
              parent: null,
              modules: [],
              aggregated: false,
              plugins: [],
              dependencies: [],
              profiles: [],
              javaVersion: 21,
              sourceEncoding: null,
              projectRoot: "/w/basemdm",
            },
          ],
          profiles: [],
          syncedAt: null,
          stale: false,
          syncError: null,
        },
        gradle: [],
      },
    });
    useCommit.setState({
      groupByDir: false,
      groupByStaging: false,
      groupByRepo: true,
      groupByModule: false,
      checks: new Map(),
      selection: [],
    });
    useProject.setState({
      project: {
        name: "w",
        root: "/w",
        trusted: true,
        isGit: true,
        settings: {},
        workspace: { version: 1, name: "w", projects: ["/w/base", "/w/basemdm"] },
      } as never,
      settings: {} as never,
    });
    useProjectRoots.setState({ root: "/w", detected: [], attached: [] });
    useVcs.setState({
      root: "/w",
      repo: "/w/base",
      roots: ["/w/base", "/w/basemdm"],
      heads: {
        "/w/base": { head: "main", headCommit: "11111111" },
        "/w/basemdm": { head: "master", headCommit: "22222222" },
      },
      status: [change("/w/base/src/Main.java"), change("/w/basemdm/src/Mdm.java")],
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("persists groupByModule across store reloads", async () => {
    setGroupByModule(true);
    vi.resetModules();
    const { useCommit: fresh } = await import("../commitStore");
    expect(fresh.getState().groupByModule).toBe(true);
  });
});
