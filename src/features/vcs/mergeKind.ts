/** The merge tab's input, one per repository; kept apart from the tab so opening one does not load it. */
import { create } from "zustand";
import type { EditorInput } from "@/workbench/contributions";

export const MERGE_KIND = "merge";

export interface MergeData {
  repo: string;
}

export function mergeInput(repo: string): EditorInput {
  return { kind: MERGE_KIND, key: `merge:${repo}`, data: { repo } satisfies MergeData };
}

interface MergeTabs {
  /** The file each repository's merge tab shows, by repository; the tab picks one when there is none. */
  selected: Readonly<Record<string, string | undefined>>;
  /** The repository whose tab the user just asked for: it takes the focus, so the number keys work at once. */
  wantsFocus: string | null;
}

export const useMergeTabs = create<MergeTabs>(() => ({ selected: {}, wantsFocus: null }));

export function selectMergeFile(repo: string, path: string | undefined) {
  useMergeTabs.setState((s) => ({ selected: { ...s.selected, [repo]: path } }));
}
