import { expect, test } from "./fixtures";

test("five conflicted files are resolved with the keyboard alone", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 800 });
  await page.goto("/");
  await page.evaluate(async () => {
    const load = (path: string) => import(path);
    const react = await load("/node_modules/.vite/deps/react.js");
    const dom = await load("/node_modules/.vite/deps/react-dom_client.js");
    const { commands } = await load("/src/platform/ipc.ts");
    const { docBackend } = await load("/src/editor/core/backend.ts");
    const { useVcs, applyStatus } = await load("/src/features/vcs/store.ts");
    const { mergeInput, useMergeTabs } = await load("/src/features/vcs/mergeKind.ts");
    const { MergeWorkspace } = await load("/src/features/vcs/MergeWorkspace.tsx");
    const repo = "/project";
    const names = ["a.ts", "b.ts", "c.ts", "d.ts", "e.ts"];
    const left = new Set(names);
    const ok = (data: unknown) => ({ status: "ok", data });
    const sides = { operation: "merge", reversed: false, branch: "main", otherBranch: "feature", commit: "abc" };
    const status = () =>
      applyStatus(
        [...left].map((relPath) => ({
          path: `${repo}/${relPath}`,
          relPath,
          staged: null,
          unstaged: "conflicted",
          renamedFrom: null,
        })),
        { head: "main", operation: "merge" },
        repo,
      );
    const version = (who: string) => `one\n${who} 1\nthree\nfour\nfive\nsix\n${who} 2\neight\n`;
    Object.assign(commands, {
      vcsMergeOverview: async () =>
        ok({
          sides,
          conflicts: [...left].map((name) => ({
            path: `${repo}/${name}`,
            shape: "bothChanged",
            base: "1",
            yours: "2",
            theirs: "3",
            rename: null,
            reused: false,
          })),
          resolved: names.filter((name) => !left.has(name)).map((name) => `${repo}/${name}`),
          autoMerged: [],
        }),
      vcsConflictVersions: async () =>
        ok({
          binary: false,
          base: version("base"),
          ours: version("mine"),
          theirs: version("theirs"),
          merged: null,
          sides,
          reused: null,
        }),
      vcsMergeDraft: async () => ok({ key: "k", content: null }),
      vcsSaveMergeDraft: async () => ok(null),
      vcsMergeReasons: async () => ok([]),
      vcsLeftoverMarkers: async () => ok([]),
      vcsStage: async (paths: string[]) => {
        for (const path of paths) left.delete(path.slice(repo.length + 1));
        status();
        return ok(null);
      },
    });
    for (const name of names) docBackend().files.set(`${repo}/${name}`, "working copy\n");
    useVcs.setState({ available: true, root: repo, repo, roots: [repo], operations: { [repo]: "merge" } });
    status();
    // As opening it from a notification does.
    useMergeTabs.setState({ wantsFocus: repo });
    const host = document.createElement("div");
    host.id = "merge-host";
    host.style.cssText = "position:fixed;inset:0;z-index:500;display:flex;background:white";
    document.body.append(host);
    const { createElement } = react.default ?? react;
    const { createRoot } = dom.default ?? dom;
    createRoot(host).render(createElement(MergeWorkspace, { input: mergeInput(repo) }));
  });
  const host = page.locator("#merge-host");
  const decision = host.getByRole("group", { name: "Decide this conflict" });
  for (let done = 0; done < 5; done++) {
    await expect(host.getByText(`Undecided (${5 - done})`)).toBeVisible();
    await expect(host.getByRole("toolbar", { name: "Merge" })).toContainText(["a", "b", "c", "d", "e"][done]!);
    await expect(decision).toContainText("Conflict 1 of 2: Undecided");
    await page.keyboard.press("1");
    await expect(decision).toContainText("Conflict 2 of 2: Undecided");
    await page.keyboard.press("2");
    await expect(host).toContainText("Every conflict in this file is decided");
    await page.keyboard.press("Enter");
  }
  await expect(host).toContainText("Every conflict is resolved. Look over the result, then continue.");
  await expect(host).toContainText("5 files resolved");
  // Enter goes on with the merge.
  await expect(host.getByRole("button", { name: "Continue Merge" })).toBeFocused();
  const saved = await page.evaluate(async () => {
    const path = "/src/editor/core/backend.ts";
    const { files } = (await import(path)).docBackend();
    return ["a", "b", "c", "d", "e"].map((name) => files.get(`/project/${name}.ts`) as string);
  });
  expect(new Set(saved)).toEqual(new Set(["one\nmine 1\nthree\nfour\nfive\nsix\ntheirs 2\neight\n"]));
});
