import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { setFileNestingConfig, useFileNesting } from "./fileNesting";
import { FileNestingDialogHost, openFileNestingDialog } from "./FileNestingDialog";

describe("FileNestingDialogHost", () => {
  beforeEach(() => {
    localStorage.clear();
    setFileNestingConfig({ enabled: false, rules: [] });
  });
  afterEach(cleanup);

  it("drops a rule whose parent and child suffixes are the same", () => {
    render(<FileNestingDialogHost />);
    act(() => openFileNestingDialog());
    fireEvent.change(screen.getByRole("textbox", { name: "Parent file suffix" }), { target: { value: ".ts" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Child file suffix" }), { target: { value: ".ts" } });
    fireEvent.click(screen.getByRole("checkbox", { name: "Enable File Nesting" }));
    fireEvent.click(screen.getByRole("button", { name: "OK" }));
    expect(useFileNesting.getState().config).toEqual({ enabled: true, rules: [] });
  });
});
