import { describe, expect, it } from "vitest";
import { svnLineError, svnLineName } from "../svn";

describe("Subversion helpers", () => {
  it("names the line New Branch creates", () => {
    expect(svnLineName("feature")).toBe("branches/feature");
    expect(svnLineName(" branches/x ")).toBe("branches/x");
    expect(svnLineName("tags/v1.0")).toBe("tags/v1.0");
    expect(svnLineError("feature")).toBeNull();
    expect(svnLineError("tags/v1.0")).toBeNull();
    expect(svnLineError("with space")).not.toBeNull();
    expect(svnLineError("tags/")).not.toBeNull();
  });
});
