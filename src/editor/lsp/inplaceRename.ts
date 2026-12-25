/**
 * In-place rename, as in IDEA: the
 * name is edited right in the editor and its occurrences in this file follow
 * as you type. ↵ / ⇥ (or leaving the name) commits through the language
 * server, Esc restores the old name; ⇧F6 again opens the rename dialog
 * (handled by `rename.ts`).
 *
 * The live edits are kept out of the undo history and the old text is put
 * back before the server renames, so the project-wide rename stays a single
 * undoable edit computed against the original document.
 */
import {
  Annotation,
  EditorSelection,
  EditorState,
  StateEffect,
  StateField,
  Transaction,
  type ChangeSet,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  repositionTooltips,
  showTooltip,
  type Tooltip,
  type ViewUpdate,
} from "@codemirror/view";
import { tooltipBounds } from "@/editor/core/cm/setup";
import { tx } from "@/platform/i18n";

export interface Span {
  from: number;
  to: number;
}

interface InplaceSession {
  /** The name being edited. */
  primary: Span;
  /** Its other occurrences in this file, kept equal to `primary`. */
  others: Span[];
  oldName: string;
  /** Advertisement under the name ("Press ⇧F6 to show dialog with more options"). */
  hint: string;
  /** Runs after the old text is back, with the typed name. */
  commit: (newName: string) => void;
  /** ⇧F6 again: the rename dialog, prefilled with the typed name. */
  dialog: (typed: string) => void;
  /** Name suggestions listed under the name; ↑ / ↓ put the previous / next one in (Introduce Variable). */
  suggestions?: readonly string[];
  /** Runs when the session ends, however it ends (after `commit`). */
  onEnd?: () => void;
  /** Postfix `.var`: after committing, leave the caret past the statement's semicolon. */
  caretAfterCommit?: boolean;
}

const startSession = StateEffect.define<InplaceSession>();
const endSession = StateEffect.define<null>();
/** Marks the session's own edits (mirroring, restoring). */
const inplaceEdit = Annotation.define<boolean>();

const mapSpan = (s: Span, changes: ChangeSet): Span => ({
  from: changes.mapPos(s.from, -1),
  to: changes.mapPos(s.to, 1),
});

const sessionField = StateField.define<InplaceSession | null>({
  create: () => null,
  update(value, tr) {
    for (const e of tr.effects) {
      if (e.is(startSession)) return e.value;
      if (e.is(endSession)) return null;
    }
    if (!value || !tr.docChanged) return value;
    return {
      ...value,
      primary: mapSpan(value.primary, tr.changes),
      others: value.others.map((o) => mapSpan(o, tr.changes)),
    };
  },
  provide: (f) => [
    EditorView.decorations.from(f, (s) => {
      if (!s) return Decoration.none;
      const ranges = [
        ...s.others.filter((o) => o.from < o.to).map((o) => occurrenceMark.range(o.from, o.to)),
        ...(s.primary.from < s.primary.to ? [primaryMark.range(s.primary.from, s.primary.to)] : []),
      ];
      return Decoration.set(ranges, true);
    }),
    showTooltip.from(f, (s): Tooltip | null =>
      s
        ? {
            pos: s.primary.from,
            above: false,
            create: (view) => {
              if (s.suggestions?.length) return nameLookup(view, s, s.suggestions);
              const dom = document.createElement("div");
              dom.className = "cm-lsp-hint cm-lsp-inplace-hint";
              dom.setAttribute("role", "status");
              dom.textContent = s.hint;
              return { dom };
            },
          }
        : null,
    ),
  ],
});

function nameLookup(view: EditorView, session: InplaceSession, suggestions: readonly string[]) {
  const dom = document.createElement("div");
  dom.className = "cm-lsp-inplace-lookup";
  const current = view.state.sliceDoc(session.primary.from, session.primary.to);
  const list = document.createElement("ul");
  list.className = "cm-lsp-inplace-suggestions";
  list.setAttribute("role", "list");
  list.setAttribute("aria-label", tx("Suggested names"));
  for (const name of suggestions) {
    const row = document.createElement("li");
    const button = document.createElement("button");
    button.type = "button";
    button.tabIndex = -1;
    button.textContent = name;
    button.title = name;
    if (name === current) button.setAttribute("aria-current", "true");
    // A click puts the name in; a double click also finishes, like Enter.
    button.addEventListener("mousedown", (event) => {
      event.preventDefault();
      putSuggestion(view, name);
      if (event.detail >= 2) endInplaceRename(view, "commit");
    });
    button.addEventListener("click", (event) => {
      if (event.detail === 0) putSuggestion(view, name);
    });
    button.addEventListener("dblclick", () => {
      if (putSuggestion(view, name)) endInplaceRename(view, "commit");
    });
    row.appendChild(button);
    list.appendChild(row);
  }
  dom.appendChild(list);
  const selected = list.querySelector('button[aria-current="true"]');
  if (session.hint) {
    const hint = document.createElement("div");
    hint.className = "cm-lsp-inplace-footer";
    hint.setAttribute("role", "status");
    hint.textContent = session.hint;
    dom.appendChild(hint);
  }

  // The body-level tooltip needs the font and available width from its own editor.
  const measure = () =>
    view.requestMeasure({
      key: dom,
      read: () => {
        const { left, right } = tooltipBounds(view);
        const { fontFamily, fontSize, fontWeight } = getComputedStyle(view.contentDOM);
        return { maxWidth: `${Math.min(480, Math.max(0, right - left))}px`, fontFamily, fontSize, fontWeight };
      },
      write: ({ maxWidth, fontFamily, fontSize, fontWeight }) => {
        if (!dom.isConnected) return;
        if (
          dom.style.maxWidth === maxWidth &&
          dom.style.fontFamily === fontFamily &&
          dom.style.fontWeight === fontWeight &&
          dom.style.getPropertyValue("--openidea-editor-font-size") === fontSize
        )
          return;
        Object.assign(dom.style, { maxWidth, fontFamily, fontWeight });
        dom.style.setProperty("--openidea-editor-font-size", fontSize);
        repositionTooltips(view);
      },
    });
  return {
    dom,
    offset: { x: -13, y: 0 },
    mount: measure,
    update: (update: ViewUpdate) => {
      if (update.geometryChanged) measure();
    },
    positioned: () => {
      if (!selected || list.scrollHeight <= list.clientHeight) return;
      const row = selected.getBoundingClientRect();
      const bounds = list.getBoundingClientRect();
      list.scrollTop += Math.min(0, row.top - bounds.top) + Math.max(0, row.bottom - bounds.bottom);
    },
  };
}

const primaryMark = Decoration.mark({ class: "cm-lsp-inplace cm-lsp-inplace-primary" });
const occurrenceMark = Decoration.mark({ class: "cm-lsp-inplace" });

function inplaceSession(state: EditorState): InplaceSession | null {
  return state.field(sessionField, false) ?? null;
}

/** Replaces the name being edited (and so its occurrences) with `name`, selected. */
function putSuggestion(view: EditorView, name: string): boolean {
  const s = inplaceSession(view.state);
  if (!s) return false;
  const { from, to } = s.primary;
  view.dispatch({
    changes: { from, to, insert: name },
    selection: EditorSelection.range(from, from + name.length),
    annotations: Transaction.addToHistory.of(false),
  });
  return true;
}

/** Puts the caret past the semicolon (or the line end) after `pos`, as IDEA does after a postfix `.var`. */
function caretToStatementEnd(view: EditorView): void {
  const head = view.state.selection.main.head;
  const line = view.state.doc.lineAt(head);
  const rest = view.state.doc.sliceString(head, line.to);
  let quote = "";
  let to = line.to;
  for (let i = 0; i < rest.length; i++) {
    const c = rest[i]!;
    if (quote) {
      if (c === "\\") i++;
      else if (c === quote) quote = "";
    } else if (c === '"' || c === "'") quote = c;
    else if (c === ";") {
      to = head + i + 1;
      break;
    }
  }
  view.dispatch({ selection: EditorSelection.cursor(to), scrollIntoView: true });
}

/**
 * Ends the session, putting the old name back everywhere. Returns the name
 * that was typed (null without a session). `commit` then runs the rename.
 */
function endInplaceRename(view: EditorView, how: "commit" | "cancel" | "restore"): string | null {
  const s = inplaceSession(view.state);
  if (!s) return null;
  const typed = view.state.sliceDoc(s.primary.from, s.primary.to);
  const spans = [s.primary, ...s.others].sort((a, b) => a.from - b.from);
  const changes = view.state.changes(spans.map((o) => ({ ...o, insert: s.oldName })));
  const head = view.state.selection.main.head;
  const inName = Math.min(Math.max(0, head - s.primary.from), s.oldName.length);
  const caret = changes.mapPos(s.primary.from, -1) + inName;
  const insideName = head >= s.primary.from && head <= s.primary.to;
  view.dispatch({
    changes,
    effects: endSession.of(null),
    // Leaving the name keeps the caret where the user put it.
    selection: insideName ? EditorSelection.cursor(caret) : undefined,
    annotations: [inplaceEdit.of(true), Transaction.addToHistory.of(false)],
  });
  if (how === "commit") s.commit(typed);
  // Before onEnd: the history group then records this as the final caret position.
  if (how === "commit" && s.caretAfterCommit) caretToStatementEnd(view);
  s.onEnd?.();
  return typed;
}
