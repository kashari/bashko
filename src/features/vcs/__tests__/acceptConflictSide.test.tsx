import { waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { FileStatus } from "@/bindings";

const ipc = vi.hoisted(() => ({ accepted: undefined as undefined | (() => void) }));
vi.mock("@/platform/ipc", async (importOriginal) => {
  const real = await importOriginal<typeof import("@/platform/ipc")>();
  const pending = () => new Promise<never>(() => {});
  return {
    ...real,
    commands: {
      ...real.commands,
      vcsAcceptConflictSide: () =>
        new Promise((resolve) => (ipc.accepted = () => resolve({ status: "ok", data: null }))),
      // The status of a large repository takes a while.
      vcsRoots: pending,
      vcsStatus: pending,
      vcsBranchInfo: pending,
    },
  };
});

import { acceptConflictSide } from "../conflictsUi";
import { conflictedFiles, useVcs } from "../store";

const conflicted = (path: string): FileStatus => ({
  path,
  relPath: path.split("/").pop()!,
  staged: null,
  unstaged: "conflicted",
  renamedFrom: null,
});

beforeEach(() =>
  useVcs.setState({
    available: true,
    root: "/p",
    repo: "/p",
    roots: ["/p"],
    operations: { "/p": "merge" },
    resolvedConflicts: new Set(),
    status: [conflicted("/p/a.ts"), conflicted("/p/b.ts")],
  }),
);
afterEach(() =>
  useVcs.setState({
    available: false,
    roots: [],
    operations: {},
    status: [],
    root: null,
    repo: null,
    resolvedConflicts: new Set(),
  }),
);

it("counts an accepted file as resolved without waiting for the next status", async () => {
  const accepted = acceptConflictSide(["/p/a.ts"], "theirs");
  await waitFor(() => expect(ipc.accepted).toBeDefined());
  expect(conflictedFiles()).toHaveLength(2);
  ipc.accepted!();
  expect(await accepted).toBe(true);
  expect(conflictedFiles().map((f) => f.path)).toEqual(["/p/b.ts"]);
  expect([...useVcs.getState().resolvedConflicts]).toEqual(["/p/a.ts"]);
});
