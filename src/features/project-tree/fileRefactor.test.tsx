import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { waitFor } from "@testing-library/react";
import type { FileMove } from "@/bindings";
import { onFilesMoved } from "@/platform/fileOps";
import { provideNotificationService } from "@/workbench/contributions";
import {
  runFileRefactoring,
  setRefactorBackendForTests,
  undoFileRefactoring,
  type FileRefactorBackend,
} from "./fileRefactor";

describe("runFileRefactoring", () => {
  let backend: FileRefactorBackend & { calls: string[] };
  const notify = vi.fn();

  beforeEach(() => {
    notify.mockReset();
    provideNotificationService({ notify });
    backend = {
      calls: [],
      move: vi.fn(async (moves: FileMove[]) => {
        backend.calls.push(`move ${moves.length}`);
        return 7;
      }),
      undo: vi.fn(async () => ({ moves: [{ from: "/p/b/util.ts", to: "/p/a/util.ts" }], conflicts: [] })),
    } as FileRefactorBackend & { calls: string[] };
    setRefactorBackendForTests(backend);
  });

  afterEach(() => setRefactorBackendForTests(null));

  const moves: FileMove[] = [{ from: "/p/a/util.ts", to: "/p/b/util.ts" }];

  it("awaits move listeners and notifies them of Undo", async () => {
    let finish!: () => void;
    const gate = new Promise<void>((resolve) => {
      finish = resolve;
    });
    const listener = vi.fn(async () => {
      await gate;
    });
    const stop = onFilesMoved(listener);
    try {
      const pending = runFileRefactoring(moves, "Move");
      await waitFor(() => expect(listener).toHaveBeenCalledWith(moves));
      expect(notify).not.toHaveBeenCalled();
      finish();
      expect(await pending).toBe("done");
      await undoFileRefactoring();
      expect(listener).toHaveBeenLastCalledWith([{ from: "/p/b/util.ts", to: "/p/a/util.ts" }]);
    } finally {
      finish();
      stop();
    }
  });
});
