import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FileStatus, MergeVersions } from "@/bindings";
import { commands } from "@/platform/ipc";
import { provideEditorService, type EditorService, type OpenEditorTab } from "@/workbench/contributions";
import { MergeEditor } from "../MergeEditor";
import { mergeInput } from "../mergeKind";
import { registerMergeActions } from "../mergeActions";
import { conflictStateInVcs, installMergeTabSync, trackMountedMergeTab } from "../mergeSync";
import { applyStatus, useVcs } from "../store";

const FILE_PATH = "/repo/requests.go";
const OTHER_PATH = "/repo/other.go";

const conflicted = (path: string): FileStatus => ({
  path,
  relPath: path.replace("/repo/", ""),
  staged: null,
  unstaged: "conflicted",
  renamedFrom: null,
});

const modified = (path: string): FileStatus => ({
  path,
  relPath: path.replace("/repo/", ""),
  staged: "modified",
  unstaged: null,
  renamedFrom: null,
});

const versions: MergeVersions = {
  binary: false,
  base: "line1\nbase\nline3\n",
  ours: "line1\nours\nline3\n",
  theirs: "line1\ntheirs\nline3\n",
  merged: null,
  sides: {
    operation: "merge",
    reversed: false,
    branch: "fix/permission-system",
    otherBranch: "main",
    commit: "deadbeef",
  },
};

function setConflictedRepo(files: FileStatus[] = [conflicted(FILE_PATH)]) {
  useVcs.setState({
    available: true,
    root: "/repo",
    repo: "/repo",
    roots: ["/repo"],
    unavailableRoots: [],
    operations: files.some((f) => f.unstaged === "conflicted") ? { "/repo": "merge" } : {},
    status: [],
    byPath: new Map(),
    statusLoaded: false,
  });
  applyStatus(files, { head: "fix/permission-system", operation: "merge" } as never, "/repo");
}

function resetVcs() {
  useVcs.setState({
    available: false,
    root: null,
    repo: null,
    roots: [],
    unavailableRoots: [],
    operations: {},
    status: [],
    byPath: new Map(),
    statusLoaded: false,
  });
}

describe("MergeEditor external conflict resolution", () => {
  const onResolved = vi.fn();
  const closeInput = vi.fn(async (_key: string) => true);
  const openFile = vi.fn(async () => {});
  let tabs: OpenEditorTab[] = [];
  let unregisterActions: (() => void) | null = null;

  beforeEach(() => {
    unregisterActions = registerMergeActions();
    onResolved.mockClear();
    closeInput.mockClear();
    openFile.mockClear();
    provideEditorService({
      closeInput,
      openFile,
      openTabs: () => tabs,
    } as unknown as EditorService);
    vi.spyOn(commands, "vcsConflictVersions").mockResolvedValue({ status: "ok", data: versions });
  });

  afterEach(() => {
    unregisterActions?.();
    unregisterActions = null;
    provideEditorService(undefined);
    resetVcs();
    vi.restoreAllMocks();
  });

  it("closes the merge editor tab when the conflict is resolved and committed externally", async () => {
    setConflictedRepo();
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    // The first editor of the file loads the language and the highlighter.
    await screen.findByText("1 conflict left in this file", {}, { timeout: 10_000 });

    act(() => {
      useVcs.setState({ operations: {} });
      applyStatus([], { head: "fix/permission-system", operation: null } as never, "/repo");
    });

    await waitFor(() => expect(onResolved).toHaveBeenCalledWith(FILE_PATH));
  });

  it("closes the merge editor tab when the conflict is resolved and staged externally", async () => {
    setConflictedRepo();
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    await screen.findByText("1 conflict left in this file");

    act(() => {
      applyStatus([modified(FILE_PATH)], { head: "fix/permission-system", operation: "merge" } as never, "/repo");
    });

    await waitFor(() => expect(onResolved).toHaveBeenCalledWith(FILE_PATH));
  });

  it("closes a binary merge editor tab when the conflict is resolved externally", async () => {
    vi.spyOn(commands, "vcsConflictVersions").mockResolvedValue({
      status: "ok",
      data: { ...versions, binary: true, base: null, ours: null, theirs: null },
    });
    setConflictedRepo();
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    await screen.findByText("This is a binary file, so it can't be merged line by line. Choose which version to keep.");

    act(() => {
      useVcs.setState({ operations: {} });
      applyStatus([], { head: "fix/permission-system", operation: null } as never, "/repo");
    });

    await waitFor(() => expect(onResolved).toHaveBeenCalledWith(FILE_PATH));
  });

  it("preserves unsaved result edits, warns, and disables stale merge actions when resolved externally", async () => {
    setConflictedRepo();
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    await screen.findByText("1 conflict left in this file");

    // Make an edit in the Result pane by resolving the conflict via both gutter controls.
    const accept = document.querySelector(".cm-merge-accept") as HTMLElement | null;
    expect(accept).not.toBeNull();
    fireEvent.click(accept!, { metaKey: true });
    await screen.findByText("Every conflict in this file is decided");

    // External tool resolves and commits the merge.
    act(() => {
      useVcs.setState({ operations: {} });
      applyStatus([], { head: "fix/permission-system", operation: null } as never, "/repo");
    });

    await screen.findByText("This file no longer has merge conflicts.");
    expect(onResolved).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Save and Review" })).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Open File" }));
    expect(openFile).toHaveBeenCalledWith(FILE_PATH, { focus: true });

    // Temporary repository unavailability does not clear the stale warning.
    act(() => {
      useVcs.setState({ roots: [], unavailableRoots: ["/repo"] });
    });
    expect(screen.getByText("This file no longer has merge conflicts.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save and Review" })).toBeDisabled();

    // If the same conflict reopens (e.g. Revert Resolved), re-reading confirms it and clears the warning.
    act(() => {
      useVcs.setState({ roots: ["/repo"], unavailableRoots: [], operations: { "/repo": "merge" } });
      applyStatus([conflicted(FILE_PATH)], { head: "fix/permission-system", operation: "merge" } as never, "/repo");
    });
    await waitFor(() => expect(screen.queryByText("This file no longer has merge conflicts.")).toBeNull());
    expect(commands.vcsConflictVersions).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("button", { name: "Save and Review" })).toBeEnabled();

    // Resolve externally again and use "Discard My Changes".
    act(() => {
      useVcs.setState({ operations: {} });
      applyStatus([], { head: "fix/permission-system", operation: null } as never, "/repo");
    });
    await screen.findByText("This file no longer has merge conflicts.");
    fireEvent.click(screen.getByRole("button", { name: "Discard My Changes" }));
    expect(onResolved).toHaveBeenCalledWith(FILE_PATH);
  });

  it("prompts reload when a dirty merge tab becomes conflicted with different versions", async () => {
    const newVersions: MergeVersions = {
      ...versions,
      ours: "line1\nnew-ours\nline3\n",
      theirs: "line1\nnew-theirs\nline3\n",
      sides: { ...versions.sides, commit: "cafebabe" },
    };
    const spy = vi.spyOn(commands, "vcsConflictVersions");
    spy.mockResolvedValueOnce({ status: "ok", data: versions });

    setConflictedRepo();
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    await screen.findByText("1 conflict left in this file");

    const accept = document.querySelector(".cm-merge-accept") as HTMLElement | null;
    expect(accept).not.toBeNull();
    fireEvent.click(accept!, { metaKey: true });
    await screen.findByText("Every conflict in this file is decided");

    // External tool resolves and commits the first merge.
    act(() => {
      useVcs.setState({ operations: {} });
      applyStatus([], { head: "fix/permission-system", operation: null } as never, "/repo");
    });
    await screen.findByText("This file no longer has merge conflicts.");

    // A later merge conflicts on the same file with different versions.
    spy.mockResolvedValue({ status: "ok", data: newVersions });
    act(() => {
      useVcs.setState({ operations: { "/repo": "merge" } });
      applyStatus([conflicted(FILE_PATH)], { head: "fix/permission-system", operation: "merge" } as never, "/repo");
    });

    await screen.findByText("Merge conflicts changed on disk.");
    expect(screen.getByRole("button", { name: "Save and Review" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Discard and Reload" })).toBeEnabled();
    expect(document.body.textContent).not.toContain("new-ours");

    // If that conflict resolves again before reloading, revert to the resolved warning.
    act(() => {
      useVcs.setState({ operations: {} });
      applyStatus([], { head: "fix/permission-system", operation: null } as never, "/repo");
    });
    await screen.findByText("This file no longer has merge conflicts.");

    // Re-conflict with the new versions again, then reload explicitly.
    act(() => {
      useVcs.setState({ operations: { "/repo": "merge" } });
      applyStatus([conflicted(FILE_PATH)], { head: "fix/permission-system", operation: "merge" } as never, "/repo");
    });
    await screen.findByText("Merge conflicts changed on disk.");

    fireEvent.click(screen.getByRole("button", { name: "Discard and Reload" }));
    await waitFor(() => expect(screen.queryByText("Merge conflicts changed on disk.")).toBeNull());
    await screen.findByText("1 conflict left in this file");
    expect(document.body.textContent).toContain("new-ours");
    expect(document.body.textContent).toContain("new-theirs");
    expect(screen.getByRole("button", { name: "Save and Review" })).toBeDisabled();
  });

  it("keeps merge actions disabled if version recheck fails and reloads into a binary conflict when requested", async () => {
    const spy = vi.spyOn(commands, "vcsConflictVersions");
    spy.mockResolvedValueOnce({ status: "ok", data: versions });

    setConflictedRepo();
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    await screen.findByText("1 conflict left in this file");

    const accept = document.querySelector(".cm-merge-accept") as HTMLElement | null;
    fireEvent.click(accept!, { metaKey: true });
    await screen.findByText("Every conflict in this file is decided");

    act(() => {
      useVcs.setState({ operations: {} });
      applyStatus([], { head: "fix/permission-system", operation: null } as never, "/repo");
    });
    await screen.findByText("This file no longer has merge conflicts.");

    // Recheck fails when the file re-conflicts: stay guarded and let the user reload.
    spy.mockResolvedValueOnce({
      status: "error",
      error: { code: "vcs_failed", message: "index locked" },
    } as never);
    act(() => {
      useVcs.setState({ operations: { "/repo": "merge" } });
      applyStatus([conflicted(FILE_PATH)], { head: "fix/permission-system", operation: "merge" } as never, "/repo");
    });

    await screen.findByText("Merge conflicts changed on disk.");
    expect(screen.getByRole("button", { name: "Save and Review" })).toBeDisabled();

    // Reloading switches cleanly to a binary conflict if the file became binary.
    spy.mockResolvedValueOnce({
      status: "ok",
      data: { ...versions, binary: true, base: null, ours: null, theirs: null },
    });
    fireEvent.click(screen.getByRole("button", { name: "Discard and Reload" }));
    await screen.findByText("This is a binary file, so it can't be merged line by line. Choose which version to keep.");
  });

  it("closes cleanly instead of showing three empty panes when vcsConflictVersions has no conflict stages", async () => {
    vi.spyOn(commands, "vcsConflictVersions").mockResolvedValue({
      status: "ok",
      data: { ...versions, binary: false, base: null, ours: null, theirs: null },
    });
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);

    await waitFor(() => expect(onResolved).toHaveBeenCalledWith(FILE_PATH));
    expect(screen.getByText("requests.go has no merge conflicts.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save and Review" })).toBeNull();
  });

  it("does not close while another file resolves, before status loads, or when the repository is unavailable", async () => {
    // Before VCS loads (like standalone e2e harnesses): stays open.
    const { unmount } = render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    await screen.findByText("1 conflict left in this file");
    expect(onResolved).not.toHaveBeenCalled();
    unmount();

    // Two conflicted files; resolving only the other file keeps this merge tab open.
    setConflictedRepo([conflicted(FILE_PATH), conflicted(OTHER_PATH)]);
    render(<MergeEditor path={FILE_PATH} onResolved={onResolved} />);
    await screen.findByText("1 conflict left in this file");

    act(() => {
      applyStatus(
        [conflicted(FILE_PATH), modified(OTHER_PATH)],
        { head: "fix/permission-system", operation: "merge" } as never,
        "/repo",
      );
    });
    expect(onResolved).not.toHaveBeenCalled();

    // Repository becomes temporarily unavailable (removed from roots): does not falsely close.
    act(() => {
      useVcs.setState({ roots: [], unavailableRoots: ["/repo"] });
      applyStatus([], null, null);
    });
    expect(onResolved).not.toHaveBeenCalled();
  });

  it("closes merge tabs in the background once their repository has nothing left to merge", async () => {
    const tab = (repo: string): OpenEditorTab => ({
      input: mergeInput(repo),
      title: "Conflicts",
      icon: "branch",
      lastActive: 1,
    });
    tabs = [
      tab("/repo"),
      { input: { kind: "file", key: `file:${FILE_PATH}`, path: FILE_PATH }, title: "a", icon: "file", lastActive: 3 },
    ];
    setConflictedRepo([conflicted(FILE_PATH)]);
    const untrack = trackMountedMergeTab(mergeInput("/repo").key);
    const dispose = installMergeTabSync();
    const merging = (files: FileStatus[], operation: string | null) =>
      act(() => {
        useVcs.setState({ operations: operation ? { "/repo": operation } : {} });
        applyStatus(files, { head: "main", operation } as never, "/repo");
      });
    try {
      // The review of the result is still to come, and a visible tab closes by itself.
      merging([modified(FILE_PATH)], "merge");
      merging([], null);
      expect(closeInput).not.toHaveBeenCalled();
      untrack();
      merging([modified(FILE_PATH)], "merge");
      expect(closeInput).not.toHaveBeenCalled();
      merging([], null);
      await waitFor(() => expect(closeInput).toHaveBeenCalledExactlyOnceWith(mergeInput("/repo").key));
    } finally {
      dispose();
    }
  });

  it("conflictStateInVcs handles trailing slashes and unloaded state", () => {
    expect(
      conflictStateInVcs(
        { available: false, statusLoaded: true, roots: ["/repo"], byPath: new Map() },
        "/repo/requests.go",
      ),
    ).toBe("unknown");
    expect(
      conflictStateInVcs(
        { available: true, statusLoaded: false, roots: ["/repo"], byPath: new Map() },
        "/repo/requests.go",
      ),
    ).toBe("unknown");
    expect(
      conflictStateInVcs(
        {
          available: true,
          statusLoaded: true,
          roots: ["/repo"],
          byPath: new Map([[FILE_PATH, conflicted(FILE_PATH)]]),
        },
        "/repo/requests.go/",
      ),
    ).toBe("conflicted");
  });
});
