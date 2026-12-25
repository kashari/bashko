/**
 * The merge editor's per-change controls, as in IntelliJ: an Accept arrow and an Ignore
 * cross beside each change in the side panes, a magic wand beside a conflict of the
 * result that can be resolved without a decision, and every change painted in the colour of
 * its type (inserted, deleted, modified, conflict) in the three panes.
 */
import {
  EditorSelection,
  RangeSet,
  StateEffect,
  StateField,
  Text,
  type EditorState,
  type Extension,
  type Range,
  type Transaction,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  GutterMarker,
  RectangleMarker,
  WidgetType,
  gutter,
  gutterLineClass,
  gutterWidgetClass,
  layer,
  type DecorationSet,
  type ViewUpdate,
} from "@codemirror/view";
import type { Chunk } from "@codemirror/merge";
import { scrollbarMarks, type ScrollbarMark } from "@/editor/api";
import { overviewLane } from "@/editor/core/cm/lanes";
import { growToLineBoxes, rowBoxes } from "@/editor/core/cm/selectionLayer";
import { hasPrimaryModifier } from "@/platform/keymap";
import { tx } from "@/platform/i18n";
import { iconMarkup } from "@/ui";
import type { DiffKind } from "./cm";
import { hasInnerFragments, ideaChunks } from "./diffOptions";
import {
  canResolveAutomatically,
  changesSide,
  isConflict,
  isResolved,
  mergeField,
  originNow,
  type MergeChange,
  type MergeOrigin,
  type MergeSide,
} from "./mergeModel";

/** What the controls do; `resolve` is set when the platform's modifier key is held. */
export interface MergeControls {
  accept(index: number, side: MergeSide, resolve: boolean): void;
  ignore(index: number, side: MergeSide, resolve: boolean): void;
  resolveAutomatically(index: number): void;
  reopen(index: number): void;
}

/** What the result shows besides the text: the change being decided, and versions beside it. */
export interface MergeView {
  /** The change the decision bar is about. */
  active: number;
  /** One column: each open conflict shows both versions under it. */
  inline: boolean;
  /** The original text of the active change is shown under it. */
  original: boolean;
}
export const setMergeView = StateEffect.define<MergeView>();
const mergeView = StateField.define<MergeView>({
  create: () => ({ active: -1, inline: false, original: false }),
  update(value, tr) {
    for (const e of tr.effects) if (e.is(setMergeView)) return e.value;
    return value;
  },
});

/** What a decision is called, on its label and in the decision bar. */
export function originLabel(origin: MergeOrigin): string {
  return {
    left: tx("Yours"),
    right: tx("Theirs"),
    both: tx("Both, yours first"),
    bothReversed: tx("Both, theirs first"),
    base: tx("Original"),
    words: tx("Merged by words"),
    earlier: tx("Reused from before"),
    edited: tx("Edited"),
  }[origin];
}

/** Tells a side pane how the changes stand, whenever the result moves them on. */
export const syncSide = StateEffect.define<readonly MergeChange[]>();

const sideChanges = StateField.define<readonly MergeChange[]>({
  create: () => [],
  update(value, tr) {
    for (const e of tr.effects) if (e.is(syncSide)) return e.value;
    return value;
  },
});

function button(className: string, title: string, icon: string, press: (e: MouseEvent) => void): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = className;
  b.title = title;
  b.setAttribute("aria-label", title);
  b.innerHTML = iconMarkup(icon, 14) ?? "";
  b.addEventListener("mousedown", (e) => {
    // Pointer presses keep the editor's focus and selection.
    e.preventDefault();
    e.stopPropagation();
  });
  b.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    press(e);
  });
  return b;
}

class SideMarker extends GutterMarker {
  constructor(
    readonly index: number,
    readonly side: MergeSide,
    readonly oneside: boolean,
    readonly controls: MergeControls,
  ) {
    super();
  }
  eq(other: SideMarker) {
    return other.index === this.index && other.side === this.side && other.oneside === this.oneside;
  }
  toDOM() {
    const box = document.createElement("div");
    box.className = "cm-merge-ops";
    const toward = this.side === "left" ? "right" : "left";
    const arrow = this.oneside ? `diff-arrow-${toward}-down` : `diff-arrow-${toward}`;
    box.append(
      button(
        "cm-merge-op cm-merge-accept",
        tx("Accept (hold the modifier key to resolve using this side)"),
        arrow,
        (e) => this.controls.accept(this.index, this.side, hasPrimaryModifier(e)),
      ),
      button(
        "cm-merge-op cm-merge-ignore",
        tx("Ignore (hold the modifier key to ignore both sides)"),
        "diff-remove",
        (e) => this.controls.ignore(this.index, this.side, hasPrimaryModifier(e)),
      ),
    );
    return box;
  }
}

/** Accept and Ignore beside each change of a side pane that is still to be decided. */
export function sideControls(side: MergeSide, controls: MergeControls): Extension {
  return [
    sideChanges,
    gutter({
      class: "cm-merge-gutter",
      // Next to the divider: the left pane's gutter is on its right.
      side: side === "left" ? "after" : "before",
      lineMarker(view, line) {
        const doc = view.state.doc;
        const changes = view.state.field(sideChanges);
        const index = changes.findIndex((c) => {
          if (!changesSide(c, side) || c.done[side]) return false;
          const from = (side === "left" ? c.leftRange : c.rightRange)[0];
          return doc.lineAt(Math.min(from, doc.length)).from === line.from;
        });
        return index < 0 ? null : new SideMarker(index, side, changes[index]!.oneside, controls);
      },
      lineMarkerChange: (update) => update.transactions.some((tr) => tr.effects.some((e) => e.is(syncSide))),
    }),
  ];
}

class WandMarker extends GutterMarker {
  constructor(
    readonly index: number,
    readonly controls: MergeControls,
  ) {
    super();
  }
  eq(other: WandMarker) {
    return other.index === this.index;
  }
  toDOM() {
    const box = document.createElement("div");
    box.className = "cm-merge-ops";
    box.append(
      button("cm-merge-op cm-merge-wand", tx("Resolve Automatically"), "diff-magic", () =>
        this.controls.resolveAutomatically(this.index),
      ),
    );
    return box;
  }
}

/** Whether the changes of the result moved, were decided or were edited. */
export const mergeChanged = (u: ViewUpdate) =>
  u.docChanged || u.startState.field(mergeField) !== u.state.field(mergeField);

/** The wand beside a conflict of the result that needs no decision. */
export function resultControls(controls: MergeControls): Extension {
  return gutter({
    class: "cm-merge-gutter",
    lineMarker(view, line) {
      const doc = view.state.doc;
      const found = view.state
        .field(mergeField)
        .findIndex(
          (c) =>
            isConflict(c) &&
            canResolveAutomatically(doc, c, "base") &&
            doc.lineAt(Math.min(c.from, doc.length)).from === line.from,
        );
      return found < 0 ? null : new WandMarker(found, controls);
    },
    lineMarkerChange: mergeChanged,
  });
}

/** A change's type (MergeConflictType): a conflict, else how the changed side(s) differ from the base. */
type MergeChangeType = "conflict" | DiffKind;

/** The type a change is painted in, the same in the three panes and the bands between them. */
export function mergeChangeType(c: MergeChange): MergeChangeType {
  if (isConflict(c)) return "conflict";
  const changed = c.kind === "right" ? c.right : c.left;
  return c.base === "" ? "inserted" : changed === "" ? "deleted" : "modified";
}

/** Each side's differences from the base by IDEA's rules (line fragments and the words inside them). */
interface MergeWords {
  readonly left: readonly Chunk[];
  readonly right: readonly Chunk[];
}

const textOf = (s: string) => Text.of(s.split(/\r\n?|\n/));

/** Compares each side with the base once, for the panes' word highlighting. */
export function mergeWords(base: string, left: string, right: string): MergeWords {
  const baseText = textOf(base);
  return {
    left: ideaChunks(baseText, textOf(left), "none", "words"),
    right: ideaChunks(baseText, textOf(right), "none", "words"),
  };
}

const sideRange = (c: MergeChange, side: MergeSide) => (side === "left" ? c.leftRange : c.rightRange);

/** Whether `side` still shows its words for `c` (a decided side paints nothing, as in IDEA). */
function sideHasWords(words: MergeWords | null, c: MergeChange, side: MergeSide): boolean {
  if (!words || !changesSide(c, side) || c.done[side]) return false;
  const [from, to] = sideRange(c, side);
  return words[side].some(
    (chunk) => hasInnerFragments(chunk) && chunk.fromB < Math.max(to, from + 1) && chunk.toB > from,
  );
}

/**
 * Whether a change's lines take the lighter colour, its words the full one (TextDiffType.getIgnoredColor,
 * DiffViewerHighlighters: `ignored` once the change has inner fragments). One answer for the change, so
 * it reads the same in every pane.
 */
const hasWords = (words: MergeWords | null, c: MergeChange) =>
  sideHasWords(words, c, "left") || sideHasWords(words, c, "right");

/** A change without lines in a pane: a thin line in its colour shows where they would be. */
class PointWidget extends WidgetType {
  constructor(readonly type: MergeChangeType) {
    super();
  }
  eq(other: PointWidget) {
    return other.type === this.type;
  }
  toDOM() {
    const el = document.createElement("div");
    el.className = `cm-merge-point cm-merge-point-${this.type}`;
    return el;
  }
}

const lineClass = (type: MergeChangeType, fine: boolean) =>
  fine ? `cm-mergeLine cm-mergeLine-${type} cm-mergeLine-fine` : `cm-mergeLine cm-mergeLine-${type}`;

class ChangedGutter extends GutterMarker {
  constructor(readonly elementClass: string) {
    super();
  }
}

/** The point's line carried across the gutters, as IDEA draws an empty range (DiffLineMarkerRenderer). */
const pointGutters = Object.fromEntries(
  (["inserted", "deleted", "modified", "conflict"] as const).map((t) => [t, new ChangedGutter(`cm-mergeGutter-${t}`)]),
) as Record<MergeChangeType, GutterMarker>;
const pointGutter = gutterWidgetClass.of((_view, widget) =>
  widget instanceof PointWidget ? pointGutters[widget.type] : null,
);

/** The lines of a change in its colour, in the text and the gutters, or a point where it has none. */
function paintChange(
  doc: Text,
  from: number,
  to: number,
  type: MergeChangeType,
  fine: boolean,
  lines: Range<Decoration>[],
  gutters: Range<GutterMarker>[],
) {
  if (to > from) {
    const deco = Decoration.line({ class: lineClass(type, fine) });
    const marker = new ChangedGutter(fine ? `cm-mergeGutter-${type} cm-mergeGutter-fine` : `cm-mergeGutter-${type}`);
    const last = doc.lineAt(Math.min(to - 1, doc.length)).number;
    for (let n = doc.lineAt(Math.min(from, doc.length)).number; n <= last; n++) {
      const at = doc.line(n).from;
      lines.push(deco.range(at));
      gutters.push(marker.range(at));
    }
  } else {
    lines.push(
      Decoration.widget({ widget: new PointWidget(type), block: true, side: -1 }).range(Math.min(from, doc.length)),
    );
  }
}

/** The words of a side pane that differ from the base, cut at line ends, in their change's colour. */
interface WordPiece {
  from: number;
  to: number;
  type: MergeChangeType;
}

interface Paint {
  lines: DecorationSet;
  gutters: RangeSet<GutterMarker>;
  words: readonly WordPiece[];
}

const painted = (lines: Range<Decoration>[], gutters: Range<GutterMarker>[], words: WordPiece[] = []): Paint => ({
  // Manual edits can make the mapped ranges of distinct changes overlap.
  lines: Decoration.set(lines, true),
  gutters: RangeSet.of(gutters, true),
  words,
});

/** Repaints a pane's changes when `changed` says they moved, into its text and its gutters. */
const paintField = (paint: (state: EditorState) => Paint, changed: (tr: Transaction) => boolean) =>
  StateField.define<Paint>({
    create: paint,
    update: (value, tr) => (tr.docChanged || changed(tr) ? paint(tr.state) : value),
    provide: (f) => [
      EditorView.decorations.from(f, (p) => p.lines),
      gutterLineClass.from(f, (p) => p.gutters),
      pointGutter,
    ],
  });

/** Says in words how a change stands, after its first line; a settled one can be reopened. */
class StateLabel extends WidgetType {
  constructor(
    readonly index: number,
    readonly origin: MergeOrigin | null,
    readonly automatic: boolean,
    readonly controls: MergeControls | undefined,
  ) {
    super();
  }
  eq(other: StateLabel) {
    return other.index === this.index && other.origin === this.origin && other.automatic === this.automatic;
  }
  ignoreEvent() {
    return true;
  }
  toDOM() {
    const label = document.createElement("span");
    label.className = "cm-merge-state";
    label.dataset.origin = this.origin ?? "undecided";
    const name = this.origin ? originLabel(this.origin) : tx("Undecided");
    const text = document.createElement("span");
    text.setAttribute("role", "img");
    const said = this.automatic ? tx`${name} (merged automatically)` : name;
    text.setAttribute("aria-label", said);
    // Drawn by CSS: copying the result must not pick the label up.
    text.dataset.label = `${this.origin ? "✓" : "?"} ${said}`;
    label.append(text);
    if (this.origin && this.controls)
      label.append(
        button("cm-merge-op cm-merge-reopen", tx("Reopen this conflict"), "undo", () =>
          this.controls?.reopen(this.index),
        ),
      );
    return label;
  }
}

/** A settled change that left no lines: its label stands in a thin row of its own. */
class EmptyResult extends WidgetType {
  constructor(readonly label: StateLabel) {
    super();
  }
  eq(other: EmptyResult) {
    return other.label.eq(this.label);
  }
  ignoreEvent() {
    return true;
  }
  toDOM() {
    const row = document.createElement("div");
    row.className = "cm-merge-empty";
    row.append(this.label.toDOM());
    return row;
  }
}

/** Versions of a change under its text in the result. */
class Versions extends WidgetType {
  constructor(readonly parts: readonly { name: string; kind: "left" | "base" | "right"; text: string }[]) {
    super();
  }
  eq(other: Versions) {
    return JSON.stringify(other.parts) === JSON.stringify(this.parts);
  }
  ignoreEvent() {
    return true;
  }
  toDOM() {
    const box = document.createElement("div");
    box.className = "cm-merge-versions";
    for (const { name, kind, text } of this.parts) {
      const part = document.createElement("section");
      part.dataset.kind = kind;
      part.setAttribute("aria-label", name);
      const title = document.createElement("div");
      title.className = "cm-merge-versionName";
      title.textContent = name;
      const body = document.createElement("pre");
      body.textContent = text === "" ? tx("(nothing here)") : text.replace(/\n$/, "");
      if (text === "") body.dataset.empty = "";
      part.append(title, body);
      box.append(part);
    }
    return box;
  }
}

function versionsOf(c: MergeChange, view: MergeView, active: boolean): Versions | null {
  const sides = view.inline && (active || (!isResolved(c) && isConflict(c)));
  const parts = [
    ...(sides ? [{ name: tx("Yours"), kind: "left" as const, text: c.left }] : []),
    ...(sides ? [{ name: tx("Theirs"), kind: "right" as const, text: c.right }] : []),
    ...(active && view.original ? [{ name: tx("Original"), kind: "base" as const, text: c.base }] : []),
  ];
  return parts.length ? new Versions(parts) : null;
}

/**
 * The changes in the result: an open one is hatched, faded and labelled "Undecided", since its
 * text is only the original; a settled one says what was taken.
 */
export function resultMarks(words: MergeWords | null, controls?: MergeControls): Extension {
  const paint = (state: EditorState): Paint => {
    const lines: Range<Decoration>[] = [];
    const gutters: Range<GutterMarker>[] = [];
    const doc = state.doc;
    const view = state.field(mergeView);
    state.field(mergeField).forEach((c, index) => {
      const active = index === view.active;
      const open = !isResolved(c);
      const label = new StateLabel(index, originNow(doc, c), c.automatic, controls);
      const at = Math.min(c.from, doc.length);
      if (open) paintChange(doc, c.from, c.to, mergeChangeType(c), hasWords(words, c), lines, gutters);
      if (c.to > c.from) {
        const first = doc.lineAt(at);
        const last = doc.lineAt(Math.min(c.to - 1, doc.length)).number;
        const deco = open ? undecidedLine : resolvedLine;
        for (let n = first.number; n <= last; n++) {
          lines.push(deco.range(doc.line(n).from));
          if (active) lines.push(activeLine.range(doc.line(n).from));
        }
        lines.push(Decoration.widget({ widget: label, side: 1 }).range(first.to));
      } else {
        lines.push(Decoration.widget({ widget: new EmptyResult(label), block: true, side: -1 }).range(at));
      }
      const versions = versionsOf(c, view, active);
      if (versions) {
        // Under the change: before the line that follows it, or after the last line.
        const end = Math.min(c.to, doc.length);
        const below = c.to > c.from && doc.lineAt(end).from !== end;
        const widget = Decoration.widget({ widget: versions, block: true, side: below ? 1 : -1 });
        lines.push(widget.range(below ? doc.lineAt(end).to : end));
      }
    });
    return painted(lines, gutters);
  };
  return [
    mergeView,
    paintField(
      paint,
      (tr) =>
        tr.startState.field(mergeField) !== tr.state.field(mergeField) ||
        tr.startState.field(mergeView) !== tr.state.field(mergeView),
    ),
  ];
}

const resolvedLine = Decoration.line({ class: "cm-merge-resolved" });
const undecidedLine = Decoration.line({ class: "cm-merge-undecided" });
const activeLine = Decoration.line({ class: "cm-merge-active" });

/**
 * The words of `side` inside its open changes (`open`, in document order like the chunks), in the
 * colour of their change; a word only the base has becomes a thin bar in `empty`.
 */
function sideWordPieces(
  doc: Text,
  side: MergeSide,
  chunks: readonly Chunk[],
  open: readonly MergeChange[],
  pieces: WordPiece[],
  empty: Range<Decoration>[],
) {
  let next = 0;
  for (const chunk of chunks) {
    if (!hasInnerFragments(chunk)) continue;
    for (const inner of chunk.changes) {
      const from = chunk.fromB + inner.fromB;
      const to = chunk.fromB + inner.toB;
      while (next < open.length && sideRange(open[next]!, side)[1] < to) next++;
      const owner = open[next];
      if (!owner || sideRange(owner, side)[0] > from) continue;
      const type = mergeChangeType(owner);
      if (from === to) {
        empty.push(emptyWord[type].range(Math.min(from, doc.length)));
        continue;
      }
      for (let pos = from; pos < to;) {
        const line = doc.lineAt(pos);
        const end = Math.min(to, line.to);
        if (end > pos) pieces.push({ from: pos, to: end, type });
        pos = line.to + 1;
      }
    }
  }
}

/** A word only the base has: a thin bar where it would be (DiffEmptyHighlighterRenderer). */
class EmptyWord extends WidgetType {
  constructor(readonly type: MergeChangeType) {
    super();
  }
  eq(other: EmptyWord) {
    return other.type === this.type;
  }
  toDOM() {
    const span = document.createElement("span");
    span.className = `cm-mergeWordEmpty cm-mergeWord-${this.type}`;
    span.setAttribute("aria-hidden", "true");
    return span;
  }
}

const TYPES: readonly MergeChangeType[] = ["inserted", "deleted", "modified", "conflict"];
const emptyWord = Object.fromEntries(
  TYPES.map((t) => [t, Decoration.widget({ widget: new EmptyWord(t), side: 1 })]),
) as Record<MergeChangeType, Decoration>;

/**
 * A side pane's changes in the colour of their type, as IDEA's merge viewer paints them: only the
 * side's own text, with a point where the side removed lines, and its words that differ from the
 * base. A side that was accepted or ignored paints nothing.
 */
export function sideMarks(side: MergeSide, words: MergeWords | null): Extension {
  const paint = (state: EditorState): Paint => {
    const lines: Range<Decoration>[] = [];
    const gutters: Range<GutterMarker>[] = [];
    const pieces: WordPiece[] = [];
    const open = state.field(sideChanges).filter((c) => changesSide(c, side) && !c.done[side]);
    for (const c of open) {
      const [from, to] = sideRange(c, side);
      paintChange(state.doc, from, to, mergeChangeType(c), sideHasWords(words, c, side), lines, gutters);
    }
    if (words) sideWordPieces(state.doc, side, words[side], open, pieces, lines);
    return painted(lines, gutters, pieces);
  };
  const field = paintField(paint, (tr) => tr.startState.field(sideChanges) !== tr.state.field(sideChanges));
  const wordLayer = layer({
    above: false,
    class: "cm-mergeWordLayer",
    markers(view) {
      const out: RectangleMarker[] = [];
      const rows = rowBoxes(view);
      const { from: vpFrom, to: vpTo } = view.viewport;
      for (const { from, to, type } of view.state.field(field).words) {
        if (to < vpFrom || from > vpTo) continue;
        const className = `cm-mergeWord cm-mergeWord-${type}`;
        for (let start = from; start < to;) {
          const rowEnd = Math.min(to, view.moveToLineBoundary(EditorSelection.cursor(start, 1), true, true).head);
          if (rowEnd <= start) break;
          const glyphs = RectangleMarker.forRange(view, className, EditorSelection.range(start, rowEnd));
          out.push(...growToLineBoxes(glyphs, className, rows));
          start = rowEnd;
        }
      }
      return out;
    },
    update: (u) =>
      u.docChanged || u.viewportChanged || u.geometryChanged || u.startState.field(field) !== u.state.field(field),
  });
  return [sideChanges, field, wordLayer];
}

const stripeMark = (c: MergeChange, from: number, to: number): ScrollbarMark => {
  const type = mergeChangeType(c);
  return {
    from,
    to: to > from ? to - 1 : from,
    color: `var(--diff-${type}-stripe)`,
    kind: "full",
    priority: type === "conflict" ? 1 : 0,
  };
};

/**
 * The open changes on a pane's overview lane, as IDEA's merge viewer: the result marks each
 * change until it is resolved, a side pane the changes of that side until that side is accepted
 * or ignored (TextMergeChange: a resolved side paints no background, so no stripe either).
 */
export function mergeStripe(pane: MergeSide | "result"): Extension {
  const marks =
    pane === "result"
      ? scrollbarMarks.compute([mergeField], (state): readonly ScrollbarMark[] =>
          state.field(mergeField).flatMap((c) => (isResolved(c) ? [] : [stripeMark(c, c.from, c.to)])),
        )
      : scrollbarMarks.compute([sideChanges], (state): readonly ScrollbarMark[] =>
          state.field(sideChanges).flatMap((c) => {
            if (!changesSide(c, pane) || c.done[pane]) return [];
            const [from, to] = pane === "left" ? c.leftRange : c.rightRange;
            return [stripeMark(c, from, to)];
          }),
        );
  return [marks, overviewLane];
}

export const mergeTheme = EditorView.baseTheme({
  // A fixed width, so the text does not shift as controls come and go while scrolling.
  ".cm-merge-gutter": { minWidth: "34px" },
  ".cm-merge-ops": { display: "flex", alignItems: "center", justifyContent: "center", height: "100%" },
  ".cm-merge-op": {
    display: "inline-flex",
    alignItems: "center",
    justifyContent: "center",
    width: "14px",
    height: "14px",
    padding: 0,
    border: "none",
    borderRadius: "var(--radius-small)",
    color: "var(--fg-secondary)",
    background: "transparent",
  },
  ".cm-merge-op:hover": { color: "var(--fg-strong)", background: "var(--bg-control-hover)" },
  // Shape as well as colour: hatching and a dashed edge for what is undecided, a solid edge once settled.
  ".cm-line.cm-merge-undecided": {
    backgroundImage:
      "repeating-linear-gradient(-45deg, transparent 0 6px, color-mix(in srgb, var(--vcs-conflict) 22%, transparent) 6px 8px)",
    color: "var(--fg-subtle)",
    fontStyle: "italic",
  },
  ".cm-line.cm-merge-undecided > span:not(.cm-merge-state)": { opacity: "0.6" },
  ".cm-line.cm-merge-resolved": { boxShadow: "inset 2px 0 var(--vcs-added)" },
  ".cm-line.cm-merge-active": { boxShadow: "inset 4px 0 var(--focus-ring)" },
  ".cm-merge-state": {
    // Stays in view at the edge of a pane narrower than its line.
    position: "sticky",
    right: "4px",
    display: "inline-flex",
    alignItems: "center",
    gap: "4px",
    // No taller than the text: the lines of the three panes stay level.
    marginBlock: "-4px",
    marginInlineStart: "16px",
    padding: "0 6px",
    border: "1px solid var(--border-strong)",
    borderRadius: "var(--radius-small)",
    background: "var(--bg-elev)",
    color: "var(--fg-strong)",
    fontFamily: "var(--font-ui)",
    fontSize: "var(--fs-small)",
    fontStyle: "normal",
    lineHeight: "1.4",
    whiteSpace: "nowrap",
    verticalAlign: "middle",
    userSelect: "none",
  },
  ".cm-merge-state > [data-label]::before": { content: "attr(data-label)" },
  ".cm-merge-state[data-origin=undecided]": { borderStyle: "dashed", borderColor: "var(--vcs-conflict)" },
  ".cm-merge-empty": { padding: "1px 0" },
  ".cm-merge-versions": {
    display: "flex",
    flexDirection: "column",
    gap: "4px",
    padding: "4px 8px 6px",
    whiteSpace: "normal",
  },
  ".cm-merge-versions > section": {
    border: "1px solid var(--border)",
    borderRadius: "var(--radius-small)",
    background: "var(--bg-elev)",
    overflow: "hidden",
  },
  ".cm-merge-versions > section[data-kind=base]": { borderStyle: "dashed" },
  ".cm-merge-versionName": {
    padding: "1px 8px",
    borderBottom: "1px solid var(--border)",
    color: "var(--fg-secondary)",
    fontFamily: "var(--font-ui)",
    fontSize: "var(--fs-small)",
  },
  ".cm-merge-versions pre": {
    margin: "0",
    padding: "2px 8px",
    font: "inherit",
    whiteSpace: "pre-wrap",
    overflowWrap: "anywhere",
    userSelect: "text",
  },
  ".cm-merge-versions pre[data-empty]": { color: "var(--fg-subtle)", fontStyle: "italic" },
  ".cm-merge-point": { height: "2px", margin: "0", pointerEvents: "none" },
  ".cm-mergeWordEmpty": {
    display: "inline-block",
    width: "2px",
    height: "1lh",
    margin: "0 -1px",
    verticalAlign: "top",
  },
  // The diff viewer's colours (cm.ts viewerTheme) for the four types: lines translucent so the
  // selection shows through, lighter where words are marked, words and gutters in the full colour.
  ...Object.fromEntries(
    TYPES.flatMap((t) => [
      [`.cm-line.cm-mergeLine-${t}`, { backgroundColor: `color-mix(in srgb, var(--diff-${t}) 70%, transparent)` }],
      [
        `.cm-line.cm-mergeLine-fine.cm-mergeLine-${t}`,
        { backgroundColor: `color-mix(in srgb, var(--diff-${t}) 28%, transparent)` },
      ],
      [`.cm-merge-point-${t}, .cm-mergeWord-${t}, .cm-mergeGutter-${t}`, { backgroundColor: `var(--diff-${t})` }],
      [
        `.cm-mergeGutter-fine.cm-mergeGutter-${t}`,
        { backgroundColor: `color-mix(in srgb, var(--diff-${t}) 40%, var(--bg-editor, var(--bg-app)))` },
      ],
    ]),
  ),
});
