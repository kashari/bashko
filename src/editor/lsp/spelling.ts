/**
 * Proofreading › Typo: misspelt words of comments, strings and declared names
 * (the backend extracts and checks them off the UI thread), reported as
 * diagnostics of the `spelling` producer at the Typo level. Quick fixes:
 * "Change to…" (comments, literals, text: the word in place) or "Rename to…"
 * (a declared name: through Rename, so references follow), "Save 'word' to
 * project / application dictionary", and the inspection's options (→).
 */
import { StateEffect, StateField, type EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { isLibrarySource } from "@/editor/api";
import { call, commands, isCancelled } from "@/platform/ipc";
import { executeAction } from "@/platform/actions";
import { useProject } from "@/platform/project";
import { inspectionProfile, SPELLING_INSPECTION } from "@/platform/inspections";
import { intentionControls } from "@/platform/inspectionControls";
import type { Settings, TypoContext } from "@/bindings";
import type { MenuItem } from "@/ui";
import { docOf } from "./lsp";
import { showHint } from "./hint";
import { caretAnchor, openPopup, type ListPopupItem } from "./popupStore";
import { renameNamePart } from "./rename";
import { tx } from "@/platform/i18n";

interface PlacedTypo {
  from: number;
  to: number;
  word: string;
  context: TypoContext;
}

const setTypos = StateEffect.define<readonly PlacedTypo[]>();

/** A custom dictionary file changed on disk; the file is checked again. */
const dictionariesChanged = StateEffect.define<null>();

/** The last check's typos, mapped through later edits (for the quick fixes). */
const typosField = StateField.define<readonly PlacedTypo[]>({
  create: () => [],
  update(typos, tr) {
    for (const e of tr.effects) if (e.is(setTypos)) return e.value;
    if (!tr.docChanged || !typos.length) return typos;
    return typos
      .map((t) => ({ ...t, from: tr.changes.mapPos(t.from, 1), to: tr.changes.mapPos(t.to, -1) }))
      .filter((t) => t.to > t.from);
  },
});

const spellingEnabled = () => inspectionProfile()[SPELLING_INSPECTION]?.enabled !== false;

const spellingOf = (s: Settings | null) => s?.spelling;

/** Lowercased words of the project and application dictionaries. */
function dictionaryWords(level: "project" | "ide"): string[] {
  const sp = spellingOf(useProject.getState().settings);
  return [...((level === "project" ? sp?.projectWords : sp?.ideWords) ?? [])];
}

async function saveToDictionary(word: string, level: "project" | "ide") {
  const w = word.toLowerCase();
  const list = dictionaryWords(level);
  if (list.includes(w)) return;
  const key = level === "project" ? "spelling.projectWords" : "spelling.ideWords";
  const scope = level === "project" ? "project" : "global";
  const settings = await call(commands.settingsSet(scope, key, JSON.stringify([...list, w].sort())));
  useProject.setState({ settings });
}

/** Configured custom dictionaries (`spelling.customDictionaries`), trimmed and in order. */
function customDictionaries(): string[] {
  return (spellingOf(useProject.getState().settings)?.customDictionaries ?? []).map((d) => d.trim()).filter(Boolean);
}

/**
 * Appends the word to a custom dictionary file (the backend resolves `~/…`
 * against the home folder, relative paths against the project root, and
 * creates the file when missing). The dictionary change re-checks the file
 * like the other saves; an error is reported at the caret.
 */
async function saveToCustomDictionary(view: EditorView, dictionary: string, word: string) {
  try {
    await call(commands.spellSaveToDictionary(dictionary, word));
    view.dispatch({ effects: dictionariesChanged.of(null) });
  } catch (e) {
    if (!isCancelled(e)) showHint(view, e instanceof Error ? e.message : String(e), { tone: "error" });
  }
}

/**
 * The dictionary "Save '…' to dictionary" writes to: the Default dictionary
 * setting (`project`, `application`, or a custom dictionary's configured
 * path); without one, project when a project is open, application otherwise.
 * A default naming a removed dictionary, or a project's file with no project
 * open, falls back — the row always works.
 */
function defaultSaveTarget(view: EditorView, word: string): () => void {
  const hasProject = !!useProject.getState().project;
  const setting = spellingOf(useProject.getState().settings)?.defaultDictionary;
  if (
    hasProject &&
    setting &&
    setting !== "project" &&
    setting !== "application" &&
    customDictionaries().includes(setting)
  ) {
    return () => saveToCustomDictionary(view, setting, word);
  }
  return () => saveToDictionary(word, hasProject && setting !== "application" ? "project" : "ide");
}

function typoAt(state: EditorState, pos: number): PlacedTypo | undefined {
  return state
    .field(typosField, false)
    ?.find((t) => t.from <= pos && pos <= t.to && state.sliceDoc(t.from, t.to) === t.word);
}

function replaceWord(view: EditorView, typo: PlacedTypo, replacement: string) {
  if (view.state.sliceDoc(typo.from, typo.to) !== typo.word) return;
  view.dispatch({
    changes: { from: typo.from, to: typo.to, insert: replacement },
    selection: { anchor: typo.from + replacement.length },
    userEvent: "input.spelling",
  });
}

/**
 * The correction: a declared name is renamed with its references (IDEA's
 * "Typo: Rename to"); words of comments, literals and text change in place.
 */
function applyCorrection(view: EditorView, typo: PlacedTypo, replacement: string): void | Promise<void> {
  if (typo.context === "code") return renameNamePart(view, typo, replacement);
  replaceWord(view, typo, replacement);
}

/** Letters and digits only: what can replace one word of an identifier. */
function isNamePart(word: string): boolean {
  return /^[\p{L}\p{N}]+$/u.test(word);
}

async function changeTo(view: EditorView, typo: PlacedTypo) {
  let suggestions: string[];
  try {
    suggestions = await call(commands.spellSuggest(typo.word));
  } catch {
    suggestions = [];
  }
  const rename = typo.context === "code";
  // A name part can only become another name part: "me sage" or "me-sage" would break the code.
  if (rename) suggestions = suggestions.filter(isNamePart);
  if (!suggestions.length) {
    showHint(view, `No suggestions for '${typo.word}'`);
    return;
  }
  openPopup({
    kind: "list",
    anchor: caretAnchor(view, typo.from),
    title: rename ? tx`Rename '${typo.word}' to` : tx`Change '${typo.word}' to`,
    items: suggestions.map((s, i) => ({ id: `${i}`, label: s, run: () => applyCorrection(view, typo, s) })),
  });
}

/**
 * Typo quick fixes at the caret (⌥↵), or none. Dictionary saves write
 * settings, so they are offered in read-only project files too.
 */
export function spellingIntentions(view: EditorView): ListPopupItem[] {
  const doc = docOf(view);
  const sel = view.state.selection.main;
  if (!doc || !sel.empty || !spellingEnabled()) return [];
  const typo = typoAt(view.state, sel.head);
  if (!typo || isLibrarySource(doc)) return [];
  const hasProject = !!useProject.getState().project;
  const dictionaries = hasProject ? customDictionaries() : [];
  // The submenu offers each available dictionary and the inspection controls.
  const saveSubmenu: MenuItem[] = [
    ...(hasProject
      ? [
          {
            id: "spelling.saveProject",
            label: "Save to project-level dictionary",
            run: () => void saveToDictionary(typo.word, "project"),
          },
        ]
      : []),
    {
      id: "spelling.saveIde",
      label: "Save to application-level dictionary",
      run: () => void saveToDictionary(typo.word, "ide"),
    },
    ...dictionaries.map((d) => ({
      id: `spelling.saveCustom.${d}`,
      label: tx`Save to '${d}'`,
      run: () => void saveToCustomDictionary(view, d, typo.word),
    })),
    ...(dictionaries.length
      ? []
      : [
          {
            id: "spelling.addCustom",
            label: "Add custom dictionary…",
            run: () => void executeAction("file.settings", "editor.naturalLanguages.spelling"),
          },
        ]),
    { kind: "separator" },
    ...intentionControls({ id: SPELLING_INSPECTION, name: "Typo" }),
  ];
  const change: ListPopupItem[] = doc.readOnly
    ? []
    : [
        {
          id: "spelling.change",
          label: typo.context === "code" ? "Typo: Rename to…" : "Typo: Change to…",
          icon: "bulb-fix",
          emphasis: true,
          run: () => changeTo(view, typo),
          submenu: saveSubmenu,
        },
      ];
  return [
    ...change,
    {
      id: "spelling.save",
      label: tx`Save '${typo.word}' to dictionary`,
      icon: "bulb-fix",
      run: defaultSaveTarget(view, typo.word),
      submenu: saveSubmenu,
    },
  ];
}
