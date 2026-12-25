import { expect, test } from "./fixtures";

test("the empty LightEdit window keeps its file actions at the same readable size", async ({ workbench: page }) => {
  await page.setViewportSize({ width: 400, height: 360 });
  await page.evaluate(async () => {
    const path = "/src/platform/project.ts";
    const { useProject } = await import(/* @vite-ignore */ path);
    useProject.setState({ project: null, lightEdit: true });
  });
  const hints = page.locator("[data-editor-area] dl");
  await expect(hints).toHaveCSS("font-size", "16px");
  await expect(hints.locator("dt")).toHaveText(["New File", "Open File", "Drop files here to open them"]);
  await expect(hints.getByRole("button", { name: "Open File", exact: true })).toBeInViewport({ ratio: 1 });
});
