import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const icons = join(root, "src-tauri/icons");
const source = join(icons, "source");
const cli = createRequire(import.meta.url).resolve("@tauri-apps/cli/tauri.js");

function exportIcons(drawing: string, files: string[]) {
  const output = mkdtempSync(join(tmpdir(), "openidea-icons-"));
  try {
    // Shrink from one large rendering: the icon tool scales a PNG much better than a picture inside an SVG.
    const run = (...args: string[]) => execFileSync(process.execPath, [cli, "icon", ...args], { stdio: "inherit" });
    const input = join(output, "input.svg");
    writeFileSync(input, drawing);
    run(input, "--output", output, "--png", "1024");
    const large = join(output, "large.png");
    renameSync(join(output, "1024x1024.png"), large);
    run(large, "--output", output);
    for (const name of files) copyFileSync(join(output, name), join(icons, name));
  } finally {
    rmSync(output, { recursive: true, force: true });
  }
}

/** Writes the wordmarks and returns the drawing for each system. They hold the full-size picture, so they are not kept. */
function writeBrandAssets() {
  const artwork = readFileSync(join(root, "src/assets/openidea-logo.svg"), "utf8").trim();
  // The app carries a small copy of the picture; the system icons use the full-size one.
  const picture = readFileSync(join(source, "openidea-logo.png")).toString("base64");
  const fullArtwork = artwork.replace(/(data:image\/png;base64,)[^"]+/, `$1${picture}`);
  if (fullArtwork === artwork) throw new Error("The logo is missing its picture");
  // Place the same drawing in each self-contained SVG. README images also render on GitHub.
  function mark(x: number, size: number, drawing = artwork) {
    return `<g transform="translate(${x} ${x}) scale(${size / 512})">${drawing}</g>`;
  }
  function svg(width: number, height: number, viewBox: string, body: string, label = "Bashko") {
    return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${viewBox}" role="img" aria-label="${label}">\n${body}\n</svg>\n`;
  }
  // Fit the continuous-corner plate in the centered 824 × 824 macOS icon grid.
  const macPlate =
    '<path id="plate" d="M174 34h164c108 0 140 32 140 140v164c0 108-32 140-140 140H174c-108 0-140-32-140-140V174c0-108 32-140 140-140Z"/>';
  const macArtwork = fullArtwork.replace(/<rect id="plate"[^>]*\/>/, macPlate);
  if (macArtwork === fullArtwork) throw new Error("The logo is missing its plate rectangle");
  const macIcon = `<g transform="translate(50 50) scale(${412 / 444}) translate(-34 -34)">${macArtwork}</g>`;
  const system = (body: string) => svg(1024, 1024, "0 0 512 512", body);
  const favicon = svg(64, 64, "0 0 128 128", mark(-3, 134));
  writeFileSync(join(source, "openidea-mark.svg"), favicon);

  const letters = readFileSync(join(source, "lettering.svg"), "utf8").trim();
  for (const [suffix, fill, secondary] of [
    ["", "#0E0E10", "#5F6470"],
    ["-dark", "#FFFFFF", "#A3A7B0"],
  ] as const) {
    const wordmark = svg(
      378,
      128,
      "0 0 378 128",
      `${mark(12, 104)}\n<g fill="${fill}" color="${secondary}">${letters}</g>`,
    );
    writeFileSync(join(source, `openidea-wordmark${suffix}.svg`), wordmark);
  }

  return {
    windows: system(mark(-20, 552, fullArtwork)),
    // Linux desktops expect no built-in margin: the plate fills about 90% of the canvas, as
    // other apps' icons in hicolor do (the padded default left it at 79%).
    linux: system(mark(-10, 532, fullArtwork)),
    macos: system(macIcon),
  };
}

const drawings = writeBrandAssets();
if (!process.argv.includes("--windows")) {
  exportIcons(drawings.linux, ["icon.png", "32x32.png", "128x128.png", "128x128@2x.png"]);
  exportIcons(drawings.macos, ["icon.icns"]);
}
exportIcons(drawings.windows, [
  "icon.ico",
  "StoreLogo.png",
  ...[30, 44, 71, 89, 107, 142, 150, 284, 310].map((size) => `Square${size}x${size}Logo.png`),
]);
