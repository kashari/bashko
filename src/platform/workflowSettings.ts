/**
 * Version Control, Build/Execution/Deployment and Tools settings as features
 * consume them: every field present and in range (mirrors
 * `ide-core::workflow_settings` defaults). Normalisation never throws.
 */
import type {
  EmptyCherryPickAction,
  FetchTagsMode,
  GitAnnotateMovement,
  GitSaveChangesPolicy,
  StashDiffTarget,
} from "@/bindings";
import { call, commands } from "./ipc";
import { useProject } from "./project";

export type UpdateMethod = "merge" | "rebase";
type IncomingCheck = "auto" | "always" | "check" | "never";
type VcsConfirm = "ask" | "silently" | "never";
type PatchCreated = "ask" | "no" | "reveal";
export interface IssueLinkValid {
  pattern: string;
  link: string;
}

export interface GitSettingsValid {
  /** Git integration on; off, no repository is found, no git runs and the Git UI is hidden. */
  enabled: boolean;
  annotate: { ignoreWhitespace: boolean; movement: GitAnnotateMovement };
  inlineBlame: boolean;
  inlineBlameClickable: boolean;
  showBranchInProjectView: boolean;
  /** Also show incoming/outgoing commit counts and the working-tree marker beside the branch. */
  showSyncDetailsInProjectView: boolean;
  syncBranchOperations: boolean;
  executable: string;
  cloneSubmodules: boolean;
  updateMethod: UpdateMethod;
  saveChangesPolicy: GitSaveChangesPolicy;
  autoUpdateOnPushRejected: boolean;
  warnCrlf: boolean;
  warnDetachedHead: boolean;
  incomingCheck: IncomingCheck;
  /** Minutes between background checks for incoming commits. */
  incomingCheckInterval: number;
  fetchTagsMode: FetchTagsMode;
  protectedBranches: string;
  signOff: boolean;
  addCherryPickOrigin: boolean;
  emptyCherryPick: EmptyCherryPickAction;
  warnLargeFiles: boolean;
  largeFileMb: number;
  warnBadFileNames: boolean;
  showPushDialog: boolean;
  pushDialogOnlyProtected: boolean;
  combineStashAndShelf: boolean;
  stashDiffTarget: StashDiffTarget;
  stagingArea: boolean;
  cliStatus: boolean;
}

export interface CommitSettingsValid {
  nonModal: boolean;
  includeChangesByDefault: boolean;
  commitAllWhenNothingStaged: boolean;
  clearInitialMessage: boolean;
  analyzeCode: boolean;
  postponeSlowChecks: boolean;
  checkTodo: boolean;
  blankLineAfterSubject: boolean;
  limitSubject: boolean;
  subjectLimit: number;
  limitBody: boolean;
  bodyLimit: number;
  showRightMargin: boolean;
  wrapAtMargin: boolean;
  /** Double-click opens the diff (`true`), the source file (`false`), or follows the interface (`null`). */
  doubleClickOpensDiff: boolean | null;
}

interface VcsSettingsValid {
  showDirtyDirectories: boolean;
  createChangelistsAutomatically: boolean;
  /** Off: diffs the user opens show in a separate window. */
  diffAsEditorTab: boolean;
  limitHistory: boolean;
  historyLimit: number;
  git: GitSettingsValid;
  commit: CommitSettingsValid;
  confirmation: {
    onCreate: VcsConfirm;
    onDelete: VcsConfirm;
    showUpdateOptions: boolean;
    confirmDropCommits: boolean;
    onPatchCreated: PatchCreated;
  };
  shelf: { removeApplied: boolean };
  issueNavigation: IssueLinkValid[];
  /** Directory Mappings: repository roots excluded from / added to the detected ones. */
  mappings: { excluded: string[]; added: string[] };
}

/** Tools › External Diff Tools: the program Show Diff in External Tool starts. */
interface ExternalDiffValid {
  enabled: boolean;
  path: string;
  /** `%1` the left file, `%2` the right file, `%3` the title. */
  parameters: string;
}

export interface WorkflowSettings {
  vcs: VcsSettingsValid;
  externalDiff: ExternalDiffValid;
}

export const WORKFLOW_LIMITS = {
  historyLimit: { min: 10, max: 100_000 },
  messageLimit: { min: 20, max: 500 },
  largeFileMb: { min: 1, max: 100_000 },
  incomingCheckInterval: { min: 1, max: 1440 },
} as const;

export const DEFAULT_WORKFLOW: WorkflowSettings = {
  vcs: {
    // IDEA's VcsConfiguration.SHOW_DIRTY_RECURSIVELY is off by default.
    showDirtyDirectories: false,
    createChangelistsAutomatically: false,
    diffAsEditorTab: true,
    limitHistory: true,
    historyLimit: 1000,
    git: {
      enabled: true,
      annotate: { ignoreWhitespace: true, movement: "none" },
      inlineBlame: false,
      inlineBlameClickable: true,
      showBranchInProjectView: true,
      showSyncDetailsInProjectView: false,
      syncBranchOperations: true,
      executable: "",
      cloneSubmodules: true,
      updateMethod: "merge",
      saveChangesPolicy: "shelve",
      autoUpdateOnPushRejected: false,
      warnCrlf: true,
      warnDetachedHead: true,
      incomingCheck: "auto",
      incomingCheckInterval: 15,
      fetchTagsMode: "auto",
      protectedBranches: "master; main",
      signOff: false,
      addCherryPickOrigin: true,
      emptyCherryPick: "skip",
      warnLargeFiles: true,
      largeFileMb: 50,
      warnBadFileNames: true,
      showPushDialog: true,
      pushDialogOnlyProtected: false,
      combineStashAndShelf: false,
      stashDiffTarget: "local",
      stagingArea: false,
      cliStatus: false,
    },
    commit: {
      nonModal: true,
      includeChangesByDefault: true,
      commitAllWhenNothingStaged: true,
      clearInitialMessage: false,
      analyzeCode: false,
      postponeSlowChecks: true,
      checkTodo: true,
      blankLineAfterSubject: true,
      limitSubject: true,
      subjectLimit: 72,
      limitBody: false,
      bodyLimit: 72,
      showRightMargin: true,
      wrapAtMargin: false,
      doubleClickOpensDiff: null,
    },
    confirmation: {
      onCreate: "ask",
      onDelete: "ask",
      showUpdateOptions: true,
      confirmDropCommits: true,
      onPatchCreated: "ask",
    },
    shelf: { removeApplied: false },
    issueNavigation: [],
    mappings: { excluded: [], added: [] },
  },
  externalDiff: { enabled: false, path: "", parameters: "%1 %2 %3" },
};

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === "object" && !Array.isArray(v) ? (v as Obj) : {});
const bool = (v: unknown, d: boolean) => (typeof v === "boolean" ? v : d);
/** A boolean the user may leave unset. */
const tri = (v: unknown): boolean | null => (typeof v === "boolean" ? v : null);
const text = (v: unknown, d: string) => (typeof v === "string" ? v : d);
const oneOf = <T extends string>(v: unknown, allowed: readonly T[], d: T): T =>
  typeof v === "string" && (allowed as readonly string[]).includes(v) ? (v as T) : d;
const num = (v: unknown, d: number, { min, max }: { min: number; max: number }, int = false) => {
  if (typeof v !== "number" || !Number.isFinite(v)) return d;
  const n = Math.min(max, Math.max(min, v));
  return int ? Math.round(n) : n;
};
const strings = (v: unknown, d: readonly string[]) =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && !!x.trim()) : [...d];

export function validateVcs(raw: unknown): VcsSettingsValid {
  const d = DEFAULT_WORKFLOW.vcs;
  const v = obj(raw);
  const g = obj(v.git);
  const annotate = obj(g.annotate);
  const c = obj(v.commit);
  const conf = obj(v.confirmation);
  const L = WORKFLOW_LIMITS;
  const confirm = ["ask", "silently", "never"] as const;
  return {
    showDirtyDirectories: bool(v.showDirtyDirectories, d.showDirtyDirectories),
    createChangelistsAutomatically: bool(v.createChangelistsAutomatically, d.createChangelistsAutomatically),
    diffAsEditorTab: bool(v.diffAsEditorTab, d.diffAsEditorTab),
    limitHistory: bool(v.limitHistory, d.limitHistory),
    historyLimit: num(v.historyLimit, d.historyLimit, L.historyLimit, true),
    git: {
      enabled: bool(g.enabled, d.git.enabled),
      annotate: {
        ignoreWhitespace: bool(annotate.ignoreWhitespace, d.git.annotate.ignoreWhitespace),
        movement: oneOf(annotate.movement, ["none", "withinFile", "acrossFiles"], d.git.annotate.movement),
      },
      inlineBlame: bool(g.inlineBlame, d.git.inlineBlame),
      inlineBlameClickable: bool(g.inlineBlameClickable, d.git.inlineBlameClickable),
      showBranchInProjectView: bool(g.showBranchInProjectView, d.git.showBranchInProjectView),
      showSyncDetailsInProjectView: bool(g.showSyncDetailsInProjectView, d.git.showSyncDetailsInProjectView),
      syncBranchOperations: bool(g.syncBranchOperations, d.git.syncBranchOperations),
      executable: text(g.executable, d.git.executable).trim(),
      cloneSubmodules: bool(g.cloneSubmodules, d.git.cloneSubmodules),
      updateMethod: oneOf(g.updateMethod, ["merge", "rebase"] as const, d.git.updateMethod),
      saveChangesPolicy: oneOf(g.saveChangesPolicy, ["shelve", "stash"] as const, d.git.saveChangesPolicy),
      autoUpdateOnPushRejected: bool(g.autoUpdateOnPushRejected, d.git.autoUpdateOnPushRejected),
      warnCrlf: bool(g.warnCrlf, d.git.warnCrlf),
      warnDetachedHead: bool(g.warnDetachedHead, d.git.warnDetachedHead),
      incomingCheck: oneOf(g.incomingCheck, ["auto", "always", "check", "never"] as const, d.git.incomingCheck),
      incomingCheckInterval: num(g.incomingCheckInterval, d.git.incomingCheckInterval, L.incomingCheckInterval, true),
      fetchTagsMode: oneOf(g.fetchTagsMode, ["auto", "sync", "always", "never"] as const, d.git.fetchTagsMode),
      protectedBranches: text(g.protectedBranches, d.git.protectedBranches),
      signOff: bool(g.signOff, d.git.signOff),
      addCherryPickOrigin: bool(g.addCherryPickOrigin, d.git.addCherryPickOrigin),
      emptyCherryPick: oneOf(g.emptyCherryPick, ["skip", "createEmpty"] as const, d.git.emptyCherryPick),
      warnLargeFiles: bool(g.warnLargeFiles, d.git.warnLargeFiles),
      largeFileMb: num(g.largeFileMb, d.git.largeFileMb, L.largeFileMb, true),
      warnBadFileNames: bool(g.warnBadFileNames, d.git.warnBadFileNames),
      showPushDialog: bool(g.showPushDialog, d.git.showPushDialog),
      pushDialogOnlyProtected: bool(g.pushDialogOnlyProtected, d.git.pushDialogOnlyProtected),
      combineStashAndShelf: bool(g.combineStashAndShelf, d.git.combineStashAndShelf),
      stashDiffTarget: oneOf(g.stashDiffTarget, ["local", "parent"] as const, d.git.stashDiffTarget),
      stagingArea: bool(g.stagingArea, d.git.stagingArea),
      cliStatus: bool(g.cliStatus, d.git.cliStatus),
    },
    commit: {
      nonModal: bool(c.nonModal, d.commit.nonModal),
      includeChangesByDefault: bool(c.includeChangesByDefault, d.commit.includeChangesByDefault),
      commitAllWhenNothingStaged: bool(c.commitAllWhenNothingStaged, d.commit.commitAllWhenNothingStaged),
      clearInitialMessage: bool(c.clearInitialMessage, d.commit.clearInitialMessage),
      analyzeCode: bool(c.analyzeCode, d.commit.analyzeCode),
      postponeSlowChecks: bool(c.postponeSlowChecks, d.commit.postponeSlowChecks),
      checkTodo: bool(c.checkTodo, d.commit.checkTodo),
      blankLineAfterSubject: bool(c.blankLineAfterSubject, d.commit.blankLineAfterSubject),
      limitSubject: bool(c.limitSubject, d.commit.limitSubject),
      subjectLimit: num(c.subjectLimit, d.commit.subjectLimit, L.messageLimit, true),
      limitBody: bool(c.limitBody, d.commit.limitBody),
      bodyLimit: num(c.bodyLimit, d.commit.bodyLimit, L.messageLimit, true),
      showRightMargin: bool(c.showRightMargin, d.commit.showRightMargin),
      wrapAtMargin: bool(c.wrapAtMargin, d.commit.wrapAtMargin),
      doubleClickOpensDiff: tri(c.doubleClickOpensDiff),
    },
    confirmation: {
      onCreate: oneOf(conf.onCreate, confirm, d.confirmation.onCreate),
      onDelete: oneOf(conf.onDelete, confirm, d.confirmation.onDelete),
      showUpdateOptions: bool(conf.showUpdateOptions, d.confirmation.showUpdateOptions),
      confirmDropCommits: bool(conf.confirmDropCommits, d.confirmation.confirmDropCommits),
      onPatchCreated: oneOf(conf.onPatchCreated, ["ask", "no", "reveal"] as const, d.confirmation.onPatchCreated),
    },
    shelf: { removeApplied: bool(obj(v.shelf).removeApplied, d.shelf.removeApplied) },
    issueNavigation: Array.isArray(v.issueNavigation)
      ? v.issueNavigation
          .map((x) => obj(x))
          .map((x) => ({ pattern: text(x.pattern, ""), link: text(x.link, "") }))
          .filter((x) => x.pattern.trim())
      : [],
    mappings: {
      excluded: strings(obj(v.mappings).excluded, d.mappings.excluded),
      added: strings(obj(v.mappings).added, d.mappings.added),
    },
  };
}

function validateExternalDiff(raw: unknown): ExternalDiffValid {
  const d = DEFAULT_WORKFLOW.externalDiff;
  const v = obj(raw);
  return {
    enabled: bool(v.enabled, d.enabled),
    path: text(v.path, d.path).trim(),
    parameters: text(v.parameters, d.parameters),
  };
}

export function validateWorkflow(raw: unknown): WorkflowSettings {
  const root = obj(raw);
  return {
    vcs: validateVcs(root.vcs),
    externalDiff: validateExternalDiff(root.externalDiff),
  };
}

// ---------------------------------------------------------------------------
// Live, normalised view of the effective settings.

let cachedRaw: unknown = Symbol("unset");
let cached: WorkflowSettings = DEFAULT_WORKFLOW;

/** Normalised settings of the open project (defaults without one). Cached per settings object. */
export function workflowSettings(): WorkflowSettings {
  const raw = useProject.getState().settings;
  if (raw !== cachedRaw) {
    cachedRaw = raw;
    cached = validateWorkflow(raw);
  }
  return cached;
}

/**
 * Settings › Version Control › Confirmation › Open diff as editor tab, written by the diff
 * viewer's settings menu. Writes the global client layer and updates a conflicting project override
 * so the choice takes effect at once across the main and diff windows.
 */
export async function setDiffAsEditorTab(asEditorTab: boolean): Promise<void> {
  let settings = await call(commands.settingsSet("global", "vcs.diffAsEditorTab", JSON.stringify(asEditorTab)));
  if (validateWorkflow(settings).vcs.diffAsEditorTab !== asEditorTab) {
    settings = await call(commands.settingsSet("project", "vcs.diffAsEditorTab", JSON.stringify(asEditorTab)));
  }
  useProject.setState({ settings });
}

/** React hook over one section, e.g. `useWorkflowSettings((s) => s.terminal)`. */
export function useWorkflowSettings<T>(select: (s: WorkflowSettings) => T): T {
  return useProject((p) => {
    if (p.settings !== cachedRaw) {
      cachedRaw = p.settings;
      cached = validateWorkflow(p.settings);
    }
    return select(cached);
  });
}

/**
 * Main menu entries (submenu and action ids) left out while Settings › Git › Enable Git integration
 * is off.
 */
export function hiddenMenuEntries(settings: WorkflowSettings = workflowSettings()): string[] {
  if (settings.vcs.git.enabled) return [];
  return ["git", "vcs.cloneProject"];
}

/** Calls `listener` whenever a section changes (deep-compared by JSON), not initially. */
export function onWorkflowSettingsChange<T>(
  select: (s: WorkflowSettings) => T,
  listener: (value: T, prev: T) => void,
): () => void {
  let prev = select(workflowSettings());
  let prevJson = JSON.stringify(prev);
  return useProject.subscribe((s, old) => {
    if (s.settings === old.settings) return;
    const next = select(workflowSettings());
    const json = JSON.stringify(next);
    if (json === prevJson) return;
    const before = prev;
    prev = next;
    prevJson = json;
    listener(next, before);
  });
}
