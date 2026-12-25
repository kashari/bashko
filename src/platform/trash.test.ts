import { expect, it, vi } from "vitest";
import { hostTrash } from "./trash";

const fsHasTrash = vi.hoisted(() => vi.fn());
vi.mock("@/platform/ipc", async (importOriginal) => {
  const m = await importOriginal<typeof import("@/platform/ipc")>();
  return { ...m, isTauri: () => true, commands: { ...m.commands, fsHasTrash } };
});

it("asks again after a failed answer, then remembers it", async () => {
  fsHasTrash.mockRejectedValueOnce(new Error("busy"));
  expect(await hostTrash()).toBe("unknown");
  fsHasTrash.mockResolvedValue(true);
  expect(await hostTrash()).toBe("trash");
  expect(await hostTrash()).toBe("trash");
  expect(fsHasTrash).toHaveBeenCalledTimes(2);
});
