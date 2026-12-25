import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands } from "./ipc";
import { WEB_DESCRIPTOR_VERSIONS, validateProjectStructure } from "./languageSettings";
import { webDescriptor } from "./projectFacets";

vi.mock("./ipc", async (original) => ({
  ...(await original<typeof import("./ipc")>()),
  commands: { fsReadText: vi.fn(), fsCreateDir: vi.fn(), fsCreateFileBytes: vi.fn() },
}));

beforeEach(() => {
  vi.mocked(commands.fsReadText).mockReset();
  vi.mocked(commands.fsCreateDir).mockReset().mockResolvedValue({ status: "ok", data: null });
  vi.mocked(commands.fsCreateFileBytes).mockReset().mockResolvedValue({ status: "ok", data: null });
});

describe("framework facets", () => {
  it("preserves all seven framework kinds and leaves old Web settings without a new version", () => {
    const facets = ["groovy", "hibernate", "jpa", "javaee", "kotlin", "spring", "web"].map((kind) => ({
      kind,
      module: "app",
    }));
    const valid = validateProjectStructure({ facets }).facets;
    expect(valid.map((f) => f.kind)).toEqual(facets.map((f) => f.kind));
    expect(valid[6]?.descriptorVersion).toBeUndefined();
  });

  it.each(WEB_DESCRIPTOR_VERSIONS)("generates well-formed Servlet %s XML with its schema", (version) => {
    const document = new DOMParser().parseFromString(webDescriptor(version), "application/xml");
    expect(document.querySelector("parsererror")).toBeNull();
    const web = document.documentElement;
    expect(web.getAttribute("version")).toBe(version);
    const namespace =
      version === "2.4"
        ? "http://java.sun.com/xml/ns/j2ee"
        : ["2.5", "3.0"].includes(version)
          ? "http://java.sun.com/xml/ns/javaee"
          : ["3.1", "4.0"].includes(version)
            ? "http://xmlns.jcp.org/xml/ns/javaee"
            : "https://jakarta.ee/xml/ns/jakartaee";
    expect(web.namespaceURI).toBe(namespace);
    expect(web.getAttributeNS("http://www.w3.org/2001/XMLSchema-instance", "schemaLocation")).toBe(
      `${namespace} ${namespace}/web-app_${version.replace(".", "_")}.xsd`,
    );
  });
});
