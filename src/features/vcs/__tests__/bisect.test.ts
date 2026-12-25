import { afterEach, expect, it, vi } from "vitest";
import type { BisectState } from "@/bindings";
import { commands } from "@/platform/ipc";
import { provideNotificationService, type NotificationService } from "@/workbench/contributions";
import { bisectRole, installBisect, useBisects } from "../bisect";
import { useVcs } from "../store";

const listed = (commit: string) => ({ commit, short: commit, subject: `Do ${commit}`, pushed: false });
const state: BisectState = {
  bad: "bad",
  good: ["good"],
  skipped: ["skip"],
  current: listed("now"),
  remaining: 7,
  steps: 2,
  culprit: null,
};
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

afterEach(() => vi.restoreAllMocks());

it("knows what each commit is in a bisect", () => {
  const roles = ["bad", "good", "skip", "now", "other"].map((id) => bisectRole(state, id));
  expect(roles).toEqual(["bad", "good", "skipped", "testing", null]);
  expect(bisectRole({ ...state, culprit: listed("bad") }, "bad")).toBe("culprit");
  expect(bisectRole(undefined, "bad")).toBeNull();
});

it("asks about each commit once, then names the first bad one, and is quiet after the end", async () => {
  const notify = vi.fn<NotificationService["notify"]>();
  const expire = vi.fn();
  provideNotificationService({ notify, expire });
  let current: BisectState | null = state;
  vi.spyOn(commands, "vcsBisectState").mockImplementation(() => Promise.resolve({ status: "ok", data: current }));
  const mark = vi.spyOn(commands, "vcsBisectMark").mockResolvedValue({ status: "ok", data: null });
  useVcs.setState({ roots: ["/r"], operations: { "/r": "bisect" }, version: 1 });
  const stop = installBisect();
  await settle();
  expect(notify).toHaveBeenCalledTimes(1);
  expect(notify.mock.calls[0]![0]).toMatchObject({
    title: "Bisect: about 2 more tests after this",
    body: "Does now “Do now” have the problem?",
  });
  expect(notify.mock.calls[0]![0].actions?.map((action) => action.label)).toEqual(["Good", "Bad", "Skip", "Stop"]);
  notify.mock.calls[0]![0].actions![1]!.run();
  await settle();
  expect(mark).toHaveBeenCalledWith("/r", "bad");

  useVcs.setState({ version: 2 });
  await settle();
  expect(notify.mock.calls.filter(([n]) => n.title.startsWith("Bisect"))).toHaveLength(1);

  current = { ...state, culprit: listed("bad") };
  useVcs.setState({ version: 3 });
  await settle();
  expect(notify.mock.lastCall![0]).toMatchObject({ title: "Found the first bad commit", body: "bad Do bad" });

  useVcs.setState({ version: 4, operations: {} });
  await settle();
  expect(expire).toHaveBeenCalledWith("vcs.bisect");
  expect(useBisects.getState().states).toEqual({});
  stop();
});
