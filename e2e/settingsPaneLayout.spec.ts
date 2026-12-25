import { expect, test } from "./fixtures";

for (const [id, selector] of [
  ["build.deployment", "[class*='layout'] > [class*='note']"],
  ["editor.inspections", "[class*='split'] section[class*='details']"],
  ["languages.servers", "[aria-label='Go tools']"],
  ["plugins", "[class*='body'] [class*='details'][aria-label]"],
  ["agents.list", "section[aria-label='Codex']"],
] as const) {
  test(`${id} keeps its details usable beside the list`, async ({ workbench: page }) => {
    await page.keyboard.press("Meta+,");
    const dialog = page.getByRole("dialog", { name: "Settings", exact: true });
    await expect(dialog).toBeVisible();
    await page.evaluate(async (id) => {
      if (id === "agents.list") {
        const path = "/src/features/agents/registry.ts";
        const { tauriCommands } = await import(/* @vite-ignore */ path);
        tauriCommands.providers = async () => [
          {
            id: "codex",
            name: "Codex",
            program: "codex",
            defaultProgram: "codex",
            args: [],
            defaultArgs: [],
            installed: true,
            commandOverridden: false,
            env: {},
            config: [],
            commands: [],
            source: { kind: "builtin" },
          },
        ];
      }
      const path = "/src/features/settings/model/staging.ts";
      (await import(/* @vite-ignore */ path)).selectPage(id);
    }, id);
    if (id === "languages.servers") {
      const languages = dialog.getByRole("list", { name: "Languages", exact: true });
      await languages.getByRole("button", { name: /^Go\b/ }).click();
    }
    const details = dialog.locator(selector).first();
    await expect(details).toBeAttached();
    for (const width of [1000, 640, 520]) {
      await page.setViewportSize({ width, height: 760 });
      await expect.poll(async () => (await details.boundingBox())?.width ?? 0).toBeGreaterThan(180);
    }
  });
}

test("every color scheme page keeps its attribute tree visible", async ({ workbench: page }) => {
  await page.keyboard.press("Meta+,");
  await expect(page.getByRole("dialog", { name: "Settings", exact: true })).toBeVisible();
  await page.setViewportSize({ width: 520, height: 760 });
  for (const section of [
    "general",
    "language-defaults",
    "debugger",
    "python",
    "markdown",
    "regexp",
    "java",
    "kotlin",
    "php",
  ]) {
    await page.evaluate(async (section) => {
      const path = "/src/features/settings/model/staging.ts";
      (await import(/* @vite-ignore */ path)).selectPage(`editor.colorScheme.${section}`);
    }, section);
    const tree = page.getByRole("tree", { name: "Color scheme attributes" });
    await expect(tree).toBeAttached();
    expect((await tree.boundingBox())!.width).toBeGreaterThan(150);
  }
});

test("Project settings aligns the visible fields and their browse buttons", async ({ workbench: page }) => {
  await page.keyboard.press("Meta+;");
  const dialog = page.getByRole("dialog", { name: "Project Structure", exact: true });
  const fields = dialog
    .getByRole("button", { name: /^(Project SDK|Project language level|Language server JDK)$/ })
    .or(dialog.getByRole("textbox", { name: "Compiler output" }));
  const browse = dialog.getByRole("button", { name: "Browse…" });
  await expect(fields).toHaveCount(4);
  await expect(browse).toHaveCount(3);
  for (const width of [1400, 800, 520]) {
    await page.setViewportSize({ width, height: 800 });
    for (const group of [fields, browse]) {
      const edges = await group.evaluateAll((elements) =>
        elements.map((element) => {
          const { left, right } = element.getBoundingClientRect();
          return [Math.round(left), Math.round(right)];
        }),
      );
      for (const edge of edges.slice(1)) expect(edge).toEqual(edges[0]);
    }
  }
});
