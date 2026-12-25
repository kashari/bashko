/** The Git menu's tools for undoing, tidying up and investigating. Their dialogs load on first use. */
import { registerActions, type Action } from "@/platform/actions";
import { call, commands } from "@/platform/ipc";
import { tx } from "@/platform/i18n";
import { notifications, toolWindowService } from "@/workbench/contributions";
import { operationRepo } from "./actions";
import { showBisect } from "./bisect";
import { updateBranches } from "./branchOps";
import { commitsArg } from "./historyActions";
import { setLogFilters } from "./logStore";
import { canApplyCommits, commitRepo } from "./multiRoot";
import { useVcs } from "./store";

const VCS = "vcsAvailable";

/** Fetches and fast-forwards every local branch that follows a remote one, in every repository. */
async function updateAllBranches() {
  const { roots } = useVcs.getState();
  const branches = await Promise.all(
    roots.map(async (repo) =>
      (await call(commands.vcsBranches(repo)).catch(() => [])).map((branch) => ({ repo, branch })),
    ),
  );
  const targets = branches.flat().filter(({ branch }) => !branch.remote && branch.upstream);
  if (targets.length) await updateBranches(targets);
  else notifications().notify({ group: "vcs", level: "info", title: tx("No branch follows a remote branch") });
}

function searchCodeHistory() {
  toolWindowService().show("git", true);
  setLogFilters({ code: true });
  // The field appears with the panel.
  requestAnimationFrame(() =>
    document.querySelector<HTMLInputElement>("[data-vcs-log-filters] input, [data-vcs-log-filters] textarea")?.focus(),
  );
}

export function registerUpkeepActions(): () => void {
  const git = (action: Omit<Action, "category" | "when">): Action => ({ category: "Git", when: VCS, ...action });
  return registerActions([
    git({
      id: "vcs.undoOperation",
      title: "Undo Last Git Operation…",
      keywords: ["reflog", "undo merge", "undo rebase", "undo commit"],
      run: async ({ arg }) => (await import("./upkeepDialogs")).showUndoOperation(operationRepo(arg)),
    }),
    git({
      id: "vcs.fixup",
      title: "Fixup Into Earlier Commits…",
      keywords: ["absorb", "autosquash", "amend"],
      run: async ({ arg }) => (await import("./upkeepDialogs")).showFixup(operationRepo(arg)),
    }),
    git({
      id: "vcs.cleanUpBranches",
      title: "Clean Up Branches…",
      keywords: ["delete merged branches", "stale", "prune"],
      run: async ({ arg }) => (await import("./upkeepDialogs")).showBranchCleanup(operationRepo(arg)),
    }),
    git({
      id: "vcs.updateAllBranches",
      title: "Update All Branches",
      keywords: ["fetch", "fast-forward", "pull all"],
      run: updateAllBranches,
    }),
    git({
      id: "vcs.searchCodeHistory",
      title: "Search Code History",
      keywords: ["log -G", "pickaxe", "removed code"],
      run: searchCodeHistory,
    }),
    git({
      id: "vcs.bisect",
      title: "Bisect…",
      keywords: ["find bad commit", "regression"],
      run: ({ arg }) => showBisect(operationRepo(arg)),
    }),
    git({
      id: "vcs.recoverCommits",
      title: "Recover Lost Commits…",
      keywords: ["reflog", "unreachable", "dangling"],
      run: async ({ arg }) => (await import("./investigateDialogs")).showLostCommits(operationRepo(arg)),
    }),
    git({
      id: "vcs.compareRebase",
      title: "Compare Before and After Rebase…",
      keywords: ["range-diff"],
      run: async ({ arg }) => (await import("./investigateDialogs")).showRangeDiff(operationRepo(arg)),
    }),
    {
      id: "vcs.log.cherryPickOnto",
      title: "Cherry-Pick Onto Branch…",
      category: "Git Log",
      when: VCS,
      enabled: ({ arg }) => {
        const commits = commitsArg(arg);
        return canApplyCommits(commits) && new Set(commits.map(commitRepo)).size === 1;
      },
      run: async ({ arg }) => (await import("./upkeepDialogs")).showCherryPickOnto(commitsArg(arg)),
    },
    {
      id: "vcs.log.bisectFrom",
      title: "Bisect From Here…",
      category: "Git Log",
      when: VCS,
      enabled: ({ arg }) => commitsArg(arg).length === 1,
      run: ({ arg }) => showBisect(null, commitsArg(arg)[0]),
    },
  ]);
}
