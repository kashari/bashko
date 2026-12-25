import { expect, test } from "./fixtures";

test("⌘1 focuses, hides and re-shows the Project tool window", async ({ workbench: page }) => {
  const project = page.getByRole("region", { name: "Project" });
  await page.keyboard.press("Meta+1");
  await expect(page.getByRole("tree", { name: "Project" })).toBeFocused();
  await page.keyboard.press("Meta+1");
  await expect(project).toBeHidden();
  await page.keyboard.press("Meta+1");
  await expect(project).toBeVisible();
});

test("a tool window resize keeps its cursor over other controls until release", async ({ workbench: page }) => {
  const gap = page.locator('[data-gap="left"]');
  const box = (await gap.boundingBox())!;
  const hide = page.getByRole("region", { name: "Project" }).getByRole("button", { name: "Hide", exact: true });
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  const x = box.x + 80;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y, { steps: 4 });
  const hitCursor = () =>
    page.evaluate(({ x, y }) => getComputedStyle(document.elementFromPoint(x, y)!).cursor, { x, y });
  await expect.poll(hitCursor).toBe("col-resize");
  await expect(page.locator("[data-drag-cursor-surface]")).toHaveCount(1);
  await page.mouse.up();
  await expect(page.locator("[data-drag-cursor-surface]")).toHaveCount(0);
  await expect(hide).toHaveCSS("cursor", "default");
});

test("Maximize Active View toggles both split editors and tool windows from one shortcut", async ({
  workbench: page,
}) => {
  // Open two files and split the editor so we have both visible tool windows and split panes.
  await page.getByRole("tree", { name: "Project" }).getByRole("treeitem", { name: "App.tsx", exact: true }).dblclick();
  await page
    .getByRole("tree", { name: "Project" })
    .getByRole("treeitem", { name: "build.gradle.kts", exact: true })
    .dblclick();
  await page.keyboard.press("Meta+\\");
  const panes = page.locator("[data-pane-id]");
  await expect(panes).toHaveCount(2);

  // Bind ⌘D to Maximize Active View through Settings › Keymap.
  await page.keyboard.press("Meta+,");
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await expect(settings).toBeVisible();
  await settings.getByRole("treeitem", { name: "Keymap", exact: true }).click();
  await settings.getByRole("textbox", { name: "Search actions", exact: true }).fill("Maximize Active View");
  const row = settings
    .getByRole("tree", { name: "Actions" })
    .getByRole("treeitem", { name: /Maximize Active View/ })
    .first();
  await expect(row).toBeVisible();
  await row.click();
  await settings.getByRole("button", { name: "Add Keyboard Shortcut", exact: true }).click();
  const recorder = page.getByRole("dialog", { name: "Keyboard Shortcut: Maximize Active View", exact: true });
  await expect(recorder).toBeVisible();
  await recorder.getByRole("textbox", { name: "First stroke" }).click();
  await page.keyboard.press("Meta+d");
  await recorder.getByRole("button", { name: "OK", exact: true }).click();
  // Resolve conflicts dialog (Meta+D is Duplicate Line by default).
  const remove = page.getByRole("button", { name: "Remove", exact: true });
  await expect(remove).toBeVisible();
  await remove.click();
  await settings.getByRole("button", { name: "OK", exact: true }).click();
  await expect(settings).toBeHidden();

  // Activate Project first so restoring the layout could replay its earlier focus request.
  await page.keyboard.press("Meta+1");
  await expect(page.getByRole("tree", { name: "Project" })).toBeFocused();
  const editor = panes.nth(0).locator(".cm-content");
  await editor.click();
  const initialFirstWidth = (await panes.nth(0).boundingBox())!.width;
  const initialSecondWidth = (await panes.nth(1).boundingBox())!.width;

  // A third ⌘D must maximize the same pane without another click.
  for (let cycle = 0; cycle < 2; cycle++) {
    await page.keyboard.press("Meta+d");
    await expect(page.getByRole("region", { name: "Project" })).toBeHidden();
    await expect.poll(async () => Math.round((await panes.nth(1).boundingBox())!.width)).toBeLessThanOrEqual(125);
    expect((await panes.nth(0).boundingBox())!.width).toBeGreaterThan(initialFirstWidth + 200);

    await page.keyboard.press("Meta+d");
    await expect(page.getByRole("region", { name: "Project" })).toBeVisible();
    await expect
      .poll(async () => Math.abs((await panes.nth(1).boundingBox())!.width - initialSecondWidth))
      .toBeLessThan(20);
    // Tool windows take focus a frame after they appear.
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await expect(editor).toBeFocused();
  }

  // In a tool window, ⌘D maximizes and restores that tool window.
  await page.getByRole("tree", { name: "Project" }).click();
  await page.keyboard.press("Meta+d");
  await expect(page.locator("[data-editor-area]")).toBeHidden();
  await page.keyboard.press("Meta+d");
  await expect(page.locator("[data-editor-area]")).toBeVisible();
});
