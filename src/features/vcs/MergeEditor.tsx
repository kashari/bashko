/** Three-pane merge editor: Yours | Result | Theirs, after IntelliJ's merge tool. */
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { setDiagnostics } from "@codemirror/lint";
import { LanguageSupport } from "@codemirror/language";
import {
  Compartment,
  StateEffect,
  StateField,
  Transaction,
  type EditorState,
  type Extension,
  type Text,
  type TransactionSpec,
} from "@codemirror/state";
import { EditorView, ViewPlugin, keymap, type ViewUpdate } from "@codemirror/view";
import { history, historyKeymap, undo, undoDepth } from "@codemirror/commands";
import type { Diagnostic, MergeDraft, MergeSides, MergeVersions } from "@/bindings";
import { embeddedEditorExtensions, scrollbarMarks, type ScrollbarMark } from "@/editor/api";
import { usePaneFind } from "@/editor/core/view/paneFind";
import { diagnosticMarks, diagnosticsExtension, toLintDiagnostics, type ProblemMark } from "@/editor/lsp/diagnostics";
import { hoverExtension } from "@/editor/lsp/hover";
import { lspTheme } from "@/editor/lsp/theme";
import { javaUnresolvedTypeClass } from "@/editor/lsp/unresolvedTypes";
import { executeAction } from "@/platform/actions";
import { setContext } from "@/platform/context";
import { tx, useTxTemplate } from "@/platform/i18n";
import { applyProfileMixed, inspectionProfile, subscribeInspectionProfile } from "@/platform/inspections";
import { call, commands, isTauri, nextRequestId, onIdeEvent } from "@/platform/ipc";
import { hasInvokeRoute } from "@/platform/tauriCore";
import { copyText } from "@/ui/selectableText";
import { Button, Spinner, SplitGroup, SplitHandle, SplitPanel, T } from "@/ui";
import { editorService } from "@/workbench/contributions";
import { blameSlot, toggleAnnotations } from "./blame";
import { documentTooltips, firstLineOf, languageFor, viewerBase } from "./cm";
import {
  applyDiffFontZoom,
  currentDiffSurfaceFontZoom,
  DiffFontZoomIndicator,
  useDiffFontZoomSurface,
} from "./diffFontZoom";
import { loadDiffOptions, saveDiffOptions } from "./diffOptions";
import { codeSoftWraps } from "@/editor/core/cm/prefs";
import { editorPrefs } from "@/platform/editorSettings";
import { useProject } from "@/platform/project";
import { registerSoftWrapSurface } from "@/workbench/softWrap";
import { confirmDialog } from "./dialogs";
import { focusedDiffNavigator, setFocusedDiffNavigator, type DiffNavigator } from "./diffNavigator";
import { bindDividerWheel } from "./diffScroll";
import { mergeDividers } from "./mergeDividers";
import { MergeNavigation, syncMergeScroll } from "./mergeScroll";
import { mergeTitles } from "./conflicts";
import { acceptConflictSide } from "./conflictsUi";
import {
  mergeChanged,
  mergeStripe,
  mergeTheme,
  mergeWords,
  resultControls,
  resultMarks,
  setMergeView,
  sideControls,
  sideMarks,
  syncSide,
  type MergeControls,
} from "./mergeGutters";
import { COMPARISONS, showMoreMenu, showResultMenu, showSideMenu } from "./mergeMenus";
import { resolveJavaImportConflicts } from "./mergeJavaImports";
import { openDiffOverEditor } from "./diffInput";
import {
  clearFocusedMergeEditor,
  refreshMergeActions,
  setFocusedMergeEditor,
  type MergeActionHost,
  type MergeCommand,
} from "./mergeActions";
import {
  applyNonConflicting,
  applyTo,
  canApply,
  changesIn,
  changesInSide,
  resolveSimple,
  revertResolved,
  mergeField,
  mergeHistory,
  originNow,
  isResolved,
  restoreMerge,
  saveMerge,
  startMerge,
  takeEarlier,
  summarize,
  unresolved,
  type MergeAction,
  type MergeChange,
  type MergeChoice,
  type MergeSide,
  type MergeSummary,
} from "./mergeModel";
import { MergeFooter, MergeToolbar } from "./MergeToolbar";
import { conflictStateInVcs } from "./mergeSync";
import { baseName } from "./model";
import { errorMessage, runOp, writeFileText } from "./ops";
import { markConflictsResolved, repoOf, useVcs, type VcsState } from "./store";
import { MergeDecisionBar, type ActiveConflict } from "./MergeDecisionBar";
import styles from "./MergeEditor.module.css";

import { readClipboardPlainText } from "@/platform/clipboard";

/** Until the result is built: nothing to step through, and no "all processed" notice yet. */
const NOTHING_LEFT: MergeSummary = {
  pending: 0,
  conflicts: 0,
  left: false,
  all: false,
  right: false,
  simple: false,
  revert: false,
};

// Changes only one side made need no decision: they are applied, as Git does, unless switched off.
const AUTO_APPLY_KEY = "openidea.merge.autoApplyNonConflicting";
const readAutoApply = () => {
  try {
    return localStorage.getItem(AUTO_APPLY_KEY) !== "false";
  } catch {
    return true;
  }
};
const writeAutoApply = (on: boolean) => {
  try {
    localStorage.setItem(AUTO_APPLY_KEY, String(on));
  } catch {
    // The choice then lasts only until the editor closes.
  }
};

// IntelliJ's "Resolve Conflicts in Import Statements" (Tools | Diff & Merge); off by default.
const RESOLVE_IMPORTS_KEY = "openidea.merge.resolveImportConflicts";
const readResolveImports = () => {
  try {
    return localStorage.getItem(RESOLVE_IMPORTS_KEY) === "true";
  } catch {
    return false;
  }
};
const writeResolveImports = (on: boolean) => {
  try {
    localStorage.setItem(RESOLVE_IMPORTS_KEY, String(on));
  } catch {
    // The choice then lasts only until the editor closes.
  }
};

// Single column or three panes; until the user picks one, the width decides.
const INLINE_KEY = "bashko.merge.inline";
const readInline = (): boolean | null => {
  try {
    const saved = localStorage.getItem(INLINE_KEY);
    return saved === null ? null : saved === "true";
  } catch {
    return null;
  }
};
const writeInline = (on: boolean) => {
  try {
    localStorage.setItem(INLINE_KEY, String(on));
  } catch {
    // The choice then lasts only until the editor closes.
  }
};
/** Narrower than this, three panes leave no room to read. */
const INLINE_BELOW = 640;
/** Side panes narrower than this wrap their lines. */
const WRAP_BELOW = 520;

const DRAFT_DELAY = 400;
const CHOICE: Partial<Record<MergeCommand, MergeChoice>> = {
  takeYours: "left",
  takeTheirs: "right",
  takeBoth: "both",
  takeBothReversed: "bothReversed",
  takeOriginal: "base",
};
const DIGITS: Readonly<Record<string, MergeCommand>> = {
  "1": "takeYours",
  "2": "takeTheirs",
  "3": "takeBoth",
  "4": "takeBothReversed",
  "0": "takeOriginal",
  e: "editResult",
  u: "undo",
};

/** The changes the user steps through: all but those merged without them. */
const decisions = (changes: readonly MergeChange[]) =>
  changes.flatMap((change, index) => (change.automatic ? [] : [{ change, index }]));

/** A file without a language; one value, so finding none again doesn't rebuild the panes. */
const NO_LANGUAGE: Extension = [];

type MergePane = MergeSide | "result";
type ExternalResolution = "closed" | "dirty" | "changed" | null;
type LoadedMergeState = {
  ours: string;
  theirs: string;
  base: string | null;
  sides: MergeSides;
  /** Git's resolution of the same conflict from an earlier merge. */
  reused: string | null;
  draft: MergeDraft | null;
};

function isBinaryConflict(v: MergeVersions): boolean {
  return !!v.binary || [v.base, v.ours, v.theirs].some((text) => text?.includes("\0"));
}

function hasNoConflictStages(v: MergeVersions, binaryContent: boolean): boolean {
  return !binaryContent && v.base === null && v.ours === null && v.theirs === null;
}

function sameMergeSides(a: MergeSides, b: MergeSides): boolean {
  return (
    a.operation === b.operation &&
    a.reversed === b.reversed &&
    a.branch === b.branch &&
    a.commit === b.commit &&
    a.otherBranch === b.otherBranch
  );
}

function sameConflictVersions(loaded: LoadedMergeState | null, v: MergeVersions, binaryContent: boolean): boolean {
  return (
    !binaryContent &&
    loaded !== null &&
    loaded.base === v.base &&
    loaded.ours === (v.ours ?? "") &&
    loaded.theirs === (v.theirs ?? "") &&
    sameMergeSides(loaded.sides, v.sides)
  );
}

/** The panes as the find bars number them. */
const FIND_PANES: readonly MergePane[] = ["left", "result", "right"];
const RESULT_DIAGNOSTICS_DELAY = 400;

const setResultDiagMarks = StateEffect.define<readonly ProblemMark[]>();

const resultDiagMarksField = StateField.define<readonly ProblemMark[]>({
  create: () => [],
  update(marks, tr) {
    for (const e of tr.effects) if (e.is(setResultDiagMarks)) return e.value;
    if (!tr.docChanged || !marks.length) return marks;
    return marks.map((m) => {
      const from = tr.changes.mapPos(m.from);
      return { ...m, from, to: Math.max(from, tr.changes.mapPos(m.to)) };
    });
  },
  provide: (f) => scrollbarMarks.from(f, (marks): readonly ScrollbarMark[] => marks),
});

/**
 * Pulls LSP diagnostics for the merge result's unsaved text snapshot (debounced, cancellable)
 * without publishing to Problems or modifying the open document.
 */
export function mergeResultDiagnostics(path: string, isJava: boolean, delay = RESULT_DIAGNOSTICS_DELAY): Extension {
  return [
    diagnosticsExtension(),
    resultDiagMarksField,
    hoverExtension(),
    lspTheme,
    documentTooltips,
    ViewPlugin.define((view) => {
      if (!isTauri() && !hasInvokeRoute()) return {};
      let timer: ReturnType<typeof setTimeout> | undefined;
      let inFlight: ReturnType<typeof nextRequestId> | null = null;
      let seq = 0;
      let destroyed = false;
      let lastItems: Diagnostic[] = [];
      let lastDoc: Text | null = null;

      const cancelInFlight = () => {
        if (inFlight === null) return;
        const id = inFlight;
        inFlight = null;
        void commands.cancelRequest(id).catch(() => {});
      };

      const applyItems = (items: Diagnostic[], doc: Text) => {
        if (destroyed || view.state.doc !== doc) return;
        const filtered = applyProfileMixed(inspectionProfile(), items);
        const lint = toLintDiagnostics(doc, filtered, undefined, isJava ? javaUnresolvedTypeClass : undefined);
        const tr = setDiagnostics(view.state, lint);
        view.dispatch({
          ...tr,
          effects: [...[tr.effects ?? []].flat(), setResultDiagMarks.of(diagnosticMarks(lint))],
        });
      };

      const run = async () => {
        const mine = ++seq;
        const doc = view.state.doc;
        cancelInFlight();
        const request = (inFlight = nextRequestId());
        try {
          const items = await call(commands.lspSnapshotDiagnostics(path, doc.toString(), request));
          if (inFlight === request) inFlight = null;
          if (destroyed || mine !== seq || view.state.doc !== doc) return;
          lastItems = items;
          lastDoc = doc;
          applyItems(items, doc);
        } catch {
          if (inFlight === request) inFlight = null;
          // Background diagnostics fail silently (cancelled or no language server).
        }
      };

      const schedule = () => {
        clearTimeout(timer);
        cancelInFlight();
        seq++;
        timer = setTimeout(() => void run(), delay);
      };

      schedule();
      const offServer = onIdeEvent("languageServer", (e) => {
        if (e.status === "ready") schedule();
      });
      const offProfile = subscribeInspectionProfile(() => {
        if (lastDoc) applyItems(lastItems, lastDoc);
      });

      return {
        update(u: ViewUpdate) {
          if (u.docChanged) schedule();
        },
        destroy() {
          destroyed = true;
          clearTimeout(timer);
          cancelInFlight();
          seq++;
          offServer();
          offProfile();
        },
      };
    }),
  ];
}

/** How many decisions a file needs, counted without opening it. */
export async function conflictCount(path: string): Promise<{ count: number; left: number } | null> {
  const [v, draft] = await Promise.all([
    call(commands.vcsConflictVersions(path)),
    call(commands.vcsMergeDraft(path)).catch(() => null),
  ]);
  if (isBinaryConflict(v)) return null;
  const start = startMerge(v.ours ?? "", v.base ?? "", v.theirs ?? "");
  const saved = draft?.content ? restoreMerge(start, draft.content) : null;
  const list = saved
    ? decisions(saved.changes).map(({ change }) => change)
    : start.changes.filter((c) => c.kind === "conflict" || !readAutoApply());
  return { count: list.length, left: list.filter((c) => !isResolved(c)).length };
}

export interface MergeEditorProps {
  path: string;
  /** What saving leads to: another file, or the review of the whole merge. */
  next?: "file" | "review";
  /** The file has no conflict any more, resolved here or by someone else. */
  onResolved: (path: string) => void;
  /** How many decisions the file needs, and how many are left. */
  onProgress?: (path: string, count: number, left: number) => void;
}

export function MergeEditor({ path, next = "review", onResolved, onProgress }: MergeEditorProps) {
  const [state, setState] = useState<LoadedMergeState | null>(null);
  const stateRef = useRef<LoadedMergeState | null>(null);
  /** Set for a binary file: what its two versions are. */
  const [binary, setBinary] = useState<MergeSides | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [lang, setLang] = useState<Extension | null>(null);
  const [summary, setSummary] = useState<MergeSummary>(NOTHING_LEFT);
  const [autoApply, setAutoApply] = useState(readAutoApply);
  const [resolveImports, setResolveImports] = useState(readResolveImports);
  const [resolved, setResolved] = useState(false);
  const [active, setActive] = useState<ActiveConflict | null>(null);
  const activeRef = useRef(-1);
  const [canUndo, setCanUndo] = useState(false);
  const [restored, setRestored] = useState(false);
  const [earlierOffered, setEarlierOffered] = useState(false);
  const [original, setOriginal] = useState(false);
  const [inlineChoice, setInlineChoice] = useState(readInline);
  const [width, setWidth] = useState(0);
  const inline = inlineChoice ?? (width > 0 && width < INLINE_BELOW);
  const [remember, setRemember] = useState(false);
  const draftRef = useRef<MergeDraft | null>(null);
  const draftTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const viewOptions = useRef({ inline, original });
  const progress = useRef(onProgress);
  useEffect(() => {
    progress.current = onProgress;
  }, [onProgress]);
  const finished = useRef(onResolved);
  useEffect(() => {
    finished.current = onResolved;
  }, [onResolved]);
  const [externalResolution, setExternalResolution] = useState<ExternalResolution>(null);
  const externalResolutionRef = useRef<ExternalResolution>(null);
  const setLoadedState = useCallback((next: LoadedMergeState | null) => {
    stateRef.current = next;
    setState(next);
  }, []);
  const setExternalState = useCallback((next: ExternalResolution) => {
    externalResolutionRef.current = next;
    setExternalResolution(next);
  }, []);
  const stale = externalResolution !== null;
  const accepting = useRef(false);
  const resolving = useRef(false);
  const resolvedRef = useRef(false);
  const loadSeq = useRef(0);
  const paneId = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const {
    surfaceKey: fontZoomKey,
    fontZoom,
    indicator: zoomIndicator,
  } = useDiffFontZoomSurface(rootRef, {
    enabled: !binary,
  });
  const paneRef = useRef<MergePane>("result");
  const [actionHost] = useState<MergeActionHost>(() => ({
    enabled: () => false,
    run: () => {},
    toggled: () => false,
  }));
  const oursRef = useRef<HTMLDivElement>(null);
  const resultRef = useRef<HTMLDivElement>(null);
  const theirsRef = useRef<HTMLDivElement>(null);
  const leftDividerRef = useRef<HTMLDivElement>(null);
  const rightDividerRef = useRef<HTMLDivElement>(null);
  const leftHandleRef = useRef<HTMLDivElement>(null);
  const rightHandleRef = useRef<HTMLDivElement>(null);
  const resultView = useRef<EditorView | null>(null);
  const [navigation] = useState(() => new MergeNavigation());
  const oursView = useRef<EditorView | null>(null);
  const theirsView = useRef<EditorView | null>(null);
  const paneView = useCallback(
    (pane: MergePane) => (pane === "left" ? oursView : pane === "right" ? theirsView : resultView).current,
    [],
  );

  // Find (⌘F / ⌘R / ⌘G): the editor's find bar over each pane, as in IDEA's merge dialog.
  const find = usePaneFind(`merge:${paneId}`, rootRef, (pane) => paneView(FIND_PANES[pane]!), 1);
  const { keys: findPaneKeys, reset: resetFind } = find;
  // Shared with the diff viewer’s "Use Soft Wraps" setting.
  const softWrapIndent = useProject((s) => editorPrefs(s.settings).general.softWrapIndent);
  const [softWrap, setSoftWrap] = useState(() => loadDiffOptions().softWrap);
  const wrapRef = useRef({ on: softWrap, indent: softWrapIndent });
  useEffect(() => {
    wrapRef.current = { on: softWrap, indent: softWrapIndent };
  }, [softWrap, softWrapIndent]);
  const [wrapSlot] = useState(() => new Compartment());
  // Long lines of a narrow side pane would be cut off, so they wrap whatever the setting says.
  const [sideWidth, setSideWidth] = useState(0);
  const sideWrap = softWrap || (sideWidth > 0 && sideWidth < WRAP_BELOW);
  const toggleSoftWrap = useCallback(() => {
    const next = !wrapRef.current.on;
    saveDiffOptions({ ...loadDiffOptions(), softWrap: next });
    setSoftWrap(next);
  }, []);
  const autoApplyRef = useRef(autoApply);
  useEffect(() => {
    autoApplyRef.current = autoApply;
  }, [autoApply]);
  const resolveImportsRef = useRef(resolveImports);
  useEffect(() => {
    resolveImportsRef.current = resolveImports;
  }, [resolveImports]);
  const supportsImportResolve = lang instanceof LanguageSupport && lang.language.name === "java";
  const txt = useTxTemplate();
  const titles = mergeTitles(state?.sides ?? binary);

  const resolvedHere = useCallback(() => finished.current(path), [path]);

  const load = useCallback(
    async (cancelled?: () => boolean) => {
      const seq = ++loadSeq.current;
      try {
        const v = await call(commands.vcsConflictVersions(path));
        if (seq !== loadSeq.current || cancelled?.()) return;
        const binaryContent = isBinaryConflict(v);
        if (hasNoConflictStages(v, binaryContent)) {
          setError(null);
          const view = resultView.current;
          if (view && undoDepth(view.state) > 0) {
            setExternalState("dirty");
          } else {
            setBinary(null);
            setLoadedState(null);
            setExternalState("closed");
            resolvedHere();
          }
          return;
        }
        const draft = binaryContent ? null : await call(commands.vcsMergeDraft(path)).catch(() => null);
        if (seq !== loadSeq.current || cancelled?.()) return;
        draftRef.current = draft;
        setExternalState(null);
        setBinary(binaryContent ? v.sides : null);
        setError(null);
        if (binaryContent) {
          setLoadedState(null);
          return;
        }
        setLoadedState({
          ours: v.ours ?? "",
          theirs: v.theirs ?? "",
          base: v.base,
          sides: v.sides,
          reused: v.reused ?? null,
          draft,
        });
      } catch (e) {
        if (seq !== loadSeq.current || cancelled?.()) return;
        setBinary(null);
        setError(errorMessage(e));
      }
    },
    [path, resolvedHere, setExternalState, setLoadedState],
  );

  useEffect(() => {
    let cancelled = false;
    void Promise.resolve().then(() => load(() => cancelled));
    return () => {
      cancelled = true;
    };
  }, [load]);

  useEffect(() => {
    let alive = true;
    const recheck = async () => {
      const seq = ++loadSeq.current;
      try {
        const v = await call(commands.vcsConflictVersions(path));
        if (!alive || seq !== loadSeq.current) return;
        const binaryContent = isBinaryConflict(v);
        if (hasNoConflictStages(v, binaryContent)) {
          const view = resultView.current;
          if (view && undoDepth(view.state) > 0) {
            setExternalState("dirty");
          } else {
            setBinary(null);
            setLoadedState(null);
            setExternalState("closed");
            resolvedHere();
          }
          return;
        }
        if (sameConflictVersions(stateRef.current, v, binaryContent)) {
          setExternalState(null);
          return;
        }
        const view = resultView.current;
        if (view && undoDepth(view.state) > 0) {
          setExternalState("changed");
        } else {
          setExternalState(null);
          setError(null);
          setBinary(binaryContent ? v.sides : null);
          setLoadedState(
            binaryContent
              ? null
              : {
                  ours: v.ours ?? "",
                  theirs: v.theirs ?? "",
                  base: v.base,
                  sides: v.sides,
                  reused: v.reused ?? null,
                  draft: null,
                },
          );
        }
      } catch {
        if (!alive || seq !== loadSeq.current) return;
        setExternalState("changed");
      }
    };
    const sync = (vcs: VcsState) => {
      if (!alive) return;
      const conflict = conflictStateInVcs(vcs, path);
      if (conflict === "unknown") return;
      if (conflict === "conflicted") {
        if (externalResolutionRef.current === "dirty") void recheck();
        return;
      }
      if (resolvedRef.current || resolving.current || accepting.current) return;
      loadSeq.current++;
      const view = resultView.current;
      if (view && undoDepth(view.state) > 0) {
        setExternalState("dirty");
      } else {
        setExternalState("closed");
        resolvedHere();
      }
    };
    const off = useVcs.subscribe((next, prev) => {
      if (
        next.byPath !== prev.byPath ||
        next.roots !== prev.roots ||
        next.statusLoaded !== prev.statusLoaded ||
        next.available !== prev.available
      ) {
        sync(next);
      }
    });
    if (conflictStateInVcs(useVcs.getState(), path) === "resolved") {
      void Promise.resolve().then(() => sync(useVcs.getState()));
    }
    return () => {
      alive = false;
      off();
    };
  }, [path, resolvedHere, setExternalState, setLoadedState]);
  // From a side's first line (hashbang-only scripts): the file on disk may start with a conflict marker.
  const firstLine = state ? firstLineOf(state.ours || state.theirs) : undefined;
  useEffect(() => {
    if (firstLine === undefined) return;
    let alive = true;
    void languageFor(path, firstLine).then((l) => alive && setLang(() => l ?? NO_LANGUAGE));
    return () => {
      alive = false;
    };
  }, [path, firstLine]);

  /** Tells the bar about the active change and the list how much is left. */
  const showActive = useCallback(
    (merge: EditorState) => {
      const list = decisions(merge.field(mergeField));
      const position = list.findIndex(({ index }) => index === activeRef.current);
      const found = list[position];
      const [ours, theirs] = [oursView.current, theirsView.current];
      progress.current?.(path, list.length, list.filter(({ change: c }) => !isResolved(c)).length);
      if (!found || !ours || !theirs) return setActive(null);
      const lines = (doc: Text, [from, to]: readonly [number, number]): [number, number] => {
        const first = doc.lineAt(Math.min(from, doc.length)).number - 1;
        return [first, to > from ? doc.lineAt(Math.min(to - 1, doc.length)).number : first];
      };
      setActive({
        index: found.index,
        position: position + 1,
        count: list.length,
        origin: originNow(merge.doc, found.change),
        resolved: isResolved(found.change),
        yours: lines(ours.state.doc, found.change.leftRange),
        theirs: lines(theirs.state.doc, found.change.rightRange),
      });
    },
    [path],
  );
  const activate = useCallback(
    (index: number) => {
      activeRef.current = index;
      const v = resultView.current;
      if (!v) return;
      // Not from inside the update that asked for it.
      queueMicrotask(() => {
        if (resultView.current !== v) return;
        v.dispatch({ effects: setMergeView.of({ ...viewOptions.current, active: activeRef.current }) });
        showActive(v.state);
      });
    },
    [showActive],
  );

  useEffect(() => {
    if (!state || lang === null || !oursRef.current || !resultRef.current || !theirsRef.current) return;
    // Like IntelliJ, the result starts as the base, with every change waiting to be decided.
    const fresh = startMerge(state.ours, state.base ?? "", state.theirs);
    const saved = draftRef.current?.content ? restoreMerge(fresh, draftRef.current.content) : null;
    const start = saved ?? fresh;
    // Each side against the base, line by line and then by words, as in the diff viewer.
    const words = state.base === null ? null : mergeWords(state.base, state.ours, state.theirs);
    const change = (index: number, action: MergeAction) => {
      setFocusedMergeEditor(actionHost);
      void executeAction("merge.change", { indexes: [index], action });
    };
    const controls: MergeControls = {
      accept: (index, side, resolve) => change(index, { type: "accept", side, resolve }),
      ignore: (index, side, resolve) => change(index, { type: "ignore", side: resolve ? null : side }),
      resolveAutomatically: (index) => change(index, { type: "auto", side: "base" }),
      reopen: (index) => change(index, { type: "reopen" }),
    };
    const wrap = () => wrapSlot.of(codeSoftWraps(wrapRef.current.on, wrapRef.current.indent));
    let touched = !!saved;
    const keepDraft = () => {
      const draft = draftRef.current;
      if (!draft) return;
      draftRef.current = { ...draft, content: saveMerge(result.state) };
      clearTimeout(draftTimer.current);
      draftTimer.current = setTimeout(flushDraft, DRAFT_DELAY);
    };
    /** Saves what was decided since the last time, unless the file was resolved meanwhile. */
    const flushDraft = () => {
      clearTimeout(draftTimer.current);
      if (resolvedRef.current || resolving.current || !draftRef.current?.content) return;
      void commands.vcsSaveMergeDraft(path, draftRef.current).catch(() => {});
    };
    const findKeys = (pane: MergePane) => findPaneKeys(FIND_PANES.indexOf(pane));
    const side = (which: MergeSide): Extension[] => [
      // The left pane's gutter is on its right, by the divider, as in the side-by-side diff.
      viewerBase({
        readOnly: true,
        path,
        fontZoom: currentDiffSurfaceFontZoom(fontZoomKey),
        lineNumbers: which === "left" ? "after" : true,
        findBar: true,
      }),
      findKeys(which),
      wrap(),
      lang,
      blameSlot(),
      EditorView.updateListener.of((u) => {
        if (u.selectionSet) refreshMergeActions(actionHost);
      }),
      sideMarks(which, words),
      sideControls(which, controls),
      mergeStripe(which),
      mergeTheme,
    ];
    const ours = new EditorView({ doc: state.ours, parent: oursRef.current, extensions: side("left") });
    const theirs = new EditorView({ doc: state.theirs, parent: theirsRef.current, extensions: side("right") });
    const result: EditorView = new EditorView({
      doc: start.text,
      parent: resultRef.current,
      extensions: [
        viewerBase({ readOnly: false, path, fontZoom: currentDiffSurfaceFontZoom(fontZoomKey), findBar: true }),
        findKeys("result"),
        wrap(),
        history(),
        keymap.of(historyKeymap),
        mergeField.init(() => start.changes),
        mergeHistory,
        embeddedEditorExtensions(path),
        mergeResultDiagnostics(path, supportsImportResolve),
        lang,
        resultMarks(words, controls),
        mergeStripe("result"),
        resultControls(controls),
        mergeTheme,
        EditorView.updateListener.of((u) => {
          if (u.selectionSet || mergeChanged(u)) refreshMergeActions(actionHost);
          if (!mergeChanged(u)) return;
          const changes = u.state.field(mergeField);
          ours.dispatch({ effects: syncSide.of(changes) });
          theirs.dispatch({ effects: syncSide.of(changes) });
          setSummary(summarize(u.state));
          setCanUndo(undoDepth(u.state) > 0);
          showActive(u.state);
          if (touched || (touched = undoDepth(u.state) > 0)) keepDraft();
        }),
        EditorView.updateListener.of((u) => {
          // The caret in a change makes it the one the decision bar is about.
          if (!u.selectionSet || u.docChanged) return;
          const at = u.state.selection.main.head;
          const under = decisions(u.state.field(mergeField)).find(({ change: c }) => c.from <= at && at <= c.to);
          if (under && under.index !== activeRef.current) activate(under.index);
        }),
      ],
    });
    resultView.current = result;
    oursView.current = ours;
    theirsView.current = theirs;
    ours.dispatch({ effects: syncSide.of(start.changes) });
    theirs.dispatch({ effects: syncSide.of(start.changes) });
    setSummary(summarize(result.state));
    if (autoApplyRef.current && !saved) {
      const spec = applyNonConflicting(result.state, "base");
      // The starting point, not a step to undo.
      if (spec) result.dispatch({ ...spec, annotations: Transaction.addToHistory.of(false) });
    }
    if (supportsImportResolve && resolveImportsRef.current && !saved) {
      const spec = resolveJavaImportConflicts(result.state, state.ours, state.theirs);
      if (spec) result.dispatch({ ...spec, annotations: Transaction.addToHistory.of(false) });
    }
    setRestored(!!saved);
    setEarlierOffered(!saved && state.reused !== null);
    setCanUndo(false);
    const list = decisions(result.state.field(mergeField));
    const first = list.find(({ change: c }) => !isResolved(c)) ?? list[0];
    activate(first?.index ?? -1);
    if (first) result.dispatch({ selection: { anchor: first.change.from } });
    const reveal = requestAnimationFrame(() => {
      if (first) result.dispatch({ effects: EditorView.scrollIntoView(first.change.from, { y: "center" }) });
      // The number keys decide as soon as the file is open; the text is a key or a click away.
      const now = document.activeElement;
      const inWorkspace = now?.contains(rootRef.current) || rootRef.current?.parentElement?.contains(now);
      if (!now || inWorkspace) rootRef.current?.focus();
    });
    // Scroll the three panes together, lined up through their changes.
    const stopSync = syncMergeScroll({ ours, result, theirs }, navigation);
    const stopWheel = [leftHandleRef.current, rightHandleRef.current].map((handle) =>
      handle ? bindDividerWheel(handle, result) : undefined,
    );
    const left = leftDividerRef.current;
    const right = rightDividerRef.current;
    const stopDividers = left && right ? mergeDividers({ ours, result, theirs }, { left, right }) : () => {};
    return () => {
      cancelAnimationFrame(reveal);
      flushDraft();
      navigation.interrupt();
      stopWheel.forEach((stop) => stop?.());
      stopSync();
      stopDividers();
      ours.destroy();
      theirs.destroy();
      result.destroy();
      // The bars searched the views just destroyed.
      resetFind();
      resultView.current = null;
      oursView.current = null;
      theirsView.current = null;
    };
  }, [
    state,
    lang,
    path,
    actionHost,
    supportsImportResolve,
    fontZoomKey,
    wrapSlot,
    findPaneKeys,
    resetFind,
    navigation,
    activate,
    showActive,
  ]);

  useEffect(() => {
    const wrap = (view: EditorView | null, on: boolean) =>
      view?.dispatch({ effects: wrapSlot.reconfigure(codeSoftWraps(on, softWrapIndent)) });
    wrap(resultView.current, softWrap || inline);
    wrap(oursView.current, sideWrap);
    wrap(theirsView.current, sideWrap);
  }, [softWrap, sideWrap, inline, softWrapIndent, wrapSlot, state, lang]);

  useEffect(() => {
    viewOptions.current = { inline, original };
    activate(activeRef.current);
  }, [inline, original, activate]);

  const shown = !!state && lang !== null;
  useEffect(() => {
    const root = rootRef.current;
    const side = oursRef.current;
    if (!root || !side || !shown) return;
    const resize = new ResizeObserver(() => {
      setWidth(root.clientWidth);
      if (side.clientWidth) setSideWidth(side.clientWidth);
    });
    resize.observe(root);
    resize.observe(side);
    return () => resize.disconnect();
  }, [shown]);

  const repo = repoOf(path);
  useEffect(() => {
    let alive = true;
    void call(commands.vcsConfigGetBool(repo, "rerere.enabled"))
      .then((on) => alive && setRemember(on === true))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [repo]);

  // View › Soft-Wrap (and the panes' context menus) toggle the merge tool's soft wraps.
  useEffect(() => {
    const root = rootRef.current;
    if (!root || !state) return;
    return registerSoftWrapSurface(root, { enabled: () => wrapRef.current.on, toggle: toggleSoftWrap });
  }, [state, toggleSoftWrap]);

  useEffect(() => {
    applyDiffFontZoom([oursView.current, resultView.current, theirsView.current], fontZoom);
  }, [fontZoom]);

  /** Brings a change into view with the caret in it. The text gets the focus only if it had it. */
  const moveTo = (index: number) => {
    const v = resultView.current;
    const at = v?.state.field(mergeField)[index]?.from;
    if (!v || at === undefined) return;
    navigation.lead("result");
    v.dispatch({ selection: { anchor: at }, effects: EditorView.scrollIntoView(at, { y: "center" }) });
    activate(index);
    if (!v.hasFocus) rootRef.current?.focus({ preventScroll: true });
  };

  const goto = (dir: 1 | -1) => {
    const v = resultView.current;
    if (!v) return;
    const list = decisions(v.state.field(mergeField));
    if (!list.length) return;
    const at = list.findIndex(({ index }) => index === activeRef.current);
    const { head } = v.state.selection.main;
    const active = list[at]?.change;
    // From the caret when the user put it elsewhere in the text, else from the conflict at hand.
    const away = v.hasFocus && !(active && active.from <= head && head <= active.to);
    const fromCaret =
      dir === 1
        ? list.findIndex(({ change }) => change.from > head)
        : list.findLastIndex(({ change }) => change.to < head);
    const next = away ? fromCaret : at < 0 ? 0 : at + dir;
    moveTo(list.at(next >= list.length ? 0 : next)!.index);
  };

  /** The change at hand while it is open, else the next one that is, going round once. */
  const gotoOpen = () => {
    const v = resultView.current;
    if (!v) return;
    const open = v.state.field(mergeField).flatMap((c, index) => (isResolved(c) ? [] : [index]));
    const target = open.find((index) => index >= activeRef.current) ?? open[0];
    if (target !== undefined) moveTo(target);
  };

  const choose = (choice: MergeChoice) => {
    command((s) => applyTo(s, [activeRef.current], { type: "choose", choice }));
    gotoOpen();
  };

  /** Runs a command on the result; `reveal` then moves to what is left to decide. */
  const command = (make: (s: EditorState) => TransactionSpec | null, reveal = false) => {
    const v = resultView.current;
    const spec = v && make(v.state);
    if (!v || !spec) return;
    // Map the viewport through a single edit so a growing result doesn't pull it down to the new bottom.
    if (reveal) v.dispatch(spec);
    else v.dispatch({ effects: v.scrollSnapshot() }, spec);
    if (reveal) gotoOpen();
  };

  const closeResolved = async () => {
    resolvedRef.current = true;
    setResolved(true);
    resolvedHere();
  };

  /** Saves the edited merge result as text and marks the conflict resolved (`git add`). */
  const writeResolved = async (text: string) => {
    resolving.current = true;
    try {
      const ok = await runOp(tx`Resolve ${baseName(path)}`, async () => {
        await writeFileText(path, text, { save: true, exact: true });
        await call(commands.vcsStage([path]));
        markConflictsResolved([path]);
        if (draftRef.current) await commands.vcsSaveMergeDraft(path, { ...draftRef.current, content: null });
        return true;
      });
      if (ok) await closeResolved();
    } finally {
      resolving.current = false;
    }
  };

  const apply = async (undecided = false) => {
    const v = resultView.current;
    if (!v || stale || (!undecided && unresolved(v.state).length)) return;
    const remaining = unresolved(v.state).length;
    if (
      remaining > 0 &&
      !(await confirmDialog({
        title: "Unresolved Changes",
        message:
          remaining === 1
            ? tx`${remaining} change is unresolved and keeps the base text. Save and mark the file as resolved anyway?`
            : tx`${remaining} changes are unresolved and keep the base text. Save and mark the file as resolved anyway?`,
        okLabel: "Mark Resolved",
      }))
    )
      return;
    const separator = (state?.base ?? state?.ours ?? state?.theirs ?? "").includes("\r\n") ? "\r\n" : "\n";
    await writeResolved(v.state.doc.sliceString(0, undefined, separator));
  };

  /** Whether the user decided or edited anything: what Accept and Cancel ask about. */
  const modified = () => {
    const v = resultView.current;
    return !!v && (restored || undoDepth(v.state) > 0);
  };

  /** Accept Yours / Accept Theirs: that version as it is, whatever was done in the result. */
  const acceptSide = async (side: MergeSide) => {
    if ((!state && !binary) || accepting.current || stale) return;
    accepting.current = true;
    try {
      if (
        modified() &&
        !(await confirmDialog({
          title: side === "left" ? "Accept Yours" : "Accept Theirs",
          message: "The result was changed. Discard the changes and take this version as it is?",
          okLabel: "Discard Changes",
          danger: true,
        }))
      )
        return;
      if (await acceptConflictSide([path], side === "left" ? "ours" : "theirs")) await closeResolved();
    } finally {
      accepting.current = false;
    }
  };

  // Next / Previous Difference (F7 / Shift+F7 by default) jump between changes through
  // the keymap, as in the diff viewer.
  // `goto` reads only refs, so the first render's one stays valid.
  const [nav] = useState<DiffNavigator>(() => ({
    next: () => goto(1),
    prev: () => goto(-1),
    jumpToSource: () => void editorService().openFile(path, { focus: true }),
    applyChange: () => false,
    file: () => {},
    showSettings: () => void actionHost.run("more"),
    focusOpposite: () => false,
    close: () => false,
    swapSides: () => false,
    showInExternalTool: () => false,
  }));
  useEffect(
    () => () => {
      if (focusedDiffNavigator() === nav) {
        setFocusedDiffNavigator(null);
        setContext("diffEditorFocus", false);
      }
    },
    [nav],
  );

  const setAutoApplyNonConflicting = (on: boolean) => {
    setAutoApply(on);
    writeAutoApply(on);
    if (on) command((s) => applyNonConflicting(s, "base"), true);
  };

  const setResolveImportConflicts = (on: boolean) => {
    setResolveImports(on);
    writeResolveImports(on);
    if (on && supportsImportResolve && state) {
      command((s) => resolveJavaImportConflicts(s, state.ours, state.theirs), true);
    }
  };

  const activePane = () => {
    const which = paneRef.current;
    return (which === "left" ? oursView : which === "right" ? theirsView : resultView).current;
  };

  const selectionDecision = (id: MergeCommand) => {
    const view = activePane();
    const result = resultView.current;
    if (!view || !result) return null;
    const { from, to } = view.state.selection.main;
    const side = paneRef.current;
    const indexes =
      side === "result"
        ? changesIn(result.state, from, to)
        : changesInSide(result.state, side, view.state.doc, from, to);
    let action: MergeAction;
    if (id === "resolveAutomatically") action = { type: "auto", side: "base" };
    else if (id === "ignore") action = { type: "ignore", side: side === "result" ? null : side };
    else if (id === "resolveUsingYours" || id === "resolveUsingTheirs")
      action = { type: "accept", side: id === "resolveUsingYours" ? "left" : "right", resolve: true };
    else if (id === "accept" && side !== "result") action = { type: "accept", side, resolve: false };
    else return null;
    return { indexes, action };
  };

  const enabled = (id: MergeCommand) => {
    if (id === "reload") return !resolved && externalResolution !== "dirty" && externalResolution !== "closed";
    if (resolved) return false;
    if (stale && (id === "apply" || id === "applyUndecided" || id === "acceptYours" || id === "acceptTheirs"))
      return false;
    if (binary) return id === "acceptYours" || id === "acceptTheirs";
    const v = resultView.current;
    if (!v || error) return false;
    const available = summarize(v.state);
    const current = v.state.field(mergeField)[activeRef.current];
    const choice = CHOICE[id];
    if (choice) return !stale && !!current && canApply(v.state.doc, current, { type: "choose", choice });
    switch (id) {
      case "apply":
        return !available.pending;
      case "applyUndecided":
        return available.pending > 0;
      case "undo":
        return undoDepth(v.state) > 0;
      case "reopen":
        return !!current && canApply(v.state.doc, current, { type: "reopen" });
      case "editResult":
        return !!current;
      case "applyLeft":
        return available.left;
      case "applyAll":
        return available.all;
      case "applyRight":
        return available.right;
      case "resolveSimple":
        return available.simple;
      case "revert":
        return available.revert;
      case "accept":
      case "resolveUsingYours":
      case "resolveUsingTheirs":
      case "ignore":
      case "resolveAutomatically": {
        const decision = selectionDecision(id);
        return !!decision?.indexes.some((i) => canApply(v.state.doc, v.state.field(mergeField)[i]!, decision.action));
      }
      case "annotate":
        return paneRef.current !== "result";
      case "cut":
        return paneRef.current === "result" && !v.state.selection.main.empty;
      case "copy":
        return !!activePane() && !activePane()!.state.selection.main.empty;
      case "paste":
        return paneRef.current === "result";
      case "resolveImportConflicts":
        return supportsImportResolve;
      default:
        return true;
    }
  };

  const menuPosition = () => {
    const button = rootRef.current?.querySelector("[data-merge-menu]");
    const rect = (button ?? rootRef.current)?.getBoundingClientRect();
    return { clientX: rect?.left ?? 0, clientY: rect?.bottom ?? 0 };
  };

  const takeReused = () => {
    const text = state?.reused;
    if (typeof text !== "string") return;
    setEarlierOffered(false);
    command((s) => takeEarlier(s, text));
  };

  const runAction = async (id: MergeCommand, arg?: unknown) => {
    const choice = CHOICE[id];
    if (choice) return choose(choice);
    switch (id) {
      case "undo": {
        const v = resultView.current;
        if (v) undo(v);
        return;
      }
      case "reopen":
        return command((s) => applyTo(s, [activeRef.current], { type: "reopen" }));
      case "editResult": {
        moveTo(activeRef.current);
        resultView.current?.focus();
        return;
      }
      case "original":
        return setOriginal(!original);
      case "inline":
        writeInline(!inline);
        return setInlineChoice(!inline);
      case "remember": {
        if (!repo) return;
        const on = !remember;
        await runOp(tx("Remember resolutions"), () => call(commands.vcsSetRememberResolutions(repo, on)), {
          refresh: false,
        });
        return setRemember(on);
      }
      case "applyLeft":
        return command((s) => applyNonConflicting(s, "left"), true);
      case "applyAll":
        return command((s) => applyNonConflicting(s, "base"), true);
      case "applyRight":
        return command((s) => applyNonConflicting(s, "right"), true);
      case "resolveSimple":
        return command(resolveSimple, true);
      case "revert":
        return command(revertResolved, true);
      case "acceptYours":
        return acceptSide("left");
      case "acceptTheirs":
        return acceptSide("right");
      case "apply":
        return apply();
      case "applyUndecided":
        return apply(true);
      case "reload":
        return load();
      case "more":
        return showMoreMenu(menuPosition(), { softWrap, toggleSoftWrap });
      case "autoApply":
        return setAutoApplyNonConflicting(!autoApply);
      case "resolveImportConflicts":
        return setResolveImportConflicts(!resolveImports);
      case "accept":
      case "resolveUsingYours":
      case "resolveUsingTheirs":
      case "ignore":
      case "resolveAutomatically": {
        const decision = selectionDecision(id);
        if (decision) command((s) => applyTo(s, decision.indexes, decision.action));
        return;
      }
      case "change": {
        const change = arg as { indexes: number[]; action: MergeAction } | undefined;
        if (change) command((s) => applyTo(s, change.indexes, change.action));
        return;
      }
      case "annotate": {
        const which = paneRef.current;
        const view = activePane();
        if (!state || !view || which === "result") return;
        const isHead = which === "left" ? !state.sides.reversed : state.sides.reversed;
        await toggleAnnotations(
          view,
          path,
          which === "left" ? state.ours : state.theirs,
          isHead ? "HEAD" : (state.sides.commit ?? "HEAD"),
        );
        return;
      }
      case "cut":
      case "copy":
      case "paste":
      case "selectAll": {
        const view = activePane();
        if (!view) return;
        const { from, to } = view.state.selection.main;
        if (id === "selectAll") view.dispatch({ selection: { anchor: 0, head: view.state.doc.length } });
        else if (id === "paste") {
          const text = await readClipboardPlainText().catch(() => undefined);
          if (text !== undefined) view.dispatch({ ...view.state.replaceSelection(text), userEvent: "input.paste" });
        } else {
          await copyText(view.state.sliceDoc(from, to));
          if (id === "cut") view.dispatch({ changes: { from, to }, userEvent: "delete.cut" });
        }
        return;
      }
      default: {
        const v = resultView.current;
        if (!state || !v || !(id in COMPARISONS)) return;
        const versions = {
          yours: { text: state.ours, label: txt(titles.yours) },
          base: { text: state.base ?? "", label: tx("Base") },
          result: { text: v.state.doc.toString(), label: tx("Result") },
          theirs: { text: state.theirs, label: txt(titles.theirs) },
        };
        const [a, b] = COMPARISONS[id as keyof typeof COMPARISONS];
        // Over the merge tool, as IntelliJ IDEA opens them: a diff tab would replace this one and
        // reopening it would start again from the conflicted file, losing what was resolved.
        await openDiffOverEditor({
          path,
          left: { type: "text", ...versions[a] },
          right: { type: "text", ...versions[b] },
        });
      }
    }
  };

  useEffect(() => {
    Object.assign(actionHost, {
      enabled,
      run: runAction,
      toggled: (id: MergeCommand) =>
        ({ autoApply, resolveImportConflicts: resolveImports, original, inline, remember })[id as string] ?? false,
    });
    refreshMergeActions(actionHost);
  });

  useEffect(() => {
    // Popup focus belongs to the editor that opened it; a real focus change releases it.
    const onFocus = (e: FocusEvent) => {
      const target = e.target as Element | null;
      if (!rootRef.current?.contains(target) && !target?.closest("[data-popup], [role=dialog]"))
        clearFocusedMergeEditor(actionHost);
    };
    document.addEventListener("focusin", onFocus);
    return () => {
      document.removeEventListener("focusin", onFocus);
      clearFocusedMergeEditor(actionHost);
    };
  }, [actionHost]);

  const findBar = (pane: MergePane) => {
    const index = FIND_PANES.indexOf(pane);
    return find.isOpen(index) && <div className={styles.findRow}>{find.panel(index)}</div>;
  };

  const focusProps = {
    // WebKit doesn't focus a clicked button: focus then moves to the nearest focusable
    // ancestor, which must be this editor for the footer and toolbar buttons to keep it the
    // focused merge editor their actions run in.
    tabIndex: -1,
    onFocusCapture: (e: React.FocusEvent<HTMLDivElement>) => {
      const target = e.target as Node;
      if (oursRef.current?.contains(target)) paneRef.current = "left";
      else if (theirsRef.current?.contains(target)) paneRef.current = "right";
      else if (resultRef.current?.contains(target)) paneRef.current = "result";
      setFocusedMergeEditor(actionHost);
      setFocusedDiffNavigator(nav);
      setContext("diffEditorFocus", true);
    },
    onBlurCapture: (e: React.FocusEvent<HTMLDivElement>) => {
      const target = e.relatedTarget as Element | null;
      if (e.currentTarget.contains(target) || target?.closest("[data-popup], [role=dialog]")) return;
      clearFocusedMergeEditor(actionHost);
      if (focusedDiffNavigator() === nav) {
        setFocusedDiffNavigator(null);
        setContext("diffEditorFocus", false);
      }
    },
  };

  if (resolved)
    return (
      <div className={styles.message}>
        {tx`${baseName(path)} has been resolved and staged.`}
        <Button onClick={() => void editorService().openFile(path, { focus: true })}>
          <T>Open File</T>
        </Button>
      </div>
    );
  if (externalResolution === "closed")
    return (
      <div className={styles.message}>
        {tx`${baseName(path)} has no merge conflicts.`}
        <Button onClick={() => void editorService().openFile(path, { focus: true })}>
          <T>Open File</T>
        </Button>
      </div>
    );
  if (error)
    return (
      <div ref={rootRef} className={styles.message} {...focusProps}>
        {error}
        <Button onClick={() => void executeAction("merge.reload")}>
          <T>Retry</T>
        </Button>
      </div>
    );
  if (binary)
    return (
      <div ref={rootRef} className={styles.message} {...focusProps}>
        <T>This is a binary file, so it can't be merged line by line. Choose which version to keep.</T>
        <div className={styles.binaryActions}>
          <Button onClick={() => void runAction("acceptYours")}>{tx`Keep Yours: ${txt(titles.yours)}`}</Button>
          <Button onClick={() => void runAction("acceptTheirs")}>{tx`Keep Theirs: ${txt(titles.theirs)}`}</Button>
        </div>
      </div>
    );

  const yourTitle = txt(titles.yours);
  const resultTitle = tx("Result");
  const theirTitle = txt(titles.theirs);
  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    find.onKeyDown(e);
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || e.nativeEvent.isComposing) return;
    const target = e.target as HTMLElement;
    // In the result a digit is text (or a Vim count); Alt+digit decides there.
    if (
      resultRef.current?.contains(target) ||
      target.closest("input, textarea, select, [role=textbox]:not(.cm-content)")
    )
      return;
    const id = e.key === "Enter" && target === e.currentTarget ? "apply" : DIGITS[e.key.toLowerCase()];
    if (!id || !enabled(id)) return;
    e.preventDefault();
    e.stopPropagation();
    void runAction(id);
  };
  return (
    <div
      ref={rootRef}
      className={styles.root}
      data-inline={inline || undefined}
      data-merge-file={state ? "" : undefined}
      {...focusProps}
      onWheelCapture={navigation.interrupt}
      onPointerDownCapture={navigation.interrupt}
      onKeyDownCapture={navigation.interrupt}
      onKeyDown={onKeyDown}
    >
      <MergeToolbar
        name={baseName(path)}
        summary={summary}
        step={goto}
        run={(c) => void runAction(c)}
        stale={externalResolution === "changed" ? "changed" : stale ? "resolved" : undefined}
      />
      {(externalResolution === "dirty" || externalResolution === "changed") && (
        <div className={styles.stale} role="status">
          <span className={styles.processedText}>
            {externalResolution === "changed" ? (
              <T>Merge conflicts changed on disk.</T>
            ) : (
              <T>This file no longer has merge conflicts.</T>
            )}
          </span>
          <div className={styles.staleActions}>
            {externalResolution === "changed" && (
              <button type="button" className={styles.processedLink} onClick={() => void runAction("reload")}>
                <T>Discard and Reload</T>
              </button>
            )}
            <button
              type="button"
              className={styles.processedLink}
              onClick={() => void editorService().openFile(path, { focus: true })}
            >
              <T>Open File</T>
            </button>
            <button type="button" className={styles.processedLink} onClick={resolvedHere}>
              <T>Discard My Changes</T>
            </button>
          </div>
        </div>
      )}
      {!stale && restored && (
        <div className={styles.processed} role="status">
          <span className={styles.processedText}>
            <T>Your unfinished decisions were restored.</T>
          </span>
        </div>
      )}
      {!stale && earlierOffered && (
        <div className={styles.stale} role="status">
          <span className={styles.processedText}>
            <T>You resolved this conflict before, and Git remembers how. Use it, look it over, then save.</T>
          </span>
          <div className={styles.staleActions}>
            <button type="button" className={styles.processedLink} onClick={takeReused}>
              <T>Use the Earlier Resolution</T>
            </button>
            <button type="button" className={styles.processedLink} onClick={() => setEarlierOffered(false)}>
              <T>Decide Again</T>
            </button>
          </div>
        </div>
      )}
      {!state || lang === null ? (
        <div className={styles.message}>
          <Spinner size={14} />
        </div>
      ) : null}
      <div className={styles.panes} hidden={!state || lang === null}>
        <SplitGroup className={styles.paneGroup} orientation="horizontal">
          <SplitPanel
            id={`${paneId}-yours`}
            role="region"
            aria-label={tx("Your version")}
            className={styles.sideColumn}
            minSize="18%"
            defaultSize="30%"
          >
            <div className={styles.paneTitle} title={yourTitle}>
              <strong className={styles.sideName}>{tx("Yours")}</strong>
              <span>{yourTitle}</span>
            </div>
            {findBar("left")}
            <div
              ref={oursRef}
              className={styles.pane}
              onContextMenu={(e) => oursView.current && showSideMenu(e, oursView.current, "left")}
            />
          </SplitPanel>
          <SplitHandle elementRef={leftHandleRef} className={styles.divider} aria-label={tx("Resize left merge pane")}>
            <div ref={leftDividerRef} className={styles.band} aria-hidden />
          </SplitHandle>
          <SplitPanel id={`${paneId}-result`} role="region" aria-label={resultTitle} minSize="24%" defaultSize="40%">
            <div className={styles.resultTitle}>{resultTitle}</div>
            {findBar("result")}
            <div
              ref={resultRef}
              className={styles.pane}
              onContextMenu={(e) => resultView.current && showResultMenu(e, resultView.current)}
            />
          </SplitPanel>
          <SplitHandle
            elementRef={rightHandleRef}
            className={styles.divider}
            aria-label={tx("Resize right merge pane")}
          >
            <div ref={rightDividerRef} className={styles.band} aria-hidden />
          </SplitHandle>
          <SplitPanel
            id={`${paneId}-theirs`}
            role="region"
            aria-label={tx("Their version")}
            className={styles.sideColumn}
            minSize="18%"
            defaultSize="30%"
          >
            <div className={styles.paneTitle} title={theirTitle}>
              <strong className={styles.sideName}>{tx("Theirs")}</strong>
              <span>{theirTitle}</span>
            </div>
            {findBar("right")}
            <div
              ref={theirsRef}
              className={styles.pane}
              onContextMenu={(e) => theirsView.current && showSideMenu(e, theirsView.current, "right")}
            />
          </SplitPanel>
        </SplitGroup>
      </div>
      <MergeDecisionBar
        path={path}
        conflict={active}
        disabled={stale || !shown}
        canUndo={canUndo}
        run={(c) => void runAction(c)}
      />
      <MergeFooter
        summary={summary === NOTHING_LEFT ? null : summary}
        next={next}
        run={(c) => void runAction(c)}
        disabled={stale || !shown}
      />
      <DiffFontZoomIndicator indicator={zoomIndicator} />
    </div>
  );
}
