/** Every menu item and every shortcut runs an action that exists. */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, it } from "vitest";
import { useActions } from "@/platform/actions";
import { PRESETS } from "@/platform/keymap";
import { activateWorkbench } from "@/workbench/activate";
import { activateFeatures, featuresReady } from "./index";

const MENU = readFileSync(resolve(import.meta.dirname, "../../crates/bashko-host/src/menu.rs"), "utf8");

it("no menu item or shortcut points to a missing action", async () => {
  activateWorkbench();
  activateFeatures();
  await featuresReady();
  const known = useActions.getState().actions;
  const menu = [...MENU.split("#[cfg(test)]")[0]!.matchAll(/\b(?:act|accel|hinted|toggle)\(\s*"([^"]+)"/g)].map(
    (m) => m[1]!,
  );
  expect(menu.length).toBeGreaterThan(100);
  const missing = (ids: Iterable<string>) => [...new Set(ids)].filter((id) => !known.has(id)).sort();
  expect(missing(menu)).toEqual([]);
  expect(missing(Object.values(PRESETS).flatMap((keymap) => Object.keys(keymap)))).toEqual([]);
}, 60_000);
