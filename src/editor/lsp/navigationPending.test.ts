import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import type { commands, Location } from "@/platform/ipc";

const { lspGoto, cancelRequest } = vi.hoisted(() => ({
  lspGoto: vi.fn<typeof commands.lspGoto>(),
  cancelRequest: vi.fn<typeof commands.cancelRequest>(async () => {}),
}));
vi.mock("@/platform/ipc", async (orig) => {
  const real = await orig<typeof import("@/platform/ipc")>();
  const fsReadText: typeof commands.fsReadText = async () => ({
    status: "error",
    error: { kind: "notFound", message: "not found" },
  });
  return {
    ...real,
    isTauri: () => true,
    commands: { ...real.commands, lspGoto, cancelRequest, fsReadText },
  };
});
vi.mock("@tauri-apps/api/core", async (orig) => ({
  ...(await orig<object>()),
  Channel: class {
    onmessage = () => {};
  },
}));

const files = await import("./files");
const { gotoTargets } = await import("./navigation");
const { lspDoc } = await import("./lsp");
const { useLspPopup, closePopup } = await import("./popupStore");
const { provideEditorService } = await import("@/workbench/contributions");
const openFile = vi.fn(async () => {});
provideEditorService({ openFile } as never);

let view: EditorView;
beforeEach(() => {
  vi.useFakeTimers();
  openFile.mockClear();
  view = new EditorView({
    state: EditorState.create({
      doc: "run()",
      extensions: [lspDoc.of({ doc: 1, path: "/p/main.rs", language: "rust", uiMode: "Rust", readOnly: false })],
    }),
    parent: document.body,
  });
});
afterEach(() => {
  view.destroy();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("slow navigation feedback", () => {
  it("shows progress while finding a definition, then opens the target and clears the hint", async () => {
    let resolve!: (result: Awaited<ReturnType<typeof commands.lspGoto>>) => void;
    lspGoto.mockImplementationOnce(() => new Promise((r) => (resolve = r)));
    const pending = gotoTargets(view, "definition");
    await vi.advanceTimersByTimeAsync(250);
    expect(document.querySelector(".cm-lsp-hint")?.textContent).toBe("Finding navigation target…");
    expect(openFile).not.toHaveBeenCalled();
    resolve({
      status: "ok",
      data: [{ path: "/p/lib.rs", range: { start: { line: 3, col: 4 }, end: { line: 3, col: 7 } }, uri: null }],
    });
    await pending;
    expect(openFile).toHaveBeenCalledWith("/p/lib.rs", { selection: { line: 3, col: 4 }, focus: true });
    expect(document.querySelector(".cm-lsp-hint")).toBeNull();
  });

  it("shows progress while the chooser's rows load after a quick answer, until the chooser opens", async () => {
    let finish!: (files: Map<string, string[]>) => void;
    vi.spyOn(files, "readManyFileLines").mockImplementationOnce(() => new Promise((r) => (finish = r)));
    lspGoto.mockResolvedValueOnce({ status: "ok", data: [at("/p/a.rs", 1), at("/p/b.rs", 2)] });
    const pending = gotoTargets(view, "definition");
    await vi.advanceTimersByTimeAsync(250);
    expect(document.querySelector(".cm-lsp-hint")?.textContent).toBe("Finding navigation target…");
    expect(listPopup()).toBeNull();
    finish(new Map());
    await pending;
    expect(listPopup()?.items).toHaveLength(2);
    expect(document.querySelector(".cm-lsp-hint")).toBeNull();
    closePopup();
  });
});

const at = (path: string, line: number): Location => ({
  path,
  range: { start: { line, col: 0 }, end: { line, col: 1 } },
  uri: null,
});

const listPopup = () => {
  const popup = useLspPopup.getState().popup;
  return popup?.kind === "list" ? popup : null;
};
