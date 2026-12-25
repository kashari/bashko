/**
 * References that Go to Declaration and ⌘-click follow when the language
 * server has no definition there, in every language:
 *  - document links from the server (`textDocument/documentLink`: HTML `href`,
 *    CSS `url()`, Markdown links, `#include`, JSON `$schema`…);
 *  - without one, URLs in the text and quoted strings naming an existing file
 *    (IDEA's file references: `open("data/x.csv")`, `include_str!("a.txt")`).
 */
import type { Text } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { type EditorDocContext } from "@/editor/api";
import { call, commands, isTauri } from "@/platform/ipc";
import { openExternalUrl } from "@/platform/openUrl";
import { CJK_PUNCTUATION } from "@/platform/urlText";
import { executeAction } from "@/platform/actions";
import { editorService } from "@/workbench/contributions";
import { npmDependencyReference } from "./npmDependencies";

export type Reference =
  | { kind: "file"; from: number; to: number; path: string; fragment?: string | null }
  | { kind: "url"; from: number; to: number; url: string }
  /** A quoted path that still has to be resolved against the file system. */
  | { kind: "path"; from: number; to: number; value: string }
  /** A folder: revealed in the project view. */
  | { kind: "folder"; from: number; to: number; path: string }
  /** A link whose file does not exist (reported, never opened). */
  | { kind: "missing"; from: number; to: number; value: string };

const URL_END = `\\s"'\`<>()[\\]{}${CJK_PUNCTUATION}`;
const URL_RE = new RegExp(`\\b(?:https?:\\/\\/|mailto:)[^${URL_END}]+[^${URL_END},.;:!?]`, "g");
const QUOTED_RE = /"([^"\\\n]*)"|'([^'\\\n]*)'|`([^`\\\n]*)`/g;
const BARE_RE = /\]\(([^()\s]+)(?:\s+"[^"]*")?\)|\burl\(\s*([^()'"\s]+)\s*\)/g;
const MAX_PATH = 260;

export function looksLikePath(value: string): boolean {
  if (!value || value.length > MAX_PATH || /^[a-z][\w+.-]*:/i.test(value) || /[\s<>|*?]/.test(value)) return false;
  const bare = value.replace(/[?#].*$/, "");
  return /\//.test(bare) || /^\.{0,2}[\w@~-][\w.@~-]*\.[A-Za-z0-9]{1,8}$/.test(bare);
}

/** A URL or path-like quoted string at `offset`, found on its line. */
export function textReference(text: Text, offset: number): Reference | null {
  const line = text.lineAt(offset);
  const col = offset - line.from;
  for (const m of line.text.matchAll(URL_RE)) {
    if (col >= m.index && col <= m.index + m[0].length)
      return { kind: "url", from: line.from + m.index, to: line.from + m.index + m[0].length, url: m[0] };
  }
  const strings = [
    ...[...line.text.matchAll(QUOTED_RE)].map((m) => ({
      value: m[1] ?? m[2] ?? m[3] ?? "",
      from: m.index + 1,
      fragment: /\bhref\s*=\s*$/i.test(line.text.slice(0, m.index)),
    })),
    ...[...line.text.matchAll(BARE_RE)].map((m) => {
      const value = m[1] ?? m[2] ?? "";
      return { value, from: m.index + m[0].indexOf(value), fragment: m[1] !== undefined };
    }),
  ];
  for (const { value, from, fragment } of strings) {
    if (col < from || col > from + value.length || (!looksLikePath(value) && !(fragment && /^#[^\s]+$/.test(value))))
      continue;
    return { kind: "path", from: line.from + from, to: line.from + from + value.length, value };
  }
  return null;
}

async function isFile(path: string): Promise<boolean> {
  if (!isTauri()) return false;
  try {
    await call(commands.fsProbe(path));
    return true;
  } catch {
    return false;
  }
}

/** Resolves a `path` reference (in the backend, like IDEA's file references); null when nothing exists there. */
export async function resolvePath(ref: Reference, from: string): Promise<Reference | null> {
  if (ref.kind !== "path") return ref;
  if (ref.value.startsWith("#")) {
    try {
      return { kind: "file", from: ref.from, to: ref.to, path: from, fragment: decodeURIComponent(ref.value.slice(1)) };
    } catch {
      return null;
    }
  }
  if (!isTauri()) return null;
  const path = await call(commands.fsResolveReference(from, ref.value)).catch(() => null);
  if (!path) return null;
  const fragment = ref.value.split("#")[1] ?? null;
  return (await isFile(path))
    ? { kind: "file", from: ref.from, to: ref.to, path, fragment }
    : { kind: "folder", from: ref.from, to: ref.to, path };
}

// --- following ----------------------------------------------------------------

/** The offset a `#fragment` names in `text` of `path`: `L12[,5]`, an element id or a Markdown heading. */
export function fragmentOffset(text: string, path: string, fragment: string): number | null {
  const line = /^L(\d+)(?:[,:C](\d+))?$/i.exec(fragment);
  const lines = text.split("\n");
  if (line) {
    const n = Math.min(Number(line[1]) - 1, lines.length - 1);
    if (n < 0) return null;
    const col = Math.min(Math.max(Number(line[2] ?? 1) - 1, 0), lines[n]!.length);
    return lines.slice(0, n).reduce((a, l) => a + l.length + 1, 0) + col;
  }
  const esc = fragment.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  if (/\.(md|markdown|mdx)$/i.test(path)) {
    let offset = 0;
    for (const l of lines) {
      const h = /^#{1,6}\s+(.*?)\s*#*$/.exec(l);
      if (h && slug(h[1]!) === fragment.toLowerCase()) return offset;
      offset += l.length + 1;
    }
  }
  const m = new RegExp(`\\b(?:id|name)\\s*=\\s*["']?${esc}(?=["'\\s>])`).exec(text);
  return m ? m.index : null;
}

const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s-]/gu, "")
    .trim()
    .replace(/\s+/g, "-");

export async function followReference(ref: Reference): Promise<void> {
  if (ref.kind === "missing") throw new Error(`Cannot find file '${ref.value}'`);
  if (ref.kind === "folder") {
    await executeAction("navigate.selectIn", { path: ref.path });
    return;
  }
  if (ref.kind === "url") {
    await openExternalUrl(ref.url, { allowHandlers: true });
    return;
  }
  if (ref.kind !== "file") return;
  let selection: { line: number; col: number } | undefined;
  if (ref.fragment) {
    const text = await call(commands.fsReadText(ref.path)).catch(() => null);
    const offset = text === null ? null : fragmentOffset(text, ref.path, ref.fragment);
    if (text !== null && offset !== null) {
      const before = text.slice(0, offset);
      const line = before.split("\n").length - 1;
      selection = { line, col: offset - (before.lastIndexOf("\n") + 1) };
    }
  }
  await editorService().openFile(ref.path, { focus: true, ...(selection ? { selection } : {}) });
}

/** The reference at `offset`: a URL or an existing file named by a quoted path. Null when there is none. */
export async function referenceAt(view: EditorView, doc: EditorDocContext, offset: number): Promise<Reference | null> {
  // A dependency entry in `package.json` names its installed package: a name or a
  // version, which the generic quoted-path guess below cannot resolve.
  if (!doc.virtual) {
    const npm = await npmDependencyReference(view.state.doc, offset, doc.path);
    if (npm) return npm;
  }
  const ref = textReference(view.state.doc, offset);
  if (!ref || doc.virtual) return ref?.kind === "url" ? ref : null;
  return resolvePath(ref, doc.path);
}
