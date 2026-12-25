import { afterEach, beforeEach, expect, it } from "vitest";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { java } from "@codemirror/lang-java";
import { useProject } from "@/platform/project";
import { clipboardDocumentPath } from "./clipboard";
import { documentLanguage, renderDocComments, renderedDocsExtension } from "./renderedDocs";

const DOC = ["/**", " * Books a room.", " */", "class Rooms {}"].join("\n");

let view: EditorView | null = null;
let calls: unknown[] = [];

beforeEach(() => {
  calls = [];
  useProject.setState({ project: { root: "/proj", trusted: true } as never });
});

afterEach(() => {
  view?.destroy();
  view = null;
  useProject.setState({ project: null });
});

function open(path = "/proj/src/A.java") {
  view = new EditorView({
    parent: document.body,
    state: EditorState.create({
      doc: DOC,
      extensions: [
        java(),
        renderedDocsExtension,
        renderDocComments.of(true),
        clipboardDocumentPath.of(path),
        documentLanguage.of("java"),
      ],
    }),
  });
  return view;
}

const widget = (v: EditorView) => v.dom.querySelector<HTMLElement>(".cm-openidea-renderedDoc")!;

it("shows nothing from the plugin in an untrusted project", async () => {
  useProject.setState({ project: { root: "/proj", trusted: false } as never });
  const v = open("/proj/src/C.java");
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(calls.length).toBe(0);
  expect(widget(v).textContent).toContain("Books a room.");
});
