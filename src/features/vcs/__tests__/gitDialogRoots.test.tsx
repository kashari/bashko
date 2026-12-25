import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/platform/ipc", async (importOriginal) => {
  const real = await importOriginal<typeof import("@/platform/ipc")>();
  return {
    ...real,
    commands: {
      ...real.commands,
      vcsBranchInfo: (repo: string | null) =>
        Promise.resolve({
          status: "ok",
          data: {
            head: repo === "/p/app" ? "main" : "?",
            headCommit: "1",
            upstream: null,
            ahead: 0,
            behind: 0,
            operation: null,
          },
        }),
    },
  };
});

const opened = vi.hoisted(() => vi.fn());
vi.mock("../gitMenuDialogs", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../gitMenuDialogs")>()),
  showPullDialog: (repo: string | null) => opened("pull", repo),
  showMergeDialog: (repo: string | null) => opened("merge", repo),
  showRebaseDialog: (repo: string | null) => opened("rebase", repo),
}));
vi.mock("../NewWorktreeDialog", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../NewWorktreeDialog")>()),
  showNewWorktree: (options: { repo?: string | null }) => opened("worktree", options.repo),
}));
vi.mock("../dialogs", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../dialogs")>()),
  // The dialog's element, to read the repository it opens on.
  openDialog: (render: (close: () => void) => { props: { repo: string | null } }) =>
    opened("unstash", render(() => {}).props.repo),
}));

import { registerVcsActions } from "../actions";
import { useBranchInfo } from "../gitMenuDialogs";
import { useVcs } from "../store";

let dispose: () => void;

/** A Git repository and a Subversion working copy, the working copy selected. */
beforeEach(() => {
  dispose = registerVcsActions();
  useVcs.setState({
    root: "/p",
    roots: ["/p/wc", "/p/app"],
    repo: "/p/wc",
  });
  opened.mockClear();
});

afterEach(() => {
  dispose();
  useVcs.setState({ roots: [], repo: null });
});

describe("the branch a Git dialog shows while a working copy is selected (Review #2)", () => {
  it("is the Git repository's, not the working copy's line", async () => {
    useVcs.setState({
      branch: { head: "trunk", headCommit: "7", upstream: null, ahead: 0, behind: 0, operation: null },
    });
    const { result } = renderHook(() => useBranchInfo("/p/app"));
    expect(result.current?.head).not.toBe("trunk");
    await waitFor(() => expect(result.current?.head).toBe("main"));
  });
});
