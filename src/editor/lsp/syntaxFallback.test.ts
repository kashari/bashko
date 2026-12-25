import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorState, Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import type { IdeError, Locals, NodeAt, Range, SymbolMatch, SyntaxNode } from "@/bindings";

type R<T> = Promise<{ status: "ok"; data: T } | { status: "error"; error: IdeError }>;
const ok = <T>(data: T) => Promise.resolve({ status: "ok" as const, data });
const unavailable = () =>
  Promise.resolve({ status: "error" as const, error: { kind: "unavailable", message: "no server" } as IdeError });

const cmd = {
  lspHover: vi.fn((): R<unknown> => ok(null)),
  lspDocumentLinks: vi.fn(() => ok([])),
  cancelRequest: vi.fn(() => ok(null)),
  lspGoto: vi.fn((): R<unknown> => unavailable()),
  lspDocumentHighlights: vi.fn((): R<unknown> => unavailable()),
  lspPrepareRename: vi.fn((): R<unknown> => unavailable()),
  lspRename: vi.fn((): R<unknown> => unavailable()),
  syntaxSupport: vi.fn(() => ok({ tree: true, locals: true })),
  syntaxLocals: vi.fn((): R<Locals> => ok({ status: "noIdentifier" })),
  syntaxNodeAt: vi.fn((): R<NodeAt | null> => ok(null)),
  syntaxIdentifiers: vi.fn((): R<unknown> => ok([])),
  syntaxErrors: vi.fn((): R<unknown> => ok({ errors: [], truncated: false })),
  findSymbols: vi.fn((): R<SymbolMatch[]> => ok([])),
  navIndexDefinitions: vi.fn((): R<SymbolMatch[]> => ok([])),
  navResolveModule: vi.fn((): R<string | null> => ok(null)),
  fsReadText: vi.fn((): R<string> => ok("")),
  applyWorkspaceEdit: vi.fn((): R<unknown> => ok(null)),
};

vi.mock("@/platform/ipc", async (orig) => {
  const actual = await orig<typeof import("@/platform/ipc")>();
  return { ...actual, isTauri: () => true, commands: { ...actual.commands, ...cmd } };
});

const executeAction = vi.hoisted(() => vi.fn());
vi.mock("@/platform/actions", async (orig) => {
  const actual = await orig<typeof import("@/platform/actions")>();
  executeAction.mockImplementation(actual.executeAction);
  return { ...actual, executeAction };
});

const openFile = vi.fn(async () => {});
const { provideEditorService } = await import("@/workbench/contributions");
provideEditorService({ openFile } as never);

const fb = await import("./syntaxFallback");
const { gotoTargets, navigationExtension, highlightUsages } = await import("./navigation");
const { lspDoc } = await import("./lsp");
const { invalidateConfigurationNavigation } = await import("./configurationNavigation");
const { closePopup } = await import("./popupStore");

const r = (line: number, col: number, endCol: number): Range => ({ start: { line, col }, end: { line, col: endCol } });
const node = (kind: string, range: Range, field: string | null = null): SyntaxNode => ({
  kind,
  range,
  field,
  named: true,
  error: false,
  missing: false,
  hasError: false,
});
const sym = (name: string, kind: SymbolMatch["kind"], path: string, container: string | null = null): SymbolMatch => ({
  name,
  kind,
  container,
  path,
  relPath: path.slice(1),
  range: r(3, 4, 4 + name.length),
  definition: true,
  score: 1,
  indices: [],
});
const local = (over: Partial<Extract<Locals, { status: "local" }>["symbol"]> = {}): Locals => ({
  status: "local",
  symbol: {
    name: "x",
    kind: "var",
    definition: r(0, 6, 7),
    scope: { start: { line: 0, col: 0 }, end: { line: 9, col: 0 } },
    references: [r(1, 2, 3)],
    certain: true,
    conflicts: [],
    ...over,
  },
});

const views: EditorView[] = [];
function editor(doc: string, language = "typescript", anchor = 0, path = "/p/a.ts") {
  const view = new EditorView({
    state: EditorState.create({
      doc,
      selection: { anchor },
      extensions: [lspDoc.of({ doc: 7, path, language, uiMode: null, readOnly: false }), navigationExtension()],
    }),
    parent: document.body,
  });
  views.push(view);
  return view;
}

beforeEach(() => {
  invalidateConfigurationNavigation();
  for (const f of Object.values(cmd)) f.mockClear();
  openFile.mockClear();
  closePopup();
});
afterEach(() => views.splice(0).forEach((v) => v.destroy()));

describe("usageRole / filterSymbols", () => {
  it("reads the role from the tree", () => {
    const id = r(0, 0, 3);
    expect(fb.usageRole({ node: node("type_identifier", id), ancestors: [] })).toBe("type");
    expect(fb.usageRole({ node: node("identifier", id, "function"), ancestors: [node("call_expression", id)] })).toBe(
      "call",
    );
    expect(fb.usageRole({ node: node("identifier", id, "name"), ancestors: [node("method_invocation", id)] })).toBe(
      "call",
    );
    expect(fb.usageRole({ node: node("identifier", id, "constructor"), ancestors: [node("new_expression", id)] })).toBe(
      "new",
    );
    expect(fb.usageRole({ node: node("identifier", id), ancestors: [node("binary_expression", id)] })).toBe("other");
    expect(fb.usageRole(null)).toBe("other");
  });

  it("keeps exact names whose kind fits the role", () => {
    const all = [
      sym("Foo", "class", "/a"),
      sym("Foo", "function", "/b"),
      sym("Foo", "field", "/c"),
      sym("Foobar", "class", "/d"),
      sym("Foo", "file", "/e"),
    ];
    expect(fb.filterSymbols(all, "Foo", "type").map((s) => s.path)).toEqual(["/a"]);
    expect(fb.filterSymbols(all, "Foo", "call").map((s) => s.path)).toEqual(["/a", "/b"]);
    expect(fb.filterSymbols(all, "Foo", "other").map((s) => s.path)).toEqual(["/a", "/b", "/c"]);
  });

  it("only keeps declarations from the same language family", () => {
    expect(fb.compatibleFiles("/a/Main.kt", "/b/Util.java")).toBe(true);
    expect(fb.compatibleFiles("/a/app.tsx", "/b/util.js")).toBe(true);
    expect(fb.compatibleFiles("/a/pets.rb", "/b/util.lua")).toBe(false);
    expect(fb.compatibleFiles("/a/x.lua", "/b/y.lua")).toBe(true);
    expect(fb.compatibleFiles("/a/Makefile", "/b/y.lua")).toBe(true);
  });

  it("ranks the current file and same-extension files first", () => {
    const t = (path: string) => ({ path, range: r(0, 0, 1) });
    expect(fb.rankTargets([t("/z.kt"), t("/b.ts"), t("/a.py"), t("/me.ts")], "/me.ts").map((x) => x.path)).toEqual([
      "/me.ts",
      "/b.ts",
      "/a.py",
      "/z.kt",
    ]);
  });
});

describe("declarationFallback", () => {
  const doc = { doc: 7, path: "/p/a.ts", language: "typescript" };
  const text = Text.of(["const x = 1;", "  x + foo();"]);

  it("jumps to a certain local definition without asking the index", async () => {
    cmd.syntaxLocals.mockReturnValueOnce(ok(local()));
    expect(await fb.declarationFallback(doc, text, { line: 1, col: 2 })).toEqual({
      kind: "targets",
      targets: [{ path: "/p/a.ts", range: r(0, 6, 7), name: "x" }],
      ambiguous: false,
    });
    expect(cmd.findSymbols).not.toHaveBeenCalled();
  });

  it("offers every same-scope declaration when the local is ambiguous", async () => {
    cmd.syntaxLocals.mockReturnValueOnce(ok(local({ certain: false, conflicts: [r(4, 4, 5)] })));
    const res = await fb.declarationFallback(doc, text, { line: 1, col: 2 });
    expect(res).toMatchObject({ kind: "targets", ambiguous: true });
    expect(res.kind === "targets" && res.targets.map((t) => t.range.start.line)).toEqual([0, 4]);
  });

  it("looks non-locals up in the index by exact name and role", async () => {
    cmd.syntaxLocals.mockReturnValueOnce(
      ok({ status: "notLocal", name: "foo", range: r(1, 6, 9), reason: "unresolved" }),
    );
    cmd.syntaxNodeAt.mockReturnValueOnce(
      ok({ node: node("identifier", r(1, 6, 9), "function"), ancestors: [node("call_expression", r(1, 6, 11))] }),
    );
    cmd.findSymbols.mockReturnValueOnce(
      ok([
        sym("foo", "function", "/p/b.ts", "util"),
        sym("foo", "field", "/p/c.ts"),
        sym("foobar", "function", "/p/d.ts"),
      ]),
    );
    const res = await fb.declarationFallback(doc, text, { line: 1, col: 7 });
    expect(cmd.findSymbols).toHaveBeenCalledWith("foo", "all", 500);
    expect(res).toEqual({
      kind: "targets",
      targets: [
        { path: "/p/b.ts", range: r(3, 4, 7), name: "foo", kind: "function", container: "util", definition: true },
      ],
      ambiguous: false,
    });
  });

  it("takes the Java class the file imports among same-named ones", async () => {
    const java = { doc: 1, path: "/p/src/com/example/Demo.java", language: "java" };
    const source = Text.of(["package com.example;", "", "import com.example.a.User;", "", "class Demo { User u; }"]);
    cmd.syntaxLocals.mockReturnValueOnce(
      ok({ status: "notLocal", name: "User", range: r(4, 13, 17), reason: "unresolved" }),
    );
    cmd.syntaxNodeAt.mockReturnValueOnce(ok({ node: node("type_identifier", r(4, 13, 17)), ancestors: [] }));
    cmd.findSymbols.mockReturnValueOnce(
      ok([
        sym("User", "class", "/p/src/com/example/b/User.java"),
        sym("User", "class", "/p/src/com/example/a/User.java"),
      ]),
    );
    cmd.fsReadText.mockImplementation((path?: unknown) =>
      ok(`package ${String(path).includes("/a/") ? "com.example.a" : "com.example.b"};\n\npublic class User {}`),
    );
    const res = await fb.declarationFallback(java, source, { line: 4, col: 14 });
    expect(res).toMatchObject({
      kind: "targets",
      targets: [{ path: "/p/src/com/example/a/User.java" }],
      ambiguous: false,
    });
    cmd.fsReadText.mockReset();
    cmd.fsReadText.mockImplementation(() => ok(""));
  });

  it("does not filter members by role", async () => {
    cmd.syntaxLocals.mockReturnValueOnce(ok({ status: "notLocal", name: "foo", range: r(1, 6, 9), reason: "member" }));
    cmd.syntaxNodeAt.mockReturnValueOnce(ok({ node: node("property_identifier", r(1, 6, 9)), ancestors: [] }));
    cmd.findSymbols.mockReturnValueOnce(
      ok([sym("foo", "method", "/p/b.ts", "A"), sym("foo", "field", "/p/c.ts", "B")]),
    );
    const res = await fb.declarationFallback(doc, text, { line: 1, col: 7 });
    expect(res).toMatchObject({ kind: "targets", ambiguous: true });
  });

  it("can reject a member reported by locals without querying the index", async () => {
    cmd.syntaxLocals.mockReturnValueOnce(ok({ status: "notLocal", name: "foo", range: r(1, 6, 9), reason: "member" }));
    const res = await fb.declarationFallback(doc, text, { line: 1, col: 7 }, undefined, false);
    expect(res).toEqual({ kind: "targets", targets: [], ambiguous: false });
    expect(cmd.syntaxNodeAt).not.toHaveBeenCalled();
    expect(cmd.findSymbols).not.toHaveBeenCalled();
  });

  it("can reject a C field node when locals are unavailable", async () => {
    cmd.syntaxSupport.mockReturnValueOnce(ok({ tree: true, locals: false }));
    cmd.syntaxNodeAt.mockReturnValueOnce(ok({ node: node("field_identifier", r(1, 6, 9)), ancestors: [] }));
    const res = await fb.declarationFallback(
      { ...doc, language: "c-fields" },
      text,
      { line: 1, col: 7 },
      undefined,
      false,
    );
    expect(res).toEqual({ kind: "targets", targets: [], ambiguous: false });
    expect(cmd.findSymbols).not.toHaveBeenCalled();
  });

  it("keeps a no-identifier answer empty outside macro replacement bodies", async () => {
    cmd.syntaxLocals.mockReturnValueOnce(ok({ status: "noIdentifier" }));
    cmd.syntaxNodeAt.mockReturnValueOnce(ok({ node: node("identifier", r(1, 6, 9)), ancestors: [] }));
    const res = await fb.declarationFallback(doc, text, { line: 1, col: 7 });
    expect(res).toEqual({ kind: "targets", targets: [], ambiguous: false });
    expect(cmd.findSymbols).not.toHaveBeenCalled();
  });

  it("uses the node text for languages without locals, and gives up without a grammar", async () => {
    cmd.syntaxSupport.mockReturnValueOnce(ok({ tree: true, locals: false }));
    cmd.syntaxNodeAt.mockReturnValueOnce(ok({ node: node("identifier", r(1, 6, 9)), ancestors: [] }));
    await fb.declarationFallback({ ...doc, language: "nolocals" }, text, { line: 1, col: 7 });
    expect(cmd.findSymbols).toHaveBeenCalledWith("foo", "all", 500);
    cmd.syntaxSupport.mockReturnValueOnce(ok({ tree: false, locals: false }));
    expect(await fb.declarationFallback({ ...doc, language: "nogrammar" }, text, { line: 0, col: 0 })).toEqual({
      kind: "unsupported",
    });
  });

  it("answers a Vue component from the <script> region's shifted coordinates", async () => {
    cmd.syntaxSupport.mockReturnValueOnce(ok({ tree: true, locals: true }));
    // The backend answers a script region's local in document coordinates.
    cmd.syntaxLocals.mockReturnValueOnce(ok(local({ name: "size", definition: r(9, 6, 10) })));
    const res = await fb.declarationFallback({ ...doc, path: "/p/App.vue", language: "vue" }, text, {
      line: 9,
      col: 6,
    });
    expect(res).toEqual({
      kind: "targets",
      targets: [{ path: "/p/App.vue", range: r(9, 6, 10), name: "size" }],
      ambiguous: false,
    });
  });
});

describe("rename helpers", () => {
  it("only highlights certain locals", () => {
    expect(fb.localHighlights(local())).toEqual([
      { range: r(0, 6, 7), kind: "write" },
      { range: r(1, 2, 3), kind: "text" },
    ]);
    expect(fb.localHighlights(local({ certain: false }))).toBeNull();
    expect(fb.localHighlights({ status: "notLocal", name: "x", range: r(0, 0, 1), reason: "topLevel" })).toBeNull();
  });
});

describe("navigation wiring", () => {
  it.each(["vue", "html", "svelte", "jsp"])("keeps %s server answers ahead of syntax", async (language) => {
    const target = { path: `/p/a.${language}`, range: r(0, 6, 7), uri: null };
    const view = editor("const x = 1;\nx;", language, 13, target.path);
    cmd.lspGoto.mockReturnValueOnce(ok([target]));
    await gotoTargets(view, "definition");
    expect(openFile).toHaveBeenCalledWith(target.path, { selection: target.range.start, focus: true });
    expect(cmd.syntaxLocals).not.toHaveBeenCalled();
    expect(cmd.syntaxNodeAt).not.toHaveBeenCalled();
    invalidateConfigurationNavigation();
    cmd.lspGoto.mockReturnValueOnce(ok([]));
    await gotoTargets(view, "definition");
    expect(openFile).toHaveBeenCalledOnce();
    expect(cmd.syntaxLocals).not.toHaveBeenCalled();
  });

  it("respects an empty server answer", async () => {
    cmd.lspGoto.mockReturnValueOnce(ok([]));
    const view = editor("const x = 1;\nx;", "typescript", 13);
    await gotoTargets(view, "definition");
    expect(cmd.syntaxLocals).not.toHaveBeenCalled();
    expect(document.querySelector(".cm-lsp-hint")?.textContent).toBe("Cannot find declaration to go to");
  });

  function clangCall(language: string, name = "indirect_call") {
    const text = `#include "direct.h"\nint main(void) { return ${name}(); }\n`;
    const path = language === "cpp" || language === "objective-cpp" ? "/p/main.cpp" : "/p/main.c";
    const col = text.split("\n")[1]!.indexOf(name);
    const range = r(1, col, col + name.length);
    const at: NodeAt = {
      node: node("identifier", range, "function"),
      ancestors: [node("call_expression", r(1, 0, text.split("\n")[1]!.length))],
    };
    cmd.syntaxLocals.mockReturnValueOnce(ok({ status: "notLocal", name, range, reason: "topLevel" }));
    cmd.syntaxNodeAt.mockReturnValueOnce(ok(at));
    const view = editor(text, language, text.indexOf(name) + 2, path);
    return { view, path, range, at, name };
  }

  it("keeps a legitimate declaration self target instead of replacing it from the index", async () => {
    const name = "indirect_call";
    const range = r(0, 4, 4 + name.length);
    const path = "/p/main.c";
    cmd.lspGoto.mockReturnValueOnce(ok([{ path, range }]));
    cmd.syntaxNodeAt.mockReturnValueOnce(
      ok({
        node: node("identifier", range, "declarator"),
        ancestors: [node("function_declarator", r(0, 0, 4 + name.length + 8))],
      }),
    );
    const view = editor(`int ${name}(void) { return 0; }\n`, "c", 6, path);
    await gotoTargets(view, "definition");
    expect(cmd.findSymbols).not.toHaveBeenCalled();
    expect(openFile).not.toHaveBeenCalled();
  });

  it("keeps clangd's original self target when the local index has no better answer", async () => {
    const { view, path, range, at } = clangCall("c");
    cmd.lspGoto.mockReturnValueOnce(ok([{ path, range }]));
    cmd.syntaxNodeAt.mockReturnValueOnce(ok(at));
    await gotoTargets(view, "definition");
    expect(openFile).not.toHaveBeenCalled();
  });

  it("answers from the index when the server cannot resolve an import into a dependency project", async () => {
    cmd.lspGoto.mockReturnValueOnce(ok([]));
    cmd.navIndexDefinitions.mockReturnValueOnce(ok([sym("ParallelDims", "class", "/deps/engine/model.py")]));
    const view = editor("from torchtitan.distributed import ParallelDims;\n", "python", 35, "/p/a.py");
    await gotoTargets(view, "definition");
    expect(openFile).toHaveBeenCalledWith("/deps/engine/model.py", {
      selection: { line: 3, col: 4 },
      focus: true,
    });
  });

  it("still looks the imported name up, not the module path", async () => {
    cmd.lspGoto.mockReturnValueOnce(ok([]));
    cmd.navIndexDefinitions.mockReturnValueOnce(ok([sym("logger", "variable", "/deps/torchtitan/tools/logging.py")]));
    const view = editor("from torchtitan.tools.logging import logger;\n", "python", 39, "/p/a.py");
    await gotoTargets(view, "definition");
    expect(cmd.navResolveModule).not.toHaveBeenCalled();
    expect(openFile).toHaveBeenCalledWith("/deps/torchtitan/tools/logging.py", {
      selection: { line: 3, col: 4 },
      focus: true,
    });
  });

  it("stays on a declaration even when the server adds another target", async () => {
    // A MyBatis mapper method: the server answers the method itself, the plugin its XML statement.
    cmd.lspGoto.mockReturnValueOnce(
      ok([
        { path: "/p/UserMapper.xml", range: r(3, 16, 24) },
        { path: "/p/UserMapper.java", range: r(3, 11, 19) },
      ]),
    );
    const view = editor(
      "package demo;\n\npublic interface UserMapper {\n    String findName(Long id);\n}\n",
      "java",
      58,
      "/p/UserMapper.java",
    );
    await gotoTargets(view, "definition");
    expect(openFile).not.toHaveBeenCalled();
  });

  it("keeps the server error when the language has no grammar", async () => {
    cmd.syntaxSupport.mockReturnValueOnce(ok({ tree: false, locals: false }));
    const view = editor("x", "plain-nogrammar", 0);
    await gotoTargets(view, "definition");
    expect(document.querySelector(".cm-lsp-hint")?.textContent).toBe("No language server available");
  });

  it("does not highlight non-locals from syntax", async () => {
    cmd.syntaxLocals.mockReturnValueOnce(ok({ status: "notLocal", name: "x", range: r(0, 0, 1), reason: "topLevel" }));
    const view = editor("x;", "typescript", 0);
    highlightUsages(view);
    await vi.waitFor(() =>
      expect(document.querySelector(".cm-lsp-hint")?.textContent).toBe("No language server available"),
    );
    expect(view.dom.querySelectorAll(".cm-lsp-occurrence")).toHaveLength(0);
  });
});

describe("modifier-hover navigation recovery", () => {
  const target = { path: "/p/target.ts", range: r(0, 0, 1), uri: null };
  let mac = false;
  beforeAll(async () => {
    mac = (await import("@/platform/keymap")).isMacHost();
  });
  function move(view: EditorView, pos = 0, primary = true) {
    vi.spyOn(view, "posAtCoords").mockReturnValue(pos);
    view.contentDOM.dispatchEvent(
      new MouseEvent("mousemove", {
        bubbles: true,
        metaKey: primary && mac,
        ctrlKey: primary && !mac,
      }),
    );
  }

  it.each(["yaml", "properties"])(
    "%s hover underlines without a popup and clicking reuses the target",
    async (language) => {
      cmd.lspGoto.mockReturnValueOnce(ok([target]));
      const view = editor("port: 8080", language);
      move(view, 1);
      await vi.waitFor(() => expect(view.dom.querySelector(".cm-lsp-link")?.textContent).toBe("port"));
      expect(cmd.lspHover).not.toHaveBeenCalled();
      view.contentDOM.dispatchEvent(
        new MouseEvent("mousedown", {
          bubbles: true,
          cancelable: true,
          metaKey: mac,
          ctrlKey: !mac,
        }),
      );
      await vi.waitFor(() => expect(openFile).toHaveBeenCalledOnce());
      expect(cmd.lspGoto).toHaveBeenCalledOnce();
      expect(view.dom.querySelector(".cm-lsp-nav-info")).toBeNull();
    },
  );

  it.each(["yaml", "properties"])("%s underlines the entire hyphenated configuration name", async (language) => {
    cmd.lspGoto.mockReturnValueOnce(ok([target]));
    const view = editor("driver-class-name: example.Driver", language);
    for (const pos of [1, 6, 8, 12, 15]) {
      move(view, pos);
      // oxlint-disable-next-line no-await-in-loop -- each caret move reuses the one-shot server answer and must be checked before the next
      await vi.waitFor(() => expect(view.dom.querySelector(".cm-lsp-link")?.textContent).toBe("driver-class-name"));
    }
    await gotoTargets(view, "definition", 14);
    expect(cmd.lspGoto).toHaveBeenCalledOnce();
    expect(openFile).toHaveBeenCalledOnce();
  });

  it("invalidates the hover marker after dependencies change", async () => {
    cmd.lspGoto.mockReturnValueOnce(ok([target]));
    const view = editor("port: 8080", "yaml");
    move(view, 1);
    await vi.waitFor(() => expect(view.dom.querySelector(".cm-lsp-link")).not.toBeNull());
    invalidateConfigurationNavigation();
    cmd.lspGoto.mockReturnValueOnce(ok([]));
    move(view, 1);
    await vi.waitFor(() => expect(view.dom.querySelector(".cm-lsp-link")).toBeNull());
    expect(cmd.lspGoto).toHaveBeenCalledTimes(2);
  });

  it("re-probes a stuck configuration lookup through the running request, without retaining its empty answer", async () => {
    let finish!: (value: Awaited<R<unknown>>) => void;
    cmd.lspGoto.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const view = editor("port: 8080", "yaml");
    vi.useFakeTimers();
    try {
      move(view, 1);
      await vi.advanceTimersByTimeAsync(3001);
      move(view, 1);
      await vi.advanceTimersByTimeAsync(0);
      expect(cmd.lspGoto).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
    finish({ status: "ok", data: [] });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(view.dom.querySelector(".cm-lsp-link")).toBeNull();
    cmd.lspGoto.mockReturnValueOnce(ok([target]));
    await gotoTargets(view, "definition", 1);
    expect(cmd.lspGoto).toHaveBeenCalledTimes(2);
    expect(openFile).toHaveBeenCalledOnce();
  });

  it("retries a transient server error instead of caching no target", async () => {
    cmd.lspGoto.mockReturnValueOnce(
      Promise.resolve({ status: "error", error: { kind: "internal", message: "timeout" } }),
    );
    const view = editor("foo");
    move(view);
    await new Promise((resolve) => setTimeout(resolve, 20));
    cmd.lspGoto.mockReturnValueOnce(ok([target]));
    move(view);
    await vi.waitFor(() => expect(view.dom.querySelector(".cm-lsp-link")?.textContent).toBe("foo"));
    expect(cmd.lspGoto).toHaveBeenCalledTimes(2);
  });

  it("re-probes a stuck word through the running request", async () => {
    let finish!: (value: Awaited<R<unknown>>) => void;
    cmd.lspGoto.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const view = editor("foo");
    vi.useFakeTimers();
    try {
      move(view);
      await vi.advanceTimersByTimeAsync(3001);
      move(view);
      await vi.advanceTimersByTimeAsync(0);
      expect(cmd.lspGoto).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
    finish(await ok([target]));
    await vi.waitFor(() => expect(view.dom.querySelector(".cm-lsp-link")?.textContent).toBe("foo"));
    expect(cmd.lspGoto).toHaveBeenCalledOnce();
  });

  it("ignores a late probe after moving to a different word", async () => {
    let finish!: (value: Awaited<R<unknown>>) => void;
    cmd.lspGoto.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    cmd.lspGoto.mockReturnValueOnce(ok([target]));
    const view = editor("foo bar");
    move(view);
    move(view, 4);
    await vi.waitFor(() => expect(view.dom.querySelector(".cm-lsp-link")?.textContent).toBe("bar"));
    finish({ status: "ok", data: [target] });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(view.dom.querySelector(".cm-lsp-link")?.textContent).toBe("bar");
  });
});

describe("same-document fragment navigation", () => {
  it.each(["definition", "declaration"] as const)(
    "follows Markdown HTML anchors through %s without a server",
    async (kind) => {
      const source = '[artist::order](#Artist-order)\n\n<a id="Artist-order"></a>';
      const view = editor(source, "markdown", source.indexOf("#Artist"), "/p/notes.md");
      await gotoTargets(view, kind);
      expect(view.state.selection.main.head).toBe(source.indexOf("id="));
      expect(openFile).not.toHaveBeenCalled();
    },
  );
});

it("reads a macro-body identifier with supplementary-plane letters whole", () => {
  const at = { node: { kind: "preproc_arg" } } as NodeAt;
  expect(fb.identifierText(Text.of(["#define A 𠮷x(1)"]), at, { line: 0, col: 12 })).toBe("𠮷x");
});
