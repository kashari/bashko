import { expect, openFromTree, test } from "./fixtures";

test("Use small font for labels shrinks the editor tab titles to the small UI font", async ({ workbench: page }) => {
  await openFromTree(page, "README.md");
  const setSmallLabels = (smallLabels: boolean) =>
    page.evaluate(async (smallLabels) => {
      const projectModule = "/src/platform/project.ts";
      const { useProject } = await import(/* @vite-ignore */ projectModule);
      const { settings } = useProject.getState();
      const tabs = { ...settings?.editor?.tabs, smallLabels };
      useProject.setState({ settings: { ...settings, editor: { ...settings?.editor, tabs } } });
    }, smallLabels);
  const tab = page.getByRole("tablist", { name: "Editor tabs" }).getByRole("tab", { name: "README.md", exact: true });
  const fontSize = () => tab.evaluate((el) => parseFloat(getComputedStyle(el).fontSize));
  const ui = await page.evaluate(() =>
    parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--fs-ui")),
  );

  await expect.poll(fontSize).toBe(ui);
  await setSmallLabels(true);
  await expect.poll(fontSize).toBe(Math.max(ui - 2, 11));
  await setSmallLabels(false);
  await expect.poll(fontSize).toBe(ui);
});
