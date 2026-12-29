import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/platform/ipc", async (importOriginal) => {
  const real = await importOriginal<typeof import("@/platform/ipc")>();
  return { ...real, isTauri: () => false, commands: { ...real.commands, recentProjects: async () => [] } };
});
vi.mock("@tauri-apps/api/path", () => ({ homeDir: async () => "/Users/me" }));

import { CloneDialog } from "../clone";

beforeEach(() => localStorage.clear());

describe("CloneDialog on a first start", () => {
  it("clones into the home folder when no project or clone folder is known", async () => {
    render(<CloneDialog onClose={() => {}} initialUrl="" />);
    const button = screen.getByRole("button", { name: "Clone" });
    expect(button).toBeDisabled();

    fireEvent.change(screen.getByLabelText("URL:"), { target: { value: "https://example.org/team/repo.git" } });

    await waitFor(() => expect(screen.getByLabelText("Directory:")).toHaveValue("/Users/me/repo"));
    expect(button).toBeEnabled();
  });
});
