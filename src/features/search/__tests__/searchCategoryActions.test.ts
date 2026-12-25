import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { getAction } from "@/platform/actions";
import { setContext } from "@/platform/context";
import { activate } from "../index";
import { hideSearchEverywhere } from "../everywhere/store";

let dispose: (() => void) | void;

beforeEach(() => {
  dispose = activate();
  setContext("projectOpen", true);
  hideSearchEverywhere();
});

afterEach(() => {
  dispose?.();
  setContext("projectOpen", false);
});

describe("plugin search categories", () => {
  it("keeps the built-in tabs' actions unchanged", () => {
    expect(getAction("navigate.gotoFile")).toBeDefined();
    expect(getAction("navigate.searchEverywhere")).toBeDefined();
  });
});
