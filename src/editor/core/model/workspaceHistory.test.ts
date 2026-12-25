import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { redo, redoDepth, undo, undoDepth, history } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { _provideOpenEditorPaths } from "@/editor/api";
import { emitLocalIdeEvent } from "@/platform/ipc";
import { createMemoryBackend, type MemoryBackend } from "../backend";
import { _resetLanguages } from "../cm/languages";
import { DocumentManager } from "./document";
import { EditorSlot, type SlotHost } from "./slot";
import { attachDocument } from "./attachment";

const commands = vi.hoisted(() => ({ undoWorkspaceEdit: vi.fn(), redoWorkspaceEdit: vi.fn() }));
vi.mock("@/bindings", () => ({ commands }));
const host: SlotHost = { onFocus() {}, onBlur() {}, onSelection() {}, onUserEdit() {}, onContextMenu() {} };
let manager: DocumentManager;
let backend: MemoryBackend;
let notify = vi.fn<(n: { level: "info" | "warning" | "error"; title: string; body?: string }) => void>();
let slots: EditorSlot[];
let attached: EditorView | null;

beforeEach(() => {
  _resetLanguages();
  backend = createMemoryBackend({ "/p/A.java": "old", "/p/B.java": "old", "/p/closed.java": "old" });
  notify = vi.fn();
  manager = new DocumentManager(backend, { settings: () => ({ files: { autoSave: false } }), notify });
  manager.start();
  slots = [];
  attached = null;
  commands.undoWorkspaceEdit.mockReset().mockImplementation(async () => {
    await replace("old");
    return { status: "ok", data: null };
  });
  commands.redoWorkspaceEdit.mockReset().mockImplementation(async () => {
    await replace("new");
    return { status: "ok", data: null };
  });
});
afterEach(() => {
  attached?.destroy();
  slots.forEach((s) => s.dispose());
  manager.stop();
});

async function open(path: string, from?: EditorSlot) {
  const slot = new EditorSlot(await manager.acquire(path), String(slots.length), host, from ? { from } : undefined);
  slots.push(slot);
  return slot;
}
async function replace(text: string) {
  await Promise.all(
    [...backend.docs.values()].map(async (d) => {
      backend.patch(d.id, [{ from: 0, to: 3, insert: text }], true);
      await backend.save(d.id);
    }),
  );
  backend.files.set("/p/closed.java", text);
}
async function rename() {
  await replace("new");
  emitLocalIdeEvent({
    type: "workspaceEditApplied",
    id: 9,
    paths: ["/p/A.java", "/p/B.java", "/p/closed.java"],
    moves: [],
    byAgent: false,
  });
}
function historyStep(slot: EditorSlot, forward = false) {
  return (forward ? redo : undo)({
    state: slot.currentState(),
    dispatch: (tr) => slot.dispatchLocal(tr),
  });
}

it("editor Undo and Redo restore the entire Java rename, with one step in every split and background tab", async () => {
  const a = await open("/p/A.java");
  const split = await open("/p/A.java");
  const b = await open("/p/B.java");
  await rename();
  for (const s of slots) expect(undoDepth(s.currentState())).toBe(1);
  expect(historyStep(split)).toBe(true);
  await vi.waitFor(() => expect(backend.files.get("/p/closed.java")).toBe("old"));
  for (const s of slots) {
    expect(s.currentState().doc.toString()).toBe("old");
    expect(undoDepth(s.currentState())).toBe(0);
    expect(redoDepth(s.currentState())).toBe(1);
  }
  expect(commands.undoWorkspaceEdit).toHaveBeenCalledExactlyOnceWith(9);
  historyStep(b, true);
  await vi.waitFor(() => expect(backend.files.get("/p/closed.java")).toBe("new"));
  expect(a.currentState().doc.toString()).toBe("new");
  expect(undoDepth(a.currentState())).toBe(1);
  expect(commands.redoWorkspaceEdit).toHaveBeenCalledExactlyOnceWith(9);
});

it("restores the editor marker when backend guards refuse Undo", async () => {
  const a = await open("/p/A.java");
  await rename();
  commands.undoWorkspaceEdit.mockResolvedValue({
    status: "error",
    error: { kind: "outOfSync", message: "external write" },
  });
  historyStep(a);
  await vi.waitFor(() => expect(notify).toHaveBeenCalled());
  expect(a.currentState().doc.toString()).toBe("new");
  expect(undoDepth(a.currentState())).toBe(1);
  expect(redoDepth(a.currentState())).toBe(0);
});

it("supports direct CodeMirror Undo from an attached diff view", async () => {
  const att = await attachDocument(manager, "/p/A.java");
  attached = new EditorView({ doc: att.text(), extensions: [att.extension, history()] });
  await Promise.resolve();
  await rename();
  undo(attached);
  await vi.waitFor(() => expect(attached!.state.doc.toString()).toBe("old"));
  expect(commands.undoWorkspaceEdit).toHaveBeenCalledOnce();
  expect(undoDepth(attached.state)).toBe(0);
  attached.destroy();
  attached = null;
  att.release();
});

it("keeps one refactoring history step when a secondary view hands its history to a tab", async () => {
  const att = await attachDocument(manager, "/p/A.java", { sharedHistory: true });
  attached = new EditorView({
    doc: att.text(),
    extensions: [att.extension],
    dispatchTransactions: att.dispatchTransactions,
  });
  await Promise.resolve();
  await rename();
  const tab = await open("/p/A.java");
  expect(undoDepth(tab.currentState())).toBe(1);
  historyStep(tab);
  await vi.waitFor(() => expect(attached!.state.doc.toString()).toBe("old"));
  expect(undoDepth(tab.currentState())).toBe(0);
  expect(commands.undoWorkspaceEdit).toHaveBeenCalledOnce();
  attached.destroy();
  attached = null;
  att.release();
});

it("keeps refactoring markers current while a secondary view is unmounted", async () => {
  const att = await attachDocument(manager, "/p/A.java", { sharedHistory: true });
  attached = new EditorView({
    doc: att.text(),
    extensions: att.extension,
    dispatchTransactions: att.dispatchTransactions,
  });
  await Promise.resolve();
  attached.destroy();
  attached = null;
  await rename();
  const tab = await open("/p/A.java");
  expect(undoDepth(tab.currentState())).toBe(1);
  historyStep(tab);
  await vi.waitFor(() => expect(tab.currentState().doc.toString()).toBe("old"));
  expect(commands.undoWorkspaceEdit).toHaveBeenCalledOnce();
  att.release();
});
