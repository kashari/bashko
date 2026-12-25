import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, waitFor } from "@testing-library/react";
import { registerProjectViewRoot } from "@/workbench/contributions";
import { provideEditorService, type EditorService } from "@/workbench/contributions";
import { activate } from "./index";
import { MemoryFs, setProjectFsForTests } from "./fs";
import { ProjectView } from "./ProjectView";
import { initProjectTree, selectModel, setExpanded, useProjectTree } from "./store";

const ipc = vi.hoisted(() => ({
  lspResolveClassFile: vi.fn(),
  docOpen: vi.fn(),
  docOpenVirtual: vi.fn(),
  docOutline: vi.fn(),
  docClose: vi.fn(),
}));
vi.mock("@/bindings", async (original) => {
  const real = await original<typeof import("@/bindings")>();
  return { ...real, commands: { ...real.commands, ...ipc } };
});

const WORKSPACE = "/workspace";
const JAR = "/m2/csv.jar!";
const PKG = `${JAR}/com/acme`;
const OUTER = `${PKG}/CSV.class`;
let dispose = () => {};
let disposeRoot = () => {};

beforeEach(() => {
  setProjectFsForTests(
    new MemoryFs(
      {
        [`${WORKSPACE}/README.md`]: "x",
        [OUTER]: "x",
        [`${PKG}/CSV$Builder.class`]: "x",
        [`${PKG}/CSV$Builder$Field.class`]: "x",
        [`${PKG}/CSV$Status.class`]: "x",
        [`${PKG}/CSV$1.class`]: "x",
      },
      WORKSPACE,
    ),
    WORKSPACE,
  );
  provideEditorService({ openFile: async () => {}, activePath: () => null } as unknown as EditorService);
  dispose = activate();
  disposeRoot = registerProjectViewRoot({
    id: "externalLibraries",
    label: "External Libraries",
    icon: "library",
    order: 5,
    readOnly: true,
    children: [
      {
        label: "Maven: com.acme:csv:1.0",
        icon: "folder-library",
        children: [{ label: "csv.jar", icon: "file-archive", path: JAR }],
      },
    ],
  });
});

afterEach(() => {
  disposeRoot();
  dispose();
  setProjectFsForTests(null);
});

describe("library class rows", () => {
  it("nests named inner classes and hides anonymous ones, with a lock badge on read-only rows", async () => {
    initProjectTree(WORKSPACE, "Workspace", [WORKSPACE]);
    render(<ProjectView />);
    await waitFor(() => expect(selectModel(useProjectTree.getState()).byKey.size).toBeGreaterThan(1));
    act(() => setExpanded(new Set([...selectModel(useProjectTree.getState()).byKey.keys()])));
    await waitFor(() => expect(selectModel(useProjectTree.getState()).keyOfPath.has(PKG)).toBe(true));
    act(() => setExpanded(new Set([...selectModel(useProjectTree.getState()).byKey.keys()])));
    const outerRow = await waitFor(() => {
      const row = document.querySelector(`[data-project-path="${OUTER}"]`);
      expect(row).not.toBeNull();
      return row as HTMLElement;
    });
    expect(outerRow.querySelector('[aria-label="Read-only"]')).not.toBeNull();

    const outerKey = selectModel(useProjectTree.getState()).keyOfPath.get(OUTER)!;
    act(() => setExpanded(new Set([...useProjectTree.getState().expanded, outerKey])));
    const builder = await waitFor(() => {
      const row = document.querySelector("[data-project-readonly]");
      expect(row?.textContent).toContain("Builder.class");
      return row as HTMLElement;
    });
    expect(builder.querySelector('[aria-label="Read-only"]')).not.toBeNull();
    expect(document.body.textContent).not.toContain("CSV$1.class");
  });

  it("only badges real read-only files, not library groups or directories", async () => {
    initProjectTree(WORKSPACE, "Workspace", [WORKSPACE]);
    render(<ProjectView />);
    await waitFor(() => expect(selectModel(useProjectTree.getState()).byKey.size).toBeGreaterThan(1));
    // Expand every key, then expand again so newly listed children (com/acme, CSV.class) show.
    act(() => setExpanded(new Set([...selectModel(useProjectTree.getState()).byKey.keys()])));
    await waitFor(() => expect(selectModel(useProjectTree.getState()).keyOfPath.has(PKG)).toBe(true));
    act(() => setExpanded(new Set([...selectModel(useProjectTree.getState()).byKey.keys()])));

    const outerRow = await waitFor(() => {
      const row = document.querySelector(`[data-project-path="${OUTER}"]`);
      expect(row).not.toBeNull();
      return row as HTMLElement;
    });
    expect(outerRow.querySelector('[aria-label="Read-only"]')).not.toBeNull();

    // Every lock in the tree sits on a file row — never on a group, root or directory.
    const lockedRows = [...document.querySelectorAll('[aria-label="Read-only"]')].map((icon) => {
      const row = icon.closest("[data-project-key]") as HTMLElement;
      const key = row.getAttribute("data-project-key")!;
      return { row, node: selectModel(useProjectTree.getState()).byKey.get(key) };
    });
    expect(lockedRows.length).toBeGreaterThan(0);
    for (const { row, node } of lockedRows) {
      expect(row.getAttribute("data-dir")).toBeFalsy();
      expect(node?.group).toBeFalsy();
      expect(node?.dir).toBeFalsy();
      expect(node?.root).toBeFalsy();
    }

    // The group row renders but carries no lock.
    const groupRow = [...document.querySelectorAll("[data-project-key]")].find((r) =>
      r.textContent?.includes("External Libraries"),
    ) as HTMLElement | undefined;
    expect(groupRow).toBeTruthy();
    expect(groupRow!.querySelector('[aria-label="Read-only"]')).toBeNull();
  });
});
