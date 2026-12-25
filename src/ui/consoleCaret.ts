type CaretMove =
  | "left"
  | "right"
  | "up"
  | "down"
  | "lineStart"
  | "lineEnd"
  | "pageUp"
  | "pageDown"
  | "textStart"
  | "textEnd";

type Keys = Pick<KeyboardEvent, "key" | "shiftKey" | "altKey" | "ctrlKey" | "metaKey">;

/** The caret movement a keystroke stands for, or null when it is not one (word moves are not). */
export function caretKey(e: Keys, mac: boolean): { move: CaretMove; extend: boolean } | null {
  const primary = mac ? e.metaKey : e.ctrlKey;
  if (e.altKey || (mac ? e.ctrlKey : e.metaKey)) return null;
  const move = ((): CaretMove | null => {
    switch (e.key) {
      case "ArrowLeft":
        return primary ? (mac ? "lineStart" : null) : "left";
      case "ArrowRight":
        return primary ? (mac ? "lineEnd" : null) : "right";
      case "ArrowUp":
        return primary ? null : "up";
      case "ArrowDown":
        return primary ? null : "down";
      case "Home":
        return primary ? "textStart" : "lineStart";
      case "End":
        return primary ? "textEnd" : "lineEnd";
      case "PageUp":
        return primary ? null : "pageUp";
      case "PageDown":
        return primary ? null : "pageDown";
      default:
        return null;
    }
  })();
  return move ? { move, extend: e.shiftKey } : null;
}

/** Marks DOM inside a row that is not part of its text (fold placeholders, typed input). */
const CARET_SKIP = "data-caret-skip";

/** The row's text nodes, without the placeholders and the line break after the text. */
function textNodes(row: Element): Text[] {
  const nodes: Text[] = [];
  const walker = row.ownerDocument.createTreeWalker(row, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.parentNode === row) continue;
    if (node.parentElement?.closest(`[${CARET_SKIP}], button`)) continue;
    nodes.push(node as Text);
  }
  return nodes;
}

/** The row element (`data-index`) under `host` that holds `node`. */
export function rowElement(host: Element, node: Node | null): HTMLElement | null {
  // Not `instanceof Element`: a detached tool window's nodes come from its own window's globals.
  const element = node?.nodeType === Node.ELEMENT_NODE ? (node as Element) : node?.parentElement;
  const row = element?.closest<HTMLElement>("[data-index]");
  return row && host.contains(row) ? row : null;
}

/** The DOM point of `offset` in a mounted row's text. */
export function domFromCaret(row: Element, offset: number): { node: Node; offset: number } {
  let at = 0;
  const nodes = textNodes(row);
  for (const text of nodes) {
    if (offset <= at + text.length) return { node: text, offset: offset - at };
    at += text.length;
  }
  const end = nodes[nodes.length - 1];
  return end ? { node: end, offset: end.length } : { node: row, offset: 0 };
}
