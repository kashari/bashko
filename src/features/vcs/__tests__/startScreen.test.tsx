import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import type { Commit } from "@/bindings";
import { StartScreen } from "../StartScreen";
import { useVcs } from "../store";

const { vcsLog, executeAction, revealCommit } = vi.hoisted(() => ({
  vcsLog: vi.fn(),
  executeAction: vi.fn(),
  revealCommit: vi.fn(),
}));
vi.mock("@/platform/ipc", async (original) => ({
  ...(await original<typeof import("@/platform/ipc")>()),
  commands: { vcsLog },
}));
vi.mock("@/platform/actions", async (original) => ({
  ...(await original<typeof import("@/platform/actions")>()),
  executeAction,
}));
vi.mock("../logStore", () => ({ revealCommit }));

const branch = { head: "main", headCommit: "abc", ahead: 2, behind: 0, upstream: null, operation: null };
const commit = { id: "abc", summary: "Fix the total", author: "Ada", timeMs: 1 } as Commit;

beforeEach(() => {
  vi.clearAllMocks();
  vcsLog.mockResolvedValue({ status: "ok", data: [commit] });
  useVcs.setState({ available: true, statusLoaded: true, root: "/r", repo: "/r", roots: ["/r"], status: [] });
  useVcs.setState({ branch: branch as never });
});

it("shows the branch, what waits to be pushed and the latest commits", async () => {
  render(<StartScreen />);
  expect(screen.getByRole("heading", { name: "main" })).toBeInTheDocument();
  expect(screen.getByText("No uncommitted changes")).toBeInTheDocument();
  fireEvent.click(screen.getByText("2 commits to push"));
  expect(executeAction).toHaveBeenCalledWith("vcs.push");
  fireEvent.click(await screen.findByText("Fix the total"));
  expect(revealCommit).toHaveBeenCalledWith("abc", "/r");
});

it("asks for no history before the first commit and shows nothing outside Git", () => {
  useVcs.setState({ branch: { ...branch, headCommit: null, ahead: 0 } as never });
  const { container, rerender } = render(<StartScreen />);
  expect(vcsLog).not.toHaveBeenCalled();
  useVcs.setState({ available: false });
  rerender(<StartScreen />);
  expect(container).toBeEmptyDOMElement();
});
