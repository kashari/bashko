import { expect, it } from "vitest";
import { EditorState } from "@codemirror/state";
import { intentionProviders } from "@/editor/api";
import { lspExtensions } from "./index";

it("shows code without offering to rewrite it", () => {
  const extensions = lspExtensions({ path: "/p/a.py", language: "python", doc: 1 } as never);
  const state = EditorState.create({ doc: "x = 1\n", extensions });
  expect(state.facet(intentionProviders)).toHaveLength(0);
});
