import {
  contributedNavigation,
  navigationEpoch,
  onNavigationProvidersChanged,
  type NavigationMatch,
} from "../navigationProviders";
/**
 * Go to declaration / implementation / type declaration (⌘B, ⌥⌘B, ⇧⌘B,
 * ⌘-click with a link underline while ⌘ is held, and a plain middle-button
 * click), the multiple-targets chooser, and document highlights (occurrences
 * of the symbol at the caret, plus the sticky find.highlightUsages variant).
 */
import {
  countColumn,
  EditorSelection,
  Prec,
  StateEffect,
  StateField,
  type Extension,
  type Text,
} from "@codemirror/state";
import { findChangedRanges } from "@/editor/core/cm/find";
import { foldedRanges, foldState } from "@codemirror/language";
import { LINE_INSET } from "@/editor/core/cm/lineInset";
import {
  closeHoverTooltips,
  Decoration,
  EditorView,
  hasHoverTooltips,
  ViewPlugin,
  keymap,
  showTooltip,
  type DecorationSet,
  type Tooltip,
  type ViewUpdate,
} from "@codemirror/view";
import {
  call,
  commands,
  isCancelled,
  type GotoKind,
  type Highlight,
  type Location,
  type OutlineItem,
  type Pos,
  type SymbolKind,
} from "@/platform/ipc";
import {
  CONTRIBUTED_DEFINITION,
  contributedAtAll,
  activeEditor,
  whenSynced,
  type ContributedDefinition,
  type EditorDocContext,
  openCodeLocation,
  scrollbarMarks,
  type ScrollbarMark,
} from "@/editor/api";
import { structure } from "@/editor/structure";
import { executeAction } from "@/platform/actions";
import { basename, relativePath, useProject } from "@/platform/project";
import { fileIconName } from "@/ui";
import {
  NO_SERVER,
  debounce,
  docOf,
  isUnavailable,
  lspDoc,
  lspRequest,
  reportLspError,
  viaWorkingCopy,
  workingCopyTarget,
} from "./lsp";
import { offsetToPos, rangeToOffsets } from "./positions";
import { javaPackageAt, javaPackageDir } from "./javaPackageNavigation";
import { propertyKeyAt, propertyKeyTargets } from "./propertyKeyNavigation";
import {
  SYNTAX_NOTE,
  declarationFallback,
  identifierText,
  indexDefinitions,
  isDeclarationName,
  isSelfTarget,
  localHighlights,
  type DeclarationTarget,
} from "./syntaxFallback";
import { showHint, showPendingHint } from "./hint";
import { outsideProjectReason } from "./outsideProject";
import { caretAnchor, openPopup, type ListPopupItem } from "./popupStore";
import { phpTypeName, readManyFileLines, targetLabel, withDocument } from "./files";
import { featureBackoff } from "./availability";
import { requestHover, showPhpConstructDocumentation } from "./hover";
import { followReference, fragmentOffset, referenceAt, textReference } from "./links";
import { declarationSummary, renderCode } from "./markdown";
import { enclosingType } from "@/editor/navigation/lineMarkers";
import { editorPrefs } from "@/platform/editorSettings";
import { isVirtualUri, virtualContainer } from "@/platform/virtualDocs";
import { isAddCaretGesture, isRectangularSelectionGesture } from "@/editor/core/cm/multiCaret";
import { dispatchMouseShortcut, shortcutLabel } from "@/platform/keymap";
import { usePlatform } from "@/platform/platformInfo";
import {
  isNavigationGesture,
  isNavigationHoverGesture,
  onNavigationModifier,
  navigationModifierHeld,
} from "@/platform/navigationModifier";
import { create } from "zustand";
import { tx } from "@/platform/i18n";
import {
  CONFIGURATION_NAVIGATION_MAX_AGE,
  configurationNavigationRevision,
  navigationWord,
  hasConfigurationNavigation,
  invalidateConfigurationNavigation,
  isConfigurationDocument,
  requestNavigation,
} from "./configurationNavigation";

const highlightsBackoff = featureBackoff();

export async function navigateTo(loc: Location) {
  await openCodeLocation(loc.path, { line: loc.range.start.line, col: loc.range.start.col });
}

const NOT_FOUND: Record<GotoKind, string> = {
  definition: "Cannot find declaration to go to",
  declaration: "Cannot find declaration to go to",
  typeDefinition: "Cannot find type declaration",
};

const TITLES: Record<GotoKind, string> = {
  definition: "Choose Declaration",
  declaration: "Choose Declaration",
  typeDefinition: "Choose Type Declaration",
};

export function dedupeLocations<T extends Location>(locs: readonly T[]): T[] {
  const seen = new Set<string>();
  return locs.filter((l) => {
    const k = `${l.path}:${l.range.start.line}:${l.range.start.col}`;
    if (seen.has(k)) return false;
    seen.add(k);
    return true;
  });
}

/** Last segments of an absolute path, `…`-prefixed (IDEA's Go to File style). */
function tailPath(path: string, keep = 2): string {
  const parts = path.split("/");
  return parts.length <= keep ? path : `…/${parts.slice(-keep).join("/")}`;
}

/** The `path:line` after a chooser row's name: project-relative, or a `…`-tail outside the project. */
function chooserWhere(root: string, path: string, line: number): string {
  if (isVirtualUri(path)) return `${virtualContainer(path)}:${line}`;
  const p = relativePath(root, path);
  return `${p === path ? tailPath(p) : p}:${line}`;
}

/**
 * The index's container for each server target (exact path+range match), keyed by
 * target index; misses (fresh edits, excluded folders, outside the project) fall
 * back to the enclosing-type heuristic. One query per distinct target name; index
 * symbols carry their container already and are not queried.
 */
async function indexContainers(
  locs: readonly DeclarationTarget[],
  names: readonly (string | null)[],
): Promise<Map<number, string>> {
  const out = new Map<number, string>();
  const byName = new Map<string, number[]>();
  locs.forEach((l, i) => {
    if (l.kind && l.name) return;
    const name = names[i];
    if (name) byName.set(name, (byName.get(name) ?? []).concat(i));
  });
  await Promise.all(
    [...byName].map(async ([name, at]) => {
      try {
        const matches = await call(commands.findSymbols(name, "all", SYMBOL_LIMIT));
        for (const i of at) {
          const l = locs[i]!;
          const hit = matches.find(
            (m) =>
              m.path === l.path && m.range.start.line === l.range.start.line && m.range.start.col === l.range.start.col,
          );
          if (hit?.container) out.set(i, hit.container);
        }
      } catch {
        // The index is optional here; the heuristic answers instead.
      }
    }),
  );
  return out;
}

const SYMBOL_LIMIT = 500;

const INTERFACE_KINDS = new Set<SymbolKind>(["interface", "trait"]);
/** Most target files whose outline is read for the interface markers. */
const MAX_OUTLINE_FILES = 8;

/**
 * Which targets are an interface / trait or a method declared in one. LSP implementation
 * answers carry no symbol kind, so the target document's outline supplies it: the symbol
 * itself for types, its parent for methods. Unresolvable targets (outline missing, a server
 * without document symbols, a file outside the project) simply get no marker.
 */
async function interfaceFlags(locs: readonly DeclarationTarget[]): Promise<boolean[]> {
  const outlines = new Map<string, OutlineItem[]>();
  const paths = [...new Set(locs.map((l) => l.path))];
  // Reading an outline opens the file in the language server: past a few files the chooser
  // would wait for the server to analyse each one, so it opens with the kinds already known.
  if (paths.length > MAX_OUTLINE_FILES) return locs.map((l) => !!l.kind && INTERFACE_KINDS.has(l.kind));
  await Promise.all(
    paths.map(async (path) => {
      try {
        outlines.set(path, await withDocument(path, (doc) => lspRequest(() => commands.docOutline(doc))));
      } catch {
        outlines.set(path, []);
      }
    }),
  );
  return locs.map((l) => {
    if (l.kind && INTERFACE_KINDS.has(l.kind)) return true;
    const line = l.range.start.line;
    const col = l.range.start.col;
    let found = false;
    const walk = (items: readonly OutlineItem[], parent: SymbolKind | null) => {
      for (const it of items) {
        const s = it.selection_range.start;
        const r = it.range.start;
        if (s.line === line && (s.col === col || (r.line === line && col >= r.col && col <= it.range.end.col))) {
          found = INTERFACE_KINDS.has(it.kind) || (parent !== null && INTERFACE_KINDS.has(parent));
          return;
        }
        walk(it.children, it.kind);
      }
    };
    walk(outlines.get(l.path) ?? [], null);
    return found;
  });
}

/**
 * Popup items for locations: icon + name, the container, and `path:line` (IDEA's chooser rows).
 * `markInterfaces` shows the editor's interface / trait badge in place of the file icon for a
 * target that is one, so it is told apart from the implementations beside it.
 */
export async function locationItems(
  locs: readonly DeclarationTarget[],
  markInterfaces = false,
): Promise<ListPopupItem[]> {
  const files = await readManyFileLines(locs.map((l) => l.path));
  const root = useProject.getState().project?.root ?? "";
  const names = locs.map((l) => targetLabel(files.get(l.path)?.[l.range.start.line] ?? "", l.range.start.col));
  const [indexed, interfaces] = await Promise.all([
    indexContainers(locs, names),
    markInterfaces ? interfaceFlags(locs) : Promise.resolve([] as boolean[]),
  ]);
  const rows = locs.map((l, i) => {
    const where = chooserWhere(root, l.path, l.range.start.line + 1);
    // Index symbols carry their container; server targets take the index's answer or the enclosing type.
    const indexSymbol = !!(l.kind && l.name);
    const line = files.get(l.path)?.[l.range.start.line] ?? "";
    const label = l.name ?? phpTypeName(l.path, line, l.range.start.col) ?? names[i] ?? basename(l.path);
    const container = indexSymbol ? l.container : (indexed.get(i) ?? enclosingType(files.get(l.path), l));
    return { l, where, label, container: container || null, indexSymbol, isInterface: interfaces[i] ?? false };
  });
  // Targets that all share one name (the implementations of a method) are told apart, and
  // speed-searched, by their containers, which become the rows' text.
  const byContainer = rows.length > 1 && rows.every((r) => r.container && r.label === rows[0]!.label);
  return rows.map(({ l, where, label, container, indexSymbol, isInterface }, i) => {
    // The outline is what knows an implementation answer points at an interface.
    const symbol = isInterface ? "interface" : indexSymbol ? l.kind! : undefined;
    return {
      id: `${i}`,
      label: byContainer ? container! : label,
      target: { container: byContainer ? null : container, path: where },
      ...(symbol ? { symbol } : { icon: fileIconName(basename(l.path), l.path) }),
      location: { path: l.path, line: l.range.start.line },
      run: () => navigateTo(l),
    };
  });
}

/** "Choose Implementation of foo (3 found)". */
export function chooserTitle(kind: GotoKind, name: string | null, count: number, fromSyntax = false): string {
  return `${TITLES[kind]}${name ? ` of ${name}` : ""} (${count} found${fromSyntax ? ", based on syntax" : ""})`;
}

function nameAt(view: EditorView, offset: number): string | null {
  const word = navigationWord(view, offset);
  return word ? view.state.sliceDoc(word.from, word.to) : null;
}

/** When each editor's document last changed (`performance.now()`). */
const editedAt = new WeakMap<EditorView, number>();

/**
 * Some servers analyse an edit asynchronously and answer from the previous
 * version meanwhile (kotlin-language-server: nothing for ~300 ms after typing).
 * An empty answer right after an edit is asked again a few times.
 */
async function gotoAfterEdits(
  view: EditorView,
  request: () => Promise<DeclarationTarget[]>,
  superseded: () => boolean,
) {
  for (let attempt = 0; ; attempt++) {
    // oxlint-disable-next-line no-await-in-loop -- a retry re-asks only after the previous answer was empty and still fresh
    const locs = await request();
    if (locs.length || attempt >= 3 || superseded() || performance.now() - (editedAt.get(view) ?? -Infinity) > 1500)
      return locs;
    // oxlint-disable-next-line no-await-in-loop -- waits before the next retry; `superseded()` is checked again after the delay
    await new Promise((r) => setTimeout(r, 250));
    if (superseded()) return [];
  }
}

/** The latest go-to gesture per editor; an older one answered later must not navigate or show anything. */
const latestGesture = new WeakMap<EditorView, number>();
const pendingGestureHints = new WeakMap<EditorView, () => void>();
let gestures = 0;

/**
 * Starts a go-to gesture on `view`, superseding the one before (its pending hint closes): the
 * result is true once a later gesture, an edit or a closed editor outdates this one.
 */
function startGesture(view: EditorView): () => boolean {
  const gesture = ++gestures;
  latestGesture.set(view, gesture);
  pendingGestureHints.get(view)?.();
  const source = view.state.doc;
  const context = docOf(view);
  return () =>
    latestGesture.get(view) !== gesture ||
    !view.dom.isConnected ||
    view.state.doc !== source ||
    docOf(view) !== context;
}

export async function gotoTargets(view: EditorView, kind: GotoKind, at?: number): Promise<void> {
  if (!docOf(view) && view.state.facet(workingCopyTarget))
    return viaWorkingCopy(view, at ?? view.state.selection.main.head, (v) => gotoTargets(v, kind));
  // Navigating closes the hover popups (quick documentation, problems), as IntelliJ hides its
  // hints: a diff's popups live under `document.body` and would stay over the target's tab.
  if (hasHoverTooltips(view.state)) view.dispatch({ effects: closeHoverTooltips });
  const superseded = startGesture(view);
  // Until the target or the chooser shows: preparing the chooser's rows (file lines, symbols)
  // can take as long as the server's answer.
  const done = showPendingHint(view, tx`Finding navigation target…`);
  pendingGestureHints.set(view, done);
  try {
    await gotoResolved(view, kind, at ?? view.state.selection.main.head, superseded);
  } finally {
    done();
    if (pendingGestureHints.get(view) === done) pendingGestureHints.delete(view);
  }
}

/** The caret is on the declaration itself: nowhere to go. */
const ALREADY_THERE = "This is the declaration";

/** Whether the caret is on the name of a declaration, by the syntax tree (no language server wait). */
async function onDeclarationName(view: EditorView, offset: number): Promise<boolean> {
  const doc = docOf(view);
  if (!doc) return false;
  const pos = offsetToPos(view.state.doc, offset);
  const at = await structure.nodeAt(doc.doc, { start: pos, end: pos }).catch(() => null);
  return isDeclarationName(at);
}

/**
 * Java: a call whose arguments don't fit any method — one still being typed, a stray comma —
 * resolves to nothing in jdtls, while IDEA offers the methods of that name. The candidates of
 * an unqualified call are this file's own methods (its outline); a qualified one needs the
 * receiver's type and stays unanswered.
 */
async function unqualifiedCallTargets(view: EditorView, doc: EditorDocContext, offset: number) {
  if (doc.language !== "java") return [];
  const word = navigationWord(view, offset);
  if (!word) return [];
  const text = view.state.doc;
  const before = text.sliceString(Math.max(0, word.from - 64), word.from).trimEnd();
  const after = text.sliceString(word.to, Math.min(text.length, word.to + 8)).trimStart();
  if (!after.startsWith("(") || /(\.|::|->|\bnew)$/.test(before)) return [];
  const outline = await lspRequest(() => commands.docOutline(doc.doc)).catch(() => []);
  return outlineMethods(outline, text.sliceString(word.from, word.to)).map((it): DeclarationTarget => ({
    path: doc.path,
    range: it.selection_range,
    name: it.name,
    kind: it.kind,
  }));
}

/** Methods named `name` anywhere in `items`; jdtls names them with their parameters (`run(String)`). */
export function outlineMethods(items: readonly OutlineItem[], name: string): OutlineItem[] {
  const out: OutlineItem[] = [];
  const walk = (list: readonly OutlineItem[]) => {
    for (const it of list) {
      if (it.kind === "method" && it.name.split("(")[0]!.trim() === name) out.push(it);
      walk(it.children);
    }
  };
  walk(items);
  return out;
}

async function gotoResolved(view: EditorView, kind: GotoKind, offset: number, superseded: () => boolean) {
  if (kind === "definition" || kind === "declaration") {
    // More than one feature can attach a definition provider to the same file (the
    // MyBatis SQL support and the Maven POM navigator both see XML). Providers decline
    // positions they do not own, so try every one instead of letting the first false
    // result hide the real target.
    const own = contributedAtAll<ContributedDefinition>(view.state, CONTRIBUTED_DEFINITION, offset);
    const anyHandled = async (index: number): Promise<boolean> => {
      if (index >= own.length) return false;
      return (await own[index]!(view, offset, superseded)) || (!superseded() && anyHandled(index + 1));
    };
    if (await anyHandled(0)) return;
    if (showPhpConstructDocumentation(view, offset)) return;
    const before = view.state.doc;
    const plugin = await contributedNavigation(view, offset).catch(() => null);
    if (view.state.doc !== before || superseded()) return;
    // ⌘B on a declaration shows its usages, also when a plugin links the name elsewhere (a
    // MyBatis mapper method to its XML statement).
    if (plugin && !(kind === "definition" && (await onDeclarationName(view, offset)))) {
      if (superseded()) return;
      if (plugin.targets.length === 1) await navigateTo(plugin.targets[0]!);
      else {
        const items = await locationItems(plugin.targets);
        if (superseded()) return;
        openPopup({
          kind: "list",
          anchor: caretAnchor(view, offset),
          title: tx`Choose Declaration`,
          items,
        });
      }
      return;
    }
  }
  const doc = docOf(view);
  if (!doc) return;
  const pos = offsetToPos(view.state.doc, offset);
  let locs: DeclarationTarget[];
  let fromSyntax = false;
  const declaration = kind === "definition" || kind === "declaration";
  // A package segment of a Java `package` / `import` line: IDEA selects the package in the Project view.
  const javaPackage = declaration && doc.language === "java" ? javaPackageAt(view, offset) : null;
  if (javaPackage) {
    const dir = await javaPackageDir(view, doc.path, javaPackage);
    if (superseded()) return;
    if (dir) {
      void executeAction("navigate.selectInProjectView", dir);
      return;
    }
  }
  let serverDown = false;
  try {
    const request = () => requestNavigation(view, offset, kind, true);
    locs = dedupeLocations(await gotoAfterEdits(view, request, superseded));
  } catch (e) {
    if (superseded()) return;
    if (isCancelled(e) || !declaration) {
      reportLspError(view, e, true);
      return;
    } else {
      // Web references and links need no server.
      if (await followReferenceAt(view, doc, offset, superseded)) return;
      serverDown = isUnavailable(e);
      // Dumb mode: the server is not ready / failing — answer from the syntax tree.
      const fb = javaPackage ? null : await gotoFallback(view, doc, pos);
      if (superseded()) return;
      if (!fb) {
        reportLspError(view, e, true);
        return;
      }
      locs = fb;
      fromSyntax = true;
    }
  }
  if (superseded()) return;
  if (!locs.length) {
    // The server has no definition here: a link (`href`, `#include`, Markdown) or a file path.
    if (declaration && !fromSyntax && (await followReferenceAt(view, doc, offset, superseded))) return;
    if (superseded()) return;
    // A property key in a string literal (`getProperty("a.b")`, Spring's `${a.b}`): IDEA resolves it
    // to the key in the project's `.properties` (and for a placeholder `application.yml`).
    const propertyKey =
      declaration && !fromSyntax && (doc.language === "java" || doc.language === "kotlin")
        ? propertyKeyAt(view.state.doc.lineAt(offset).text, offset - view.state.doc.lineAt(offset).from)
        : null;
    if (propertyKey) {
      const keys = await propertyKeyTargets(propertyKey);
      if (superseded()) return;
      if (keys.length === 1) {
        await navigateTo(keys[0]!);
        return;
      }
      if (keys.length > 1) {
        openPopup({
          kind: "list",
          anchor: caretAnchor(view, offset),
          title: chooserTitle(kind, propertyKey.key, keys.length),
          items: await locationItems(keys),
        });
        return;
      }
    }
    // On a declaration's own name there is nowhere to go, also when the server has no definition
    // there instead of answering the declaration itself (kotlin-language-server).
    if (kind === "definition" && !fromSyntax && (await onDeclarationName(view, offset))) {
      if (superseded()) return;
      showHint(view, ALREADY_THERE);
      return;
    }
    // The server only resolves what it sees: answer from the project index, which also
    // covers attached dependency projects (an unresolved import into them). Never for a
    // Java package: a segment is not a symbol name.
    if (declaration && !fromSyntax && !javaPackage) {
      const name = nameAt(view, offset);
      let targets = await unqualifiedCallTargets(view, doc, offset);
      if (superseded()) return;
      if (!targets.length && name) targets = await indexDefinitions(doc.path, name).catch(() => []);
      if (targets.length) {
        if (isSelfTarget(targets, doc.path, pos)) {
          showHint(view, ALREADY_THERE);
          return;
        }
        if (targets.length === 1) {
          await navigateTo(targets[0]!);
          return;
        }
        openPopup({
          kind: "list",
          anchor: caretAnchor(view, offset),
          title: chooserTitle(kind, name, targets.length),
          items: await locationItems(targets),
        });
        return;
      }
    }
    // The server only checks this file's syntax: say why instead of just "not found".
    const reason = serverDown ? null : outsideProjectReason(doc.path);
    showHint(
      view,
      serverDown
        ? `${NOT_FOUND[kind]}: no language server is running for this file`
        : reason
          ? `${tx(NOT_FOUND[kind])}. ${tx(reason)}`
          : NOT_FOUND[kind],
    );
    return;
  }
  if (kind === "definition" && locs.some((l) => isSelfTarget([l], doc.path, pos))) {
    if (!superseded()) showHint(view, ALREADY_THERE);
    return;
  }
  if (locs.length === 1) {
    await navigateTo(locs[0]!);
    // After the editor applied the navigation's selection (which dismisses hints).
    if (fromSyntax)
      setTimeout(() => {
        if (superseded()) return;
        const target = activeEditor()?.view;
        if (target) showHint(target, SYNTAX_NOTE, { timeout: 2500 });
      }, 150);
    return;
  }
  const name = nameAt(view, offset);
  const items = await locationItems(locs, false);
  if (superseded()) return;
  openPopup({
    kind: "list",
    anchor: caretAnchor(view, offset),
    targetKind: declaration ? "declaration" : kind,
    title: chooserTitle(kind, name, locs.length, fromSyntax),
    items,
  });
}

/** Follows the link, URL or file path at `offset`; false when there is none. */
async function followReferenceAt(
  view: EditorView,
  doc: EditorDocContext,
  offset: number,
  superseded: () => boolean,
): Promise<boolean> {
  const ref = await referenceAt(view, doc, offset);
  if (superseded()) return true;
  if (!ref) return false;
  try {
    if (ref.kind === "file" && ref.path === doc.path && ref.fragment) {
      const target = fragmentOffset(view.state.doc.toString(), doc.path, ref.fragment);
      if (target !== null) {
        view.dispatch({ selection: EditorSelection.cursor(target), effects: EditorView.scrollIntoView(target) });
        view.focus();
        return true;
      }
    }
    await followReference(ref);
  } catch (e) {
    if (!superseded()) showHint(view, e instanceof Error ? e.message : String(e), { tone: "error" });
  }
  return true;
}

/** Declaration targets from the structure service; null when it cannot answer for this file. */
async function gotoFallback(
  view: EditorView,
  doc: EditorDocContext,
  pos: Pos,
  allowMember = true,
): Promise<DeclarationTarget[] | null> {
  try {
    await whenSynced(view);
    const text = view.state.doc;
    const fb = await declarationFallback(doc, text, pos, undefined, allowMember);
    return fb.kind === "unsupported" ? null : fb.targets;
  } catch (e) {
    console.debug("[syntax] declaration fallback", e);
    return null;
  }
}

// ---------------------------------------------------------------------------
// ⌘-hover link + ⌘-click

type NavInfo = NonNullable<ReturnType<typeof declarationSummary>>;

interface LinkState {
  from: number;
  to: number;
  /** Brief declaration info shown above the underlined element (IDEA's ⌘-hover tooltip). */
  info: NavInfo | null;
}

const setLink = StateEffect.define<LinkState | null>();
const linkMark = Decoration.mark({ class: "cm-lsp-link" });

const linkField = StateField.define<LinkState | null>({
  create: () => null,
  update(value, tr) {
    for (const e of tr.effects) if (e.is(setLink)) return e.value;
    return tr.docChanged ? null : value;
  },
  provide: (f) => [
    EditorView.decorations.from(f, (v) => (v ? Decoration.set([linkMark.range(v.from, v.to)]) : Decoration.none)),
    showTooltip.from(f, (v): Tooltip | null => {
      const info = v?.info;
      if (!v || !info) return null;
      return {
        pos: v.from,
        above: true,
        arrow: true,
        create: (view) => {
          const dom = document.createElement("div");
          dom.className = "cm-lsp-hover cm-lsp-nav-info";
          if ("code" in info)
            dom.appendChild(renderCode(info.code, info.language ?? docOf(view)?.uiMode ?? null, "cm-lsp-code"));
          else dom.textContent = info.text;
          return { dom };
        },
      };
    }),
  ],
});

/** What ⌘-hover underlines: a whole link, URL or path (always navigable), else the word. */
function linkAt(view: EditorView, x: number, y: number): { from: number; to: number; link: boolean } | null {
  const pos = view.posAtCoords({ x, y }, false);
  if (pos == null) return null;
  // A reference a contributed definition reads (a class name in Spring XML) is no path to guess at.
  for (const definition of contributedAtAll<ContributedDefinition>(view.state, CONTRIBUTED_DEFINITION, pos)) {
    const own = definition.referenceAt?.(view.state, pos);
    if (own) return { from: own.from, to: own.to, link: false };
  }
  const text = textReference(view.state.doc, pos);
  if (text) return { from: text.from, to: text.to, link: true };
  const word = navigationWord(view, pos);
  return word && word.from < word.to ? { from: word.from, to: word.to, link: false } : null;
}

/**
 * Whether ⌘-click at `offset` would navigate somewhere, with the declaration
 * info to show; null when there is no target (no underline then, as in IDEA).
 */
async function probeNavigation(
  view: EditorView,
  offset: number,
): Promise<{ info: NavInfo | null; plugin?: NavigationMatch } | null> {
  const plugin = await contributedNavigation(view, offset).catch(() => null);
  if (plugin) return { info: null, plugin };
  const doc = docOf(view);
  let navigable = contributedAtAll<ContributedDefinition>(view.state, CONTRIBUTED_DEFINITION, offset).some(
    (definition) => definition.canHandle?.(view.state, offset) ?? true,
  );
  const javaPackage = doc?.language === "java" ? javaPackageAt(view, offset) : null;
  if (!navigable && doc && javaPackage) navigable = !!(await javaPackageDir(view, doc.path, javaPackage));
  if (!navigable && doc) {
    const pos = offsetToPos(view.state.doc, offset);
    let fromSyntax = false;
    try {
      navigable = (await requestNavigation(view, offset, "definition")).length > 0;
    } catch (e) {
      if (!isUnavailable(e)) throw e;
      navigable = !javaPackage && !!(await gotoFallback(view, doc, pos))?.length;
      fromSyntax = true;
    }
    if (!navigable && !fromSyntax && !javaPackage) {
      const word = navigationWord(view, offset);
      const name = word ? view.state.sliceDoc(word.from, word.to) : null;
      const targets = name ? await indexDefinitions(doc.path, name).catch(() => []) : [];
      navigable = targets.length > 0 || (await unqualifiedCallTargets(view, doc, offset)).length > 0;
    }
  }
  if (!navigable && doc && doc.path.startsWith("git-revision:")) {
    // A revision pane's changed line has no faithful mapped answer: mark the
    // word from the syntax tree alone — an affordance to click, whose target
    // the click still asks the servers for. The diff hands over the ranges it
    // changed; a word fully inside one sits on a changed line.
    const word = navigationWord(view, offset);
    const changed = view.state.facet(findChangedRanges)?.(view.state) ?? [];
    if (word && changed.some((range) => range.from <= word.from && word.to <= range.to)) {
      const start = offsetToPos(view.state.doc, word.from);
      try {
        const at = await structure.nodeAt(doc.doc, { start, end: offsetToPos(view.state.doc, word.to) });
        navigable = identifierText(view.state.doc, at, start) !== null;
      } catch {
        // No grammar for the language: nothing certain to mark.
        navigable = false;
      }
    }
  }
  if (!navigable) return null;
  return { info: null };
}

const linkPlugin = ViewPlugin.fromClass(
  class {
    last: { x: number; y: number } | null = null;
    /** Probe results per word (`from:to`) for the current document. */
    private probed = new Map<
      string,
      { result: { info: NavInfo | null; plugin?: NavigationMatch } | null; at: number }
    >();
    private revision = configurationNavigationRevision();
    private probedDoc: Text | null = null;
    private providerEpoch = -1;
    private probing: string | null = null;
    private off: () => void;
    private offProviders: () => void;
    private disposed = false;
    private hovered: string | null = null;
    private probeVersion = 0;
    private probeTimer: ReturnType<typeof setTimeout> | undefined;
    private middleClickVersion = 0;
    private stopMiddleClick: (() => void) | null = null;
    constructor(readonly view: EditorView) {
      // Window-wide, so ⌘/Ctrl over an unfocused editor underlines too; released anywhere clears it.
      const offModifier = onNavigationModifier((held) => {
        if (!held || this.last) this.show(held);
      });
      this.offProviders = onNavigationProvidersChanged(() => {
        if (this.disposed) return;
        this.probeVersion++;
        clearTimeout(this.probeTimer);
        this.probing = null;
        this.probed.clear();
        this.set(null);
        if (this.last) this.show(navigationModifierHeld());
      });
      // IDEA's macOS "Force touch" shortcut: a force click navigates like ⌘-click
      // (the keyboard dispatcher keeps the system Look Up popover away).
      const onForceDown = (e: Event) => {
        const m = e as MouseEvent;
        if (m.metaKey || m.ctrlKey || m.altKey || m.shiftKey) return;
        if (navigateFromPointer(view, m)) m.preventDefault();
      };
      view.contentDOM.addEventListener("webkitmouseforcedown", onForceDown);
      this.off = () => {
        offModifier();
        view.contentDOM.removeEventListener("webkitmouseforcedown", onForceDown);
      };
    }
    destroy() {
      this.cancelMiddleClick();
      this.off();
      this.offProviders();
      this.disposed = true;
      this.probeVersion++;
      clearTimeout(this.probeTimer);
    }
    update(update: ViewUpdate) {
      if (update.docChanged || update.startState.facet(lspDoc) !== update.state.facet(lspDoc)) this.cancelMiddleClick();
    }
    cancelMiddleClick() {
      this.middleClickVersion++;
      this.stopMiddleClick?.();
    }
    startMiddleClick(event: MouseEvent) {
      const view = this.view;
      const pos = view.posAtCoords({ x: event.clientX, y: event.clientY }, false);
      if (pos == null) return;
      const source = view.state.doc;
      const context = docOf(view);
      const selection = view.state.selection;
      const version = this.middleClickVersion;
      const doc = view.contentDOM.ownerDocument;
      const win = doc.defaultView!;
      let dragged = false;
      // Tolerate click jitter, but a real selection must never turn into navigation.
      const moved = (e: MouseEvent) =>
        Math.max(Math.abs(e.clientX - event.clientX), Math.abs(e.clientY - event.clientY)) >= 4 ||
        (view.state.selection !== selection &&
          (view.state.selection.ranges.length > 1 || !view.state.selection.main.empty));
      const cancel = () => this.cancelMiddleClick();
      const stop = () => {
        doc.removeEventListener("mousemove", move);
        doc.removeEventListener("mouseup", up);
        doc.removeEventListener("keydown", cancel, true);
        win.removeEventListener("mousedown", cancel, true);
        win.removeEventListener("blur", cancel);
        if (this.stopMiddleClick === stop) this.stopMiddleClick = null;
      };
      const move = (e: MouseEvent) => {
        if (!(e.buttons & 4)) return cancel();
        dragged ||= moved(e);
      };
      const up = (e: MouseEvent) => {
        if (e.button !== 1) return;
        dragged ||= moved(e);
        doc.removeEventListener("mousemove", move);
        doc.removeEventListener("mouseup", up);
        if (
          dragged ||
          e.altKey !== event.altKey ||
          e.ctrlKey !== event.ctrlKey ||
          e.metaKey !== event.metaKey ||
          e.shiftKey !== event.shiftKey ||
          !view.contentDOM.contains(e.target as Node)
        ) {
          stop();
          return;
        }
        // CodeMirror's document mouseup handler must finish before we replace its selection.
        queueMicrotask(() => {
          stop();
          if (
            version !== this.middleClickVersion ||
            this.disposed ||
            view.state.doc !== source ||
            docOf(view) !== context
          )
            return;
          view.dispatch({ selection: EditorSelection.cursor(pos), effects: setLink.of(null) });
          view.focus();
          void gotoTargets(view, "definition", pos);
        });
      };
      this.stopMiddleClick = stop;
      doc.addEventListener("mousemove", move);
      doc.addEventListener("mouseup", up);
      doc.addEventListener("keydown", cancel, true);
      win.addEventListener("mousedown", cancel, true);
      win.addEventListener("blur", cancel);
    }
    private set(value: LinkState | null) {
      const current = this.view.state.field(linkField);
      if (
        current === value ||
        (current && value && current.from === value.from && current.to === value.to && current.info === value.info)
      )
        return;
      if (!current && !value) return;
      this.view.dispatch({ effects: setLink.of(value) });
    }
    show(meta: boolean) {
      const view = this.view;
      const doc = meta ? docOf(view) : null;
      const target = meta && this.last ? linkAt(view, this.last.x, this.last.y) : null;
      const hovered = target ? `${target.from}:${target.to}` : null;
      if (hovered !== this.hovered) {
        this.hovered = hovered;
        this.probeVersion++;
        clearTimeout(this.probeTimer);
        this.probing = null;
      }
      if (!target) {
        this.probeVersion++;
        clearTimeout(this.probeTimer);
        this.probing = null;
        this.set(null);
        return;
      }
      if (target.link) {
        this.probing = null;
        this.set({ from: target.from, to: target.to, info: null });
        return;
      }
      if (
        this.probedDoc !== view.state.doc ||
        this.providerEpoch !== navigationEpoch() ||
        this.revision !== configurationNavigationRevision()
      ) {
        this.providerEpoch = navigationEpoch();
        this.revision = configurationNavigationRevision();
        this.probeVersion++;
        clearTimeout(this.probeTimer);
        this.probing = null;
        this.probed.clear();
        this.probedDoc = view.state.doc;
      }
      const key = `${target.from}:${target.to}`;
      const hit = this.probed.get(key);
      // Configuration targets appear as the Java import progresses: they expire, and a
      // remembered target must still be in the shared results. Other results last until an edit.
      const config = isConfigurationDocument(view);
      if (
        hit &&
        (!config || Date.now() - hit.at < (hit.result ? CONFIGURATION_NAVIGATION_MAX_AGE : 1000)) &&
        (!hit.result || !config || hasConfigurationNavigation(view, target.from))
      ) {
        const found = hit.result;
        this.set(
          found
            ? { from: found.plugin?.from ?? target.from, to: found.plugin?.to ?? target.to, info: found.info }
            : null,
        );
        return;
      }
      const current = view.state.field(linkField);
      if (current && (current.from !== target.from || current.to !== target.to)) this.set(null);
      if (this.probing === key) return;
      this.probing = key;
      const version = ++this.probeVersion;
      clearTimeout(this.probeTimer);
      // A timed-out probe must be retryable, rather than cached as "no target".
      // A revision pane's first answer derives and type-checks HEAD in the
      // server: give it the time to arrive instead of discarding the link.
      const probeTimeout = doc?.path.startsWith("git-revision:") ? 10000 : 3000;
      this.probeTimer = setTimeout(() => {
        if (this.probeVersion === version) {
          this.probeVersion++;
          this.probing = null;
        }
      }, probeTimeout);
      const docAt = view.state.doc;
      const epochAt = navigationEpoch();
      const revision = this.revision;
      void probeNavigation(view, target.from)
        .then((result) => {
          if (
            this.disposed ||
            view.state.doc !== docAt ||
            this.probeVersion !== version ||
            epochAt !== navigationEpoch() ||
            revision !== configurationNavigationRevision()
          )
            return;
          clearTimeout(this.probeTimer);
          if (this.probed.size >= 128) this.probed.delete(this.probed.keys().next().value!);
          this.probed.set(key, { result, at: Date.now() });
          if (this.probing !== key) return;
          this.probing = null;
          if (!result) this.set(null);
          if (result) {
            this.set({ from: result.plugin?.from ?? target.from, to: result.plugin?.to ?? target.to, info: null });
            // Configuration navigation is a link gesture. Plain hover still
            // shows schema/type documentation; do not cover the key with it here.
            if (result.plugin || isConfigurationDocument(view)) return;
            // Documentation must never delay the link cursor or underline.
            void requestHover(view, target.from)
              .then((hover) => {
                if (this.disposed || view.state.doc !== docAt || this.probeVersion !== version || !hover) return;
                const info = declarationSummary(hover.contents);
                this.probed.set(key, { result: { info }, at: Date.now() });
                this.set({ from: target.from, to: target.to, info });
              })
              .catch(() => {});
          }
        })
        .catch(() => {
          if (this.disposed || this.probeVersion !== version) return;
          clearTimeout(this.probeTimer);
          this.probing = null;
          // Cancellation and server errors are transient, not negative results.
        });
    }
  },
  {
    eventHandlers: {
      mousemove(e) {
        // Not through a popup or an inlay hint (which navigates on its own ⌘-click) to the text under it.
        const over = e.target instanceof Element ? e.target : null;
        this.last = over?.closest(".cm-tooltip, .cm-lsp-inlay") ? null : { x: e.clientX, y: e.clientY };
        this.show(isNavigationHoverGesture(e));
      },
      mouseleave() {
        this.last = null;
        this.show(false);
      },
      mousedown(e, view) {
        this.cancelMiddleClick();
        if (e.button !== 0 && e.button !== 1) return false;
        if (isAddCaretGesture(e)) return false;
        const rectangle = isRectangularSelectionGesture(e);
        let middleDeclaration = false;
        // The action is enabled only once this pane has focus, so the click focuses it first.
        if (e.button === 0 && !rectangle && !view.hasFocus && isNavigationHoverGesture(e)) placeCaretAndFocus(view, e);
        if (
          dispatchMouseShortcut(e, (id) => {
            if (e.button === 1 && id === "navigate.declaration") {
              middleDeclaration = true;
              return false;
            }
            return placeCaretAndFocus(view, e) != null;
          })
        ) {
          e.preventDefault();
          return true;
        }
        if (e.button === 1) {
          if (middleDeclaration || (!e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey)) this.startMiddleClick(e);
          // A rectangle press goes on to CodeMirror, which cancels it once the selection starts. Any other
          // press is cancelled here: otherwise WebView2 on Windows starts middle-click autoscroll (IDEA has none).
          return !rectangle && usePlatform.getState().os === "windows";
        }
        if (rectangle || !isNavigationGesture(e)) return false;
        if (!navigateFromPointer(view, e)) return false;
        e.preventDefault();
        return true;
      },
    },
  },
);

/** Puts the caret under the pointer and goes to the declaration there, like a ⌘/Ctrl-click. */
function navigateFromPointer(view: EditorView, e: MouseEvent): boolean {
  const pos = placeCaretAndFocus(view, e);
  if (pos == null) return false;
  void gotoTargets(view, "definition", pos);
  return true;
}

/** Caret first, then focus (WebKit may scroll to the old selection on focus). */
function placeCaretAndFocus(view: EditorView, e: MouseEvent): number | null {
  const pos = view.posAtCoords({ x: e.clientX, y: e.clientY }, false);
  if (pos == null) return null;
  view.dispatch({ selection: EditorSelection.cursor(pos), effects: setLink.of(null) });
  view.focus();
  return pos;
}

// ---------------------------------------------------------------------------
// Document highlights

interface HighlightState {
  deco: DecorationSet;
  /** The highlighted usages (the decorations also hold whole-line backgrounds). */
  ranges: readonly { from: number; to: number; kind: Highlight["kind"] }[];
  sticky: boolean;
}

type HighlightItem = { from: number; to: number; kind: Highlight["kind"] };

const setHighlights = StateEffect.define<{ items: HighlightItem[]; sticky: boolean }>();

const OCCURRENCE = "cm-lsp-occurrence";
const KIND_CLASS = {
  text: OCCURRENCE,
  read: `${OCCURRENCE} ${OCCURRENCE}-read`,
  write: `${OCCURRENCE} ${OCCURRENCE}-write`,
};
const marks = {
  text: Decoration.mark({ class: KIND_CLASS.text }),
  read: Decoration.mark({ class: KIND_CLASS.read }),
  write: Decoration.mark({ class: KIND_CLASS.write }),
};
/** The text a multi-line highlight paints with line backgrounds: a line class would also colour its indent. */
const lineText = {
  text: Decoration.mark({ class: "cm-lsp-occurrence-text" }),
  read: Decoration.mark({ class: "cm-lsp-occurrence-text" }),
  write: Decoration.mark({ class: "cm-lsp-occurrence-text cm-lsp-occurrence-text-write" }),
};
const fullLines = {
  text: Decoration.line({ class: KIND_CLASS.text }),
  read: Decoration.line({ class: KIND_CLASS.read }),
  write: Decoration.line({ class: KIND_CLASS.write }),
};

/**
 * Highlights as IDEA paints a text range: one on a single line marks its text; one over
 * several lines (a `return` statement's exit point) is a block, from its start to the right
 * edge, whole lines between, and its last line up to its end.
 */
function highlightDeco(doc: Text, tabSize: number, items: readonly HighlightItem[]): DecorationSet {
  const out = [];
  for (const i of items) {
    if (i.from >= i.to) continue;
    const first = doc.lineAt(i.from);
    const last = doc.lineAt(i.to);
    if (first.number === last.number) {
      out.push(marks[i.kind].range(i.from, i.to));
      continue;
    }
    const col = countColumn(first.text.slice(0, i.from - first.from), tabSize);
    const tail = Decoration.line({
      class: i.kind === "write" ? "cm-lsp-occurrence-tail cm-lsp-occurrence-tail-write" : "cm-lsp-occurrence-tail",
      attributes: { style: `--lsp-occurrence-from: calc(${LINE_INSET}px + ${col}ch)` },
    });
    out.push(tail.range(first.from), lineText[i.kind].range(i.from, last.from));
    for (let n = first.number + 1; n < last.number; n++) out.push(fullLines[i.kind].range(doc.line(n).from));
    if (i.to > last.from) out.push(marks[i.kind].range(last.from, i.to));
  }
  return Decoration.set(out, true);
}

const highlightField = StateField.define<HighlightState>({
  create: () => ({ deco: Decoration.none, ranges: [], sticky: false }),
  update(value, tr) {
    for (const e of tr.effects)
      if (e.is(setHighlights)) {
        const items = e.value.items.filter((i) => i.from < i.to);
        return {
          deco: highlightDeco(tr.state.doc, tr.state.tabSize, items),
          ranges: items.map(({ from, to, kind }) => ({ from, to, kind })),
          sticky: e.value.sticky,
        };
      }
    // Kept (mapped) until recomputed; ⌘⇧F7 highlights survive edits until Escape.
    if (tr.docChanged)
      return {
        deco: value.deco.map(tr.changes),
        ranges: value.ranges.map((r) => ({
          from: tr.changes.mapPos(r.from, 1),
          to: tr.changes.mapPos(r.to, -1),
          kind: r.kind,
        })),
        sticky: value.sticky,
      };
    return value;
  },
  provide: (f) => [
    EditorView.decorations.from(f, (v) => v.deco),
    // IDEA's error stripe marks every usage of the element at the caret, writes in their own colour.
    scrollbarMarks.compute([f], (s): readonly ScrollbarMark[] =>
      s.field(f).ranges.map((r) => ({
        from: r.from,
        to: r.to,
        color:
          r.kind === "write" ? "var(--identifier-under-caret-write-stripe)" : "var(--identifier-under-caret-stripe)",
      })),
    ),
  ],
});

/**
 * A folded region holding a highlighted usage colours its placeholder (`…`), the write colour
 * when a write is inside, as IDEA does. The placeholders are fold widgets, which marks don't
 * wrap, so their DOM gets the class after each update that can change it.
 */
const foldOccurrencePlugin = ViewPlugin.fromClass(
  class {
    constructor(view: EditorView) {
      this.schedule(view);
    }
    update(u: ViewUpdate) {
      if (
        u.docChanged ||
        u.viewportChanged ||
        u.state.field(highlightField) !== u.startState.field(highlightField) ||
        u.state.field(foldState, false) !== u.startState.field(foldState, false)
      )
        this.schedule(u.view);
    }
    schedule(view: EditorView) {
      view.requestMeasure({ key: this, read: () => null, write: () => paintFoldOccurrences(view) });
    }
  },
);

function paintFoldOccurrences(view: EditorView) {
  const { ranges } = view.state.field(highlightField);
  const folded = foldedRanges(view.state);
  for (const el of view.contentDOM.querySelectorAll<HTMLElement>(".cm-foldPlaceholder")) {
    let kind: "read" | "write" | null = null;
    if (ranges.length) {
      const at = view.posAtDOM(el);
      folded.between(at, at, (from, to) => {
        const inside = ranges.filter((r) => r.from >= from && r.to <= to);
        if (inside.length) kind = inside.some((r) => r.kind === "write") ? "write" : "read";
      });
    }
    el.classList.toggle("cm-lsp-fold-occurrence", kind !== null);
    el.classList.toggle("cm-lsp-fold-occurrence-write", kind === "write");
  }
}

/**
 * The latest usages found per editor, for its current document: a caret landing in one shows
 * them at once while the server is asked again, as IDEA's highlighting follows the caret.
 */
const recentHighlights = new WeakMap<EditorView, { doc: Text; sets: HighlightItem[][] }>();
const RECENT_SETS = 8;

function rememberHighlights(view: EditorView, doc: Text, items: HighlightItem[]) {
  if (!items.length) return;
  let recent = recentHighlights.get(view);
  if (recent?.doc !== doc) recentHighlights.set(view, (recent = { doc, sets: [] }));
  recent.sets = [items, ...recent.sets].slice(0, RECENT_SETS);
}

function recentHighlightsAt(view: EditorView, doc: Text, head: number): HighlightItem[] | null {
  const recent = recentHighlights.get(view);
  if (recent?.doc !== doc) return null;
  return recent.sets.find((set) => set.some((i) => i.from <= head && head <= i.to)) ?? null;
}

/** IDEA's status bar text while ⌘⇧F7 highlights are shown. */
const useUsagesStatus = create<{ text: string | null; owner: EditorView | null }>(() => ({
  text: null,
  owner: null,
}));

function setUsagesStatus(owner: EditorView | null, text: string | null) {
  useUsagesStatus.setState({ owner, text });
}

export function usagesStatusText(count: number, name: string, toggleKeys: string | null): string {
  const again = toggleKeys ? `press ${toggleKeys} again to remove the highlighting, ` : "";
  return `${count} ${count === 1 ? "usage" : "usages"} of ${name} found (${again}Escape to remove all highlighting)`;
}

function clearHighlights(view: EditorView) {
  view.dispatch({ effects: setHighlights.of({ items: [], sticky: false }) });
  if (useUsagesStatus.getState().owner === view) setUsagesStatus(null, null);
}

async function fetchHighlights(view: EditorView, sticky: boolean) {
  const doc = docOf(view);
  if (!doc) return;
  await whenSynced(view);
  const state = view.state;
  const head = state.selection.main.head;
  const stale = () => view.state.doc !== state.doc || view.state.selection.main.head !== head;
  const apply = (items: HighlightItem[]) => {
    view.dispatch({ effects: setHighlights.of({ items, sticky: sticky && items.length > 0 }) });
    rememberHighlights(view, state.doc, items);
    if (!sticky) return;
    if (!items.length) {
      if (useUsagesStatus.getState().owner === view) setUsagesStatus(null, null);
      return;
    }
    const at = items.find((i) => i.from <= head && head <= i.to) ?? state.wordAt(head);
    const name = at ? state.sliceDoc(at.from, at.to) : "";
    setUsagesStatus(
      view,
      usagesStatusText(items.length, name ? `'${name}'` : "the element", shortcutLabel("find.highlightUsages") ?? null),
    );
  };
  let lspError: unknown = null;
  if (!highlightsBackoff.active(doc.doc)) {
    try {
      const items = await lspRequest(() => commands.lspDocumentHighlights(doc.doc, offsetToPos(state.doc, head)));
      if (stale()) return;
      if (sticky && !items.length) showHint(view, "No usages found in file");
      apply(items.map((h) => ({ ...rangeToOffsets(state.doc, h.range), kind: h.kind })));
      return;
    } catch (e) {
      if (isCancelled(e)) return;
      if (isUnavailable(e)) highlightsBackoff.mark(doc.doc);
      lspError = e;
    }
  }
  // No usable server: only a certain local's same-scope occurrences (anything wider is too noisy to guess).
  const local = await syntaxHighlights(view, doc, head);
  if (stale()) return;
  if (local) {
    if (sticky) showHint(view, SYNTAX_NOTE, { timeout: 2500 });
    apply(local.map((h) => ({ ...rangeToOffsets(state.doc, h.range), kind: h.kind })));
    return;
  }
  if (lspError) reportLspError(view, lspError, sticky);
  else if (sticky) showHint(view, NO_SERVER);
  // Drop stale marks from an earlier caret position.
  if (view.state.field(highlightField).ranges.length) apply([]);
}

async function syntaxHighlights(view: EditorView, doc: EditorDocContext, head: number) {
  try {
    if (!(await structure.support(doc.language)).locals) return null;
    await whenSynced(view);
    if (view.state.selection.main.head !== head) return null;
    return localHighlights(await structure.locals(doc.doc, offsetToPos(view.state.doc, head)));
  } catch (e) {
    if (!isCancelled(e)) console.debug("[syntax] highlight fallback", e);
    return null;
  }
}

/** ⌘⇧F7: highlight usages of the symbol at the caret until Escape; again on a highlighted usage removes them. */
export function highlightUsages(view: EditorView) {
  const st = view.state.field(highlightField, false);
  const head = view.state.selection.main.head;
  const onUsage = !!st?.ranges.some(({ from, to }) => from <= head && head <= to);
  if (st?.sticky && onUsage) {
    clearHighlights(view);
    return;
  }
  void fetchHighlights(view, true);
}

const highlightPlugin = ViewPlugin.fromClass(
  class {
    // Keyboard moves wait a little, so holding an arrow key does not ask for every line.
    private request = debounce(() => void fetchHighlights(this.view, false), 100);
    constructor(private view: EditorView) {}
    update(u: ViewUpdate) {
      // Recomputed after caret moves and, like IDEA's daemon, after edits.
      if (!u.selectionSet && !u.docChanged) return;
      const st = u.state.field(highlightField);
      if (st.sticky) {
        this.request.cancel();
        return;
      }
      const clear = () => {
        this.request.cancel();
        if (st.ranges.length)
          queueMicrotask(() => this.view.dispatch({ effects: setHighlights.of({ items: [], sticky: false }) }));
      };
      // Code Editing › "Usages of element at caret".
      if (!editorPrefs().codeEditing.highlightUsages || !u.state.selection.main.empty) {
        clear();
        return;
      }
      const doc = u.state.doc;
      const head = u.state.selection.main.head;
      const known = u.docChanged ? null : recentHighlightsAt(this.view, doc, head);
      if (known)
        queueMicrotask(() => {
          const now = this.view.state;
          if (now.doc === doc && now.selection.main.head === head)
            this.view.dispatch({ effects: setHighlights.of({ items: known, sticky: false }) });
        });
      // A click asks at once (IDEA highlights as the caret lands).
      if (u.transactions.some((tr) => tr.isUserEvent("select.pointer"))) {
        this.request.cancel();
        void fetchHighlights(this.view, false);
      } else this.request();
    }
    destroy() {
      this.request.cancel();
      if (useUsagesStatus.getState().owner === this.view) setUsagesStatus(null, null);
    }
  },
);

/** ⌘/Ctrl-click in a revision pane (no document, so no link plugin): the same gesture as in an editor. */
export function workingCopyNavigation(): Extension {
  return EditorView.domEventHandlers({
    mousedown(e, view) {
      if (e.button !== 0 || isAddCaretGesture(e) || isRectangularSelectionGesture(e) || !isNavigationHoverGesture(e))
        return false;
      // The actions are enabled only once this pane has focus, so the click focuses it first.
      if (!view.hasFocus) placeCaretAndFocus(view, e);
      if (
        dispatchMouseShortcut(e, () => placeCaretAndFocus(view, e) != null) ||
        (isNavigationGesture(e) && navigateFromPointer(view, e))
      ) {
        e.preventDefault();
        return true;
      }
      return false;
    },
  });
}

export function navigationExtension(): Extension {
  return [
    EditorView.updateListener.of((u) => {
      if (u.docChanged) {
        editedAt.set(u.view, performance.now());
        invalidateConfigurationNavigation();
      }
    }),
    linkField,
    linkPlugin,
    highlightField,
    foldOccurrencePlugin,
    highlightPlugin,
    Prec.high(
      keymap.of([
        {
          key: "Escape",
          run: (view) => {
            const st = view.state.field(highlightField, false);
            if (!st?.sticky) return false;
            clearHighlights(view);
            return true;
          },
        },
      ]),
    ),
  ];
}
