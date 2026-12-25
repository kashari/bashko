import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { executeAction, getAction, registerActions } from "@/platform/actions";
import { setContext } from "@/platform/context";
import { usePlatform } from "@/platform/platformInfo";
import { resolveMenuItems, useContextMenuStore, type MenuItem } from "@/ui";
import {
  clearProjectViewLead,
  provideEditorService,
  registerMenuGroup,
  setProjectViewLead,
  useProjectViewLead,
  type EditorService,
} from "@/workbench/contributions";
import { registerProjectActions, selectInTargets } from "./actions";
import { revealLabel } from "./contextMenu";
import { leadSelection, setSelection, useProjectTree } from "./store";

vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: vi.fn() }));
vi.mock("@/platform/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/platform/ipc")>()),
  isTauri: () => true,
}));

const labels = (items: MenuItem[]) => resolveMenuItems(items).map((r) => (r.kind === "separator" ? "-" : r.label));

const entry = (path: string, kind: "dir" | "file") => ({
  name: path.slice(path.lastIndexOf("/") + 1),
  path,
  kind,
  size: 0,
  mtimeMs: 0,
  hidden: false,
  ignored: false,
  excluded: false,
});

const disposers: Array<() => void> = [];
afterEach(() => {
  disposers.splice(0).forEach((d) => d());
  useContextMenuStore.setState({ menu: null });
  clearProjectViewLead();
  setContext("projectViewFocus", false);
  setContext("editorFocus", false);
  setContext("toolWindowFocus", false);
  setContext("activeToolWindow", undefined);
  vi.mocked(revealItemInDir).mockClear();
});

describe("Reveal in Finder for external libraries", () => {
  beforeEach(() => {
    disposers.push(registerProjectActions(), () => setContext("projectOpen", false));
    setContext("projectOpen", true);
  });

  it("reveals the archive itself for a library class", async () => {
    await executeAction("project.revealInFinder", "/m2/lib.jar!/p/C.class");
    expect(revealItemInDir).toHaveBeenCalledExactlyOnceWith("/m2/lib.jar");
  });

  it("splits a mixed selection into real paths and archive containers", async () => {
    await executeAction("project.revealInFinder", [
      "/p/src/Main.java",
      "/m2/lib.jar!/p/A.class",
      "/m2/lib.jar!/p/B.class",
      "/other/tools.jar!/q/T.class",
    ]);
    expect(revealItemInDir).toHaveBeenCalledTimes(2);
    expect(revealItemInDir).toHaveBeenNthCalledWith(1, "/p/src/Main.java");
    expect(revealItemInDir).toHaveBeenNthCalledWith(2, ["/m2/lib.jar", "/other/tools.jar"]);
  });
});

describe("Open in Terminal", () => {});

describe("Select In (⌥F1)", () => {
  it.each([
    ["macos", "Finder", "Reveal in Finder"],
    ["windows", "Explorer", "Show in Explorer"],
    ["linux", "Files", "Show in Files"],
  ])("uses the platform store for %s menus and action titles", (os, name, title) => {
    const previous = usePlatform.getState().os;
    try {
      usePlatform.setState({ os });
      disposers.push(registerProjectActions());
      expect(revealLabel()).toBe(name);
      expect(labels(selectInTargets("/p/a.ts"))).toContain(name);
      expect(getAction("project.revealInFinder")?.title).toBe(title);
    } finally {
      usePlatform.setState({ os: previous });
    }
  });

  it("lists the project view, contributed targets, and Finder", () => {
    disposers.push(
      registerMenuGroup({
        id: "test.selectIn",
        menus: ["selectIn"],
        items: () => [{ label: "Structure", run: () => {} }],
      }),
    );
    expect(labels(selectInTargets("/p/src/a.ts"))).toEqual([
      "Select In",
      "Project View",
      "Structure",
      "-",
      revealLabel(),
    ]);
  });

  it("without a path shows the chooser for the active file; with one selects it in the project view", async () => {
    disposers.push(registerProjectActions(), () => setContext("projectOpen", false));
    setContext("projectOpen", true);
    provideEditorService({ activePath: () => "/p/src/a.ts" } as unknown as EditorService);
    expect(getAction("navigate.selectInProjectView")?.title).toBe("Select in Project View");
    await executeAction("navigate.selectIn");
    expect(useContextMenuStore.getState().menu?.items[1]).toMatchObject({ label: "Project View" });
    // IDEA numbers the Select In rows so a digit picks the target.
    expect(useContextMenuStore.getState().menu?.numbers).toBe(true);
    useContextMenuStore.setState({ menu: null });
    await executeAction("navigate.selectIn", { path: "/p/src/a.ts" });
    expect(useContextMenuStore.getState().menu).toBeNull();
  });

  it("Select In offers the active tab's own spelling of its file's path (a symlink)", async () => {
    const paths: string[][] = [];
    disposers.push(
      registerProjectActions(),
      () => setContext("projectOpen", false),
      registerMenuGroup({
        id: "test.selectIn",
        menus: ["selectIn"],
        items: (_menu, ctx) => {
          paths.push([...(ctx.paths ?? [])]);
          return [];
        },
      }),
      registerActions([{ id: "navigate.navigationBar", title: "Navigation Bar", run: () => {} }]),
    );
    setContext("projectOpen", true);
    provideEditorService({
      activePath: () => "/p/lib/a.ts",
      activeInput: () => ({ path: "/p/app/a.ts" }),
    } as unknown as EditorService);
    await executeAction("navigate.selectIn");
    expect(paths.at(-1)).toEqual(["/p/app/a.ts"]);
    expect(labels(useContextMenuStore.getState().menu!.items)).toContain("Navigation Bar");
  });

  it("Select Opened File is a Project View action of its own, as in IDEA's keymap", async () => {
    const { IDEA_ACTIONS } = await import("@/platform/ideaActions");
    disposers.push(registerProjectActions(), () => setContext("projectOpen", false));
    setContext("projectOpen", true);
    expect(getAction("project.selectOpenedFile")).toMatchObject({
      title: "Select Opened File",
      category: "Project View",
    });
    expect(IDEA_ACTIONS.SelectOpenedFileInProjectView).toBe("project.selectOpenedFile");
    expect(IDEA_ACTIONS.SelectInProjectView).toBe("navigate.selectInProjectView");
  });

  it("expands an in-project folder when expand is true and reveals out-of-project folders in the file manager", async () => {
    const { useProjectTree } = await import("./store");
    const prev = useProjectTree.getState();
    disposers.push(
      registerProjectActions(),
      () => setContext("projectOpen", false),
      () => useProjectTree.setState(prev),
    );
    setContext("projectOpen", true);
    useProjectTree.setState({ root: "/p", expanded: new Set(["/p"]) });

    await executeAction("navigate.selectIn", { path: "/p/src/features", expand: true, revealOutside: true });
    expect(useProjectTree.getState().expanded.has("/p/src")).toBe(true);
    expect(useProjectTree.getState().expanded.has("/p/src/features")).toBe(true);
    expect(useProjectTree.getState().revealRequest).toMatchObject({ path: "/p/src/features", focus: true });
    expect(revealItemInDir).not.toHaveBeenCalled();

    await executeAction("navigate.selectIn", { path: "/tmp/outside-dir", expand: true, revealOutside: true });
    expect(revealItemInDir).toHaveBeenCalledExactlyOnceWith("/tmp/outside-dir");
  });

  it("ignores stale Project view lead when another tool window has focus and respects deselected leads", async () => {
    const prev = useProjectTree.getState();
    const listings = new Map([
      ["/p", [entry("/p/build", "dir"), entry("/p/src", "dir")]],
      ["/p/src", [entry("/p/src/a.ts", "file")]],
    ]);
    disposers.push(
      registerProjectActions(),
      () => setContext("projectOpen", false),
      () => useProjectTree.setState(prev),
    );
    setContext("projectOpen", true);
    provideEditorService({ activePath: () => "/p/src/a.ts" } as unknown as EditorService);
    useProjectTree.setState({ root: "/p", listings, expanded: new Set(["/p"]) });

    // Stale lead from an earlier Project view click must not hijack Alt+F1 when Terminal is focused.
    setSelection(new Set(["/p/build"]), "/p/build");
    setProjectViewLead({ path: "/p/build", dir: true });
    setContext("projectViewFocus", false);
    setContext("editorFocus", false);
    setContext("toolWindowFocus", true);
    setContext("activeToolWindow", "terminal");
    await executeAction("navigate.selectIn");
    resolveMenuItems(useContextMenuStore.getState().menu!.items).find((i) => i.label === revealLabel())!.run!();
    await vi.waitFor(() => expect(revealItemInDir).toHaveBeenCalledExactlyOnceWith("/p/src/a.ts"));

    // Deselected lead (Ctrl/Cmd+Click toggle-off leaves `selected` empty with stale `lead`) falls back to active editor.
    vi.mocked(revealItemInDir).mockClear();
    useContextMenuStore.setState({ menu: null });
    setSelection(new Set(), "/p/build");
    expect(leadSelection()).toBeNull();
    clearProjectViewLead();
    setContext("toolWindowFocus", false);
    setContext("projectViewFocus", true);
    await executeAction("navigate.selectIn");
    resolveMenuItems(useContextMenuStore.getState().menu!.items).find((i) => i.label === revealLabel())!.run!();
    await vi.waitFor(() => expect(revealItemInDir).toHaveBeenCalledExactlyOnceWith("/p/src/a.ts"));
  });

  it("re-publishes lead on compacted segment click and focus return, while ignoring passive reveals", async () => {
    const { activate } = await import("./index");
    const prev = useProjectTree.getState();
    const listings = new Map([
      ["/p", [entry("/p/com", "dir")]],
      ["/p/com", [entry("/p/com/acme", "dir")]],
    ]);
    const dispose = activate();
    disposers.push(dispose, () => useProjectTree.setState(prev));
    useProjectTree.setState({ root: "/p", listings, expanded: new Set(["/p"]) });

    // Segment change within the same compacted row updates useProjectViewLead.
    setSelection(new Set(["/p/com"]), "/p/com", "/p/com");
    expect(useProjectViewLead.getState().lead).toEqual({ path: "/p/com", dir: true });
    setSelection(new Set(["/p/com"]), "/p/com", "/p/com/acme");
    expect(useProjectViewLead.getState().lead).toEqual({ path: "/p/com/acme", dir: true });

    // Editor focus clears lead; passive reveal (autoscrollFromSource) must not steal it back.
    clearProjectViewLead();
    setSelection(new Set(["/p/com"]), "/p/com", "/p/com", { passive: true });
    expect(useProjectViewLead.getState().lead).toBeNull();

    // Returning focus to the Project view (e.g. ⌘1 / Alt+1) republishes the active lead.
    setContext("projectViewFocus", true);
    expect(useProjectViewLead.getState().lead).toEqual({ path: "/p/com", dir: true });

    // When a tree lead is already active, a passive reveal updates it instead of leaving a stale path behind.
    setSelection(new Set(["/p/com"]), "/p/com", "/p/com/acme", { passive: true });
    expect(useProjectViewLead.getState().lead).toEqual({ path: "/p/com/acme", dir: true });
  });
});
