/**
 * Outline-based navigation: Next / Previous Method (⌃⇧↓ / ⌃⇧↑) and Super
 * Method (⌘U). The outline is the language server's document symbols, or
 * tree-sitter's without a server (`doc_outline`).
 */
import { type HierarchyItem, type OutlineItem, type Pos, type SymbolKind } from "@/platform/ipc";

const METHODS = new Set<SymbolKind>(["function", "method", "constructor"]);
const TYPES = new Set<SymbolKind>(["class", "interface", "struct", "enum", "trait", "module", "namespace"]);

const before = (a: Pos, b: Pos) => a.line < b.line || (a.line === b.line && a.col <= b.col);
const inside = (i: OutlineItem, p: Pos) => before(i.range.start, p) && before(p, i.range.end);

interface CaretMember {
  /** Innermost method at the caret. */
  method: OutlineItem | null;
  /** Innermost type around the caret (around `method` when there is one). */
  type: OutlineItem | null;
}

export function memberAt(outline: readonly OutlineItem[], caret: Pos): CaretMember {
  let method: OutlineItem | null = null;
  let type: OutlineItem | null = null;
  let level: readonly OutlineItem[] = outline;
  for (;;) {
    const hit = level.find((i) => inside(i, caret));
    if (!hit) break;
    if (METHODS.has(hit.kind)) method = hit;
    else if (TYPES.has(hit.kind) && !method) type = hit;
    level = hit.children;
  }
  return { method, type };
}

/** `beta(int)` (jdtls) and `beta` name the same method. */
export const baseName = (name: string) => name.replace(/\s*[(<].*$/, "");

/** The text between a signature's parentheses, respecting nested `()`, `<>` and `[]`. */
function parameterText(text: string): string | null {
  const open = text.indexOf("(");
  if (open < 0) return null;
  let depth = 0;
  let angle = 0;
  for (let i = open; i < text.length; i++) {
    const c = text[i]!;
    if (c === "<") angle++;
    else if (c === ">" && angle > 0) angle--;
    else if (angle > 0) continue;
    else if (c === "(") depth++;
    else if (c === ")" && --depth === 0) return text.slice(open + 1, i);
  }
  return null;
}

/** A parameter without its name (`String s` → `String`, `String args[]` → `String[]`). */
function parameterType(parameter: string): string {
  let text = parameter.replace(/\s+/g, " ").trim();
  if (!text) return "";
  // Modifiers and type annotations are not part of the type.
  text = text.replace(/^(?:(?:final|@[\w.]+(?:\([^)]*\))?)\s+)+/, "").trim();
  // The last space outside `<...>`, `(...)` and `[...]` separates the type from the parameter name.
  let angle = 0;
  let brackets = 0;
  let space = -1;
  for (let i = 0; i < text.length; i++) {
    const c = text[i]!;
    if (c === "<") angle++;
    else if (c === ">" && angle > 0) angle--;
    else if (c === "[") brackets++;
    else if (c === "]" && brackets > 0) brackets--;
    else if (c === " " && angle === 0 && brackets === 0) space = i;
  }
  if (space < 0) return text;
  const type = text.slice(0, space).trim();
  const name = text.slice(space + 1);
  const dims = /^[\p{L}_$][\p{L}\p{N}_$]*((?:\[\])+)$/u.exec(name)?.[1];
  if (dims) return type + dims;
  return /^[\p{L}_$][\p{L}\p{N}_$]*$/u.test(name) ? type : text;
}

/** The parameter types of `text`, or null when it names no parameters. */
function parameterTypes(text: string): string[] | null {
  const raw = parameterText(text);
  if (raw === null) return null;
  const types: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i <= raw.length; i++) {
    const c = raw[i];
    if (i === raw.length || (c === "," && depth === 0)) {
      const type = parameterType(raw.slice(start, i));
      if (type) types.push(type);
      start = i + 1;
    } else if (c === "<" || c === "(" || c === "[") depth++;
    else if ((c === ">" || c === ")" || c === "]") && depth > 0) depth--;
  }
  return types;
}

/**
 * The signature a server names a method with. jdtls writes it in the name (`eat(String)`,
 * `eat(String) : void`); java-analyzer writes a bare name and puts the parameters in `detail`
 * (`eat` + `(String s): void`). Parameter names are dropped, so both forms compare equal.
 */
export function methodSignature(name: string, detail?: string | null): string {
  const direct = parameterTypes(name);
  if (direct) return `${baseName(name)}(${direct.join(", ")})`;
  const fromDetail = detail?.trim().startsWith("(") ? parameterTypes(detail) : null;
  if (fromDetail) return `${baseName(name)}(${fromDetail.join(", ")})`;
  // No parameter list anywhere: the bare name, without a return type some servers append.
  return name.replace(/\s*:.*$/, "").trim();
}

/** The signature of an outline method, from its `name` and the `detail` its server sends. */
export const outlineSignature = (item: OutlineItem): string => methodSignature(item.name, item.detail);

/** The outline node of the type declared at `item` (found by position). */
export function typeOf(outline: readonly OutlineItem[], item: HierarchyItem): OutlineItem | null {
  const at = item.selectionRange.start;
  const find = (items: readonly OutlineItem[]): OutlineItem | null => {
    for (const i of items) {
      if (TYPES.has(i.kind) && i.selection_range.start.line === at.line) return i;
      const deeper = inside(i, at) ? find(i.children) : null;
      if (deeper) return deeper;
    }
    return null;
  };
  return find(outline);
}
