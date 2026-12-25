import { describe, expect, it, vi } from "vitest";
import {
  closeTabsWithWindowEnabled,
  closeWithoutWelcomeEnabled,
  confirmExitEnabled,
  decideClose,
  returnsToWelcome,
  type CloseDeps,
  type CloseInput,
} from "../closeGuard";
import type { MessageRequest as PromptRequest, MessageResult as PromptResult } from "@/workbench/messages";
import type { EditorCloseSession } from "@/workbench/contributions";

function deps(answers: PromptResult[]) {
  const asked: PromptRequest[] = [];
  const d: CloseDeps = {
    ask: vi.fn(async (r: PromptRequest) => {
      asked.push(r);
      return answers.shift() ?? { button: "cancel", checked: false };
    }),
    saveAll: vi.fn(async () => {}),
    disableConfirmExit: vi.fn(async () => {}),
    onSaveFailed: vi.fn(),
  };
  return { d, asked };
}

const base: CloseInput = {
  quitting: false,
  windows: 1,
  confirmExit: false,
  dirty: 0,
  project: "openidea",
};

describe("decideClose", () => {
  it("keeps review drafts when leaving a project is cancelled", async () => {
    const { d } = deps([]);
    d.confirmReviewDrafts = async () => false;
    d.prepareClose = vi.fn(async () => undefined);
    await expect(decideClose(base, d)).resolves.toBe(false);
    expect(d.prepareClose).not.toHaveBeenCalled();
  });

  it("closes silently when nothing needs asking", async () => {
    const { d, asked } = deps([]);
    await expect(decideClose(base, d)).resolves.toBe(true);
    expect(asked).toHaveLength(0);
  });

  it("confirms exit for the last window when enabled", async () => {
    const { d } = deps([{ button: "exit", checked: false }]);
    await expect(decideClose({ ...base, confirmExit: true }, d)).resolves.toBe(true);
    expect(d.disableConfirmExit).not.toHaveBeenCalled();
  });

  it("cancelling the exit prompt keeps the window", async () => {
    const { d } = deps([{ button: "cancel", checked: false }]);
    await expect(decideClose({ ...base, confirmExit: true }, d)).resolves.toBe(false);
  });

  it("'don't ask again' turns the setting off", async () => {
    const { d } = deps([{ button: "exit", checked: true }]);
    await decideClose({ ...base, confirmExit: true }, d);
    expect(d.disableConfirmExit).toHaveBeenCalled();
  });

  it("does not confirm exit for one of several windows or during quit", async () => {
    const { d, asked } = deps([]);
    await decideClose({ ...base, confirmExit: true, windows: 2 }, d);
    await decideClose({ ...base, confirmExit: true, quitting: true }, d);
    expect(asked).toHaveLength(0);
  });

  it("asks about processes before discarding unsaved changes", async () => {
    const { d, asked } = deps([{ button: "cancel", checked: false }]);
    await expect(decideClose({ ...base, dirty: 1 }, d)).resolves.toBe(false);
    expect(asked).toHaveLength(1);
    expect(d.saveAll).not.toHaveBeenCalled();
  });

  it("does not ask about processes when the setting is off", async () => {
    const { d, asked } = deps([]);
    await decideClose({ ...base }, d);
    expect(asked).toHaveLength(0);
  });

  it("saves all on Save", async () => {
    const { d } = deps([{ button: "save", checked: false }]);
    await expect(decideClose({ ...base, dirty: 2 }, d)).resolves.toBe(true);
    expect(d.saveAll).toHaveBeenCalled();
  });

  it("discards without saving", async () => {
    const { d } = deps([{ button: "discard", checked: false }]);
    await expect(decideClose({ ...base, dirty: 1, quitting: true }, d)).resolves.toBe(true);
    expect(d.saveAll).not.toHaveBeenCalled();
  });

  it("keeps the window when saving fails or the user cancels", async () => {
    const failing = deps([{ button: "save", checked: false }]);
    failing.d.saveAll = vi.fn(async () => {
      throw new Error("disk full");
    });
    await expect(decideClose({ ...base, dirty: 1 }, failing.d)).resolves.toBe(false);
    expect(failing.d.onSaveFailed).toHaveBeenCalled();
    const cancel = deps([{ button: "cancel", checked: false }]);
    await expect(decideClose({ ...base, dirty: 1 }, cancel.d)).resolves.toBe(false);
  });

  it("reads general.confirmExit", () => {
    expect(confirmExitEnabled({ general: { confirmExit: true } })).toBe(true);
    expect(confirmExitEnabled({ general: {} })).toBe(false);
    expect(confirmExitEnabled(null)).toBe(false);
  });

  it("returns to Welcome on macOS unless the user chooses to close the last window", () => {
    const on = { general: { closeWithoutWelcome: true } };
    expect(closeWithoutWelcomeEnabled(null)).toBe(false);
    expect(closeWithoutWelcomeEnabled({ general: {} })).toBe(false);
    expect(closeWithoutWelcomeEnabled(on)).toBe(true);
    expect(returnsToWelcome(false, 1, true, null, true)).toBe(true);
    expect(returnsToWelcome(false, 1, true, { general: {} }, true)).toBe(true);
    expect(returnsToWelcome(false, 1, true, on, true)).toBe(false);
    expect(returnsToWelcome(true, 1, true, null, true)).toBe(false);
    expect(returnsToWelcome(false, 2, true, null, true)).toBe(false);
    expect(returnsToWelcome(false, 1, false, null, true)).toBe(false);
  });

  it("closes the last window instead of returning to Welcome on Windows and Linux", () => {
    const on = { general: { closeWithoutWelcome: true } };
    expect(returnsToWelcome(false, 1, true, null, false)).toBe(false);
    expect(returnsToWelcome(false, 1, true, { general: {} }, false)).toBe(false);
    expect(returnsToWelcome(false, 1, true, on, false)).toBe(false);
  });

  it("keeps editor tabs across a close unless the user chooses to drop them", () => {
    expect(closeTabsWithWindowEnabled(null)).toBe(false);
    expect(closeTabsWithWindowEnabled({ general: {} })).toBe(false);
    expect(closeTabsWithWindowEnabled({ general: { closeTabsWithWindow: true } })).toBe(true);
  });

  it("includes dirty changes produced while preparing a custom document", async () => {
    const { d } = deps([{ button: "save", checked: false }]);
    let text = "old output";
    let saved = "";
    let frozen = false;
    const session: EditorCloseSession = {
      dirty: 1,
      discard: async () => {
        text = "";
      },
      cancel: () => {
        frozen = false;
      },
      commit: () => {
        frozen = true;
      },
    };
    d.prepareClose = async () => {
      frozen = true;
      text = "final execution output";
      return session;
    };
    d.saveAll = async () => {
      expect(frozen).toBe(true);
      saved = text;
    };
    await expect(decideClose(base, d)).resolves.toBe(true);
    expect(saved).toBe("final execution output");
    expect(frozen).toBe(true);
  });

  it.each(["cancel", "save", "discard"])(
    "resumes a prepared document when %s cannot authorize closing",
    async (button) => {
      const { d } = deps([{ button, checked: false }]);
      let frozen = true;
      let text = "unsaved source";
      const session: EditorCloseSession = {
        dirty: 1,
        discard: async () => {
          throw new Error("reload failed");
        },
        cancel: () => {
          frozen = false;
        },
        commit: () => {
          text = "closed";
        },
      };
      d.prepareClose = async () => session;
      d.saveAll = async () => {
        throw new Error("disk full");
      };
      await expect(decideClose(base, d)).resolves.toBe(false);
      expect(frozen).toBe(false);
      expect(text).toBe("unsaved source");
    },
  );

  it("Don't Save discards prepared custom edits without saving them", async () => {
    const { d } = deps([{ button: "discard", checked: false }]);
    let text = "unsaved";
    let saved = "disk baseline";
    d.saveAll = async () => {
      saved = text;
    };
    d.prepareClose = async () => ({
      dirty: 1,
      discard: async () => {
        text = saved;
      },
      cancel: () => {},
      commit: () => {},
    });
    await expect(decideClose(base, d)).resolves.toBe(true);
    expect(saved).toBe("disk baseline");
    expect(text).toBe("disk baseline");
  });
});

it("includes pending local edits and restored dirty buffers before backend dirty events", async () => {
  const service = await import("@/workbench/contributions");
  const { dirtyCount, installCloseGuard, confirmLeave } = await import("../closeGuard");
  const { emitLocalIdeEvent } = await import("@/platform/ipc");
  const { d, asked } = deps([{ button: "cancel", checked: false }]);
  const uninstall = installCloseGuard(d);
  const spy = vi.spyOn(service, "maybeEditorService").mockReturnValue({ dirtyDocumentIds: () => [10, 11] } as never);
  try {
    emitLocalIdeEvent({ type: "docDirty", doc: 11, dirty: true, version: 1 });
    emitLocalIdeEvent({ type: "docDirty", doc: 12, dirty: true, version: 1 });
    expect(dirtyCount()).toBe(3);
    await expect(confirmLeave(d)).resolves.toBe(false);
    expect(asked[0]?.body).toContain("3");
  } finally {
    emitLocalIdeEvent({ type: "docDirty", doc: 11, dirty: false, version: 1 });
    emitLocalIdeEvent({ type: "docDirty", doc: 12, dirty: false, version: 1 });
    uninstall();
    spy.mockRestore();
  }
});

it("counts untitled buffers when leaving a project another window keeps open", async () => {
  const service = await import("@/workbench/contributions");
  const { confirmLeave } = await import("../closeGuard");
  const spy = vi.spyOn(service, "maybeEditorService").mockReturnValue({
    dirtyDocumentIds: () => [7],
    untitledDirtyDocumentIds: () => [7],
    saveAll: vi.fn(async () => {}),
  } as never);
  try {
    // Only the project's last window carries its drafts away: this one would leave them behind.
    // Save with the Save As cancelled keeps the project open.
    const shared = deps([{ button: "save", checked: false }]);
    shared.d.projectShared = vi.fn(async () => true);
    await expect(confirmLeave(shared.d, "openidea", true)).resolves.toBe(false);
    expect(shared.asked[0]?.body).toContain("1");
    // Untitled buffers are saved too: Save As asks for their paths.
    expect(shared.d.saveAll).toHaveBeenCalledWith(undefined);
  } finally {
    spy.mockRestore();
  }
});

it.each([true, false])(
  "Don't Save closes only this window's dirty documents when leaving a shared project (keepUntitled=%s)",
  async (keepUntitled) => {
    const service = await import("@/workbench/contributions");
    const { commands } = await import("@/platform/ipc");
    const { confirmLeave } = await import("../closeGuard");
    const editorSaveAll = vi.fn(async () => {});
    const spy = vi.spyOn(service, "maybeEditorService").mockReturnValue({
      dirtyDocumentIds: () => [7],
      untitledDirtyDocumentIds: () => [7],
      saveAll: editorSaveAll,
    } as never);
    const docClose = vi.spyOn(commands, "docClose").mockResolvedValue({ status: "ok", data: null });
    try {
      const shared = deps([{ button: "discard", checked: false }]);
      shared.d.projectShared = vi.fn(async () => true);
      await expect(confirmLeave(shared.d, "openidea", keepUntitled)).resolves.toBe(true);
      expect(shared.asked).toHaveLength(1);
      expect(shared.d.saveAll).not.toHaveBeenCalled();
      expect(editorSaveAll).not.toHaveBeenCalled();
      expect(docClose).toHaveBeenCalledExactlyOnceWith(7);
    } finally {
      spy.mockRestore();
      docClose.mockRestore();
    }
  },
);

it("a leave whose save is already confirmed does not ask whether the project is shared", async () => {
  const { confirmLeave } = await import("../closeGuard");
  const { d } = deps([]);
  d.projectShared = vi.fn(async () => true);
  await expect(confirmLeave(d, "openidea", false, true)).resolves.toBe(true);
  expect(d.projectShared).not.toHaveBeenCalled();
});

it("counts untitled buffers only when leaving for Welcome, and stays when one isn't saved", async () => {
  const service = await import("@/workbench/contributions");
  const { confirmLeave } = await import("../closeGuard");
  let untitled = [7];
  const spy = vi.spyOn(service, "maybeEditorService").mockReturnValue({
    dirtyDocumentIds: () => untitled,
    untitledDirtyDocumentIds: () => untitled,
    saveAll: vi.fn(async () => {}),
  } as never);
  try {
    // Another project in place keeps the buffer: nothing to ask.
    const kept = deps([]);
    await expect(confirmLeave(kept.d, "openidea", true)).resolves.toBe(true);
    expect(kept.asked).toHaveLength(0);
    // Close Project asks; Save with the Save As cancelled keeps the project open, quietly.
    const left = deps([{ button: "save", checked: false }]);
    await expect(confirmLeave(left.d, "openidea", false)).resolves.toBe(false);
    expect(left.asked[0]?.body).toContain("1");
    expect(left.d.saveAll).toHaveBeenCalled();
    // Saved: the project closes.
    const saved = deps([{ button: "save", checked: false }]);
    saved.d.saveAll = async () => {
      untitled = [];
    };
    await expect(confirmLeave(saved.d, "openidea", false)).resolves.toBe(true);
  } finally {
    spy.mockRestore();
  }
});
