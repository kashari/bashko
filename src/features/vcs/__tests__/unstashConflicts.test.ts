import { beforeEach, expect, it, vi } from "vitest";
import type { FileStatus, Stash } from "@/bindings";

const mocks = vi.hoisted(() => ({
  notify: vi.fn(),
  expire: vi.fn(),
  executeAction: vi.fn(),
  apply: vi.fn(),
  list: vi.fn(),
  openInput: vi.fn(async () => {}),
}));
vi.mock("@/platform/actions", async (original) => ({
  ...(await original<typeof import("@/platform/actions")>()),
  executeAction: mocks.executeAction,
}));
vi.mock("@/workbench/contributions", async (original) => ({
  ...(await original<typeof import("@/workbench/contributions")>()),
  notifications: () => ({ notify: mocks.notify, expire: mocks.expire }),
  maybeEditorService: () => null,
  editorService: () => ({ openInput: mocks.openInput }),
}));
vi.mock("@/platform/ipc", async (original) => {
  const real = await original<typeof import("@/platform/ipc")>();
  return {
    ...real,
    commands: { ...real.commands, vcsStashApply: mocks.apply, vcsStashes: mocks.list },
  };
});

import { applyStash } from "../changeOps";
import { openMergeEditor, showConflicts } from "../conflictsUi";
import { mergeInput, useMergeTabs } from "../mergeKind";
import { useVcs } from "../store";

const stash: Stash = { index: 1, id: "stash-id", base: "base-id", message: "On main: Selected stash", timeMs: null };
const file = (relPath: string, unstaged: FileStatus["unstaged"]): FileStatus => ({
  path: `/p/${relPath}`,
  relPath,
  staged: null,
  unstaged,
  renamedFrom: null,
});

beforeEach(() => {
  vi.clearAllMocks();
  mocks.list.mockResolvedValue({ status: "ok", data: [stash] });
  mocks.apply.mockResolvedValue({
    status: "error",
    error: { kind: "io", message: "The stash cannot be applied" },
  });
  mocks.executeAction.mockImplementation(async (id: string, arg?: unknown) => {
    if (id === "vcs.resolveConflicts") showConflicts(arg);
    return true;
  });
  useVcs.setState({
    root: "/p",
    repo: "/p/worker",
    roots: ["/p/app", "/p/worker"],
    heads: {},
    operations: {},
    available: false,
    status: [],
    resolvedConflicts: new Set(),
  });
});

it("opens the conflicts of the repository Git reported after an unstash", async () => {
  useVcs.setState({
    status: [file("app/from-stash.txt", "conflicted"), file("worker/from-merge.txt", "conflicted")],
    resolvedConflicts: new Set(["/p/worker/already-resolved.txt"]),
  });
  mocks.list.mockResolvedValue({ status: "ok", data: [{ ...stash, index: 0 }] });
  mocks.apply.mockResolvedValue({
    status: "ok",
    data: { index: 0, outcome: { kind: "conflicts", repository: "/p/app" } },
  });
  await applyStash(stash, true, null);

  expect(mocks.apply).toHaveBeenCalledWith(null, stash, true, false, null);
  // The merge tab of that repository, not of the one selected or the first with conflicts.
  expect(mocks.openInput).toHaveBeenCalledExactlyOnceWith(mergeInput("/p/app"), { focus: true });
  expect(mocks.notify).not.toHaveBeenCalled();
});

it("opens the merge tab of the repository that has something to resolve", () => {
  useVcs.setState({ status: [file("app/a.txt", "conflicted")], resolvedConflicts: new Set() });
  showConflicts();
  expect(mocks.openInput).toHaveBeenLastCalledWith(mergeInput("/p/app"), { focus: true });
  openMergeEditor("/p/app/a.txt");
  expect(useMergeTabs.getState().selected["/p/app"]).toBe("/p/app/a.txt");
  useVcs.setState({ status: [], resolvedConflicts: new Set(["/p/worker/done.txt"]) });
  showConflicts();
  expect(mocks.openInput).toHaveBeenLastCalledWith(mergeInput("/p/worker"), { focus: true });
  mocks.openInput.mockClear();
  useVcs.setState({ resolvedConflicts: new Set() });
  showConflicts();
  expect(mocks.openInput).not.toHaveBeenCalled();
  expect(mocks.notify).toHaveBeenLastCalledWith(expect.objectContaining({ title: "No merge conflicts" }));
});

it("reports a failed unstash even if the target and another repository already have conflicts", async () => {
  useVcs.setState({
    status: [file("app/from-merge.txt", "conflicted"), file("worker/from-merge.txt", "conflicted")],
  });
  await applyStash(stash, false, "/p/app");
  expect(mocks.executeAction).not.toHaveBeenCalled();
  expect(mocks.notify).toHaveBeenCalledWith(
    expect.objectContaining({ level: "error", title: "Apply stash@{1} failed", body: "The stash cannot be applied" }),
  );
});

it("reports the selected stash disappearing without applying a replacement", async () => {
  mocks.list.mockResolvedValue({ status: "ok", data: [{ ...stash, id: "different" }] });
  mocks.apply.mockResolvedValue({
    status: "error",
    error: { kind: "invalidInput", message: "The selected stash is no longer available" },
  });
  await applyStash(stash, false, "/p/app");
  expect(mocks.apply).toHaveBeenCalledExactlyOnceWith("/p/app", stash, false, false, null);
  expect(mocks.executeAction).not.toHaveBeenCalled();
  expect(mocks.notify).toHaveBeenCalledWith(
    expect.objectContaining({ level: "error", body: "The selected stash is no longer available" }),
  );
});
