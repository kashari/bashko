/** "Resolve Conflicts" dialog and in-editor conflict resolution actions. */
import type { ConflictSide } from "@/bindings";
import { activeEditor } from "@/editor/api";
import { call, commands } from "@/platform/ipc";
import { editorService, notifications } from "@/workbench/contributions";
import { blockAt, parseConflicts, resolutionText, type Resolution } from "./conflicts";
import { confirmDialog } from "./dialogs";
import { mergeTabVisible } from "./mergeSync";
import { mergeInput, selectMergeFile, useMergeTabs } from "./mergeKind";
import { baseName, stripSlash } from "./model";
import { inProgress } from "./operations";
import { runOp, saveAll } from "./ops";
import { conflictedFiles, currentRepoRoot, markConflictsResolved, repoOf, useVcs } from "./store";
import { tx } from "@/platform/i18n";

/** What to resolve: a repository, or the first of several that has something to resolve. */
interface ConflictScope {
  repo?: unknown;
  mergeRepo?: unknown;
  repositories?: unknown;
}

/** Opens the merge tab of the repository that has conflicts, at `path` when given. */
export function showConflicts(arg?: unknown, path?: string) {
  const scope: ConflictScope = arg && typeof arg === "object" ? arg : {};
  const state = useVcs.getState();
  const asked = scope.repo ?? scope.mergeRepo;
  const named = typeof asked === "string" ? [asked] : Array.isArray(scope.repositories) ? scope.repositories : null;
  const candidates: unknown[] = named ?? [currentRepoRoot(), ...state.roots];
  const conflicted = new Set(conflictedFiles().map((file) => repoOf(file.path)));
  const resolved = new Set([...state.resolvedConflicts].map((file) => repoOf(file)));
  const find = (has: ReadonlySet<string | null>) =>
    candidates.find((root): root is string => typeof root === "string" && has.has(root));
  const repo = find(conflicted) ?? find(resolved);
  if (!repo) {
    notifications().notify({ group: "vcs", level: "info", title: "No merge conflicts" });
    return;
  }
  if (path) selectMergeFile(repo, path);
  useMergeTabs.setState({ wantsFocus: repo });
  void editorService().openInput(mergeInput(repo), { focus: true });
}

/** Opens the merge tab at a conflicted file. */
export function openMergeEditor(path: string) {
  const file = stripSlash(path);
  showConflicts({ repo: repoOf(file) }, file);
}

export function canRevertResolved(paths: readonly string[]): boolean {
  const { resolvedConflicts } = useVcs.getState();
  return paths.length > 0 && paths.every((path) => resolvedConflicts.has(stripSlash(path)));
}

export async function revertResolved(paths: string[]) {
  if (!canRevertResolved(paths)) return;
  const count = paths.length;
  const name = baseName(paths[0]!);
  const message = count === 1 ? tx`Revert the resolution of ${name}?` : tx`Revert resolutions for ${count} files?`;
  if (!(await confirmDialog({ title: "Revert Resolved Files", message, okLabel: "Revert", danger: true }))) return;
  await saveAll();
  await runOp(tx("Reverting resolved conflicts"), () => call(commands.vcsRevertResolved(paths)), {
    success: tx("Resolved conflicts reopened"),
  });
}

/** Accept Yours / Accept Theirs for whole conflicted files. */
export async function acceptConflictSide(files: readonly string[], side: ConflictSide): Promise<boolean> {
  if (!files.length) return false;
  const paths = files.map(stripSlash);
  const count = paths.length;
  const path = paths[0]!;
  const title =
    side === "ours"
      ? count === 1
        ? tx`Accept yours for ${baseName(path)}`
        : tx`Accept yours for ${count} files`
      : count === 1
        ? tx`Accept theirs for ${baseName(path)}`
        : tx`Accept theirs for ${count} files`;
  const accepted = await runOp(
    title,
    async () => {
      await saveAll();
      await call(commands.vcsAcceptConflictSide(paths, side));
      markConflictsResolved(paths);
      return true;
    },
    {
      success: mergeTabVisible()
        ? undefined
        : count === 1
          ? tx`${baseName(path)} resolved`
          : tx`${count} files resolved`,
    },
  );
  return accepted === true;
}

/** Resolves the conflict block at the caret of the active editor. */
export function resolveAtCaret(how: Resolution): boolean {
  const ed = activeEditor();
  if (!ed) return false;
  const { view } = ed;
  const blocks = parseConflicts(view.state.doc.toString());
  const block = blockAt(blocks, view.state.selection.main.head);
  if (!block) {
    notifications().notify({ group: "vcs", level: "info", title: "The caret is not inside a conflict" });
    return false;
  }
  view.dispatch({
    // During a rebase the user's commit is git's "theirs" section, as in the merge editor.
    changes: { from: block.from, to: block.to, insert: resolutionText(block, how, inProgress() === "rebase") },
    userEvent: "input.resolve",
    scrollIntoView: true,
  });
  return true;
}

/** Moves the caret to the next conflict marker in the active editor. */
export function gotoConflict(dir: 1 | -1): boolean {
  const ed = activeEditor();
  if (!ed) return false;
  const { view } = ed;
  const blocks = parseConflicts(view.state.doc.toString());
  if (!blocks.length) return false;
  const head = view.state.selection.main.head;
  const target =
    dir === 1
      ? (blocks.find((b) => b.from > head) ?? blocks[0]!)
      : ([...blocks].reverse().find((b) => b.to < head) ?? blocks[blocks.length - 1]!);
  view.dispatch({ selection: { anchor: target.from }, scrollIntoView: true });
  view.focus();
  return true;
}
