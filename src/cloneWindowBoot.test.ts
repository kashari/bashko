import { describe, expect, it, vi } from "vitest";
import { bootCloneWindow } from "./cloneWindowBoot";
import { useContributions } from "./workbench/contributions";

vi.mock("./features/app/locale", () => ({ installLocaleSync: () => () => {} }));
vi.mock("./features/settings/runtime", () => ({ trackRuntimeSettings: () => () => {} }));
vi.mock("./workbench/dialogWindow", () => ({ activateDialogWindow: () => () => {} }));
vi.mock("./features/github/clone/source", () => ({ githubCloneSource: { id: "github" } }));
vi.mock("./features/vcs/cloneWindow", () => ({ activateCloneLaunches: () => () => {}, CloneWindow: () => null }));

describe("bootCloneWindow", () => {
  it("shows a clone's credential prompts in this window", () => {
    bootCloneWindow("main");
    expect(useContributions.getState().overlays.has("ssh.askpass")).toBe(true);
  });
});
