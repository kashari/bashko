/**
 * Keeps merge tabs in step with VCS status: closes those in the background when their
 * repository has nothing left to merge, and lets the merge editor notice a file that was
 * resolved elsewhere while it holds unsaved decisions.
 */
import { maybeEditorService } from "@/workbench/contributions";
import { MERGE_KIND, type MergeData } from "./mergeKind";
import { effectiveKind, stripSlash } from "./model";
import { repoOf, useVcs, type VcsState } from "./store";

const mounted = new Map<string, number>();

/** Tracks a merge tab on screen, which closes by itself once the user has seen the result. */
export function trackMountedMergeTab(key: string): () => void {
  mounted.set(key, (mounted.get(key) ?? 0) + 1);
  return () => {
    const next = (mounted.get(key) ?? 1) - 1;
    if (next > 0) mounted.set(key, next);
    else mounted.delete(key);
  };
}

/** Whether the user is looking at a merge tab, which says all a conflict notice would. */
export const mergeTabVisible = () => mounted.size > 0;

type VcsConflictState = "conflicted" | "resolved" | "unknown";

/**
 * Returns whether VCS status is loaded for `path`'s active repository and reports
 * `path` as conflicted, resolved, or unknown (before status loads or when the
 * repository is unavailable, so transient states never falsely change a merge tab).
 */
export function conflictStateInVcs(
  state: Pick<VcsState, "available" | "statusLoaded" | "roots" | "byPath">,
  path: string,
): VcsConflictState {
  if (!state.available || !state.statusLoaded) return "unknown";
  const norm = stripSlash(path);
  if (!repoOf(norm, state.roots)) return "unknown";
  const file = state.byPath.get(norm);
  return file && effectiveKind(file) === "conflicted" ? "conflicted" : "resolved";
}

/** Closes merge tabs in the background once their repository has no conflict and no operation left. */
export function installMergeTabSync(): () => void {
  const closing = new Set<string>();
  const sync = (state: VcsState) => {
    if (!state.available || !state.statusLoaded) return;
    const editor = maybeEditorService();
    if (!editor?.openTabs || !editor.closeInput) return;
    for (const tab of editor.openTabs()) {
      if (tab.input.kind !== MERGE_KIND) continue;
      const { key } = tab.input;
      if (mounted.has(key) || closing.has(key)) continue;
      const { repo } = tab.input.data as MergeData;
      const busy =
        !state.roots.includes(repo) ||
        !!state.operations[repo] ||
        state.status.some((file) => effectiveKind(file) === "conflicted" && repoOf(file.path, state.roots) === repo);
      if (busy) continue;
      closing.add(key);
      void Promise.resolve(editor.closeInput(key)).finally(() => closing.delete(key));
    }
  };
  sync(useVcs.getState());
  return useVcs.subscribe((next, prev) => {
    if (
      next.byPath !== prev.byPath ||
      next.roots !== prev.roots ||
      next.operations !== prev.operations ||
      next.statusLoaded !== prev.statusLoaded ||
      next.available !== prev.available
    ) {
      sync(next);
    }
  });
}
