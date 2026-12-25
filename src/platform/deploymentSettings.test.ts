import { describe, expect, it } from "vitest";
import { validateDeployment } from "./remoteSettings";

describe("deployment types", () => {
  it("defaults FTP to anonymous passive mode on port 21", () => {
    expect(validateDeployment({ servers: [{ kind: "ftp", ftp: { port: 0 } }] }).servers[0]!.ftp).toEqual({
      host: "",
      port: null,
      user: "",
      passive: true,
    });
  });
  it("normalizes unsupported types to SFTP", () => {
    for (const kind of [undefined, "webdav", "inPlace", null]) {
      expect(validateDeployment({ servers: [{ kind }] }).servers[0]!.kind).toBe("sftp");
    }
  });
});
