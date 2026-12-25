import { readFileSync } from "node:fs";
import { useMemo } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { executeAction } from "@/platform/actions";
import { ContextMenuHost, hideContextMenu } from "@/ui";
import { _setSchemeSource } from "@/platform/colorScheme";
import { useProject } from "@/platform/project";
import { DEFAULT_SETTINGS } from "../model/schema";
import { openSettings, stage, stagedValue, useSettingsDialog } from "../model/staging";
import { PageContext } from "../components/context";
import { COLOR_SCHEME_PAGES } from "../pages/editor/colorScheme";
import { preloadBuiltinPage } from "../pages/lazyPage";

const mocks = vi.hoisted(() => ({
  open: vi.fn(),
  save: vi.fn(),
  read: vi.fn(),
  write: vi.fn(),
  kind: vi.fn(),
  ask: vi.fn(),
  confirm: vi.fn(),
  error: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.open, save: mocks.save }));
vi.mock("@/workbench/messages", () => ({ ask: mocks.ask, confirm: mocks.confirm, showError: mocks.error }));
vi.mock("@/platform/ipc", async (original) => {
  const actual = await original<typeof import("@/platform/ipc")>();
  return {
    ...actual,
    commands: { ...actual.commands, fsReadText: mocks.read, fsCreateFileBytes: mocks.write, fsEntryKind: mocks.kind },
  };
});
const value = (key: string) => stagedValue(useSettingsDialog.getState(), "global", `editor.${key}`);
const run = (name: string) =>
  act(async () => {
    await executeAction(`editor.colorScheme.${name}`);
  });
function SchemePage({ id }: { id: string }) {
  const page = COLOR_SCHEME_PAGES.find((p) => p.id === id)!;
  const Page = page.component!;
  const value = useMemo(() => ({ pageId: id, scope: "project" as const }), [id]);
  return (
    <PageContext.Provider value={value}>
      <Page />
    </PageContext.Provider>
  );
}
const schemePage = (id: string) =>
  render(
    <>
      <SchemePage id={id} />
      <ContextMenuHost />
    </>,
  );

beforeAll(() => preloadBuiltinPage("editor.colorScheme"));
beforeEach(() => {
  vi.resetAllMocks();
  hideContextMenu();
  mocks.open.mockResolvedValue("/schemes/forest.icls");
  mocks.save.mockResolvedValue("/schemes/export.icls");
  mocks.kind.mockRejectedValue({ kind: "notFound", message: "missing" });
  mocks.read.mockResolvedValue({
    status: "ok",
    data: readFileSync("src/platform/__fixtures__/colorSchemes/forest.icls", "utf8"),
  });
  mocks.write.mockResolvedValue({ status: "ok", data: null });
  useProject.setState({ settings: structuredClone(DEFAULT_SETTINGS), project: null });
  openSettings("editor.colorScheme");
});

describe("scheme actions", () => {
  beforeEach(() => schemePage("editor.colorScheme"));
  it("offers the scheme actions from the gear menu", async () => {
    fireEvent.click(screen.getByRole("button", { name: "Show Scheme Actions" }));
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual([
      "Import…",
      "Export…",
      "Restore",
    ]);
    expect(screen.getByRole("menuitem", { name: "Restore" })).toHaveAttribute("aria-disabled", "true");
    expect(screen.queryByRole("menuitem", { name: "Delete…" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("menuitem", { name: "Import…" }));
    await waitFor(() => expect(value("colorScheme")).toMatch(/^custom-/));
  });
  it("imports and selects in global scope, exports and confirms deletion", async () => {
    await run("import");
    const id = value("colorScheme") as string;
    expect(id).toMatch(/^custom-/);
    expect(screen.getByRole("status")).toHaveTextContent("Applied 16 values; skipped 2");
    expect(Object.values(useSettingsDialog.getState().staged).every((s) => s.scope === "global")).toBe(true);
    await run("export");
    expect(mocks.write).toHaveBeenCalledWith("/schemes/export.icls", expect.any(String));
    expect(
      new TextDecoder().decode(Uint8Array.from(atob(mocks.write.mock.calls[0]![1]), (c) => c.charCodeAt(0))),
    ).toContain('name="Forest &amp; Moss"');
    mocks.confirm.mockResolvedValueOnce(false);
    await run("delete");
    expect(value("colorScheme")).toBe(id);
    mocks.confirm.mockResolvedValueOnce(true);
    await run("delete");
    expect(value("colorScheme")).toBe("theme-default");
    expect(value("customSchemes")).toEqual({});
  });

  it("accepts file paths from action callers and keeps the same import/export flow", async () => {
    await act(async () => {
      await executeAction("editor.colorScheme.import", "/chosen/custom.icls");
    });
    expect(mocks.open).not.toHaveBeenCalled();
    expect(mocks.read).toHaveBeenCalledWith("/chosen/custom.icls");
    expect(value("colorScheme")).toMatch(/^custom-/);
    await act(async () => {
      await executeAction("editor.colorScheme.export", "/chosen/custom-export.icls");
    });
    expect(mocks.save).not.toHaveBeenCalled();
    expect(mocks.write).toHaveBeenCalledWith("/chosen/custom-export.icls", expect.any(String));
  });

  it("supports cancel, keep both and overwrite collisions", async () => {
    await run("import");
    const first = value("colorScheme");
    mocks.ask.mockResolvedValueOnce({ button: "cancel" });
    await run("import");
    expect(value("colorScheme")).toBe(first);
    mocks.ask.mockResolvedValueOnce({ button: "both" });
    await run("import");
    expect(Object.values(value("customSchemes") as Record<string, { name: string }>).map((s) => s.name)).toEqual([
      "Forest & Moss",
      "Forest & Moss (2)",
    ]);
    act(() =>
      stage("editor.colorScheme", "global", "editor.colorOverrides", {
        [first as string]: { keyword: { foreground: "#ff0000" } },
      }),
    );
    mocks.ask.mockResolvedValueOnce({ button: "overwrite" });
    await run("import");
    expect(value("colorScheme")).toBe(first);
    expect(value("colorOverrides")).toEqual({});
    expect(Object.keys(value("customSchemes") as object)).toHaveLength(2);
  });

  it("shows a malformed-file error without staging any changes", async () => {
    mocks.read.mockResolvedValueOnce({ status: "ok", data: '<scheme name="bad">' });
    await run("import");
    await waitFor(() =>
      expect(mocks.error).toHaveBeenCalledWith("Import Scheme", expect.stringContaining("Invalid .icls color scheme")),
    );
    expect(useSettingsDialog.getState().staged).toEqual({});
  });

  it("offers .xml scheme files in the chooser and imports one (#2714)", async () => {
    mocks.open.mockResolvedValueOnce("/downloads/Material Darker.xml");
    mocks.read.mockResolvedValueOnce({
      status: "ok",
      data: readFileSync("src/platform/__fixtures__/colorSchemes/material-darker.xml", "utf8"),
    });
    await run("import");
    expect(mocks.open).toHaveBeenCalledWith({
      multiple: false,
      filters: [{ name: "IntelliJ Color Scheme", extensions: ["icls", "xml"] }],
    });
    expect(value("colorScheme")).toMatch(/^custom-/);
    expect(screen.getByRole("status")).toHaveTextContent("Applied 13 values; skipped 2");
    const schemes = value("customSchemes") as Record<string, { name: string }>;
    expect(Object.values(schemes).some((s) => s.name === "Material Darker")).toBe(true);
  });

  it("names a scheme without a name attribute after its file (#2714)", async () => {
    mocks.open.mockResolvedValueOnce("/downloads/one-dark-wrapped.xml");
    mocks.read.mockResolvedValueOnce({
      status: "ok",
      data: readFileSync("src/platform/__fixtures__/colorSchemes/one-dark-wrapped.xml", "utf8"),
    });
    await run("import");
    const schemes = value("customSchemes") as Record<string, { name: string }>;
    expect(Object.values(schemes).some((s) => s.name === "one-dark-wrapped")).toBe(true);
  });
});

describe("Git colors", () => {
  it("groups inline blame and project view attributes and overrides the preview", () => {
    act(() => stage("editor.colorScheme", "global", "editor.colorScheme", "dark"));
    schemePage("editor.colorScheme.git");
    const tree = screen.getByRole("tree", { name: "Color scheme attributes" });
    expect(within(tree).getByRole("treeitem", { name: "Editor inline blame" })).toBeInTheDocument();
    expect(within(tree).getByRole("treeitem", { name: "Project View" })).toBeInTheDocument();
    const preview = screen.getByLabelText("Color scheme preview");
    act(() => fireEvent.click(within(preview).getByText(/^Kitov/)));
    expect(screen.getByRole("treeitem", { name: "Author", selected: true })).toBeInTheDocument();
    act(() => fireEvent.click(screen.getByRole("checkbox", { name: "Foreground" })));
    expect(value("colorOverrides")).toEqual({ dark: { gitBlameAuthor: { foreground: "#808080" } } });
    expect(preview.style.getPropertyValue("--git-blame-author")).toBe("#808080");
  });

  it("selects a project view branch colour from the preview suffix", () => {
    act(() => stage("editor.colorScheme", "global", "editor.colorScheme", "dark"));
    schemePage("editor.colorScheme.git");
    const preview = screen.getByLabelText("Color scheme preview");
    act(() => fireEvent.click(within(preview).getByText("feature/login")));
    expect(screen.getByRole("treeitem", { name: "Local branch decoration", selected: true })).toBeInTheDocument();
  });

  it("lets a project view branch decoration be set bold and italic (#3385)", () => {
    act(() => stage("editor.colorScheme", "global", "editor.colorScheme", "dark"));
    schemePage("editor.colorScheme.git");
    const preview = screen.getByLabelText("Color scheme preview");
    act(() => fireEvent.click(within(preview).getByText("feature/login")));
    const bold = screen.getByRole("checkbox", { name: "Bold" });
    expect(bold).toBeEnabled();
    act(() => fireEvent.click(bold));
    expect(value("colorOverrides")).toEqual({ dark: { gitLocalBranch: { bold: true } } });
  });
});
