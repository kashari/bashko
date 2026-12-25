import { expect, test } from "./fixtures";

test("stripe tooltips stay inside the viewport with a gap on either side and at corners", async ({
  workbench: page,
}) => {
  await page.setViewportSize({ width: 520, height: 760 });
  await page.evaluate(() => {
    const button = document.createElement("button");
    button.id = "tooltip-anchor";
    button.dataset.tooltipVerbatim = "";
    button.dataset.tooltipShortcut = "⌘1";
    button.style.cssText = "position:fixed;width:40px;height:40px;z-index:2000";
    document.body.append(button);
  });
  const button = page.locator("#tooltip-anchor");
  const tooltip = page.getByRole("tooltip");
  for (const side of ["left", "right"]) {
    for (const top of [0, 360, 720]) {
      for (const long of [false, true]) {
        await page.mouse.move(260, 200);
        await button.evaluate(
          (button, { side, top, long }) => {
            button.dataset.tooltipStripe = side;
            button.dataset.tooltip = long ? "A long tool window title ".repeat(12) : "Project";
            button.style.left = side === "left" ? "0" : "480px";
            button.style.top = `${top}px`;
          },
          { side, top, long },
        );
        await button.hover();
        await expect(tooltip).toHaveAttribute("data-placed", "true");
        const a = (await button.boundingBox())!;
        const t = (await tooltip.boundingBox())!;
        expect(t.x).toBeGreaterThanOrEqual(6);
        expect(t.y).toBeGreaterThanOrEqual(6);
        expect(t.x + t.width).toBeLessThanOrEqual(514);
        expect(t.y + t.height).toBeLessThanOrEqual(754);
        expect(
          t.x >= a.x + a.width + 5 ||
            t.x + t.width <= a.x - 5 ||
            t.y >= a.y + a.height + 5 ||
            t.y + t.height <= a.y - 5,
        ).toBe(true);
        if (!long) expect(side === "left" ? t.x > a.x : t.x < a.x).toBe(true);
        await page.keyboard.press("Escape");
        await expect(tooltip).toHaveCount(0);
      }
    }
  }
});
