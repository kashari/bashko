import { expect, it } from "vitest";
import data from "./ui/fileIcons.json";
import { bashkoFileIcons as icons } from "./ui/bashkoIcons";
import { showsMenu, showsSettingsPage } from "./bashko";

it("keeps Git and editor settings and drops the rest", () => {
  expect(showsSettingsPage("vcs.git")).toBe(true);
  expect(showsSettingsPage("tools.database")).toBe(false);
  expect(showsMenu("git")).toBe(true);
  expect(showsMenu("run")).toBe(false);
});

it("has the drawing of every icon it names", () => {
  const drawn = new Set(Object.keys(data.icons));
  const named = [...Object.values(data.extensions), ...Object.values(data.names), "file", "folder", "folder-open"];
  for (const folder of Object.values(data.folders)) named.push(folder, `${folder}-open`);
  expect(named.filter((name) => !drawn.has(name))).toEqual([]);
});

it("picks icons by name, then by the longest known extension", () => {
  expect(icons.file("package.json")).not.toBe(icons.file("data.json"));
  expect(icons.file("types.d.ts")).not.toBe(icons.file("main.ts"));
  expect(icons.file("constructor")).toBe("ext:bashko/file");
  expect(icons.folder("src", true)).not.toBe(icons.folder("src", false));
  expect(icons.folder("whatever", false)).toBe("ext:bashko/folder");
});
