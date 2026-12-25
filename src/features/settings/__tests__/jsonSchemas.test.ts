import { describe, expect, it } from "vitest";
import { validateJsonSchemas } from "../model/schema";

describe("JSON Schema Mappings", () => {
  it("keeps named mappings and their string fields", () => {
    expect(
      validateJsonSchemas([
        { name: "App", schema: "schemas/app.json", files: ["config/*.json", 3, " "] },
        { schema: "nameless.json" },
        "junk",
      ]),
    ).toEqual([{ name: "App", schema: "schemas/app.json", files: ["config/*.json"] }]);
    expect(validateJsonSchemas(undefined)).toEqual([]);
  });
});
