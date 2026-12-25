import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FileStatus } from "@/bindings";
import { useProject } from "@/platform/project";
import { provideEditorService, type EditorService } from "@/workbench/contributions";
import { mergeResolved } from "../conflictsUi";
import { VcsDialogHost } from "../dialogs";
import { useVcs } from "../store";

const openInput = vi.fn(async () => {});

const conflicted = (path: string): FileStatus => ({
  path,
  relPath: path.split("/").pop()!,
  staged: null,
  unstaged: "conflicted",
  renamedFrom: null,
});

beforeEach(() => provideEditorService({ openInput } as unknown as EditorService));
afterEach(() => {
  provideEditorService(undefined);
  openInput.mockClear();
  useProject.setState({ settings: null });
  useVcs.setState({ roots: [], kinds: {}, status: [], root: null, repo: null });
});

describe("after a plugin's merge editor marked a file resolved", () => {
  it("ignores files of other projects", async () => {
    useVcs.setState({ root: "/p", repo: "/p", roots: ["/p"], kinds: { "/p": "git" }, status: [conflicted("/p/b.ts")] });
    render(<VcsDialogHost />);
    await act(() => mergeResolved("/elsewhere/a.ts"));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("returns to the Conflicts dialog while the repository has other conflicts", async () => {
    useVcs.setState({
      root: "/p",
      repo: "/p",
      roots: ["/p"],
      kinds: { "/p": "git" },
      status: [conflicted("/p/a.ts"), conflicted("/p/b.ts")],
    });
    render(<VcsDialogHost />);
    await act(() => mergeResolved("/p/a.ts"));
    expect(await screen.findByText("b.ts")).toBeInTheDocument();
  });
});
