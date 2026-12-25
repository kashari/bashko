/** Commands target the merge editor that opened a toolbar menu or Find Action. */
import { registerActions, type Action } from "@/platform/actions";
import { setContext } from "@/platform/context";

const COMMANDS = [
  ["applyLeft", "Apply Non-Conflicting Changes from the Left Side", "diff-apply-left"],
  ["applyAll", "Apply All Non-Conflicting Changes", "diff-apply-all"],
  ["applyRight", "Apply Non-Conflicting Changes from the Right Side", "diff-apply-right"],
  ["resolveSimple", "Resolve Simple Conflicts", "diff-magic-toolbar"],
  ["revert", "Revert Conflict Resolution", "diff-revert"],
  ["takeYours", "Take Yours"],
  ["takeTheirs", "Take Theirs"],
  ["takeBoth", "Take Both, Yours First"],
  ["takeBothReversed", "Take Both, Theirs First"],
  ["takeOriginal", "Take the Original"],
  ["editResult", "Edit the Result"],
  ["reopen", "Reopen Conflict", "undo"],
  ["undo", "Undo Decision", "undo"],
  ["acceptYours", "Accept Yours for the Whole File"],
  ["acceptTheirs", "Accept Theirs for the Whole File"],
  ["apply", "Save and Next File"],
  ["applyUndecided", "Save with Undecided Changes…"],
  ["original", "Show the Original Text"],
  ["inline", "Single Column View"],
  ["remember", "Remember Resolutions"],
  ["reload", "Reload from Disk", "refresh"],
  ["more", "More Merge Actions", "more"],
  ["autoApply", "Automatically Apply Non-Conflicting Changes"],
  ["resolveImportConflicts", "Resolve Conflicts in Import Statements"],
  ["compareYoursResult", "Yours and Result"],
  ["compareResultTheirs", "Result and Theirs"],
  ["compareYoursTheirs", "Yours and Theirs"],
  ["compareBaseYours", "Base and Yours"],
  ["compareBaseResult", "Base and Result"],
  ["compareBaseTheirs", "Base and Theirs"],
  ["accept", "Accept"],
  ["resolveUsingYours", "Resolve Using Yours"],
  ["resolveUsingTheirs", "Resolve Using Theirs"],
  ["ignore", "Ignore", "diff-remove"],
  ["resolveAutomatically", "Resolve Automatically", "diff-magic"],
  ["annotate", "Annotate with Git Blame", "changelist"],
  ["cut", "Cut"],
  ["copy", "Copy", "copy"],
  ["paste", "Paste"],
  ["selectAll", "Select All"],
  ["change", "Resolve Merge Change"],
] as const;

export type MergeCommand = (typeof COMMANDS)[number][0];

export interface MergeActionHost {
  enabled(command: MergeCommand): boolean;
  run(command: MergeCommand, arg?: unknown): void | Promise<void>;
  /** The state of the commands that switch something on and off. */
  toggled(command: MergeCommand): boolean;
}

const TOGGLES: readonly MergeCommand[] = ["autoApply", "resolveImportConflicts", "original", "inline", "remember"];
/** Their shortcuts would otherwise reach a tool window (Alt+1 is the Project view). */
const OWN_KEYS: readonly MergeCommand[] = ["takeYours", "takeTheirs", "takeBoth", "takeBothReversed", "takeOriginal"];

let focused: MergeActionHost | null = null;

export function setFocusedMergeEditor(host: MergeActionHost | null) {
  focused = host;
  setContext("mergeEditorFocus", !!host);
  for (const [command] of COMMANDS) setContext(`merge.${command}`, host?.enabled(command) ?? false);
}

export function refreshMergeActions(host: MergeActionHost) {
  if (focused === host) setFocusedMergeEditor(host);
}

export function clearFocusedMergeEditor(host: MergeActionHost) {
  if (focused === host) setFocusedMergeEditor(null);
}

export function registerMergeActions(): () => void {
  return registerActions(
    COMMANDS.map(([command, title, icon]): Action => ({
      id: `merge.${command}`,
      title,
      icon,
      category: "Merge",
      when: `mergeEditorFocus && merge.${command}`,
      visibleWhen:
        command === "resolveImportConflicts" ? "mergeEditorFocus && merge.resolveImportConflicts" : undefined,
      keywords: ["merge", "conflict"],
      hidden: command === "change",
      keyWhen: OWN_KEYS.includes(command) ? "mergeEditorFocus" : undefined,
      toggled: TOGGLES.includes(command) ? () => focused?.toggled(command) ?? false : undefined,
      run: ({ arg }) => focused?.run(command, arg),
    })),
  );
}
