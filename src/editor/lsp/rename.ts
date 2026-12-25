/**
 * Rename (⇧F6): `lsp_prepare_rename` → the name is edited in place with this
 * file's occurrences linked (`inplaceRename.ts`; ⇧F6 again opens the name
 * dialog) → `lsp_rename` → preview dialog when the edit spans several files
 * (or moves files) or may have missed usages, otherwise applied directly via
 * `apply_workspace_edit`.
 *
 * Dumb mode: when the server is not ready / failing, or answers nothing over
 * code with syntax errors, a *local* variable is renamed in place from the
 * syntax tree (definition + same-scope references, `{ x }` shorthands keep
 * their key). Anything else — members, types, top-level or cross-file
 * symbols — is left to the server. Ambiguous cases ask first.
 */
import type { EditorView } from "@codemirror/view";
import type { PythonMention } from "@/bindings";
import {
  commands,
  IpcError,
  isCancelled,
  nextRequestId,
  type Pos,
  type RequestId,
  type WorkspaceEdit,
} from "@/platform/ipc";
import { whenAllSynced, whenSynced, type EditorDocContext } from "@/editor/api";
import { structure } from "@/editor/structure";
import { docOf, incompleteNote, lspRequest, reportLspError } from "./lsp";
import { offsetToPos, rangeToOffsets } from "./positions";
import { showHint } from "./hint";
import { openPopup, type PreviewOccurrence } from "./popupStore";
import { needsPreview, summarizeWorkspaceEdit, withoutFiles } from "./workspaceEdit";
import { type Span } from "./inplaceRename";
import {
  SYNTAX_NOTE,
  VALID_NAME,
  planLocalRename,
  renameChanges,
  renameRisks,
  type LocalRenamePlan,
} from "./syntaxFallback";
import { tx } from "@/platform/i18n";
import { synchronizeDocumentIndexes } from "@/workbench/contributions";
import { searchInComments, searchInCommentsAvailable } from "./renameOptions";

async function applyEdit(view: EditorView, edit: WorkspaceEdit) {
  try {
    await whenAllSynced();
    await lspRequest(() => commands.applyWorkspaceEdit(edit));
  } catch (e) {
    reportLspError(view, e, true);
  }
}

async function prepareIndexes(view: EditorView, path: string): Promise<boolean> {
  const before = view.state.doc;
  try {
    await synchronizeDocumentIndexes(path, "refactor");
    return view.state.doc === before;
  } catch (e) {
    reportLspError(view, e, true);
    return false;
  }
}

async function hasSyntaxErrors(doc: number): Promise<boolean> {
  try {
    return (await structure.syntaxErrors(doc)).errors.length > 0;
  } catch {
    return false;
  }
}

/** `name` with `[at, at + length)` replaced. */
function spliceName(name: string, at: number, length: number, replacement: string): string {
  return name.slice(0, at) + replacement + name.slice(at + length);
}

/**
 * Replaces `part` of a declared name (a misspelt word of `checkpointer_pol`)
 * through Rename, so every reference follows. Falls back to the syntax-based
 * local rename; when neither can rename the symbol, says so and changes nothing
 * (a lone text replacement would break the references).
 */
export async function renameNamePart(view: EditorView, part: Span, replacement: string) {
  const doc = docOf(view);
  if (!doc) return;
  if (doc.readOnly) {
    showHint(view, "The file is read-only");
    return;
  }
  const word = view.state.sliceDoc(part.from, part.to);
  await whenSynced(view);
  if (view.state.sliceDoc(part.from, part.to) !== word) return;
  const pos = offsetToPos(view.state.doc, part.from);
  const refuse = (why: string) =>
    showHint(view, `Cannot rename safely: ${why}. '${word}' was left unchanged`, { tone: "warning" });
  const viaSyntax = async (): Promise<boolean> => {
    const plan = await syntaxPlan(view, doc, pos);
    if (!plan) return false;
    const at = plan.occurrences
      .map((o) => rangeToOffsets(view.state.doc, o.range))
      .find((o) => o.from <= part.from && part.to <= o.to);
    if (!at) return false;
    await commitSyntaxRename(
      view,
      doc,
      plan,
      spliceName(plan.symbol.name, part.from - at.from, word.length, replacement),
    );
    return true;
  };
  if (!(await prepareIndexes(view, doc.path))) return;
  let range;
  try {
    range = await lspRequest(() => commands.lspPrepareRename(doc.doc, pos));
  } catch (e) {
    if (isCancelled(e)) return;
    if (e instanceof IpcError && (e.kind === "outOfSync" || e.kind === "invalidInput")) {
      reportLspError(view, e, true);
      return;
    }
    if (!(await viaSyntax())) refuse("no language server can rename this symbol");
    return;
  }
  if (!range) {
    if (!(await viaSyntax())) refuse("this element can't be renamed");
    return;
  }
  const { from, to } = rangeToOffsets(view.state.doc, range);
  if (from > part.from || part.to > to) {
    refuse("the word is not part of a renamable name");
    return;
  }
  const oldName = view.state.sliceDoc(from, to);
  await finishRename(view, doc, pos, oldName, spliceName(oldName, part.from - from, word.length, replacement));
}

/** The rename waiting for the server's edit: a newer one replaces it. */
let renameRequest: RequestId | null = null;

async function finishRename(view: EditorView, doc: EditorDocContext, pos: Pos, oldName: string, newName: string) {
  if (!newName || newName === oldName) return;
  if (renameRequest !== null) void commands.cancelRequest(renameRequest).catch(() => {});
  const request = nextRequestId();
  renameRequest = request;
  let renamed;
  let edit: WorkspaceEdit;
  let preview;
  let mentions: PythonMention[] = [];
  const before = view.state.doc;
  try {
    await synchronizeDocumentIndexes(doc.path, "refactor");
    if (renameRequest !== request || view.state.doc !== before) return;
    renamed = await lspRequest(() => commands.lspRename(request, doc.doc, pos, newName));
    if (renameRequest !== request) return;
    ({ edit } = renamed);
    preview = !!renamed.preview;
    if (searchInCommentsAvailable(doc.path) && edit.files.length) {
      // A language server never renames a notebook's cells, so their identifiers are renamed here.
      edit = await lspRequest(() => commands.refactorPythonNotebookRename(request, oldName, newName, edit));
      if (renameRequest !== request) return;
      if (view.state.doc !== before) {
        showHint(view, "The file changed; rename cancelled", { tone: "warning" });
        return;
      }
    }
    if (searchInCommentsAvailable(doc.path) && searchInComments() && edit.files.length) {
      const server = edit;
      ({ edit, mentions } = await lspRequest(() =>
        commands.refactorPythonMentionEdits(request, oldName, newName, server),
      ));
      if (renameRequest !== request) return;
      if (view.state.doc !== before) {
        showHint(view, "The file changed; rename cancelled", { tone: "warning" });
        return;
      }
      // Text matches are guesses: never applied unseen.
      preview ||= mentions.length > 0;
    }
  } catch (e) {
    if (renameRequest !== request) return;
    reportLspError(view, e, true);
    return;
  } finally {
    if (renameRequest === request) renameRequest = null;
  }
  const { incomplete } = renamed;
  const note = incomplete && incompleteNote(incomplete, oldName);
  await presentRename(
    view,
    edit,
    oldName,
    newName,
    note || null,
    preview,
    async () => {
      if (!(await hasSyntaxErrors(doc.doc))) return false;
      const plan = await syntaxPlan(view, doc, pos);
      if (!plan || plan.symbol.name !== oldName) return false;
      await commitSyntaxRename(view, doc, plan, newName);
      return true;
    },
    mentions,
  );
}

/**
 * Applies a rename's edit, after a preview when it spans several files or may have missed
 * usages; `fallback` gets a chance when the edit changes nothing.
 */
async function presentRename(
  view: EditorView,
  edit: WorkspaceEdit,
  oldName: string,
  newName: string,
  note: string | null,
  preview: boolean,
  fallback: () => Promise<boolean>,
  mentions: PythonMention[] = [],
) {
  const summary = summarizeWorkspaceEdit(edit);
  if (!summary.files) {
    if (await fallback()) return;
    if (note) showHint(view, note, { tone: "warning" });
    else showHint(view, "Nothing to rename");
    return;
  }
  // An edit that may leave usages behind is never applied unseen.
  if (!preview && !note && !needsPreview(summary)) {
    await applyEdit(view, edit);
    return;
  }
  openPopup({
    kind: "preview",
    title: tx`Rename '${oldName}' to '${newName}'`,
    summary,
    renameThemeClasses: view.themeClasses,
    ...(note ? { warnings: [note] } : {}),
    confirmLabel: note ? "Rename Anyway" : "Do Refactor",
    ...(mentions.length
      ? {
          textMatches: mentions.map((m) => ({
            path: m.path,
            line: m.range.start.line,
            text: m.line,
            from: m.range.start.col,
            to: m.range.end.col,
          })),
        }
      : {}),
    onConfirm: (excluded, excludedFiles) => {
      let chosen = edit;
      if (excludedFiles?.size) {
        // The file being renamed keeps its edit: excluding it would leave the declaration behind.
        const here = docOf(view)?.path;
        const dropped = new Set([...excludedFiles].filter((p) => p !== here));
        chosen = withoutFiles(chosen, dropped);
      }
      if (excluded?.size)
        chosen = withoutMatches(
          chosen,
          mentions.filter((_, i) => excluded.has(i)),
        );
      void applyEdit(view, chosen);
    },
  });
}

/** `edit` without the replacements at `dropped`; its preconditions stay. */
function withoutMatches(edit: WorkspaceEdit, dropped: PythonMention[]): WorkspaceEdit {
  const key = (path: string, at: Pos) => `${path}:${at.line}:${at.col}`;
  const keys = new Set(dropped.map((m) => key(m.path, m.range.start)));
  const files = edit.files.flatMap<WorkspaceEdit["files"][number]>((f) => {
    if (f.kind !== "edit") return [f];
    const edits = f.edits.filter((e) => !keys.has(key(f.path, e.range.start)));
    return edits.length ? [{ ...f, edits }] : [];
  });
  return { ...edit, files };
}

// ---------------------------------------------------------------------------
// Syntax-based local rename

/** The local rename plan at `pos`, or null when the element is not a local the fallback may rename. */
async function syntaxPlan(view: EditorView, doc: EditorDocContext, pos: Pos): Promise<LocalRenamePlan | null> {
  try {
    await whenSynced(view);
    const result = await planLocalRename(doc, pos);
    return result.kind === "plan" ? result.plan : null;
  } catch (e) {
    if (!isCancelled(e)) console.debug("[syntax] rename fallback", e);
    return null;
  }
}

/** Applies a local rename in place, asking first when the syntax answer is not certain. */
async function commitSyntaxRename(view: EditorView, doc: EditorDocContext, plan: LocalRenamePlan, newName: string) {
  const oldName = plan.symbol.name;
  if (!newName || newName === oldName) return;
  if (VALID_NAME.test(oldName) && !VALID_NAME.test(newName)) {
    showHint(view, `'${newName}' is not a valid identifier`, { tone: "error" });
    return;
  }
  const state = view.state;
  let risks: string[];
  try {
    risks = await renameRisks(doc.doc, plan, newName);
  } catch (e) {
    if (isCancelled(e)) return;
    risks = ["The name could not be checked for clashes."];
  }
  const apply = () => {
    if (view.state.doc !== state.doc) {
      showHint(view, "The file changed; rename cancelled", { tone: "warning" });
      return;
    }
    const changes = renameChanges(view.state.doc, plan, newName);
    if (!changes) {
      showHint(view, "The file changed; rename cancelled", { tone: "warning" });
      return;
    }
    view.dispatch({ changes, userEvent: "rename", scrollIntoView: true });
    showHint(view, `${SYNTAX_NOTE}: renamed ${changes.length} ${changes.length === 1 ? "occurrence" : "occurrences"}`, {
      timeout: 2500,
    });
  };
  if (!risks.length) {
    apply();
    return;
  }
  const occurrences: PreviewOccurrence[] = plan.occurrences.map((o) => {
    const { from, to } = rangeToOffsets(state.doc, o.range);
    const line = state.doc.lineAt(from);
    return { line: line.number - 1, text: line.text, from: from - line.from, to: Math.min(to, line.to) - line.from };
  });
  openPopup({
    kind: "preview",
    title: tx`Rename '${oldName}' to '${newName}'`,
    summary: {
      files: 1,
      occurrences: occurrences.length,
      hasFileOperations: false,
      entries: [{ path: doc.path, edits: occurrences.length }],
    },
    warnings: [...risks, `${SYNTAX_NOTE}. Only the occurrences below will be renamed.`],
    occurrences,
    renameThemeClasses: view.themeClasses,
    confirmLabel: "Rename Anyway",
    onConfirm: apply,
  });
}
