import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import type { IdeError } from "@/bindings";
import { registerAction } from "@/platform/actions";
import { IpcError } from "@/platform/ipc";
import { _resetI18nForTests } from "@/platform/i18n";
import { provideNotificationService } from "@/workbench/contributions";
import { clearNotifications, notificationServiceImpl, useNotifications } from "@/workbench/notificationStore";
import { formatDocument } from "./format";
import * as lsp from "./lsp";

const views: EditorView[] = [];
const viewFor = (path = "/project/file.css") => {
  const view = new EditorView({
    state: EditorState.create({
      doc: ".card {",
      extensions: [lsp.lspDoc.of({ doc: 1, path, language: "css", uiMode: null, readOnly: false })],
    }),
  });
  views.push(view);
  return view;
};
const failWith = (error: IdeError) => vi.spyOn(lsp, "lspRequest").mockRejectedValue(new IpcError(error));

beforeEach(() => {
  clearNotifications();
  provideNotificationService(notificationServiceImpl);
});
afterEach(() => {
  views.splice(0).forEach((view) => view.destroy());
  clearNotifications();
  vi.restoreAllMocks();
  _resetI18nForTests();
});

describe.each(["prettier", "oxfmt", "biome", "dprint", "ruff", "csharpier"])("%s formatter errors", (name) => {
  const tool = { type: "tool", tool: name, missing: false } as const;
  it("uses structured missing-tool information to request the shared install prompt", async () => {
    const prompt = vi.fn();
    const dispose = registerAction({
      id: "tools.promptInstall",
      title: "Install Missing Tool",
      run: ({ arg }) => prompt(arg),
    });
    try {
      failWith({ kind: "notFound", message: "unrelated diagnostic", data: { ...tool, missing: true } });
      await formatDocument(viewFor());
      expect(prompt).toHaveBeenCalledWith({ name, sticky: true, formatter: true });
      await formatDocument(viewFor(), { explicit: false, onSave: true });
      expect(prompt).toHaveBeenLastCalledWith({ name, sticky: false, formatter: true });
      expect(useNotifications.getState().items).toHaveLength(0);
    } finally {
      dispose();
    }
  });

  it("does not treat text alone or a broken custom executable as a missing installation", async () => {
    const prompt = vi.fn();
    const dispose = registerAction({
      id: "tools.promptInstall",
      title: "Install Missing Tool",
      run: ({ arg }) => prompt(arg),
    });
    try {
      const request = failWith({ kind: "unavailable", message: "Prettier is not installed" });
      const view = viewFor();
      await formatDocument(view, { explicit: false });
      expect(useNotifications.getState().items).toHaveLength(0);
      request.mockRejectedValue(new IpcError({ kind: "notFound", message: "custom executable missing", data: tool }));
      await formatDocument(view);
      expect(prompt).not.toHaveBeenCalled();
      expect(useNotifications.getState().items).toHaveLength(1);
    } finally {
      dispose();
    }
  });
});
