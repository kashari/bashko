import { expect, stubDesktop, test } from "./fixtures";

const projectName = "Regional Order Fulfillment and Payments";

test.beforeEach(async ({ workbench: page }) => {
  await stubDesktop(page);
  await page.evaluate(async (projectName) => {
    const platform = "/src/platform/platformInfo.ts";
    const project = "/src/platform/project.ts";
    const vcs = "/src/features/vcs/store.ts";
    const { usePlatform } = await import(/* @vite-ignore */ platform);
    const { useProject } = await import(/* @vite-ignore */ project);
    const { useVcs } = await import(/* @vite-ignore */ vcs);
    usePlatform.setState({ os: "windows", framelessTitleBar: true, overlayTitleBar: false });
    useProject.setState({ project: { ...useProject.getState().project, displayName: projectName } });
    useVcs.setState({
      available: true,
      branch: { head: "main", headCommit: "a".repeat(40), upstream: null, ahead: 0, behind: 0, operation: null },
    });
  }, projectName);
});

test("the merged menu restores the same titles after resizing with long toolbar labels", async ({
  workbench: page,
}) => {
  await page.evaluate(async () => {
    window.__ipc.handlers.menu_model = () =>
      ["File", "Edit", "View", "Navigate", "Code", "Refactor", "Build", "Run", "Git", "Tools", "Window", "Help"].map(
        (label) => ({ kind: "submenu", id: label.toLowerCase(), label, children: [] }),
      );
    const path = "/src/platform/project.ts";
    const { useProject } = await import(/* @vite-ignore */ path);
    const { settings } = useProject.getState();
    useProject.setState({
      settings: { ...settings, appearance: { ...settings?.appearance, mainMenuStyle: "merged" } },
    });
  });
  const menu = page.getByRole("menubar");
  const help = menu.getByRole("menuitem", { name: "Help", exact: true });
  const overflow = menu.getByRole("menuitem", { name: "Main Menu", exact: true });
  await page.setViewportSize({ width: 850, height: 620 });
  await expect(overflow).toBeVisible();
  const project = page.locator("header").getByText(projectName, { exact: true });
  const projectWidth = () => project.evaluate((label) => label.clientWidth);
  await expect.poll(projectWidth).toBeLessThan(80);
  const wide = { width: 1650, height: 620 };
  await page.setViewportSize(wide);
  await expect(help).toBeVisible();
  await expect.poll(projectWidth).toBeGreaterThan(80);
  const expanded = await projectWidth();
  await page.setViewportSize({ width: 1400, height: 620 });
  await expect(overflow).toBeVisible();
  // The label cap is applied a frame after the menu changes.
  await expect.poll(projectWidth).not.toBe(expanded);
  await page.setViewportSize(wide);
  await expect(help).toBeVisible();
  await expect(overflow).toHaveCount(0);
  // A title can be present in the DOM but clipped by the menu slot.
  await expect(help).toBeInViewport({ ratio: 1 });
});
