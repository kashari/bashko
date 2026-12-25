import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FileStatus, ProjectInfo } from "@/bindings";

const mocks = vi.hoisted(() => ({
  stage: vi.fn(),
  ask: vi.fn(),
  refresh: vi.fn(),
  notify: vi.fn(),
  mode: "ask",
  onDelete: "never",
}));
vi.mock("@/platform/ipc", async (original) => {
  const real = await original<typeof import("@/platform/ipc")>();
  return {
    ...real,
    isTauri: () => true,
    commands: { ...real.commands, vcsStage: mocks.stage },
  };
});
vi.mock("@/workbench/messages", () => ({ ask: mocks.ask }));
vi.mock("@/platform/workflowSettings", () => ({
  workflowSettings: () => ({ vcs: { confirmation: { onCreate: mocks.mode, onDelete: mocks.onDelete } } }),
}));
vi.mock("../store", async () => {
  const { create } = await import("zustand");
  return { useVcs: create(() => ({})), refreshNow: mocks.refresh, beginGitWork: () => () => {} };
});
import { notifyFileOperation } from "@/platform/fileOps";
import { useProject } from "@/platform/project";
import { provideNotificationService } from "@/workbench/contributions";
import { installFileConfirmations } from "../confirmations";
import { clearConsole } from "../ops";
import { useVcs } from "../store";

const file = (
  path: string,
  staged: FileStatus["staged"] = null,
  unstaged: FileStatus["unstaged"] = "untracked",
): FileStatus => ({ path, relPath: path.slice(3), staged, unstaged, renamedFrom: null });
const publish = (...status: FileStatus[]) => useVcs.setState({ status });
const createFile = (path: string) => notifyFileOperation({ kind: "created", paths: [path] });
const settle = async () => {
  for (let i = 0; i < 30; i++) {
    // oxlint-disable-next-line no-await-in-loop -- each await flushes one microtask turn; the number of turns is the point
    await Promise.resolve();
  }
};
let dispose: () => void;

beforeEach(() => {
  vi.clearAllMocks();
  mocks.mode = "ask";
  mocks.onDelete = "never";
  mocks.ask.mockResolvedValue({ button: "ok", checked: false });
  mocks.refresh.mockResolvedValue(undefined);
  mocks.stage.mockImplementation(async (paths: string[]) => {
    publish(
      ...useVcs
        .getState()
        .status.map((f) => (paths.includes(f.path) ? { ...f, staged: "added" as const, unstaged: null } : f)),
    );
    return { status: "ok", data: null };
  });
  clearConsole();
  provideNotificationService({ notify: mocks.notify });
  useProject.setState({ project: { root: "/p" } as ProjectInfo, opening: false, openingPath: null });
  useVcs.setState({
    available: true,
    root: "/p",
    roots: ["/p"],
    repo: "/p",
    statusLoaded: true,
    loading: false,
    error: null,
    status: [],
  });
  dispose = installFileConfirmations();
});
afterEach(() => dispose());

const other = "/p/src/Main.java";

describe("Asking to add a new file to Git", () => {
  it.each([
    { mode: "ask", button: "ok", prompts: 1, adds: 1 },
    { mode: "ask", button: "cancel", prompts: 1, adds: 0 },
    { mode: "silently", button: "cancel", prompts: 0, adds: 1 },
    { mode: "never", button: "ok", prompts: 0, adds: 0 },
  ])("$mode with $button", async ({ mode, button, prompts, adds }) => {
    publish(file(other));
    mocks.mode = mode;
    mocks.ask.mockResolvedValue({ button, checked: false });
    createFile(other);
    await settle();
    expect(mocks.ask).toHaveBeenCalledTimes(prompts);
    if (prompts) expect(mocks.ask).toHaveBeenCalledWith(expect.objectContaining({ title: "Add File to Git" }));
    expect(mocks.stage).toHaveBeenCalledTimes(adds);
    if (adds) expect(mocks.stage).toHaveBeenCalledWith([other]);
  });

  it.each(["another project was opened", "the file was staged meanwhile"])("adds nothing when %s", async (what) => {
    publish(file(other));
    mocks.ask.mockImplementationOnce(async () => {
      if (what === "another project was opened") useVcs.setState({ root: "/other" });
      else publish(file(other, "added", null));
      return { button: "ok", checked: false };
    });
    createFile(other);
    await settle();
    expect(mocks.stage).not.toHaveBeenCalled();
  });

  it("does not add files from another project's similarly named path", async () => {
    const outside = "/project/New.cs";
    publish(file(outside));
    createFile(outside);
    await settle();
    expect(mocks.stage).not.toHaveBeenCalled();
  });
});
