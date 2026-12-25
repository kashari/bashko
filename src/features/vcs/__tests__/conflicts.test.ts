import { describe, expect, it } from "vitest";
import { blockAt, mergeTitles, parseConflicts } from "../conflicts";

const text = [
  "keep\n",
  "<<<<<<< HEAD\n",
  "ours 1\n",
  "ours 2\n",
  "||||||| base\n",
  "base\n",
  "=======\n",
  "theirs\n",
  ">>>>>>> feature\n",
  "tail\n",
  "<<<<<<< HEAD\n",
  "=======\n",
  "only theirs\n",
  ">>>>>>> feature\n",
].join("");

describe("parseConflicts", () => {
  it("parses diff3 and plain blocks", () => {
    const blocks = parseConflicts(text);
    expect(blocks).toHaveLength(2);
    const [a, b] = blocks;
    expect(a).toMatchObject({
      ours: "ours 1\nours 2\n",
      base: "base\n",
      theirs: "theirs\n",
      oursLabel: "HEAD",
      theirsLabel: "feature",
    });
    expect(text.slice(a!.from, a!.to)).toMatch(/^<<<<<<< HEAD\n[\s\S]*>>>>>>> feature\n$/);
    expect(b).toMatchObject({ ours: "", base: null, theirs: "only theirs\n" });
    expect(blockAt(blocks, text.indexOf("theirs\n"))).toBe(a);
    expect(blockAt(blocks, 0)).toBeUndefined();
  });

  it("locates the marker lines, without their terminators", () => {
    const [a, b] = parseConflicts(text);
    const lines = (block: typeof a) => block!.markers.map((m) => text.slice(m.from, m.to));
    expect(lines(a)).toEqual(["<<<<<<< HEAD", "||||||| base", "=======", ">>>>>>> feature"]);
    expect(lines(b)).toEqual(["<<<<<<< HEAD", "=======", ">>>>>>> feature"]);
    const crlf = "<<<<<<< a\r\nx\r\n=======\r\ny\r\n>>>>>>> b\r\n";
    expect(parseConflicts(crlf)[0]!.markers.map((m) => crlf.slice(m.from, m.to))).toEqual([
      "<<<<<<< a",
      "=======",
      ">>>>>>> b",
    ]);
  });

  it("ignores unterminated markers", () => {
    expect(parseConflicts("<<<<<<< HEAD\nx\n=======\ny\n")).toEqual([]);
  });
});

describe("mergeTitles", () => {
  const sides = (operation: string | null, extra: Record<string, string | boolean | null> = {}) => ({
    operation,
    reversed: operation === "rebase",
    branch: "feature",
    commit: "abc12345",
    otherBranch: "main",
    ...extra,
  });
  it("names the sides of each operation", () => {
    expect(mergeTitles(sides("rebase"))).toEqual({
      yours: "Your commit abc12345 from feature",
      theirs: "main, with your commits already moved there",
    });
    expect(mergeTitles(sides("rebase", { subject: "Fix it" })).yours).toBe(
      "Your commit abc12345 “Fix it” from feature",
    );
    expect(mergeTitles(sides("rebase", { otherBranch: null })).theirs).toBe(
      "The new base, with your commits already moved there",
    );
    expect(mergeTitles(sides("revert")).theirs).toBe("Without the changes of abc12345");
    expect(mergeTitles(sides("merge"))).toEqual({ yours: "Changes from feature", theirs: "Changes from main" });
    expect(mergeTitles(sides("apply-patch"))).toEqual({ yours: "Local Version", theirs: "Patched Version" });
    expect(mergeTitles(sides("cherry-pick"))).toEqual({
      yours: "Local Changes",
      theirs: "Changes from cherry-pick abc12345",
    });
    expect(mergeTitles(sides("stash-apply"))).toEqual({
      yours: "Local Changes",
      theirs: "Changes from Stash",
    });
    expect(mergeTitles(sides("unshelve"))).toEqual({
      yours: "Uncommitted changes from the shelf",
      theirs: "Changes from feature",
    });
    expect(mergeTitles(sides("unstash"))).toEqual({
      yours: "Your uncommitted changes",
      theirs: "Changes from feature",
    });
    expect(mergeTitles(null)).toEqual({ yours: "Your version", theirs: "Theirs (incoming)" });
  });
});
