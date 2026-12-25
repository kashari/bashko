import "./semantic/java";
import "./semantic/javascript";
import { describe, expect, it } from "vitest";
import { Text } from "@codemirror/state";
import { RAINBOW_COLORS, rainbowIndex, semanticRanges } from "./semantic";
import { dedupeLocations, usagesStatusText } from "./navigation";
import { declarationSummary } from "./markdown";

describe("semanticRanges", () => {
  const doc = Text.of(["let mut count = Foo::new();", "const MAX: u32 = 1;"]);
  const tokens = {
    tokenTypes: ["variable", "struct", "function", "keyword"],
    tokenModifiers: ["mutable", "constant", "static", "deprecated"],
    // [line, col, len, type, modifiers]
    data: [0, 8, 5, 0, 0b0001, 0, 16, 3, 1, 0, 0, 21, 3, 2, 0b1000, 1, 6, 3, 0, 0b0010, 0, 0, 3, 3, 0, 9, 0, 1, 1, 0],
  };

  it("maps types and modifiers to classes and skips plain variables / unknown types", () => {
    expect(semanticRanges(doc, tokens)).toEqual([
      { from: 8, to: 13, className: "cm-sem-mutable" },
      { from: 16, to: 19, className: "cm-sem-type" },
      { from: 21, to: 24, className: "cm-sem-function cm-sem-deprecated" },
      { from: 34, to: 37, className: "cm-sem-constant" },
    ]);
  });

  it("ignores type and modifier names that only exist on Object.prototype", () => {
    const input = {
      tokenTypes: ["method", "toString"],
      tokenModifiers: ["valueOf"],
      data: [0, 0, 3, 0, 1, 0, 4, 3, 1, 1],
    };
    expect(semanticRanges(doc, input)).toEqual([{ from: 0, to: 3, className: "cm-sem-function" }]);
  });

  it("marks globals (lua-language-server's `global` modifier)", () => {
    const input = {
      tokenTypes: ["variable", "function"],
      tokenModifiers: ["global"],
      data: [0, 0, 3, 0, 1, 0, 4, 3, 1, 1],
    };
    expect(semanticRanges(doc, input)).toEqual([
      { from: 0, to: 3, className: "cm-sem-global" },
      { from: 4, to: 7, className: "cm-sem-function cm-sem-global" },
    ]);
  });

  it("colours typescript-language-server's `member` (a method) like vtsls's `method`", () => {
    const input = {
      tokenTypes: ["member", "method"],
      tokenModifiers: ["declaration", "defaultLibrary"],
      data: [0, 0, 3, 0, 1, 0, 4, 3, 1, 1, 0, 8, 3, 0, 2],
    };
    expect(semanticRanges(doc, input, false, "typescript")).toEqual([
      { from: 0, to: 3, className: "cm-sem-function cm-sem-declaration cm-sem-js-instance-method" },
      { from: 4, to: 7, className: "cm-sem-function cm-sem-declaration cm-sem-js-instance-method" },
      // A library's method keeps the Predefined style.
      { from: 8, to: 11, className: "cm-sem-function cm-sem-builtin" },
    ]);
  });

  it("colours rust-analyzer's `self` as a keyword", () => {
    const input = { tokenTypes: ["selfKeyword"], tokenModifiers: [], data: [0, 0, 3, 0, 0] };
    expect(semanticRanges(doc, input)[0]?.className).toBe("cm-sem-keyword");
  });

  it("colours a constructor (jdtls: class + `constructor`) as a function", () => {
    const input = { tokenTypes: ["class"], tokenModifiers: ["constructor", "declaration"], data: [0, 0, 3, 0, 0b11] };
    expect(semanticRanges(doc, input)[0]?.className).toBe("cm-sem-function cm-sem-declaration");
  });
});

describe("semantic highlighting (rainbow identifiers)", () => {
  // fn f(total: u32, self) { let count = total; static S; obj.field; count }
  const doc = Text.of(["fn f(total, self) { let count = total; S; obj.field; count + total }"]);
  const tokens = {
    tokenTypes: ["variable", "parameter", "property", "selfParameter"],
    tokenModifiers: ["static", "declaration"],
    data: [
      [0, 5, 5, 1, 0b10], // total (parameter declaration)
      [0, 12, 4, 3, 0], // self
      [0, 24, 5, 0, 0b10], // count
      [0, 32, 5, 1, 0], // total
      [0, 39, 1, 0, 0b01], // S (static)
      [0, 42, 3, 0, 0], // obj
      [0, 46, 5, 2, 0], // field
      [0, 53, 5, 0, 0], // count
      [0, 61, 5, 1, 0], // total
    ].flat(),
  };
  const rainbow = (r: { className: string }) => /cm-sem-rainbow-(\d)/.exec(r.className)?.[1] ?? null;

  it("hashes names to a stable palette index", () => {
    expect(rainbowIndex("count")).toBe(rainbowIndex("count"));
    const all = ["a", "b", "count", "total", "index", "value", "name", "item", "result", "i", "j", "k"].map(
      rainbowIndex,
    );
    for (const n of all) expect(n >= 1 && n <= RAINBOW_COLORS).toBe(true);
    expect(new Set(all).size).toBeGreaterThan(2);
  });

  it("colours locals and parameters by name, only when enabled", () => {
    expect(semanticRanges(doc, tokens).some((r) => rainbow(r))).toBe(false);
    const ranges = semanticRanges(doc, tokens, true);
    const byText = new Map<string, Set<string | null>>();
    for (const r of ranges) {
      const name = doc.sliceString(r.from, r.to);
      byText.set(name, (byText.get(name) ?? new Set()).add(rainbow(r)));
    }
    expect(byText.get("total")).toEqual(new Set([String(rainbowIndex("total"))]));
    expect(byText.get("count")).toEqual(new Set([String(rainbowIndex("count"))]));
    expect(byText.get("obj")).toEqual(new Set([String(rainbowIndex("obj"))]));
    // Parameters keep their own class too; self, statics and fields get no rainbow colour.
    expect(ranges.find((r) => r.from === 5)!.className).toBe(
      `cm-sem-parameter cm-sem-declaration cm-sem-rainbow-${rainbowIndex("total")}`,
    );
    expect(byText.get("self")).toEqual(new Set([null]));
    expect(byText.get("S")).toEqual(new Set([null]));
    expect(byText.get("field")).toEqual(new Set([null]));
  });

  it("leaves module-level variables plain when the server marks locals", () => {
    const ts = Text.of(["let top = 1; function f(p) { let x = top + p; }"]);
    const r = semanticRanges(
      ts,
      {
        tokenTypes: ["variable", "parameter"],
        tokenModifiers: ["declaration", "local"],
        data: [0, 4, 3, 0, 0b01, 0, 24, 1, 1, 0b11, 0, 33, 1, 0, 0b11, 0, 37, 3, 0, 0, 0, 43, 1, 1, 0b10],
      },
      true,
    );
    expect(r.filter((x) => x.className.includes("rainbow")).map((x) => ts.sliceString(x.from, x.to))).toEqual([
      "p",
      "x",
      "p",
    ]);
  });
});

describe("dedupeLocations", () => {
  it("drops duplicate targets", () => {
    const loc = (path: string, line: number) => ({ path, range: { start: { line, col: 0 }, end: { line, col: 1 } } });
    expect(dedupeLocations([loc("/a", 1), loc("/a", 1), loc("/b", 1)])).toHaveLength(2);
  });
});

describe("lineErrorsAwayFromCaret", () => {});

describe("usagesStatusText", () => {
  it("reads like IDEA's status bar message", () => {
    expect(usagesStatusText(1, "'x'", "⇧⌘F7")).toBe(
      "1 usage of 'x' found (press ⇧⌘F7 again to remove the highlighting, Escape to remove all highlighting)",
    );
    expect(usagesStatusText(3, "'x'", null)).toBe("3 usages of 'x' found (Escape to remove all highlighting)");
  });
});

describe("declarationSummary", () => {
  it("takes the first code block of hover markdown", () => {
    expect(declarationSummary({ kind: "markdown", value: "```ts\nconst x: number\n```\n---\nDocs" })).toEqual({
      code: "const x: number",
      language: "ts",
    });
  });

  it("falls back to the first paragraph", () => {
    expect(declarationSummary({ kind: "plaintext", value: "fn main()\n\nmore" })).toEqual({ text: "fn main()" });
    expect(declarationSummary({ kind: "markdown", value: "  " })).toBeNull();
  });
});

describe("definitionSpan", () => {});
