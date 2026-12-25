import { describe, expect, it } from "vitest";
import { loadMarkdown, renderMarkup } from "./markdown";

const { prepareDocSignature } = await import("./docs");

describe("Quick Documentation signatures", () => {
  const long = "val id: String, val label: String, val options: Map<String, List<String>> = ...";
  it.each([
    ["kotlin", "data class Point(val x: Int, val y: Int)"],
    ["kotlin", `data class Record(\n  ${long}\n)`],
    ["kotlin", `data class Record(${long}`],
    ["kotlin", `data class Record @Inject(a, b) constructor(${long})`],
    [
      "kotlin",
      'data class RawExample(val first: String = """x", y""", val second: String = """p", q""", val third: Int = 1)',
    ],
    ["kotlin", 'data class Template(val first: String = "${join("a, b")}", val second: String = "example")'],
    ["kotlin", `class Record(${long})`],
    ["scala", `data class Record(${long})`],
  ])("keeps %s code as received for %s", async (language, text) => {
    await loadMarkdown();
    const markup = { kind: "markdown" as const, value: ["```" + language, text, "```"].join("\n") };
    const dom = renderMarkup(markup, "kotlin", undefined, prepareDocSignature);
    expect(dom.querySelector("code")?.textContent).toBe(text);
  });
});
