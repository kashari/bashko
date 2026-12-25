/**
 * CSS custom properties from the whole project: `var(--…)` completion (the document's own
 * declarations first, values in the type column, a swatch for colors) and the hover over
 * `var(--x)`. The language server only sees the open stylesheet; declarations come from
 * the backend (`web_css_variables`: the document's text plus the project index).
 */
import type { EditorView } from "@codemirror/view";
import { whenSynced } from "@/editor/api";
import { call, commands, isTauri, type CssVariable, type Hover } from "@/platform/ipc";
import { basename } from "@/platform/project";
import { lspDoc } from "./lsp";
import { offsetToPos } from "./positions";

export const STYLESHEETS = new Set(["css", "scss", "less"]);

/** The `--name` of a `var(--name)` on `line` that covers column `col`. */
export function cssVariableAt(line: string, col: number): { name: string; from: number; to: number } | null {
  for (const m of line.matchAll(/\bvar\(\s*(--[\w-]+)/g)) {
    const to = m.index + m[0].length;
    const from = to - m[1]!.length;
    if (col >= from && col <= to) return { name: m[1]!, from, to };
  }
  return null;
}

const NOT_SWATCH = /^(?:inherit|initial|unset|revert|revert-layer|currentcolor)$/i;

/** The value as a CSS color, when the browser parses it as one (not `var(…)`: that is always "valid"). */
export function swatchColor(value: string | null): string | null {
  const color = value?.replace(/\s*!important$/i, "");
  if (!color || /var\(/i.test(color) || NOT_SWATCH.test(color)) return null;
  return typeof CSS !== "undefined" && CSS.supports?.("color", color) ? color : null;
}

async function variablesOf(doc: number, view: EditorView | undefined): Promise<CssVariable[]> {
  if (view) await whenSynced(view);
  return call(commands.webCssVariables(doc)).catch(() => []);
}

/** Hover over `var(--x)`: each declaration with its value and file. */
function variableHoverMarkdown(name: string, vars: readonly CssVariable[]): string | null {
  const lines = vars
    .filter((v) => v.name === name)
    .map((v) => `${name}: ${v.value ?? ""}; /* ${basename(v.location.path)}:${v.location.range.start.line + 1} */`);
  return lines.length ? "```css\n" + lines.join("\n") + "\n```" : null;
}

export async function cssVariableHover(view: EditorView, pos: number): Promise<Hover | null> {
  const doc = view.state.facet(lspDoc);
  if (!doc || doc.virtual || !STYLESHEETS.has(doc.language) || !isTauri()) return null;
  const line = view.state.doc.lineAt(pos);
  const at = cssVariableAt(line.text, pos - line.from);
  if (!at) return null;
  const value = variableHoverMarkdown(at.name, await variablesOf(doc.doc, view));
  if (!value) return null;
  const range = {
    start: offsetToPos(view.state.doc, line.from + at.from),
    end: offsetToPos(view.state.doc, line.from + at.to),
  };
  return { contents: { kind: "markdown", value }, range };
}
