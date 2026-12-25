import { describe, expect, it } from "vitest";
import { type OutlineItem, type SymbolKind } from "@/platform/ipc";
import { memberAt, methodSignature } from "./structureNav";

const r = (l1: number, l2: number) => ({ start: { line: l1, col: 0 }, end: { line: l2, col: 1 } });
function item(name: string, kind: SymbolKind, from: number, to: number, children: OutlineItem[] = []): OutlineItem {
  return {
    name,
    kind,
    detail: null,
    range: r(from, to),
    selection_range: { start: { line: from, col: 4 }, end: { line: from, col: 4 + name.length } },
    children,
  };
}

describe("methodSignature", () => {
  it("reads the parameters from the name or from java-analyzer's detail", () => {
    expect(methodSignature("eat(String)")).toBe("eat(String)");
    expect(methodSignature("eat(String) : void")).toBe("eat(String)");
    expect(methodSignature("eat", "(String s): void")).toBe("eat(String)");
    expect(methodSignature("eat", "(String s, int times): void")).toBe("eat(String, int)");
    expect(methodSignature("save", "(Map<String, String> map, int n): void")).toBe("save(Map<String, String>, int)");
    expect(methodSignature("notify")).toBe("notify");
  });
});

const OUTLINE = [
  item("Foo", "class", 0, 20, [
    item("x", "field", 1, 1),
    item("a", "method", 2, 5),
    item("b", "method", 7, 9),
    item("Inner", "class", 11, 18, [item("c", "method", 12, 14)]),
  ]),
  item("main", "function", 22, 25),
];

describe("Super Method", () => {
  it("finds the method and type at the caret", () => {
    expect(memberAt(OUTLINE, { line: 13, col: 2 })).toMatchObject({ method: { name: "c" }, type: { name: "Inner" } });
    expect(memberAt(OUTLINE, { line: 10, col: 0 })).toMatchObject({ method: null, type: { name: "Foo" } });
    expect(memberAt(OUTLINE, { line: 23, col: 0 })).toMatchObject({ method: { name: "main" }, type: null });
  });
});
