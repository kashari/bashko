import { afterEach, describe, expect, it, vi } from "vitest";
import type { SymbolKind, WorkspaceSymbol } from "@/platform/ipc";
import { provideEditorService, type EditorService } from "@/workbench/contributions";
import { openClassRow } from "./ProjectView";
import type { ProjectNode } from "./model";

const ipc = vi.hoisted(() => ({
  lspWorkspaceSymbols: vi.fn(),
  lspResolveClassFile: vi.fn(),
  docOpen: vi.fn(),
  docClose: vi.fn(),
  docOutline: vi.fn(),
}));
vi.mock("@/bindings", async (original) => {
  const real = await original<typeof import("@/bindings")>();
  return { ...real, commands: { ...real.commands, ...ipc } };
});

const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const sym = (name: string, kind: SymbolKind, container: string | null, path: string): WorkspaceSymbol => ({
  name,
  kind,
  container,
  location: { path, uri: path, range: { start: { line: 7, col: 0 }, end: { line: 7, col: 0 } } },
});

const JDK = "/jdk21/lib/src.zip!/java.base/java/lang/String.java";
const node = { key: JDK, path: JDK, readOnly: true, dir: false, label: "String.java" } as ProjectNode;

describe("openClassRow on a JDK source", () => {
  afterEach(() => {
    vi.resetAllMocks();
  });

  it("falls back to the src.zip text when no server indexes the class", async () => {
    ipc.lspResolveClassFile.mockRejectedValue(new Error("no class-file route"));
    ipc.lspWorkspaceSymbols.mockResolvedValue(ok([]));
    const openFile = vi.fn(async () => {});
    provideEditorService({ openFile, activePath: () => null } as unknown as EditorService);

    await openClassRow(node);

    expect(openFile).toHaveBeenCalledWith(JDK, expect.anything());
  });

  it("does not touch project source files", async () => {
    const projectNode = {
      key: "/p/src/App.java",
      path: "/p/src/App.java",
      readOnly: false,
      dir: false,
      label: "App.java",
    } as ProjectNode;
    ipc.lspWorkspaceSymbols.mockResolvedValue(ok([sym("App", "class", "app", "jdt://contents/x")]));
    const openFile = vi.fn(async () => {});
    provideEditorService({ openFile, activePath: () => null } as unknown as EditorService);

    await openClassRow(projectNode);

    expect(ipc.lspWorkspaceSymbols).not.toHaveBeenCalled();
    expect(openFile).toHaveBeenCalledWith("/p/src/App.java", expect.anything());
  });
});
