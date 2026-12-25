import type { Page } from "@playwright/test";
import { expect, openFromTree, test, testWindows } from "./fixtures";

test("opens a file from the project tree and types into it", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  await editor.locator(".cm-content").click();
  await page.keyboard.press("Meta+ArrowDown");
  await page.keyboard.press("Enter");
  await page.keyboard.type("// typed by e2e");
  await expect(editor.locator(".cm-content")).toContainText("// typed by e2e");
  // Undo removes the typing again.
  await page.keyboard.press("Meta+z");
  await expect(editor.locator(".cm-content")).not.toContainText("// typed by e2e");
});

test("typing over a select-all leaves no extra line when the file has no final newline", async ({
  workbench: page,
}) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  await editor.locator(".cm-content").click();
  await page.keyboard.press("Meta+ArrowDown");
  await page.keyboard.press("Backspace");
  await expect(editor.locator(".cm-line").last()).not.toHaveText("");
  await page.keyboard.press("Meta+a");
  await page.keyboard.type("xyz");
  await expect(editor.locator(".cm-line")).toHaveCount(1);
  await expect(editor.locator(".cm-content")).toHaveText("xyz");
});

test("indentation shows the language and current width with room for the keyboard choices", async ({
  workbench: page,
}) => {
  await openFromTree(page, "build.gradle.kts");
  await page.evaluate(async () => {
    const path = "/src/editor/core/controller.ts";
    const { editorController, useEditorStatus } = await import(/* @vite-ignore */ path);
    const active = useEditorStatus.getState().status!.path;
    editorController().manager.get(active)!.setIndent({ tabSize: 3, insertSpaces: true });
  });

  const status = page.getByRole("button", { name: "3 spaces", exact: true });
  await status.click();
  const menu = page.getByRole("menu", { name: "Indentation", exact: true });
  const title = page.getByText("Kotlin Code Style", { exact: true });
  await expect(title).toBeVisible();
  await page.setViewportSize({ width: 500, height: 520 });
  await expect(title).toBeInViewport({ ratio: 1 });
  await expect(title).toHaveCSS("font-size", "13px");
  await expect(title).toHaveCSS("font-weight", "600");
  await expect(menu.getByRole("menuitemcheckbox", { name: "3 spaces", checked: true })).toBeInViewport({ ratio: 1 });
  await expect(menu.getByRole("menuitem", { name: "Configure Indents…" })).toBeInViewport({ ratio: 1 });

  await expect(menu.getByRole("menuitemcheckbox", { name: "2 spaces", checked: false })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(menu).toBeHidden();
  const four = page.getByRole("button", { name: "4 spaces", exact: true });
  await expect(four).toBeVisible();
  await four.click();
  await expect(menu.getByRole("menuitemcheckbox", { name: "4 spaces", checked: true })).toBeVisible();
});

test("Delete edits text after the focused Project tree is remounted", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "README.md");
  const content = editor.locator(".cm-content");
  await content.press("Meta+End");
  await page.keyboard.press("Enter");
  await page.keyboard.insertText("delete probe abc");
  const line = editor.locator(".cm-line", { hasText: "delete probe" });
  await expect(line).toHaveText("delete probe abc");

  const tree = page.getByRole("tree", { name: "Project" });
  await tree.focus();
  await page.evaluate(async () => {
    const keymapModule = "/src/platform/keymap.ts";
    const layoutModule = "/src/workbench/toolwindows/store.ts";
    const { applyKeymapSettings } = await import(/* @vite-ignore */ keymapModule);
    const { moveToolWindow } = await import(/* @vite-ignore */ layoutModule);
    applyKeymapSettings("intellij-windows", {});
    moveToolWindow("project", "right");
  });
  await expect(page.locator('[data-toolwindow="project"]')).toBeVisible();
  await expect(tree).not.toBeFocused();

  await content.press("ArrowLeft");
  await page.keyboard.press("Delete");
  await expect(line).toHaveText("delete probe ab");
  await page.keyboard.press("Backspace");
  await expect(line).toHaveText("delete probe a");
});

test("⌘F opens the find bar and highlights matches; Escape returns to the editor", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  await editor.locator(".cm-content").click();
  await page.keyboard.press("Meta+f");
  const find = page.getByRole("textbox", { name: "Find" });
  await expect(find).toBeFocused();
  await find.fill("Order");
  await expect(editor.locator(".cm-openidea-findMatch").first()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(find).toBeHidden();
  await expect(editor.locator(".cm-content")).toBeFocused();
});

test("Go to Line keeps its label beside the selected coordinates and returns focus to the editor", async ({
  workbench: page,
}) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  const content = editor.locator(".cm-content");
  await content.focus();
  await page.keyboard.press("Meta+l");
  const dialog = page.getByRole("dialog", { name: "Go to Line:Column", exact: true });
  const coordinates = dialog.getByRole("textbox", { name: "Line and column", exact: true });
  await expect(coordinates).toBeFocused();
  await expect(coordinates).toHaveValue("1:1");
  expect(await coordinates.evaluate((el: HTMLInputElement) => [el.selectionStart, el.selectionEnd])).toEqual([0, 3]);

  await page.setViewportSize({ width: 360, height: 500 });
  const label = dialog.getByText("Line and column", { exact: true });
  await expect(label).toBeVisible();
  // Sample both boxes in the same frame while the dialog is opening.
  const { horizontalGap, centerOffset } = await label.or(coordinates).evaluateAll(([label, coordinates]) => {
    const text = label!.getBoundingClientRect();
    const field = coordinates!.getBoundingClientRect();
    return {
      horizontalGap: field.left - text.right,
      centerOffset: Math.abs(text.y + text.height / 2 - field.y - field.height / 2),
    };
  });
  expect(horizontalGap).toBeGreaterThan(0);
  expect(centerOffset).toBeLessThan(2);
  await expect(coordinates).toHaveCSS("font-size", await label.evaluate((el) => getComputedStyle(el).fontSize));

  await coordinates.fill("0:2");
  await expect(coordinates).toHaveAttribute("aria-invalid", "true");
  await expect(dialog.getByRole("button", { name: "OK", exact: true })).toBeDisabled();
  await coordinates.fill("6:8");
  await coordinates.press("Enter");
  await expect(dialog).toBeHidden();
  await expect(content).toBeFocused();
  await page.setViewportSize({ width: 960, height: 600 });
  await expect(page.getByRole("button", { name: "6:8", exact: true })).toBeVisible();
});

test("each file keeps its own find bar, query and caret", async ({ workbench: page }) => {
  const find = page.getByRole("textbox", { name: "Find" });
  const caret = page.getByRole("button", { name: /^\d+:\d+/ });
  const tab = (name: string) => page.getByRole("tablist", { name: "Editor tabs" }).getByRole("tab", { name });

  const a = await openFromTree(page, "build.gradle.kts");
  await a.locator(".cm-content").click();
  await page.keyboard.press("Meta+f");
  await find.fill("Order");
  await expect(caret).toHaveText(/\(5 chars\)/);
  const caretA = await caret.textContent();

  // Another file has no bar until ⌘F; opening one starts from the last search without moving the caret.
  const b = await openFromTree(page, "settings.gradle.kts");
  await expect(find).toBeHidden();
  await b.locator(".cm-line", { hasText: "@PostMapping" }).click();
  const caretB = await caret.textContent();
  await page.keyboard.press("Meta+f");
  await expect(find).toHaveValue("Order");
  await expect(caret).toHaveText(caretB!);
  await find.fill("status");
  await expect(caret).toHaveText(/\(6 chars\)/);
  const caretB2 = await caret.textContent();

  // A third file starts from the latest search.
  await openFromTree(page, "README.md");
  await expect(find).toBeHidden();
  await page.keyboard.press("Meta+f");
  await expect(find).toHaveValue("status");

  // Switching back shows each file's own query, caret untouched.
  await tab("build.gradle.kts").click();
  await expect(find).toHaveValue("Order");
  await expect(caret).toHaveText(caretA!);
  await tab("settings.gradle.kts").click();
  await expect(find).toHaveValue("status");
  await expect(caret).toHaveText(caretB2!);
  await find.press("Escape");
  await expect(find).toBeHidden();
  await tab("build.gradle.kts").click();
  await expect(find).toHaveValue("Order");
});

test("opening several files creates tabs and ⌘W closes the active one", async ({ workbench: page }) => {
  await openFromTree(page, "build.gradle.kts");
  await openFromTree(page, "settings.gradle.kts");
  const tabs = page.getByRole("tablist", { name: "Editor tabs" }).getByRole("tab");
  await expect(tabs).toHaveCount(2);
  await page.locator(".cm-editor .cm-content").first().click();
  await page.keyboard.press("Meta+w");
  await expect(tabs).toHaveCount(1);
  await expect(tabs.first()).toHaveText(/build\.gradle\.kts/);
});

test("breadcrumbs follow the caret into the symbol under it", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  const status = page.getByRole("navigation", { name: "Breadcrumbs", exact: true });
  const code = page.getByRole("navigation", { name: "Code breadcrumbs" });
  await editor.locator(".cm-line", { hasText: "service.find(status" }).click();
  await expect(status).toContainText("list()");
  await expect(code).toContainText("OrderController");
  await expect(code).toContainText("list()");
  // Typing inside the method keeps its crumb.
  await page.keyboard.press("Home");
  await page.keyboard.type("checked ");
  await expect(code).toContainText("list()");
  await editor.locator(".cm-line", { hasText: "return order.toDto()" }).click();
  await expect(code).toContainText("create()");
  await expect(code).not.toContainText("list()");
  await expect(status).toContainText("create()");
  // ⌘↑ opens the navigation bar at the caret's symbol.
  await page.keyboard.press("Meta+ArrowUp");
  const bar = page.getByRole("toolbar", { name: "Navigation bar" });
  await expect(bar).toContainText("create()");
  await page.keyboard.press("Escape");
  await expect(bar).toBeHidden();
});

test("narrow breadcrumb bars keep the current symbol visible and allow opening earlier crumbs", async ({
  workbench: page,
}) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  const path = page.getByRole("navigation", { name: "Breadcrumbs", exact: true });
  const code = page.getByRole("navigation", { name: "Code breadcrumbs" });
  await editor.locator(".cm-line", { hasText: "service.find(status" }).click();
  await expect(code).toContainText("list()");

  await page.evaluate(async () => {
    const documentModule = "/src/editor/core/model/document.ts";
    const editorModule = "/src/editor/core/controller.ts";
    const projectModule = "/src/platform/project.ts";
    const schemaModule = "/src/features/settings/model/schema.ts";
    const [{ useOutline }, { useEditorStatus }, { useProject }, { DEFAULT_SETTINGS }] = await Promise.all([
      import(/* @vite-ignore */ documentModule),
      import(/* @vite-ignore */ editorModule),
      import(/* @vite-ignore */ projectModule),
      import(/* @vite-ignore */ schemaModule),
    ]);
    const base = useProject.getState().settings ?? DEFAULT_SETTINGS;
    useProject.setState({ settings: { ...base, editor: { ...base.editor, fontSize: 17 } } });
    const activePath = useEditorStatus.getState().status.path;
    let outline = useOutline.getState()[activePath];
    for (const name of ["OrderProcessingStrategies", "SalesApplicationRouting", "CheckoutWorkspaceConfiguration"]) {
      outline = [{ ...outline[0], name, detail: null, children: outline }];
    }
    useOutline.setState({ [activePath]: outline });
  });

  await page.setViewportSize({ width: 620, height: 620 });
  const fullyInBar = (bar: typeof path, label: string) =>
    bar.evaluate((nav, text) => {
      const crumb = [...nav.querySelectorAll("button")].find((button) => button.textContent === text);
      if (!crumb) return false;
      const { left, right } = nav.getBoundingClientRect();
      const rect = crumb.getBoundingClientRect();
      return rect.width > 0 && rect.left >= left - 1 && rect.right <= right + 1;
    }, label);
  for (const bar of [path, code]) {
    await expect.poll(() => fullyInBar(bar, "list()")).toBe(true);
    await expect(bar.locator('[aria-current="location"]')).toHaveText("list()");
  }
  await expect(code.locator('[aria-current="location"]')).toHaveCSS("font-size", "17px");
  await code.hover();
  await page.mouse.wheel(0, -1200);
  await expect.poll(() => fullyInBar(code, "CheckoutWorkspaceConfiguration")).toBe(true);

  const current = path.locator('[aria-current="location"]');
  await current.focus();
  await current.press("Home");
  const project = path.getByRole("button", { name: /acme-api/ }).first();
  await expect(project).toBeFocused();
  await expect.poll(() => fullyInBar(path, "acme-api")).toBe(true);
  await project.press("ArrowDown");
  await expect(page.getByRole("listbox", { name: "acme-api" })).toBeVisible();
});

/** What the in-memory backend has saved for `path`. */
const saved = (page: Page, path: string) =>
  page.evaluate(async (path) => {
    const backendModule = "/src/editor/core/backend.ts";
    const { docBackend } = await import(/* @vite-ignore */ backendModule);
    return (docBackend() as { files: Map<string, string> }).files.get(path) ?? null;
  }, path);

test("an edit marks the tab modified and ⌘S saves it", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  // The only tab; its modified dot sits next to its close button.
  const tabs = page.getByRole("tablist", { name: "Editor tabs" });
  await expect(tabs.getByLabel("Modified")).toHaveCount(0);
  await editor.locator(".cm-line", { hasText: "return order.toDto()" }).click();
  await page.keyboard.press("End");
  await page.keyboard.press("Enter");
  await page.keyboard.type("// saved by e2e");
  await expect(tabs.getByLabel("Modified")).toHaveCount(1);
  expect(await saved(page, "/dev/acme-api/build.gradle.kts")).toBeNull();
  await page.keyboard.press("Meta+s");
  await expect(tabs.getByLabel("Modified")).toHaveCount(0);
  expect(await saved(page, "/dev/acme-api/build.gradle.kts")).toContain("// saved by e2e");
});

test("⌘R replaces every match in the file", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  await editor.locator(".cm-content").click();
  await page.keyboard.press("Meta+r");
  const bar = page.getByRole("search", { name: "Replace in file" });
  await bar.getByRole("textbox", { name: "Find" }).fill("OrderDto");
  await bar.getByRole("textbox", { name: "Replace" }).fill("OrderView");
  await bar.getByRole("button", { name: "Replace All" }).click();
  const content = editor.locator(".cm-content");
  await expect(content).not.toContainText("OrderDto");
  await expect(editor.locator(".cm-line", { hasText: "OrderView" })).toHaveCount(2);
  // One undo step takes the whole replacement back.
  await content.click();
  await page.keyboard.press("Meta+z");
  await expect(editor.locator(".cm-line", { hasText: "OrderDto" })).toHaveCount(2);
});

test("the inline find and replace fields share a column that grows with the editor", async ({ workbench: page }) => {
  await page.setViewportSize({ width: 1120, height: 760 });
  const editor = await openFromTree(page, "build.gradle.kts");
  await editor.locator(".cm-content").click();
  await page.keyboard.press("Meta+r");
  const bar = page.getByRole("search", { name: "Replace in file" });
  const find = bar.getByRole("textbox", { name: "Find" });
  const replace = bar.getByRole("textbox", { name: "Replace" });
  const more = bar.getByRole("button", { name: "More", exact: true });
  const close = bar.getByRole("button", { name: "Close", exact: true });
  await find.fill("OrderDto");
  await replace.fill("OrderView");

  const column = () =>
    bar.evaluate((panel) => {
      const [find, replace] = panel.querySelectorAll("textarea");
      const findField = find!.parentElement!.getBoundingClientRect();
      const replaceField = replace!.parentElement!.getBoundingClientRect();
      return {
        left: findField.left,
        width: findField.width,
        replaceLeft: replaceField.left,
        replaceWidth: replaceField.width,
      };
    });
  const initial = await column();
  expect(initial.left).toBeCloseTo(initial.replaceLeft);
  expect(initial.width).toBeCloseTo(initial.replaceWidth);

  for (const width of [1120, 1480]) {
    await page.setViewportSize({ width, height: 760 });
    const [moreBox, closeBox] = await Promise.all([more.boundingBox(), close.boundingBox()]);
    expect(closeBox!.y).toBeCloseTo(moreBox!.y);
    expect(closeBox!.x).toBeGreaterThanOrEqual(moreBox!.x + moreBox!.width);
    expect(closeBox!.x).toBeLessThanOrEqual(moreBox!.x + moreBox!.width + 4);
  }
  await expect.poll(async () => (await column()).width).toBeGreaterThan(initial.width + 60);
  await close.click();
  await expect(bar).toBeHidden();
});

test("the inline find and replace controls stay inside a narrow editor pane", async ({ workbench: page }) => {
  await page.setViewportSize({ width: 1120, height: 760 });
  const editor = await openFromTree(page, "build.gradle.kts");
  await editor.locator(".cm-content").click();
  await page.keyboard.press("Meta+r");
  const bar = page.getByRole("search", { name: "Replace in file" });
  const find = bar.getByRole("textbox", { name: "Find" });
  const replace = bar.getByRole("textbox", { name: "Replace" });
  const next = bar.getByRole("button", { name: /Next Occurrence/ });
  await find.fill("OrderDto");
  await find.press("Tab");
  await expect(replace).toBeFocused();
  await replace.fill("OrderView");
  const navigationIsBelowFind = async () => {
    const [input, button] = await Promise.all([find.boundingBox(), next.boundingBox()]);
    return !!input && !!button && button.y >= input.y + input.height;
  };
  const controlsFit = () =>
    bar.evaluate((panel) => {
      const bounds = panel.getBoundingClientRect();
      return [...panel.querySelectorAll("button, textarea")].every((element) => {
        const control = element.getBoundingClientRect();
        return control.width > 0 && control.left >= bounds.left && control.right <= bounds.right;
      });
    });
  await expect.poll(navigationIsBelowFind).toBe(false);

  await page.setViewportSize({ width: 590, height: 760 });
  await expect.poll(controlsFit).toBe(true);
  await expect.poll(navigationIsBelowFind).toBe(true);
  await page.setViewportSize({ width: 495, height: 760 });
  await expect.poll(controlsFit).toBe(true);
  const close = bar.getByRole("button", { name: "Close", exact: true });
  const more = bar.getByRole("button", { name: "More", exact: true });
  const [moreBox, closeBox] = await Promise.all([more.boundingBox(), close.boundingBox()]);
  expect(closeBox!.y).toBeCloseTo(moreBox!.y);
  expect(closeBox!.x).toBeGreaterThanOrEqual(moreBox!.x + moreBox!.width);
  expect(closeBox!.x).toBeLessThanOrEqual(moreBox!.x + moreBox!.width + 4);
  await expect(find).toHaveValue("OrderDto");
  await expect(replace).toHaveValue("OrderView");
  await next.click();
  await expect(bar.getByText(/^[12]\/2$/)).toBeVisible();
  await bar.getByRole("button", { name: "Replace All" }).click();
  await expect(editor.locator(".cm-line", { hasText: "OrderView" })).toHaveCount(2);
  await close.click();
  await expect(bar).toBeHidden();
});

test("the bookmark gutter collapses when empty and scales numbered bookmarks with editor zoom", async ({
  workbench: page,
}) => {
  const editor = await openFromTree(page, "README.md");
  const column = editor.locator(".cm-gutter.cm-openidea-bookmarks");
  const width = () => column.evaluate((el) => el.getBoundingClientRect().width);
  await expect.poll(width).toBe(0);

  await editor.locator(".cm-content").click();
  await page.keyboard.press("F3");
  await expect(column.locator(".cm-openidea-bookmark")).toBeVisible();
  const plainWidth = await width();
  expect(plainWidth).toBeGreaterThan(0);

  await page.keyboard.press("Control+Shift+1");
  const marker = column.locator(".cm-openidea-bookmarkMnemonic");
  await expect(marker).toHaveText("1");
  const checkSize = async (size: number) => {
    await expect(marker).toHaveCSS("width", `${size}px`);
    await expect(marker).toHaveCSS("height", `${size}px`);
    await expect(marker).toHaveCSS("font-size", `${size * 0.75}px`);
    await expect(marker).toHaveCSS(
      "font-family",
      await editor.locator(".cm-content").evaluate((el) => getComputedStyle(el).fontFamily),
    );
  };
  await checkSize(14);
  expect(await width()).toBe(plainWidth);
  await page.evaluate(async () => {
    const path = "/src/platform/actions.ts";
    const { executeAction } = await import(/* @vite-ignore */ path);
    for (let i = 0; i < 4; i++) await executeAction("editor.increaseFontSize");
  });
  await checkSize(18);
  expect(await width()).toBe(plainWidth + 4);

  await page.keyboard.press("Control+Shift+1");
  await expect.poll(width).toBe(0);
});

test("single-line selection stays on its own row when font glyphs exceed line height", async ({ workbench: page }) => {
  await page.evaluate(async () => {
    const projectModule = "/src/platform/project.ts";
    const schemaModule = "/src/features/settings/model/schema.ts";
    const [{ useProject }, { DEFAULT_SETTINGS }] = await Promise.all([
      import(/* @vite-ignore */ projectModule),
      import(/* @vite-ignore */ schemaModule),
    ]);
    const base = useProject.getState().settings ?? DEFAULT_SETTINGS;
    useProject.setState({
      settings: { ...base, editor: { ...base.editor, fontSize: 20, lineHeight: 22 } },
    });
    await document.fonts.ready;
  });

  const editor = await openFromTree(page, "README.md");
  const content = editor.locator(".cm-content");
  await content.click();
  await page.keyboard.press("Meta+a");
  await page.keyboard.insertText("- Build desktop bundle\n- Run integration suite\n---");

  const targetLine = editor.locator(".cm-line", { hasText: "Run integration suite" });
  await expect(targetLine).toBeVisible();
  await targetLine.dblclick();

  const sel = editor.locator(".cm-openidea-selectionLayer .cm-selectionBackground");
  await expect(sel).toHaveCount(1);
  const [lineBox, selBox] = await Promise.all([targetLine.boundingBox(), sel.boundingBox()]);
  expect(lineBox).not.toBeNull();
  expect(selBox).not.toBeNull();
  expect(Math.abs(selBox!.y - lineBox!.y)).toBeLessThanOrEqual(1);
  expect(Math.abs(selBox!.height - lineBox!.height)).toBeLessThanOrEqual(1);
});

test("find and occurrence highlights stay on their own row when font glyphs exceed line height", async ({
  workbench: page,
}) => {
  await page.evaluate(async () => {
    const projectModule = "/src/platform/project.ts";
    const schemaModule = "/src/features/settings/model/schema.ts";
    const [{ useProject }, { DEFAULT_SETTINGS }] = await Promise.all([
      import(/* @vite-ignore */ projectModule),
      import(/* @vite-ignore */ schemaModule),
    ]);
    const base = useProject.getState().settings ?? DEFAULT_SETTINGS;
    useProject.setState({
      settings: { ...base, editor: { ...base.editor, fontSize: 18, lineHeight: 18 } },
    });
    const root = document.documentElement.style;
    root.setProperty("--bg-editor", "#ffffff");
    root.setProperty("--bg-current-line", "#ffffff");
    root.setProperty("--bg-identifier-under-caret", "#cc0000");
    root.setProperty("--bg-search-match", "#cc00cc");
    root.setProperty("--bg-search-match-current", "#cc8800");
    await document.fonts.ready;
  });

  const editor = await openFromTree(page, "README.md");
  const content = editor.locator(".cm-content");
  await content.click();
  await page.keyboard.press("Meta+a");
  await page.keyboard.insertText(
    ["            ", "description", "            ", "description", "            "].join("\n"),
  );

  const lines = editor.locator(".cm-line");
  await expect(lines).toHaveCount(5);

  const blankRowsAreUnpainted = async () => {
    const [editorBox, b0, b2, b4, matchBox] = await Promise.all([
      editor.boundingBox(),
      lines.nth(0).boundingBox(),
      lines.nth(2).boundingBox(),
      lines.nth(4).boundingBox(),
      lines.nth(1).boundingBox(),
    ]);
    const png = await editor.screenshot();
    const base64 = png.toString("base64");
    return page.evaluate(
      async ({ base64, editorBox, blanks, probeX }) => {
        const img = new Image();
        img.src = `data:image/png;base64,${base64}`;
        await img.decode();
        const scale = img.width / editorBox!.width;
        const canvas = document.createElement("canvas");
        canvas.width = img.width;
        canvas.height = img.height;
        const ctx = canvas.getContext("2d")!;
        ctx.drawImage(img, 0, 0);
        const x = Math.round((probeX - editorBox!.x) * scale);
        for (const row of blanks) {
          const yStart = Math.ceil((row!.y - editorBox!.y) * scale) + 1;
          const yEnd = Math.floor((row!.y + row!.height - editorBox!.y) * scale) - 1;
          for (let y = yStart; y <= yEnd; y++) {
            const [r, g, b] = ctx.getImageData(x, y, 1, 1).data;
            if (r !== 255 || g !== 255 || b !== 255) return { ok: false, x, y, rgb: [r, g, b] };
          }
        }
        return { ok: true };
      },
      { base64, editorBox, blanks: [b0, b2, b4], probeX: matchBox!.x + 30 },
    );
  };

  // Selection match on line 4 (`description`) when line 2 is selected.
  await lines.nth(1).dblclick();
  await expect(editor.locator(".cm-selectionMatch")).toHaveCount(1);
  expect(await blankRowsAreUnpainted()).toEqual({ ok: true });

  // Find matches: line 2 is `.cm-openidea-findMatch-current` (with 1px frame), line 4 is `.cm-openidea-findMatch`.
  await page.keyboard.press("Meta+f");
  const find = page.getByRole("textbox", { name: "Find" });
  await expect(find).toBeFocused();
  await find.fill("description");
  await expect(editor.locator(".cm-openidea-findMatch-current")).toHaveCount(1);
  await expect(editor.locator(".cm-openidea-findMatch")).toHaveCount(2);
  expect(await blankRowsAreUnpainted()).toEqual({ ok: true });
});

test("vertical tabs leave a narrow editor group most of its width", async ({ workbench: page }) => {
  await page.setViewportSize({ width: 900, height: 600 });
  await openFromTree(page, "settings.gradle.kts");
  await page.evaluate(async () => {
    const projectModule = "/src/platform/project.ts";
    const schemaModule = "/src/features/settings/model/schema.ts";
    const controllerModule = "/src/editor/core/controller.ts";
    const [{ useProject }, { DEFAULT_SETTINGS }, { editorController, useTabs }] = await Promise.all([
      import(/* @vite-ignore */ projectModule),
      import(/* @vite-ignore */ schemaModule),
      import(/* @vite-ignore */ controllerModule),
    ]);
    const base = useProject.getState().settings ?? DEFAULT_SETTINGS;
    useProject.setState({
      settings: { ...base, editor: { ...base.editor, tabs: { ...base.editor.tabs, placement: "left" } } },
    });
    editorController().split(useTabs.getState().activePane, "row");
  });

  const panes = page.locator("[data-pane-id]");
  await expect(panes).toHaveCount(2);
  for (const pane of await panes.all()) {
    const strip = pane.getByRole("tablist", { name: "Editor tabs" });
    await expect(strip).toHaveAttribute("aria-orientation", "vertical");
    const [paneBox, contentBox] = await Promise.all([pane.boundingBox(), pane.getByRole("tabpanel").boundingBox()]);
    expect(contentBox!.width).toBeGreaterThanOrEqual(paneBox!.width * 0.6 - 1);
  }
});

test("vertical editor tabs are as tall as horizontal ones and packed closely", async ({ workbench: page }) => {
  await openFromTree(page, "settings.gradle.kts");
  await openFromTree(page, "README.md");
  const strip = page.getByRole("tablist", { name: "Editor tabs" });
  const horizontal = (await strip.getByRole("tab").first().boundingBox())!.height;
  await page.evaluate(async () => {
    const projectModule = "/src/platform/project.ts";
    const schemaModule = "/src/features/settings/model/schema.ts";
    const [{ useProject }, { DEFAULT_SETTINGS }] = await Promise.all([
      import(/* @vite-ignore */ projectModule),
      import(/* @vite-ignore */ schemaModule),
    ]);
    const base = useProject.getState().settings ?? DEFAULT_SETTINGS;
    useProject.setState({
      settings: { ...base, editor: { ...base.editor, tabs: { ...base.editor.tabs, placement: "left" } } },
    });
  });
  await expect(strip).toHaveAttribute("aria-orientation", "vertical");
  const [first, second] = await Promise.all([0, 1].map((i) => strip.getByRole("tab").nth(i).boundingBox()));
  expect(first!.height).toBeCloseTo(horizontal, 0);
  expect(second!.y - first!.y - first!.height).toBeCloseTo(2, 0);
});

test("dragging the vertical tab column's edge resizes it and the width is kept", async ({ workbench: page }) => {
  await openFromTree(page, "settings.gradle.kts");
  const placeLeft = () =>
    page.evaluate(async () => {
      const projectModule = "/src/platform/project.ts";
      const schemaModule = "/src/features/settings/model/schema.ts";
      const [{ useProject }, { DEFAULT_SETTINGS }] = await Promise.all([
        import(/* @vite-ignore */ projectModule),
        import(/* @vite-ignore */ schemaModule),
      ]);
      const base = useProject.getState().settings ?? DEFAULT_SETTINGS;
      useProject.setState({
        settings: { ...base, editor: { ...base.editor, tabs: { ...base.editor.tabs, placement: "left" } } },
      });
    });
  await placeLeft();

  const strip = page.getByRole("tablist", { name: "Editor tabs" });
  const handle = page.getByRole("separator", { name: "Resize editor tabs" });
  const before = (await strip.boundingBox())!.width;
  const box = (await handle.boundingBox())!;
  await page.mouse.move(box.x, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x - 60, box.y + box.height / 2, { steps: 5 });
  await page.mouse.up();
  await expect.poll(async () => (await strip.boundingBox())!.width).toBeLessThan(before - 40);
  const narrowed = (await strip.boundingBox())!.width;

  // The next session starts with the dragged width.
  await page.reload();
  await openFromTree(page, "settings.gradle.kts");
  await placeLeft();
  await expect.poll(async () => Math.round((await strip.boundingBox())!.width)).toBe(Math.round(narrowed));
});

test("Select Line at Caret extends an existing selection on each invocation", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "README.md");
  await expect(editor.locator(".cm-content")).toBeVisible();
  const selections = await editor.locator(".cm-content").evaluate(async (element) => {
    const { executeAction } = await import("/src/platform/actions.ts" as string);
    const view = (
      element as HTMLElement & {
        cmTile: {
          view: {
            dispatch: (transaction: object) => void;
            focus: () => void;
            state: { doc: { length: number }; selection: { main: { anchor: number; head: number } } };
          };
        };
      }
    ).cmTile.view;
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: "first\nsecond\nthird\nfourth\nfifth" },
      selection: { anchor: 8, head: 12 },
    });
    view.focus();
    const ranges: Array<{ anchor: number; head: number }> = [];
    for (let i = 0; i < 3; i++) {
      if (!(await executeAction("editor.selectLine"))) throw new Error("editor.selectLine did not run");
      const { anchor, head } = view.state.selection.main;
      ranges.push({ anchor, head });
    }
    return ranges;
  });
  expect(selections).toEqual([
    { anchor: 6, head: 13 },
    { anchor: 6, head: 19 },
    { anchor: 6, head: 26 },
  ]);
});

test("Cut Line Backward cuts from the previous line start to the primary caret", async ({ workbench: page }) => {
  const path = "/dev/acme-api/cut-backward.ts";
  await page.evaluate(async (filePath) => {
    const backendModule = "/src/editor/core/backend.ts";
    const servicesModule = "/src/workbench/contributions.ts";
    const [{ docBackend }, { editorService }] = await Promise.all([
      import(/* @vite-ignore */ backendModule),
      import(/* @vite-ignore */ servicesModule),
    ]);
    docBackend().files.set(filePath, "first\nsecond\nthird");
    await editorService().openFile(filePath);
  }, path);

  const editor = page.locator('.cm-editor[data-language="TypeScript"]').last();
  await expect(editor.locator(".cm-content")).toBeVisible();
  await page.evaluate(async () => {
    const actionsModule = "/src/platform/actions.ts";
    const { executeAction } = await import(/* @vite-ignore */ actionsModule);
    const content = document.querySelector(".cm-editor .cm-content") as HTMLElement & {
      cmTile: { view: { dispatch: (transaction: object) => void; focus: () => void } };
    };
    content.cmTile.view.dispatch({ selection: { anchor: 15 } });
    content.cmTile.view.focus();
    await executeAction("code.cutLineBackward");
  });
  await expect(editor.locator(".cm-line")).toHaveText(["first", "ird"]);
  const history = await page.evaluate(async () => {
    const historyModule = "/src/editor/core/clipboardHistory.ts";
    const { clipboardHistory } = await import(/* @vite-ignore */ historyModule);
    return clipboardHistory().map((entry: { text: string }) => entry.text);
  });
  expect(history[0]).toBe("second\nth");
});

test("drags selected text to move it, and copies it with Option held", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  const content = editor.locator(".cm-content");
  /** Sets the document and selection, and returns the client point of each requested position. */
  const prepare = (doc: string, from: number, to: number, points: number[]) =>
    content.evaluate(
      async (el, { doc, from, to, points }) => {
        const viewModule = "/node_modules/.vite/deps/@codemirror_view.js";
        const { EditorView } = await import(/* @vite-ignore */ viewModule);
        const view = EditorView.findFromDOM(el as HTMLElement)!;
        view.dispatch({
          changes: { from: 0, to: view.state.doc.length, insert: doc },
          selection: { anchor: from, head: to },
        });
        view.focus();
        return points.map((p) => {
          const c = view.coordsAtPos(p, 1)!;
          return { x: c.left + 1, y: (c.top + c.bottom) / 2 };
        });
      },
      { doc, from, to, points },
    );
  const docText = () =>
    content.evaluate(async (el) => {
      const viewModule = "/node_modules/.vite/deps/@codemirror_view.js";
      const { EditorView } = await import(/* @vite-ignore */ viewModule);
      return EditorView.findFromDOM(el as HTMLElement)!.state.doc.toString();
    });
  const drag = async (from: { x: number; y: number }, to: { x: number; y: number }, copy = false) => {
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(from.x + 10, from.y + 2, { steps: 2 });
    // Option is pressed once the drag is under way: Option+press itself starts a column selection.
    if (copy) await page.keyboard.down("Alt");
    await page.mouse.move(to.x, to.y, { steps: 4 });
    // The cursor follows the drop: the plain arrow while it moves, `copy` with the modifier.
    await expect
      .poll(() => page.evaluate(() => getComputedStyle(document.documentElement).cursor))
      .toBe(copy ? "copy" : "default");
    await expect(editor.locator(".cm-openidea-textDropLayer .cm-dropCursor")).toHaveCount(1);
    await page.mouse.up();
    if (copy) await page.keyboard.up("Alt");
  };

  // "alpha" (0–5) dragged to the start of the third line.
  let [grab, target] = await prepare("alpha beta\ngamma\ndelta", 0, 5, [2, 17]);
  await drag(grab!, target!);
  await expect.poll(docText).toBe(" beta\ngamma\nalphadelta");
  await expect(editor.locator(".cm-openidea-textDropLayer .cm-dropCursor")).toHaveCount(0);

  // With Option held, the text is copied instead.
  [grab, target] = await prepare("alpha beta\ngamma\ndelta", 0, 5, [2, 17]);
  await drag(grab!, target!, true);
  await expect.poll(docText).toBe("alpha beta\ngamma\nalphadelta");

  // A click on the selection without dragging places the caret there.
  [grab] = await prepare("alpha beta", 0, 5, [2]);
  await page.mouse.click(grab!.x, grab!.y);
  await expect.poll(docText).toBe("alpha beta");
  await page.keyboard.type("X");
  await expect.poll(docText).toBe("alXpha beta");
});

testWindows("Ctrl held from the press drags a copy, as in VS Code", async ({ workbench: page }) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  const content = editor.locator(".cm-content");
  const [grab, target] = (await content.evaluate(async (el) => {
    const viewModule = "/node_modules/.vite/deps/@codemirror_view.js";
    const { EditorView } = await import(/* @vite-ignore */ viewModule);
    const view = EditorView.findFromDOM(el as HTMLElement)!;
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: "alpha beta\ngamma\ndelta" } });
    view.dispatch({ selection: { anchor: 0, head: 5 } });
    view.focus();
    return [2, 17].map((p) => {
      const c = view.coordsAtPos(p, 1)!;
      return { x: c.left + 1, y: (c.top + c.bottom) / 2 };
    });
  })) as [{ x: number; y: number }, { x: number; y: number }];
  await page.keyboard.down("Control");
  await page.mouse.move(grab.x, grab.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 4 });
  // Ctrl held from the press: the cursor is `copy` for the whole drag.
  await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).cursor)).toBe("copy");
  await expect(editor.locator(".cm-openidea-textDropLayer .cm-dropCursor")).toHaveCount(1);
  await page.mouse.up();
  await page.keyboard.up("Control");
  await expect
    .poll(() =>
      content.evaluate(async (el) => {
        const viewModule = "/node_modules/.vite/deps/@codemirror_view.js";
        const { EditorView } = await import(/* @vite-ignore */ viewModule);
        return EditorView.findFromDOM(el as HTMLElement)!.state.doc.toString();
      }),
    )
    .toBe("alpha beta\ngamma\nalphadelta");
});
