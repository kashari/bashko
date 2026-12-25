import { expect, openFromTree, stubDesktop, test } from "./fixtures";

test("File Structure prefers matches inside the caret symbol", async ({ workbench: page }) => {
  await openFromTree(page, "build.gradle.kts");
  await stubDesktop(page);
  await page.evaluate(async () => {
    const range = (start: number, end: number) => ({
      start: { line: start, col: 0 },
      end: { line: end, col: 1 },
    });
    const symbol = (name: string, kind: string, start: number, end: number, children: unknown[] = []) => ({
      name,
      kind,
      range: range(start, end),
      selection_range: range(start, end),
      children,
    });
    window.__ipc.handlers.doc_outline = () => [
      symbol("Container", "class", 0, 11, [
        symbol("current", "method", 2, 7, [symbol("loadChild", "method", 3, 4), symbol("loadSibling", "method", 6, 7)]),
      ]),
      symbol("load", "function", 10, 11),
    ];
    window.__ipc.handlers.lsp_type_hierarchy = () => [];
    const contributionsPath = "/src/workbench/contributions.ts";
    const trackingPath = "/src/features/search/common/tracking.ts";
    const actionsPath = "/src/platform/actions.ts";
    const { maybeEditorService } = await import(/* @vite-ignore */ contributionsPath);
    const path = maybeEditorService()?.activePath();
    if (!path) throw new Error("No active editor path");
    const { useTracking } = await import(/* @vite-ignore */ trackingPath);
    useTracking.setState({ caret: { path, doc: 1, line: 2, col: 5, offset: 20 } });
    const { executeAction } = await import(/* @vite-ignore */ actionsPath);
    await executeAction("navigate.fileStructure");
  });

  const dialog = page.getByRole("dialog", { name: "File Structure" });
  const tree = dialog.getByRole("tree", { name: "Symbols" });
  await expect(tree.getByRole("treeitem", { name: "current", exact: true })).toBeVisible();
  await dialog.getByRole("textbox", { name: "Filter symbols" }).fill("load");
  await expect(tree.getByRole("treeitem", { name: "loadChild", selected: true })).toBeVisible();
  await expect(tree.getByRole("treeitem", { name: "load", exact: true })).toHaveAttribute("aria-selected", "false");
});

test("File Structure auto-enables temporary filters without saving them", async ({ workbench: page }) => {
  await openFromTree(page, "build.gradle.kts");
  await stubDesktop(page);
  await page.evaluate(async () => {
    const optionsPath = "/src/features/search/structure/store.ts";
    const { useStructureOptions } = await import(/* @vite-ignore */ optionsPath);
    useStructureOptions.setState({ showFields: false, showNonPublic: false, showInherited: false, narrowDown: true });
    const range = { start: { line: 0, col: 0 }, end: { line: 1, col: 1 } };
    const symbol = (name: string, kind: string, visibility?: string) => ({
      name,
      kind,
      visibility,
      range,
      selection_range: range,
      children: [],
    });
    window.__ipc.handlers.doc_outline = () => [
      {
        ...symbol("Container", "class"),
        children: [
          symbol("hiddenField", "field"),
          symbol("hiddenMethod", "method", "private"),
          symbol("visible", "method"),
        ],
      },
    ];
    window.__ipc.handlers.lsp_type_hierarchy = () => [];
    const actionsPath = "/src/platform/actions.ts";
    const { executeAction } = await import(/* @vite-ignore */ actionsPath);
    await executeAction("navigate.fileStructure");
  });

  const dialog = page.getByRole("dialog", { name: "File Structure" });
  const filter = dialog.getByRole("textbox", { name: "Filter symbols" });
  const tree = dialog.getByRole("tree", { name: "Symbols" });
  const fields = dialog.getByRole("checkbox", { name: "Show fields" });
  const nonPublic = dialog.getByRole("checkbox", { name: "Show non-public" });
  const readOptions = () =>
    page.evaluate(async () => {
      const path = "/src/features/search/structure/store.ts";
      const { useStructureOptions } = await import(/* @vite-ignore */ path);
      const { showFields, showNonPublic, showInherited } = useStructureOptions.getState();
      return { showFields, showNonPublic, showInherited };
    });

  await expect(fields).not.toBeChecked();
  await expect(nonPublic).not.toBeChecked();
  await filter.fill("hiddenField");
  await expect(fields).toBeChecked();
  await expect(nonPublic).not.toBeChecked();
  await expect(tree.getByRole("treeitem", { name: "hiddenField", selected: true })).toBeVisible();
  expect(await readOptions()).toEqual({ showFields: false, showNonPublic: false, showInherited: false });

  await nonPublic.check();
  expect(await readOptions()).toEqual({ showFields: false, showNonPublic: true, showInherited: false });
  const saved = await page.evaluate(() => localStorage.getItem("openidea.structure.options.v1"));
  await filter.press("End");
  await filter.press("Backspace");
  await expect(filter).toHaveValue("hiddenFiel");
  await expect(fields).not.toBeChecked();
  await expect(nonPublic).toBeChecked();
  await expect(tree.getByRole("treeitem", { name: "hiddenField", exact: true })).toBeHidden();
  expect(await readOptions()).toEqual({ showFields: false, showNonPublic: true, showInherited: false });

  await filter.fill("hiddenField");
  await expect(fields).toBeChecked();
  await fields.uncheck();
  await expect(fields).not.toBeChecked();
  await filter.press("Escape");
  await expect(filter).toHaveValue("");
  await expect(fields).not.toBeChecked();
  await filter.press("Escape");
  await expect(dialog).toBeHidden();
  expect(await readOptions()).toEqual({ showFields: false, showNonPublic: true, showInherited: false });
  expect(await page.evaluate(() => localStorage.getItem("openidea.structure.options.v1"))).toBe(saved);

  await page.evaluate(async () => {
    const path = "/src/platform/actions.ts";
    const { executeAction } = await import(/* @vite-ignore */ path);
    await executeAction("navigate.fileStructure");
  });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("checkbox", { name: "Show fields" })).not.toBeChecked();
  await expect(dialog.getByRole("checkbox", { name: "Show non-public" })).toBeChecked();
  expect(await page.evaluate(() => localStorage.getItem("openidea.structure.options.v1"))).toBe(saved);
});

test("F4 jumps to the filtered File Structure symbol", async ({ workbench: page }) => {
  await openFromTree(page, "build.gradle.kts");
  await stubDesktop(page);
  await page.evaluate(async () => {
    const range = { start: { line: 6, col: 4 }, end: { line: 6, col: 13 } };
    window.__ipc.handlers.doc_outline = () => [
      {
        name: "separate",
        kind: "method",
        range,
        selection_range: range,
        children: [],
      },
    ];
    window.__ipc.handlers.lsp_type_hierarchy = () => [];
    const path = "/src/platform/actions.ts";
    const { executeAction } = await import(/* @vite-ignore */ path);
    await executeAction("navigate.fileStructure");
  });

  const dialog = page.getByRole("dialog", { name: "File Structure" });
  const filter = dialog.getByRole("textbox", { name: "Filter symbols" });
  await filter.fill("separate");
  await expect(dialog.getByRole("treeitem", { name: "separate", selected: true })).toBeVisible();
  await filter.press("F4");
  await expect(dialog).toBeHidden();
  await expect
    .poll(async () =>
      page.evaluate(async () => {
        const path = "/src/features/search/common/tracking.ts";
        const { useTracking } = await import(/* @vite-ignore */ path);
        return useTracking.getState().caret;
      }),
    )
    .toMatchObject({ line: 6, col: 4 });
});
