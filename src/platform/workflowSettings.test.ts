import { describe, expect, it } from "vitest";
import { DEFAULT_WORKFLOW, validateWorkflow } from "./workflowSettings";

describe("validateWorkflow", () => {
  it("keeps Git enabled unless switched off", () => {
    const enabled = (value: unknown) => validateWorkflow({ vcs: { git: { enabled: value } } }).vcs.git.enabled;
    expect(enabled(undefined)).toBe(true);
    expect(enabled(false)).toBe(false);
    expect(enabled("off")).toBe(true);
  });

  it("recurses into submodules when cloning unless switched off", () => {
    const recurse = (cloneSubmodules: unknown) =>
      validateWorkflow({ vcs: { git: { cloneSubmodules } } }).vcs.git.cloneSubmodules;
    expect(recurse(undefined)).toBe(true);
    expect(recurse(false)).toBe(false);
    expect(recurse("off")).toBe(true);
  });

  it("keeps all four Git fetch tag modes and uses Auto for older projects", () => {
    const mode = (fetchTagsMode: unknown) =>
      validateWorkflow({ vcs: { git: { fetchTagsMode } } }).vcs.git.fetchTagsMode;
    expect(["auto", "sync", "always", "never"].map(mode)).toEqual(["auto", "sync", "always", "never"]);
    expect(mode(undefined)).toBe("auto");
    expect(mode("prune")).toBe("auto");
  });

  it("defaults inline blame off and accepts only boolean values", () => {
    expect(DEFAULT_WORKFLOW.vcs.git.inlineBlame).toBe(false);
    expect(validateWorkflow({ vcs: { git: { inlineBlame: true } } }).vcs.git.inlineBlame).toBe(true);
    expect(validateWorkflow({ vcs: { git: { inlineBlame: "true" } } }).vcs.git.inlineBlame).toBe(false);
  });

  it("keeps the inline blame label clickable unless switched off", () => {
    const clickable = (inlineBlameClickable: unknown) =>
      validateWorkflow({ vcs: { git: { inlineBlameClickable } } }).vcs.git.inlineBlameClickable;
    expect(DEFAULT_WORKFLOW.vcs.git.inlineBlameClickable).toBe(true);
    expect(clickable(false)).toBe(false);
    expect(clickable("no")).toBe(true);
  });

  it("executes branch operations on all repositories unless switched off", () => {
    const sync = (syncBranchOperations: unknown) =>
      validateWorkflow({ vcs: { git: { syncBranchOperations } } }).vcs.git.syncBranchOperations;
    expect(DEFAULT_WORKFLOW.vcs.git.syncBranchOperations).toBe(true);
    expect(sync(false)).toBe(false);
    expect(sync("off")).toBe(true);
  });

  it("shows the branch beside repository roots in the Project view unless switched off", () => {
    const show = (showBranchInProjectView: unknown) =>
      validateWorkflow({ vcs: { git: { showBranchInProjectView } } }).vcs.git.showBranchInProjectView;
    expect(DEFAULT_WORKFLOW.vcs.git.showBranchInProjectView).toBe(true);
    expect(show(undefined)).toBe(true);
    expect(show(false)).toBe(false);
    expect(show("on")).toBe(true);
  });

  it("keeps incoming/outgoing counts and working-tree markers off unless switched on", () => {
    const details = (showSyncDetailsInProjectView: unknown) =>
      validateWorkflow({ vcs: { git: { showSyncDetailsInProjectView } } }).vcs.git.showSyncDetailsInProjectView;
    expect(DEFAULT_WORKFLOW.vcs.git.showSyncDetailsInProjectView).toBe(false);
    expect(details(undefined)).toBe(false);
    expect(details(true)).toBe(true);
    expect(details("yes")).toBe(false);
  });

  it("records the cherry-pick origin unless explicitly turned off", () => {
    const origin = (addCherryPickOrigin: unknown) =>
      validateWorkflow({ vcs: { git: { addCherryPickOrigin } } }).vcs.git.addCherryPickOrigin;
    expect(origin(undefined)).toBe(true);
    expect(origin(false)).toBe(false);
    expect(origin("false")).toBe(true);
  });

  it("skips empty picks by default and accepts the create-empty choice", () => {
    const action = (emptyCherryPick: unknown) =>
      validateWorkflow({ vcs: { git: { emptyCherryPick } } }).vcs.git.emptyCherryPick;
    expect(action(undefined)).toBe("skip");
    expect(action("createEmpty")).toBe("createEmpty");
    expect(action("other")).toBe("skip");
  });

  it("compares stashed files against the working copy unless the parent is selected", () => {
    const target = (stashDiffTarget: unknown) =>
      validateWorkflow({ vcs: { git: { stashDiffTarget } } }).vcs.git.stashDiffTarget;
    expect(target(undefined)).toBe("local");
    expect(target("parent")).toBe("parent");
    expect(target("other")).toBe("local");
  });

  it("shelves automatically saved changes by default and accepts Stash", () => {
    const policy = (saveChangesPolicy: unknown) =>
      validateWorkflow({ vcs: { git: { saveChangesPolicy } } }).vcs.git.saveChangesPolicy;
    expect(policy(undefined)).toBe("shelve");
    expect(policy("stash")).toBe("stash");
    expect(policy("other")).toBe("shelve");
  });

  it("includes commit changes by default unless explicitly switched off", () => {
    const inclusion = (includeChangesByDefault: unknown) =>
      validateWorkflow({ vcs: { commit: { includeChangesByDefault } } }).vcs.commit.includeChangesByDefault;
    expect(inclusion(undefined)).toBe(true);
    expect(inclusion(true)).toBe(true);
    expect(inclusion(false)).toBe(false);
    expect(inclusion("false")).toBe(true);
  });

  it("keeps the double-click choice unset until it is made", () => {
    expect(DEFAULT_WORKFLOW.vcs.commit.doubleClickOpensDiff).toBeNull();
    expect(validateWorkflow(undefined).vcs.commit.doubleClickOpensDiff).toBeNull();
    const commit = (doubleClickOpensDiff: unknown) =>
      validateWorkflow({ vcs: { commit: { doubleClickOpensDiff } } }).vcs.commit.doubleClickOpensDiff;
    expect(commit(true)).toBe(true);
    expect(commit(false)).toBe(false);
    expect(commit("yes")).toBeNull();
  });
});
