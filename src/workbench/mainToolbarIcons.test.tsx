import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({
  files: new Map<string, string>(),
  remote: false,
  local: [] as string[],
  desktop: [] as string[],
}));
const read = (path: string) => {
  const content = ipc.files.get(path);
  return content === undefined ? Promise.reject(new Error("not found")) : Promise.resolve(content);
};
vi.mock("@/platform/ipc", async (original) => ({
  ...(await original<typeof import("@/platform/ipc")>()),
  call: (result: Promise<string>) => result,
  callDesktop: (command: string, { path }: { path: string }) => {
    ipc.desktop.push(`${command} ${path}`);
    return read(path);
  },
  commands: {
    fsReadSvgIcon: (path: string) => (ipc.local.push(`fs_read_svg_icon ${path}`), read(path)),
    fsReadImage: (path: string) => (ipc.local.push(`fs_read_image ${path}`), read(path)),
  },
}));
const { readIconFile } = await import("./mainToolbar");

const png =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
let decodes: boolean;

beforeEach(() => {
  ipc.files.clear();
  ipc.remote = false;
  ipc.local = [];
  ipc.desktop = [];
  decodes = true;
  // jsdom has no decode().
  HTMLImageElement.prototype.decode = () => (decodes ? Promise.resolve() : Promise.reject(new Error("broken")));
});
afterEach(() => {
  delete (HTMLImageElement.prototype as Partial<HTMLImageElement>).decode;
});

describe("main toolbar icon files", () => {
  it("refuses a PNG that doesn't decode", async () => {
    ipc.files.set("/icons/bad.png", "data:image/png;base64,SGk=");
    decodes = false;
    expect(await readIconFile("/icons/bad.png")).toBeNull();
    decodes = true;
    ipc.files.set("/icons/good.png", png);
    expect(await readIconFile("/icons/good.png")).toBe(png);
  });
});
