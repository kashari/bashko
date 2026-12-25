import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ConflictFile, FileStatus, MergeOverview } from "@/bindings";
import { commands } from "@/platform/ipc";
import { provideEditorService, type EditorService } from "@/workbench/contributions";
import { mergeInput, selectMergeFile } from "../mergeKind";
import { MergeWorkspace } from "../MergeWorkspace";
import { useVcs } from "../store";

vi.mock("../MergeEditor", () => ({
  conflictCount: async (path: string) => ({ count: 3, left: path.endsWith("a.ts") ? 2 : 0 }),
  MergeEditor: ({ path, next, onResolved }: { path: string; next: string; onResolved: (path: string) => void }) => (
    <button onClick={() => onResolved(path)}>{`editing ${path}, then ${next}`}</button>
  ),
}));
vi.mock("../DiffEditor", () => ({
  DiffEditor: ({ input }: { input: { path?: string } }) => <div>{`diff of ${input.path}`}</div>,
}));

const REPO = "/r";
const conflict = (name: string, extra: Partial<ConflictFile> = {}): ConflictFile => ({
  path: `${REPO}/${name}`,
  shape: "bothChanged",
  base: "1111111111",
  yours: "2222222222",
  theirs: "3333333333",
  rename: null,
  reused: false,
  ...extra,
});
const status = (path: string): FileStatus => ({
  path,
  relPath: path.slice(3),
  staged: null,
  unstaged: "conflicted",
  renamedFrom: null,
});
let overview: MergeOverview;
const closeInput = vi.fn(async () => true);
const ok = <T,>(data: T) => ({ status: "ok" as const, data });

function setup(conflicts: ConflictFile[], more: Partial<MergeOverview> = {}, operation: string | null = "merge") {
  overview = {
    sides: { operation, reversed: false, branch: "main", commit: "abc", otherBranch: "vip" },
    conflicts,
    resolved: [],
    autoMerged: [],
    ...more,
  };
  useVcs.setState({
    available: true,
    statusLoaded: true,
    root: REPO,
    repo: REPO,
    roots: [REPO],
    operations: operation ? { [REPO]: operation } : {},
    heads: {},
    remoteBusy: null,
    resolvedConflicts: new Set(),
    status: conflicts.map((file) => status(file.path)),
  });
  return render(<MergeWorkspace input={mergeInput(REPO)} />);
}
/** Git no longer lists `paths` as conflicted. */
const settle = (...paths: string[]) =>
  act(() => useVcs.setState((s) => ({ status: s.status.filter((file) => !paths.includes(file.path)) })));

beforeEach(() => {
  provideEditorService({ closeInput } as unknown as EditorService);
  vi.spyOn(commands, "vcsMergeOverview").mockImplementation(async () => ok(overview));
  vi.spyOn(commands, "vcsLeftoverMarkers").mockResolvedValue(ok([]));
  vi.spyOn(commands, "vcsAcceptConflictSide").mockResolvedValue(ok(null));
});
afterEach(() => {
  cleanup();
  selectMergeFile(REPO, undefined);
  provideEditorService(undefined);
  vi.restoreAllMocks();
  closeInput.mockClear();
  useVcs.setState({ available: false, statusLoaded: false, roots: [], operations: {}, status: [], root: null });
});

it("lists every file with what is left, and goes through them to the review", async () => {
  setup([conflict("a.ts"), conflict("b.ts")], { autoMerged: ["/r/auto.ts"] });
  expect(await screen.findByText("editing /r/a.ts, then file")).toBeInTheDocument();
  expect(await screen.findByText("2 of 3 left")).toBeInTheDocument();
  expect(await screen.findByText("decided, not saved")).toBeInTheDocument();
  expect(screen.getByText("Undecided (2)")).toBeInTheDocument();
  expect(screen.getByText("Merged by Git (1)")).toBeInTheDocument();
  expect(screen.getByText("File 1 of 2")).toBeInTheDocument();
  const goOn = screen.getByRole("button", { name: "Continue Merge" });
  expect(goOn).toBeDisabled();

  settle("/r/a.ts");
  fireEvent.click(await screen.findByText(/^editing \/r\/b.ts, then review$/));
  settle("/r/b.ts");
  expect(await screen.findByText("Every conflict is resolved. Look over the result, then continue.")).toBeVisible();
  expect(await screen.findByText("No conflict markers are left.")).toBeInTheDocument();
  await waitFor(() => expect(goOn).toBeEnabled());
});

it("shows the leftover markers of the review and asks before going on", async () => {
  vi.mocked(commands.vcsLeftoverMarkers).mockResolvedValue(ok([{ path: "/r/a.ts", line: 6 }]));
  setup([], { resolved: ["/r/a.ts"] });
  expect(await screen.findByText("a.ts, line 7: a conflict marker is still there")).toBeInTheDocument();
  expect(screen.getByText("diff of /r/a.ts")).toBeInTheDocument();
  expect(commands.vcsLeftoverMarkers).toHaveBeenCalledWith(REPO, ["/r/a.ts"]);
});

it("says what happened to a deleted file and takes a side by number", async () => {
  vi.spyOn(commands, "vcsConflictVersions").mockResolvedValue(
    ok({ binary: false, base: "x\n", ours: null, theirs: "y\n", merged: null, sides: overview?.sides }),
  );
  setup([conflict("gone.ts", { shape: "deletedByYou", yours: null })]);
  const text = await screen.findByText("You deleted gone.ts. The other side changed it.");
  expect(await screen.findByText("diff of /r/gone.ts")).toBeInTheDocument();
  fireEvent.keyDown(text.parentElement!, { key: "2" });
  await waitFor(() => expect(commands.vcsAcceptConflictSide).toHaveBeenCalledWith(["/r/gone.ts"], "theirs"));
});

it("treats a file renamed on both sides as one conflict and can keep both names", async () => {
  const rename = { from: "/r/old.ts", yours: "/r/mine.ts", theirs: "/r/other.ts" };
  setup([
    conflict("mine.ts", { shape: "renamed", rename, base: null, theirs: null }),
    conflict("old.ts", { shape: "renamed", rename, yours: null, theirs: null }),
    conflict("other.ts", { shape: "renamed", rename, base: null, yours: null }),
  ]);
  expect(await screen.findByText("Undecided (1)")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Name It mine\.ts/ })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: /Keep Both Files/ }));
  await waitFor(() => expect(commands.vcsAcceptConflictSide).toHaveBeenCalledTimes(2));
  expect(vi.mocked(commands.vcsAcceptConflictSide).mock.calls).toEqual([
    [["/r/old.ts", "/r/mine.ts"], "ours"],
    [["/r/other.ts"], "theirs"],
  ]);
});

it("names the submodule commits", async () => {
  setup([conflict("lib", { shape: "submodule" })]);
  expect(await screen.findByRole("button", { name: /Use Your Commit 22222222/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Use Their Commit 33333333/ })).toBeInTheDocument();
});

it("filters the list", async () => {
  setup([conflict("a.ts")], { resolved: ["/r/done.ts"], autoMerged: ["/r/auto.ts"] });
  await screen.findByText("done.ts");
  fireEvent.click(screen.getByRole("button", { name: /Files to show/ }));
  fireEvent.click(await screen.findByRole("option", { name: "Resolved" }));
  await waitFor(() => expect(screen.queryByText("auto.ts")).toBeNull());
  expect(screen.getByText("done.ts")).toBeInTheDocument();
});

it("closes once the operation is over, and stays for the review of a stash", async () => {
  setup([conflict("a.ts")]);
  await screen.findByText(/^editing/);
  act(() => useVcs.setState({ operations: {}, status: [] }));
  await waitFor(() => expect(closeInput).toHaveBeenCalledWith(mergeInput(REPO).key));
});

it("a stash has no operation to continue: Done closes the tab", async () => {
  setup([conflict("a.ts")], {}, null);
  fireEvent.click(await screen.findByText(/^editing/));
  settle("/r/a.ts");
  const done = await screen.findByRole("button", { name: "Done" });
  await waitFor(() => expect(done).toBeEnabled());
  expect(closeInput).not.toHaveBeenCalled();
  expect(screen.getByText("1 file resolved")).toBeInTheDocument();
  fireEvent.click(done);
  await waitFor(() => expect(closeInput).toHaveBeenCalled());
});
