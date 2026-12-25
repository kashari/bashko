/** Action-backed context menus and drop-downs of the merge editor. */
import type { EditorView } from "@codemirror/view";
import { showContextMenu, type MenuItem } from "@/ui";
import type { MergeSide } from "./mergeModel";

type MenuPosition = { clientX: number; clientY: number };

function selectUnderPointer(view: EditorView, e: React.MouseEvent) {
  const at = view.posAtCoords({ x: e.clientX, y: e.clientY });
  const picked = view.state.selection.main;
  if (at !== null && (at < picked.from || at > picked.to)) view.dispatch({ selection: { anchor: at } });
  view.focus();
}

export function showResultMenu(e: React.MouseEvent, view: EditorView) {
  e.preventDefault();
  selectUnderPointer(view, e);
  showContextMenu(e.nativeEvent, [
    { kind: "action", action: "merge.takeYours" },
    { kind: "action", action: "merge.takeTheirs" },
    { kind: "action", action: "merge.takeBoth" },
    { kind: "action", action: "merge.takeBothReversed" },
    { kind: "action", action: "merge.takeOriginal" },
    { kind: "action", action: "merge.resolveAutomatically" },
    { kind: "action", action: "merge.reopen" },
    { kind: "separator" },
    { kind: "action", action: "merge.cut" },
    { kind: "action", action: "merge.copy" },
    { kind: "action", action: "merge.paste" },
    { kind: "action", action: "merge.selectAll" },
    { kind: "separator" },
    { kind: "action", action: "editor.toggleSoftWrap" },
  ]);
}

export function showSideMenu(e: React.MouseEvent, view: EditorView, which: MergeSide) {
  e.preventDefault();
  selectUnderPointer(view, e);
  showContextMenu(e.nativeEvent, [
    { kind: "action", action: "merge.accept" },
    { kind: "action", action: which === "left" ? "merge.resolveUsingYours" : "merge.resolveUsingTheirs" },
    { kind: "action", action: "merge.ignore" },
    { kind: "separator" },
    { kind: "action", action: "merge.annotate" },
    { kind: "action", action: "editor.toggleSoftWrap" },
  ]);
}

export const COMPARISONS = {
  compareYoursResult: ["yours", "result"],
  compareResultTheirs: ["result", "theirs"],
  compareYoursTheirs: ["yours", "theirs"],
  compareBaseYours: ["base", "yours"],
  compareBaseResult: ["base", "result"],
  compareBaseTheirs: ["base", "theirs"],
} as const;

/** Everything the merge editor can do that isn't a decision about one conflict. */
export function showMoreMenu(at: MenuPosition, wrap: { softWrap: boolean; toggleSoftWrap: () => void }) {
  const compare: MenuItem[] = Object.keys(COMPARISONS).map((command) => ({
    kind: "action",
    action: `merge.${command}`,
  }));
  compare.splice(3, 0, { kind: "separator" });
  showContextMenu(at, [
    { kind: "action", action: "merge.applyUndecided" },
    { kind: "action", action: "merge.acceptYours" },
    { kind: "action", action: "merge.acceptTheirs" },
    { kind: "separator" },
    { kind: "action", action: "merge.resolveSimple" },
    { kind: "action", action: "merge.applyAll" },
    { kind: "action", action: "merge.applyLeft" },
    { kind: "action", action: "merge.applyRight" },
    { kind: "action", action: "merge.revert" },
    { kind: "separator" },
    { id: "compare", label: "Compare", submenu: compare },
    { kind: "action", action: "merge.original" },
    { kind: "action", action: "merge.inline" },
    { id: "softWrap", label: "Use Soft Wraps", checked: wrap.softWrap, run: wrap.toggleSoftWrap },
    { kind: "separator" },
    { kind: "action", action: "merge.autoApply" },
    { kind: "action", action: "merge.resolveImportConflicts" },
    { kind: "action", action: "merge.remember" },
    { kind: "separator" },
    { kind: "action", action: "merge.reload" },
  ]);
}
