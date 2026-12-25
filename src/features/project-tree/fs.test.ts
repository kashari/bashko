import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { onFileOperation } from "@/platform/fileOps";
import { commands, onIdeEvent } from "@/platform/ipc";
import { useTasks } from "@/workbench/tasks";
import { tauriFs } from "./fs";

beforeEach(() => {
  useTasks.setState({ tasks: [] });
});
afterEach(() => {
  vi.restoreAllMocks();
  useTasks.setState({ tasks: [] });
});

describe("Undo of a delete", () => {
  it.each([
    [[], [["/p/a.txt"]]],
    [["/p/a.txt"], []],
  ])("reports the restored path as a disk change (skipped: %j)", async (skipped, created) => {
    vi.spyOn(commands, "fsDeleteWithUndo").mockResolvedValue({ status: "ok", data: "undo" } as never);
    vi.spyOn(commands, "fsUndoDelete").mockResolvedValue({ status: "ok", data: skipped });
    const restore = await tauriFs.delete("/p/a.txt");
    const seen: string[][] = [];
    const operation = vi.fn();
    const off = [onIdeEvent("fsChanged", (e) => seen.push(e.created)), onFileOperation(operation)];
    expect(await restore()).toEqual(skipped);
    off.forEach((dispose) => dispose());
    expect(seen).toEqual(created);
    // A "created" operation would offer the file to version control again.
    expect(operation).not.toHaveBeenCalled();
  });
});
