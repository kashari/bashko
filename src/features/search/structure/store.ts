/**
 * Outline of the active editor, loaded on demand (while the Structure tool
 * window or the File Structure popup is mounted). Reloads when the active
 * editor changes and after 500 ms of idle following edits.
 */
import { useEffect, useMemo } from "react";
import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { onEditorEvent, useEditorRegistry } from "@/editor/api";
import { call, commands, onIdeEvent, type OutlineItem } from "@/platform/ipc";
import type { MenuItem } from "@/ui";
import { loadJson, saveJson } from "../common/open";
import { useTracking } from "../common/tracking";
import { allKeys, applyViewFilter, keyOutline, sortOutline } from "./outline";

interface OutlineState {
  path: string | null;
  doc: number | null;
  language: string | null;
  items: OutlineItem[] | null;
  loading: boolean;
  error: string | null;
}

export const useOutline = create<OutlineState>(() => ({
  path: null,
  doc: null,
  language: null,
  items: null,
  loading: false,
  error: null,
}));

export const isMarkdownOutline = (state: Pick<OutlineState, "language">) =>
  state.language === "markdown" || state.language === "mdx";

const IDLE_MS = 500;
const consumers = { docked: 0, popup: 0 };
let stop: (() => void) | null = null;
let seq = 0;
let reloadOutline: (() => void) | null = null;

async function load(doc: number, path: string, language: string) {
  const my = ++seq;
  useOutline.setState((s) =>
    s.path === path && s.doc === doc && s.language === language
      ? { loading: true }
      : {
          path,
          doc,
          language,
          items: null,
          loading: true,
          error: null,
        },
  );
  try {
    const items = await call(commands.docOutline(doc));
    if (my !== seq) return;
    useOutline.setState({ path, doc, items, loading: false, error: null });
  } catch (e) {
    if (my === seq) useOutline.setState({ path, doc, loading: false, error: String((e as Error)?.message ?? e) });
  }
}

function start(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const current = () => useEditorRegistry.getState().active?.ctx ?? null;
  const reloadNow = () => {
    clearTimeout(timer);
    const ctx = current();
    if (!ctx) {
      seq++;
      useOutline.setState({
        path: null,
        doc: null,
        language: null,
        items: null,
        loading: false,
        error: null,
      });
      return;
    }
    void load(ctx.doc, ctx.path, ctx.language);
  };
  reloadOutline = reloadNow;
  reloadNow();
  const unsubActive = useEditorRegistry.subscribe((s, prev) => {
    if (s.active?.ctx.doc !== prev.active?.ctx.doc || s.active?.ctx.path !== prev.active?.ctx.path) reloadNow();
  });
  const unsubLanguage = onIdeEvent("docLanguage", ({ doc, language }) => {
    const ctx = current();
    if (ctx?.doc !== doc) return;
    clearTimeout(timer);
    void load(doc, ctx.path, language);
  });
  const unsubEdits = useTracking.subscribe((s, prev) => {
    const ctx = current();
    if (!ctx || s.editVersions.get(ctx.path) === prev.editVersions.get(ctx.path)) return;
    clearTimeout(timer);
    timer = setTimeout(reloadNow, IDLE_MS);
  });
  // Published after each analysis, independently of the requests above.
  return () => {
    clearTimeout(timer);
    if (reloadOutline === reloadNow) reloadOutline = null;
    unsubActive();
    unsubLanguage();
    unsubEdits();
  };
}

/** Keeps the outline live while the calling component is mounted. */
export function useLiveOutline(surface: keyof typeof consumers = "docked") {
  useEffect(() => {
    consumers[surface]++;
    if (!stop) stop = start();
    return () => {
      consumers[surface]--;
      if (!consumers.docked && !consumers.popup) {
        stop?.();
        stop = null;
      }
    };
  }, [surface]);
}

// ---------------------------------------------------------------------------
// View options (persisted)

const OPTIONS_KEY = "openidea.structure.options.v1";

interface StructureOptions {
  alphabetical: boolean;
  /** Select the symbol at the caret (IDEA: off; replaces the old `autoscroll`, which defaulted on). */
  autoscrollFromSource: boolean;
  /** Selecting a symbol shows it in the editor (IDEA: on). */
  autoscrollToSource: boolean;
  /** File Structure popup: typing hides non-matching symbols (else only highlights them). */
  narrowDown: boolean;
  showFields: boolean;
  showNonPublic: boolean;
  sortByVisibility: boolean;
}

const savedOptions = loadJson<Partial<StructureOptions> | null>(OPTIONS_KEY, null) ?? {};

export const useStructureOptions = create<StructureOptions>(() => ({
  alphabetical: false,
  autoscrollFromSource: false,
  autoscrollToSource: true,
  narrowDown: true,
  showFields: true,
  showNonPublic: true,
  sortByVisibility: false,
  ...savedOptions,
}));

useStructureOptions.subscribe((s) =>
  saveJson(OPTIONS_KEY, {
    alphabetical: s.alphabetical,
    autoscrollFromSource: s.autoscrollFromSource,
    autoscrollToSource: s.autoscrollToSource,
    narrowDown: s.narrowDown,
    showFields: s.showFields,
    showNonPublic: s.showNonPublic,
    sortByVisibility: s.sortByVisibility,
  }),
);

// Keep explicit folds with the open document. Symbols added by a later outline use the language default.
export const useStructureExpansion = create<{ byDoc: ReadonlyMap<number, ReadonlyMap<string, boolean>> }>(() => ({
  byDoc: new Map(),
}));

export function setStructureExpansion(
  doc: number | null,
  keys: readonly string[],
  expanded: ReadonlySet<string> | boolean,
) {
  if (doc === null || !keys.length) return;
  const state = new Map(keys.map((key) => [key, typeof expanded === "boolean" ? expanded : expanded.has(key)]));
  useStructureExpansion.setState(({ byDoc }) => ({ byDoc: new Map(byDoc).set(doc, state) }));
}

onEditorEvent((event) => {
  if (event.type !== "docClosed") return;
  const { byDoc } = useStructureExpansion.getState();
  if (!byDoc.has(event.doc)) return;
  const next = new Map(byDoc);
  next.delete(event.doc);
  useStructureExpansion.setState({ byDoc: next });
});

const outlinePreferences = (s: StructureOptions) => ({
  alphabetical: s.alphabetical,
  sortByVisibility: s.sortByVisibility,
  showFields: s.showFields,
  showNonPublic: s.showNonPublic,
});

type OutlinePreferences = ReturnType<typeof outlinePreferences>;

function outlineNodes(
  items: OutlineState["items"],
  options: ReturnType<typeof outlinePreferences>,
  language: OutlineState["language"],
) {
  const markdown = isMarkdownOutline({ language });
  const python = language === "python";
  const nodes = sortOutline(
    applyViewFilter(keyOutline(items ?? []), {
      fields: options.showFields,
      nonPublic: python || options.showNonPublic,
    }),
    !markdown && options.alphabetical,
    !markdown && !python && options.sortByVisibility,
  );
  return nodes;
}

/** Snapshot builder for query-event transitions, which cannot call hooks. */
export function getOutlineNodes(overrides?: Partial<OutlinePreferences>) {
  const { items, language } = useOutline.getState();
  const options = { ...outlinePreferences(useStructureOptions.getState()), ...overrides };
  return outlineNodes(items, options, language);
}

export function useOutlineNodes(overrides?: Partial<OutlinePreferences>) {
  const items = useOutline((s) => s.items);
  const language = useOutline((s) => s.language);
  const options = useStructureOptions(useShallow(outlinePreferences));
  const effective = useMemo(() => (overrides ? { ...options, ...overrides } : options), [options, overrides]);
  return useMemo(() => outlineNodes(items, effective, language), [items, effective, language]);
}

export function useStructureHeaderMenu(): MenuItem[] {
  const ready = useOutline((s) => !!s.path && s.items !== null);
  const fromSource = useStructureOptions((s) => s.autoscrollFromSource);
  const toSource = useStructureOptions((s) => s.autoscrollToSource);
  if (!ready) return [];
  return [
    {
      label: "Expand All",
      icon: "expand-all",
      run: () => setStructureExpansion(useOutline.getState().doc, allKeys(getOutlineNodes()), true),
    },
    {
      label: "Collapse All",
      icon: "collapse-all",
      run: () => setStructureExpansion(useOutline.getState().doc, allKeys(getOutlineNodes()), false),
    },
    { kind: "separator" },
    {
      label: "Autoscroll to Source",
      checked: toSource,
      run: () => useStructureOptions.setState({ autoscrollToSource: !toSource }),
    },
    {
      label: "Autoscroll from Source",
      checked: fromSource,
      run: () => useStructureOptions.setState({ autoscrollFromSource: !fromSource }),
    },
  ];
}
