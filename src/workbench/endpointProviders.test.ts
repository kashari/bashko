import { expect, it, vi } from "vitest";
import { endpointsChanged, onEndpointsChanged } from "./contributions";

it("keeps notifying endpoint listeners after one throws", () => {
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  const second = vi.fn();
  const offs = [
    onEndpointsChanged(() => {
      throw new Error("boom");
    }),
    onEndpointsChanged(second),
  ];
  try {
    endpointsChanged();
  } finally {
    offs.forEach((off) => off());
  }
  expect(second).toHaveBeenCalledOnce();
  expect(error).toHaveBeenCalledOnce();
  error.mockRestore();
});
