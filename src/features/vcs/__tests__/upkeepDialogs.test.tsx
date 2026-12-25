import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Commit } from "@/bindings";
import { commands } from "@/platform/ipc";
import { notifications, provideNotificationService } from "@/workbench/contributions";
import { VcsDialogHost } from "../dialogs";
import { useVcs } from "../store";
import { showBranchCleanup, showCherryPickOnto, showFixup, showUndoOperation } from "../upkeepDialogs";
import { showRangeDiff } from "../investigateDialogs";

type Notice = Parameters<ReturnType<typeof notifications>["notify"]>[0];
const notices: Notice[] = [];
const ok = <T,>(data: T) => Promise.resolve({ status: "ok" as const, data });
const settle = () => act(async () => void (await new Promise((resolve) => setTimeout(resolve, 0))));
const press = async (name: string | RegExp) => {
  fireEvent.click(screen.getByRole("button", { name }));
  await settle();
};

beforeEach(() => {
  notices.length = 0;
  provideNotificationService({ notify: (n) => void notices.push(n) });
  useVcs.setState({ root: "/r", roots: ["/r"], heads: { "/r": { head: "main" } as never } });
  render(<VcsDialogHost />);
});
afterEach(() => {
  // Dialogs outlive their host: close the ones a test left open.
  for (const close of screen.queryAllByRole("button", { name: /^(Cancel|Close)$/ })) fireEvent.click(close);
  cleanup();
  vi.restoreAllMocks();
});

const open = async (show: () => void) => {
  act(show);
  await settle();
  await settle();
};
const operation = (what: string, before: string, after: string, keepsFiles: boolean) => ({
  what,
  before,
  after,
  keepsFiles,
  onto: what === "Rebase" ? "onto" : null,
  timeMs: 1,
});
const preview = {
  leaving: [{ commit: "c", short: "c", subject: "Last", pushed: true }],
  leavingCount: 1,
  pushed: 1,
  returning: [],
  returningCount: 0,
  files: 3,
};

it("undoes a commit without touching files, and warns that it is pushed", async () => {
  vi.spyOn(commands, "vcsLastOperations").mockReturnValue(
    ok([operation("Commit “Last”", "b", "c", true), operation("Merge of topic", "a", "b", false)]),
  );
  const previews = vi.spyOn(commands, "vcsUndoPreview").mockReturnValue(ok(preview));
  const back = vi.spyOn(commands, "vcsTakeBack").mockReturnValue(ok(null));
  const reset = vi.spyOn(commands, "vcsRestoreHead").mockReturnValue(ok(null));
  await open(() => showUndoOperation());
  expect(previews).toHaveBeenLastCalledWith("/r", "b", "c");
  expect(screen.getByText(/Your files stay as they are/)).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("already pushed");
  await press("Undo");
  expect(back).toHaveBeenLastCalledWith("/r", "b", "c");
  expect(notices.at(-1)?.title).toBe("Undone: Commit “Last”");
  // Undo of the undo.
  notices.at(-1)!.actions![0]!.run();
  await settle();
  expect(back).toHaveBeenLastCalledWith("/r", "c", "b");
  expect(reset).not.toHaveBeenCalled();
});

it("undoes an earlier merge together with what came after it, from the current tip", async () => {
  vi.spyOn(commands, "vcsLastOperations").mockReturnValue(
    ok([operation("Commit “Last”", "b", "c", true), operation("Merge of topic", "a", "b", false)]),
  );
  vi.spyOn(commands, "vcsUndoPreview").mockReturnValue(ok({ ...preview, pushed: 0 }));
  const reset = vi.spyOn(commands, "vcsRestoreHead").mockReturnValue(ok(null));
  await open(() => showUndoOperation());
  fireEvent.mouseDown(screen.getByText("Merge of topic"));
  fireEvent.click(screen.getByText("Merge of topic"));
  await settle();
  expect(screen.getByText("Also undoes the operation after it.")).toBeTruthy();
  expect(screen.getByText("3 files change. Your local changes are kept.")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  await press("Undo");
  expect(reset).toHaveBeenLastCalledWith("/r", "a", "c", "main", null);
});

it("sends each staged change to its commit and can undo it", async () => {
  const change = (path: string, suggested: string | null) => ({
    path,
    line: 2,
    preview: ["-a", "+b"],
    moreLines: 0,
    suggested,
  });
  vi.spyOn(commands, "vcsFixupPlan").mockReturnValue(
    ok({
      head: "h",
      staged: "s",
      commits: [{ commit: "one", short: "one", subject: "First", timeMs: 1 }],
      changes: [change("a.txt", "one"), change("b.txt", null)],
    }),
  );
  const fixup = vi.spyOn(commands, "vcsFixup").mockReturnValue(ok({ before: "h", after: "n" }));
  const back = vi.spyOn(commands, "vcsTakeBack").mockReturnValue(ok(null));
  await open(() => showFixup());
  expect(screen.getByRole("status").textContent).toContain("1 commit will be rewritten");
  await press("Fixup");
  expect(fixup).toHaveBeenCalledWith("/r", "h", "s", ["one", null]);
  notices.at(-1)!.actions![0]!.run();
  await settle();
  expect(back).toHaveBeenCalledWith("/r", "h", "n");
});

it("says why there is nothing to fix up", async () => {
  vi.spyOn(commands, "vcsFixupPlan").mockReturnValue(ok({ head: "h", staged: "s", commits: [], changes: [] }));
  await open(() => showFixup());
  expect(screen.getByRole("status").textContent).toContain("already pushed");
});

it("deletes ticked branches only: not locked ones, nor those with commits of their own", async () => {
  const branch = (name: string, reason: "merged" | "gone", locked: "current" | null = null) => ({
    name,
    reason,
    locked,
    tip: name,
    subject: name,
    lastCommitMs: 1,
    upstreamGone: reason === "gone",
    unmerged: reason === "gone" ? 2 : 0,
  });
  vi.spyOn(commands, "vcsStaleBranches").mockReturnValue(
    ok({
      base: "origin/main",
      branches: [branch("done", "merged"), branch("here", "merged", "current"), branch("own", "gone")],
    }),
  );
  const remove = vi
    .spyOn(commands, "vcsDeleteBranch")
    .mockImplementation((_repo, name) => ok({ name, commit: name } as never));
  const bring = vi.spyOn(commands, "vcsRestoreBranch").mockReturnValue(ok(null));
  await open(() => showBranchCleanup());
  const list = within(screen.getByRole("list", { name: "Branches" }));
  expect((list.getByRole("checkbox", { name: "here" }) as HTMLInputElement).disabled).toBe(true);
  expect(list.getByText("deleted on the remote, 2 commits only here")).toBeTruthy();
  await press("Delete 1 Branch");
  expect(remove.mock.calls).toEqual([["/r", "done"]]);
  notices.at(-1)!.actions![0]!.run();
  await settle();
  expect(bring).toHaveBeenCalledTimes(1);
});

it("copies commits oldest first and explains a conflict", async () => {
  vi.spyOn(commands, "vcsBranches").mockReturnValue(
    ok([
      { name: "main", remote: false, current: true },
      { name: "release", remote: false, current: false },
    ] as never),
  );
  const pick = vi
    .spyOn(commands, "vcsCherryPickOnto")
    .mockReturnValue(ok({ kind: "conflicts", commit: "new", files: ["a.txt"] }));
  const commit = (id: string, parents: string[]) =>
    ({ id, shortId: id, summary: `Do ${id}`, parents, refs: [], timeMs: id === "new" ? 2 : 1 }) as unknown as Commit;
  await open(() => showCherryPickOnto([commit("new", ["old"]), commit("old", [])]));
  fireEvent.click(screen.getByRole("button", { name: "Branch" }));
  await settle();
  fireEvent.click(screen.getByRole("option", { name: /release/ }));
  await press("Cherry-Pick");
  expect(pick).toHaveBeenCalledWith("/r", ["old", "new"], "release");
  expect(notices.at(-1)?.body).toContain("“Do new” conflicts in a.txt. Nothing was changed.");
});

it("starts a comparison at the last rebase and its first changed commit", async () => {
  vi.spyOn(commands, "vcsLastOperations").mockReturnValue(
    ok([operation("Commit “Later”", "b", "c", true), operation("Rebase", "a", "b", false)]),
  );
  const row = (subject: string, change: "same" | "changed", diff = "") => ({
    subject,
    change,
    diff,
    before: "1",
    after: "2",
  });
  const compare = vi
    .spyOn(commands, "vcsRangeDiff")
    .mockReturnValue(ok([row("Kept", "same"), row("Edited", "changed", "-+four\n++FOUR\n")]));
  await open(() => showRangeDiff());
  expect(compare).toHaveBeenLastCalledWith("/r", "a", "b", "onto");
  expect(screen.getByText("++FOUR")).toBeTruthy();
});
