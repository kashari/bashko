import { expect, test } from "./fixtures";

test("trusted Quick Documentation opens its external manual from More Actions", async ({ workbench: page }) => {
  const url = "https://www.php.net/manual/en/function.empty.php";
  await page.evaluate(async (externalUrl) => {
    window.open = (opened?: string | URL) => {
      (window as unknown as { __externalDocumentation: string }).__externalDocumentation = String(opened);
      return null;
    };
    const popupModule = "/src/editor/lsp/popupStore.ts";
    const { openPopup } = await import(/* @vite-ignore */ popupModule);
    openPopup({
      kind: "doc",
      anchor: { x: 240, y: 180 },
      entries: [
        {
          markup: { kind: "plaintext", value: "empty(mixed $var): bool" },
          language: "PHP",
          externalUrl,
        },
      ],
      index: 0,
      themeClasses: "",
    });
  }, url);

  const popup = page.getByRole("dialog", { name: "Documentation", exact: true });
  await expect(popup).toContainText("empty(mixed $var): bool");
  await popup.getByRole("button", { name: "More Actions" }).click();
  await page.getByRole("menuitem", { name: "External Documentation" }).click();
  await expect
    .poll(async () =>
      page.evaluate(() => (window as unknown as { __externalDocumentation?: string }).__externalDocumentation),
    )
    .toBe(url);
});
