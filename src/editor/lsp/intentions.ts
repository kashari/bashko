/**
 * Code actions: the lightbulb on the caret line (debounced lookup), the ⌥↵
 * intentions popup (quick fixes first, preferred in bold), Optimize Imports and
 * Generate. Refactor This and the Refactor menu live in `@/editor/refactor`.
 */
import { beginHistoryGroup, endHistoryGroup } from "./historyGroup";
import { type Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { forEachDiagnostic } from "@codemirror/lint";
import { indentUnit } from "@codemirror/language";
import { diff } from "@codemirror/merge";
import { commands, type CodeAction, type Diagnostic } from "@/platform/ipc";
import {
  contributedIntentions,
  contributedIntentionsAsync,
  contributedQuickFixes,
  inspectionControlProviders,
  whenSynced,
  type ContributedIntention,
} from "@/editor/api";
import { docOf, lspRequest, reportLspError } from "./lsp";
import { offsetsToRange } from "./positions";
import { showHint } from "./hint";
import { formatLines } from "./format";
import {
  caretAnchor,
  closePopup,
  openPopup,
  updatePopup,
  useLspPopup,
  type ListPopupItem,
  type ListPreview,
  type PopupPoint,
} from "./popupStore";
import { editPreviewLines } from "./workspaceEdit";
import { foreground } from "./foreground";
import { spellingIntentions } from "./spelling";
import { inspectionsAt, type EditorDiagnostic } from "./diagnostics";
import { SPELLING_INSPECTION, type InspectionRef } from "@/platform/inspections";
import { editInspectionSettings, intentionControls } from "@/platform/inspectionControls";
import { runInteractiveCodeAction } from "./interactiveCommand";
import { tx, txPart } from "@/platform/i18n";

const isQuickFix = (a: CodeAction) => !!a.kind && (a.kind === "quickfix" || a.kind.startsWith("quickfix."));

/** The red bulb is reserved for errors; other inspections use the ordinary bulb. */
function quickFixIcon(view: EditorView): "bulb" | "bulb-fix" {
  const sel = view.state.selection.main;
  const line = view.state.doc.lineAt(sel.head);
  let error = false;
  forEachDiagnostic(view.state, (d, from, to) => {
    if (d.severity === "error" && from <= line.to && to >= line.from) error = true;
  });
  return error ? "bulb-fix" : "bulb";
}

const isFixItem = (item: ListPopupItem) => item.quickFix ?? item.icon === "bulb-fix";

/** Local and language-server fixes share icons and are grouped separately from other actions. */
function listedIntentions(view: EditorView, items: ListPopupItem[]): ListPopupItem[] {
  const rank = (item: ListPopupItem) => (item.disabled ? 4 : 0) + (isFixItem(item) ? 0 : 2) + (item.emphasis ? 0 : 1);
  return items
    .map((item) => {
      const fix = isFixItem(item);
      return {
        ...item,
        ...(fix && { quickFix: true, icon: quickFixIcon(view) }),
        section: item.section ?? { id: item.disabled ? "unavailable" : fix ? "quick-fixes" : "intentions" },
      };
    })
    .sort((a, b) => rank(a) - rank(b));
}

/** IDEA ordering: quick fixes first, preferred before others, disabled last; stable otherwise. */
export function sortCodeActions(actions: readonly CodeAction[]): CodeAction[] {
  const rank = (a: CodeAction) => (a.disabledReason ? 4 : 0) + (isQuickFix(a) ? 0 : 2) + (a.isPreferred ? 0 : 1);
  return actions
    .map((a, i) => ({ a, i }))
    .sort((x, y) => rank(x.a) - rank(y.a) || x.i - y.i)
    .map((x) => x.a);
}

/** Servers that omit diagnostic tags retain range-based actions. Tagged actions must match the problem. */
function actionsForDiagnostic(actions: readonly CodeAction[], problem: Diagnostic): CodeAction[] {
  if (!actions.some((a) => a.diagnostics?.length)) return [...actions];
  return actions.filter((a) =>
    a.diagnostics?.some(
      (d) =>
        d.message === problem.message &&
        d.range.start.line === problem.range.start.line &&
        d.range.start.col === problem.range.start.col &&
        d.range.end.line === problem.range.end.line &&
        d.range.end.col === problem.range.end.col &&
        (d.code == null || problem.code == null || d.code === problem.code) &&
        (d.source == null || problem.source == null || d.source === problem.source),
    ),
  );
}

async function fetchActions(view: EditorView, only: string[], whole = false): Promise<CodeAction[]> {
  const doc = docOf(view);
  if (!doc) return [];
  await whenSynced(view);
  const sel = view.state.selection.main;
  const range = whole
    ? offsetsToRange(view.state.doc, 0, view.state.doc.length)
    : offsetsToRange(view.state.doc, sel.from, sel.to);
  return lspRequest(() => commands.lspCodeActions(doc.doc, range, only));
}

interface PlacedProblem {
  from: number;
  to: number;
  severity: string;
}

/**
 * As in IDEA, when no error touches the caret, the fixes of an
 * error elsewhere on the caret line are offered too. The errors to ask about,
 * in line order; none when an error is at the caret.
 */
export function lineErrorsAwayFromCaret(
  problems: readonly PlacedProblem[],
  lineFrom: number,
  lineTo: number,
  caret: number,
): PlacedProblem[] {
  const errors = problems.filter((p) => p.severity === "error");
  if (errors.some((p) => p.from <= caret && caret <= p.to)) return [];
  return errors.filter((p) => p.from >= lineFrom && p.from <= lineTo).sort((a, b) => a.from - b.from);
}

/**
 * ⌥↵ / lightbulb actions: those at the caret plus, as in IDEA, quick fixes of
 * another error on the line. Both are asked at once: the line's errors are a
 * separate query the server answers independently, so waiting for the caret's
 * answer first would double the latency of every ⌥↵ on a broken line.
 */
async function fetchIntentions(view: EditorView): Promise<CodeAction[]> {
  const state = view.state;
  const doc = docOf(view);
  const sel = state.selection.main;
  const problems: PlacedProblem[] = [];
  const line = doc && sel.empty ? state.doc.lineAt(sel.head) : null;
  if (line) forEachDiagnostic(state, (d, from, to) => problems.push({ from, to, severity: d.severity }));
  const errors = line ? lineErrorsAwayFromCaret(problems, line.from, line.to, sel.head) : [];

  const lineFixes = async (): Promise<CodeAction[]> => {
    for (const p of errors) {
      // oxlint-disable-next-line no-await-in-loop -- returns the first line's fixes; a stale document stops the search entirely
      const more = await lspRequest(() =>
        commands.lspCodeActions(doc!.doc, offsetsToRange(state.doc, p.from, p.to), ["quickfix"]),
      ).catch(() => null);
      if (more === null || view.state.doc !== state.doc) return [];
      // Disabled ones and duplicates of the caret's actions are dropped below.
      if (more.some((a) => isQuickFix(a) && !a.disabledReason)) return more;
    }
    return [];
  };

  const [main, more] = await Promise.all([fetchActions(view, []), errors.length ? lineFixes() : Promise.resolve([])]);
  const actions = main.filter((a) => !a.disabledReason);
  if (view.state.doc !== state.doc) return actions;
  const titles = new Set(actions.map((a) => a.title));
  const extra = more.filter((a) => isQuickFix(a) && !a.disabledReason && !titles.has(a.title));
  return extra.length ? [...actions, ...extra] : actions;
}

type EditorQuickFix = CodeAction | { title: string; run: () => void | Promise<void> };

/** Enabled quick fixes of the problem at `from..to`, including local inspections. */
export async function quickFixesAt(
  view: EditorView,
  from: number,
  to: number,
  problem?: Diagnostic,
): Promise<EditorQuickFix[]> {
  const local = contributedQuickFixes(view, from, to).map((fix) => ({ title: fix.label, run: fix.run }));
  const doc = docOf(view);
  if (!doc) return local;
  try {
    await whenSynced(view);
    const actions = await lspRequest(() =>
      commands.lspCodeActions(doc.doc, offsetsToRange(view.state.doc, from, to), ["quickfix"]),
    );
    const matching = problem ? actionsForDiagnostic(actions, problem) : actions;
    return [...local, ...sortCodeActions(matching.filter((a) => isQuickFix(a) && !a.disabledReason))];
  } catch (e) {
    if (local.length) return local;
    throw e;
  }
}

/**
 * ⌥⇧↵: applies the preferred (else first) quick fix of the most severe problem
 * at the caret, or of one elsewhere on the caret line.
 */
export async function applyQuickFix(view: EditorView) {
  const state = view.state;
  const caret = state.selection.main.head;
  const line = state.doc.lineAt(caret);
  const problems: Array<PlacedProblem & { rank: number; problem?: Diagnostic }> = [];
  forEachDiagnostic(state, (d, from, to) => {
    if (d.severity === "hint" || to < line.from || from > line.to) return;
    const rank =
      (d.severity === "error" ? 0 : d.severity === "warning" ? 1 : 2) + (from <= caret && caret <= to ? 0 : 3);
    problems.push({ from, to, severity: d.severity, rank, problem: (d as EditorDiagnostic).problem });
  });
  problems.sort((a, b) => a.rank - b.rank);
  try {
    for (const p of problems) {
      // oxlint-disable-next-line no-await-in-loop -- applies the first available fix, then stops; later fixes are not requested
      const fix = (await foreground(() => quickFixesAt(view, p.from, p.to, p.problem)))[0];
      if (view.state.doc !== state.doc) return;
      if (fix) return applyCodeAction(view, fix);
    }
  } catch (e) {
    reportLspError(view, e, true);
    return;
  }
  showHint(view, "No quick fixes available");
}

/**
 * Commands a server leaves to the client (jdtls' `java.action.applyRefactoringCommand`, which
 * opens a dialog or asks for a destination). A handler returns false for arguments it doesn't take.
 */
type ClientCommand = (view: EditorView, args: readonly unknown[], action: CodeAction) => Promise<boolean>;
const clientCommands = new Map<string, ClientCommand>();

function parseArgument(arg: string): unknown {
  try {
    return JSON.parse(arg);
  } catch {
    return arg;
  }
}

export async function applyCodeAction(view: EditorView, action: EditorQuickFix) {
  if ("run" in action) return action.run();
  const doc = docOf(view);
  if (!doc) return;
  if (action.disabledReason) {
    showHint(view, action.disabledReason);
    return;
  }
  const client = !action.edit && action.command ? clientCommands.get(action.command.command) : undefined;
  if (client && (await client(view, action.command!.arguments.map(parseArgument), action))) return;
  const before = view.state.doc;
  // The server's edit and its reformatting undo as one step (with the refactoring's own Undo).
  const grouped = beginHistoryGroup(view);
  try {
    try {
      if (!(await runInteractiveCodeAction(doc.doc, action))) return;
    } catch (e) {
      reportLspError(view, e, true);
      return;
    }
    if (!action.kind?.startsWith("source.organizeImports") && !action.kind?.startsWith("source.fixAll"))
      await reformatGenerated(view, before);
  } finally {
    if (grouped) endHistoryGroup(view, "quickfix");
  }
}

/**
 * Code the server generated follows its own indentation (jdtls tabs,
 * tsserver 4 spaces); like IDEA, the lines an action inserted are reformatted
 * to the file's style.
 */
async function reformatGenerated(view: EditorView, before: Text) {
  for (let i = 0; i < 100 && view.state.doc === before; i++) {
    // oxlint-disable-next-line no-await-in-loop -- polls for the generated edit to land before formatting it
    await new Promise((r) => setTimeout(r, 20));
  }
  // Bottom up, so the line numbers of the hunks above stay valid.
  for (const lines of changedLines(before, view.state.doc).reverse()) {
    if (lines.to - lines.from < 1) continue;
    const doc = view.state.doc;
    const shift = indentUnderBrace(doc, lines.from, lines.to, view.state.facet(indentUnit));
    // A server that generated code without its context formats ranges the same
    // way (back to column 0): its range formatting is skipped then.
    if (shift.length) view.dispatch({ changes: shift, userEvent: "format", scrollIntoView: false });
    else {
      // oxlint-disable-next-line no-await-in-loop -- hunks are formatted bottom up so earlier line numbers stay valid
      const formatted = await formatLines(view, doc.line(lines.from).from, doc.line(lines.to).to);
      if (!formatted && view.state.doc !== doc) return;
    }
  }
}

/**
 * Generated lines right under a `{` line but not indented past it (servers
 * that format the snippet on its own, kotlin-language-server): the block moves
 * one level in, keeping its own nesting. Never applies to indentation-based
 * languages, whose blocks don't open with `{`.
 */
function indentUnderBrace(
  doc: Text,
  fromLine: number,
  toLine: number,
  unit: string,
): Array<{ from: number; insert: string }> {
  if (fromLine < 2) return [];
  const prev = doc.line(fromLine - 1).text;
  if (!prev.trimEnd().endsWith("{")) return [];
  const lead = (t: string) => t.slice(0, t.length - t.trimStart().length);
  const target = lead(prev) + unit;
  let first: string | null = null;
  for (let n = fromLine; n <= toLine && first === null; n++)
    if (doc.line(n).text.trim()) first = lead(doc.line(n).text);
  if (first === null || first.length > lead(prev).length || !target.startsWith(first)) return [];
  const extra = target.slice(first.length);
  const out: Array<{ from: number; insert: string }> = [];
  for (let n = fromLine; n <= toLine; n++) {
    const line = doc.line(n);
    if (line.text.trim()) out.push({ from: line.from, insert: extra });
  }
  return out;
}

/**
 * 1-based line spans of `after` that an edit changed, top to bottom: an added
 * import and the code using it are separate spans, so the user's code between
 * them is left alone.
 */
export function changedLines(before: Text, after: Text): Array<{ from: number; to: number }> {
  if (before.eq(after)) return [];
  const spans: Array<{ from: number; to: number }> = [];
  const a = before.toString();
  const b = after.toString();
  for (const c of diff(a, b)) {
    // Text inserted at a line's end or start (`{⏎ added`, `added⏎`) leaves that line as it was.
    const lead = b[c.fromB] === "\n" && (c.toA === c.fromA || a[c.fromA] === "\n");
    const trail = c.toB > c.fromB && b[c.toB - 1] === "\n" && (c.toA === c.fromA || a[c.toA - 1] === "\n");
    const from = after.lineAt(lead ? c.fromB + 1 : c.fromB).number;
    const end = trail ? c.toB - 1 : c.toB;
    const to = Math.max(from, after.lineAt(end).number);
    const last = spans[spans.length - 1];
    if (last && from <= last.to + 1) last.to = Math.max(last.to, to);
    else spans.push({ from, to });
  }
  return spans;
}

/**
 * Sorted, one action per title: servers can report the same action under two
 * kinds (jdtls: "Generate toString()" as quickassist and source.generate).
 */
function listedCodeActions(actions: readonly CodeAction[]): CodeAction[] {
  const seen = new Set<string>();
  return sortCodeActions(actions).filter((a) => !seen.has(a.title) && !!seen.add(a.title));
}

function actionItems(
  view: EditorView,
  actions: CodeAction[],
  resolved?: Map<CodeAction, Promise<CodeAction>>,
  actionIcon?: (action: CodeAction) => string,
): ListPopupItem[] {
  return listedCodeActions(actions).map((a, i) => ({
    id: `lsp:${i}`,
    label: a.title,
    icon: actionIcon?.(a) ?? (isQuickFix(a) ? quickFixIcon(view) : "bulb"),
    quickFix: isQuickFix(a),
    emphasis: a.isPreferred,
    disabled: a.disabledReason,
    // The edit the preview already resolved is applied as is.
    run: async () => applyCodeAction(view, (await resolved?.get(a)?.catch(() => a)) ?? a),
  }));
}

function isLazyPluginAction(action: CodeAction): boolean {
  return action.server === 0 && !action.edit && !action.command;
}

/** The action with its edit (resolved once per popup; servers may compute edits lazily). */
function resolveOnce(
  doc: number,
  action: CodeAction,
  cache: Map<CodeAction, Promise<CodeAction>>,
): Promise<CodeAction> {
  let p = cache.get(action);
  if (!p) {
    p =
      action.edit || action.command
        ? Promise.resolve(action)
        : lspRequest(() => commands.lspResolveCodeAction(doc, action));
    cache.set(action, p);
    p.catch(() => cache.delete(action));
  }
  return p;
}

/** Intention preview (IDEA's side panel): the diff the action would make to this file. */
async function intentionPreview(
  view: EditorView,
  action: CodeAction,
  cache: Map<CodeAction, Promise<CodeAction>>,
  signal: AbortSignal,
): Promise<ListPreview | null> {
  const ctx = docOf(view);
  if (!ctx) return null;
  // Lazy plugin actions can ask the user; resolve only after invocation.
  if (isLazyPluginAction(action)) {
    return { kind: "text", text: "Preview isn't available for this action" };
  }
  const doc = view.state.doc;
  const full = await resolveOnce(ctx.doc, action, cache);
  if (signal.aborted || view.state.doc !== doc) return null;
  const files = full.edit?.files ?? [];
  const here = files.find((f) => f.kind === "edit" && f.path === ctx.path);
  const others = new Set(files.map((f) => (f.kind === "rename" ? f.from : f.path)).filter((p) => p !== ctx.path)).size;
  const note =
    others === 1 ? tx("Also changes 1 other file") : others ? tx`Also changes ${others} other files` : undefined;
  if (here?.kind === "edit") {
    const lines = editPreviewLines(doc, here.edits);
    if (lines.length) return { kind: "diff", lines, note };
  }
  if (note) return { kind: "text", text: note };
  return {
    kind: "text",
    text: full.command && !full.edit ? "Preview isn't available for this action" : "No changes in this file",
  };
}

/**
 * IDEA's → menu on inspection-derived intentions: with one inspection reporting
 * at the caret its quick fixes get its controls (Edit inspection profile
 * setting, Disable inspection); otherwise each inspection there gets a row of
 * its own. Typo fixes carry theirs already.
 */
function withInspectionControls(view: EditorView, items: ListPopupItem[]): ListPopupItem[] {
  const doc = docOf(view);
  if (!doc) return items;
  const inspections = inspectionsAt(doc.path, view.state.doc, view.state.selection.main.head).filter(
    (i) => i.id !== SPELLING_INSPECTION,
  );
  if (!inspections.length) return items;
  const fixes = items.filter((i) => isFixItem(i) && !i.submenu);
  const controls = (inspection: InspectionRef) => [
    ...intentionControls(inspection),
    ...view.state.facet(inspectionControlProviders).flatMap((provide) => provide(view, inspection.id)),
  ];
  if (inspections.length === 1 && fixes.length) {
    const submenu = controls(inspections[0]!);
    return items.map((i) => (fixes.includes(i) ? { ...i, submenu } : i));
  }
  return [
    ...items,
    ...inspections.map((inspection) => ({
      id: `inspection:${inspection.id}`,
      label: tx`Inspection '${txPart(inspection.name)}' options`,
      section: { id: "inspection-options" },
      icon: "settings",
      run: () => editInspectionSettings(inspection.id),
      submenu: controls(inspection),
    })),
  ];
}

/** `intentions` without the fallbacks the server's `actions` make redundant. */
export function withoutSuperseded(
  intentions: readonly ContributedIntention[],
  actions: readonly CodeAction[],
): ContributedIntention[] {
  return intentions.filter((i) => !i.supersededBy || !actions.some((a) => !a.disabledReason && i.supersededBy!(a)));
}

/**
 * How long ⌥↵ waits for the server's actions before showing the popup with a
 * progress row: the answer that arrives sooner appears at once (no flash), a
 * slower one no longer leaves the key without any feedback.
 */
const INTENTIONS_POPUP_DELAY_MS = 100;

/** ⌥↵ */
export async function showIntentions(view: EditorView) {
  const state = view.state;
  // Local inspections need no language server.
  const local: ListPopupItem[] = [...spellingIntentions(view), ...contributedIntentions(view)];
  const anchor: PopupPoint = caretAnchor(view, state.selection.main.head);
  const resolved = new Map<CodeAction, Promise<CodeAction>>();
  const previews = new Map<string, CodeAction>();
  const itemsFor = (actions: CodeAction[]) => {
    const sorted = listedCodeActions(actions);
    const serverItems = actionItems(view, sorted, resolved);
    serverItems.forEach((item, i) => previews.set(item.id, sorted[i]!));
    return withInspectionControls(view, listedIntentions(view, [...local, ...serverItems]));
  };
  const preview = (item: ListPopupItem, signal: AbortSignal) => {
    const action = previews.get(item.id);
    return action ? intentionPreview(view, action, resolved, signal) : Promise.resolve(null);
  };

  // The popup is ours while `seq` is its sequence number; another popup took its place otherwise.
  let seq: number | null = null;
  // Escape (or a click elsewhere) closes it: a late answer must not reopen it.
  let dismissed = false;
  const ours = () => {
    const { popup, seq: current } = useLspPopup.getState();
    return seq !== null && popup?.kind === "list" && current === seq;
  };
  const display = (items: ListPopupItem[], busy: boolean) => {
    if (dismissed) return;
    if (ours()) {
      updatePopup("list", { items, busy });
      return;
    }
    // A popup the user opened meanwhile (another ⌥↵, a chooser) stays: only ours is replaced.
    if (seq !== null) return;
    openPopup({
      kind: "list",
      anchor,
      title: "Intentions",
      items,
      busy,
      preview,
      hasPreview: (item) => previews.has(item.id),
      previewSource: () => view.state.doc,
      themeClasses: view.themeClasses,
      onClose: () => {
        dismissed = true;
      },
    });
    seq = useLspPopup.getState().seq;
  };

  const timer = setTimeout(() => {
    // IDEA shows the list while it is still being filled; the rows found locally come first.
    display(itemsFor([]), true);
  }, INTENTIONS_POPUP_DELAY_MS);

  const asked = new AbortController();
  try {
    let failure: unknown = null;
    // Like IDEA, only applicable intentions are listed (servers also report disabled refactorings).
    // The user waits for this answer: background requests to the same server give way.
    const [actions, found] = await Promise.all([
      foreground(() => fetchIntentions(view)).catch((e: unknown) => {
        failure = e;
        return null;
      }),
      contributedIntentionsAsync(view, asked.signal),
    ]);
    local.push(...withoutSuperseded(found, actions ?? []));
    clearTimeout(timer);
    const items = actions ? itemsFor(actions) : withInspectionControls(view, listedIntentions(view, local));
    if (!items.length) {
      if (ours()) closePopup();
      if (failure) throw failure;
      showHint(view, "No intentions available");
      return;
    }
    // The list is about the caret's context: an edit while it was being computed makes it stale.
    if (view.state.doc !== state.doc) {
      if (ours()) closePopup();
      return;
    }
    display(items, false);
  } catch (e) {
    clearTimeout(timer);
    if (ours()) closePopup();
    reportLspError(view, e, true);
  } finally {
    asked.abort();
  }
}

// ---------------------------------------------------------------------------
// Lightbulb
