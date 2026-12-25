/** A `git bisect` in progress: the question it asks, and the marks on its commits in the log. */
import { create } from "zustand";
import type { BisectMark, BisectState, Commit } from "@/bindings";
import { call, commands } from "@/platform/ipc";
import { tx } from "@/platform/i18n";
import { notifications } from "@/workbench/contributions";
import { revealCommit } from "./logStore";
import { commitRepo } from "./multiRoot";
import { runOp, saveAll } from "./ops";
import { currentRepoRoot, useVcs, type VcsState } from "./store";
import styles from "./Upkeep.module.css";

const BISECT = "vcs.bisect";

/** Bisects in progress, by repository: the log marks their commits. */
export const useBisects = create<{ states: Readonly<Record<string, BisectState>> }>(() => ({ states: {} }));

type BisectRole = "good" | "bad" | "skipped" | "testing" | "culprit";

export function bisectRole(state: BisectState | undefined, commit: string): BisectRole | null {
  if (!state) return null;
  if (state.culprit?.commit === commit) return "culprit";
  if (state.bad === commit) return "bad";
  if (state.good.includes(commit)) return "good";
  if (state.skipped.includes(commit)) return "skipped";
  return state.current?.commit === commit ? "testing" : null;
}

const roleLabel: Record<BisectRole, () => string> = {
  good: () => tx("good"),
  bad: () => tx("bad"),
  skipped: () => tx("skipped"),
  testing: () => tx("testing"),
  culprit: () => tx("first bad commit"),
};

/** What a commit is in the bisect of its repository, shown in the log. */
export function BisectTag({ repo, commit }: { repo: string; commit: string }) {
  const role = useBisects((s) => bisectRole(s.states[repo], commit));
  return (
    role && (
      <span className={styles.bisect} data-role={role}>
        {roleLabel[role]()}
      </span>
    )
  );
}

async function mark(repo: string, value: BisectMark) {
  await saveAll();
  await runOp(tx("Bisect"), () => call(commands.vcsBisectMark(repo, value)));
}

async function stop(repo: string) {
  await saveAll();
  await runOp(tx("Stop Bisect"), () => call(commands.vcsBisectReset(repo)));
}

/** Says which commit is being tested, with the answers as buttons, until the bisect ends. */
function announce(repo: string, state: BisectState) {
  const { culprit, current, steps } = state;
  const notify = notifications().notify;
  if (culprit) {
    notify({
      group: "vcs",
      level: "info",
      key: BISECT,
      sticky: true,
      userInitiated: true,
      title: tx("Found the first bad commit"),
      body: `${culprit.short} ${culprit.subject}`,
      actions: [
        {
          label: "Show Commit",
          run: () => {
            void revealCommit(culprit.commit, repo);
          },
        },
        { label: "Finish", run: () => void stop(repo) },
      ],
    });
    return;
  }
  if (!current) return;
  notify({
    group: "vcs",
    level: "info",
    key: BISECT,
    sticky: true,
    userInitiated: true,
    title:
      steps === null || steps === 0
        ? tx("Bisect: last test")
        : steps === 1
          ? tx("Bisect: about 1 more test after this")
          : tx`Bisect: about ${steps} more tests after this`,
    body: tx`Does ${`${current.short} “${current.subject}”`} have the problem?`,
    actions: [
      { label: "Good", run: () => void mark(repo, "good") },
      { label: "Bad", run: () => void mark(repo, "bad") },
      { label: "Skip", run: () => void mark(repo, "skip") },
      { label: "Stop", run: () => void stop(repo) },
    ],
  });
}

/** Follows bisects, also those started or answered in a terminal. */
export function installBisect(): () => void {
  let seen = "";
  let live = true;
  const sync = async ({ roots, operations }: VcsState) => {
    const busy = roots.filter((root) => operations[root] === "bisect");
    const found = await Promise.all(
      busy.map(async (root) => [root, await call(commands.vcsBisectState(root)).catch(() => null)] as const),
    );
    const states: Record<string, BisectState> = {};
    for (const [root, state] of found) if (state) states[root] = state;
    const key = JSON.stringify(states);
    if (!live || key === seen) return;
    seen = key;
    useBisects.setState({ states });
    const [first] = Object.entries(states);
    if (first) announce(...first);
    else notifications().expire?.(BISECT);
  };
  const stopFollowing = useVcs.subscribe((state, previous) => {
    if (state.version !== previous.version || state.operations !== previous.operations) void sync(state);
  });
  void sync(useVcs.getState());
  return () => {
    live = false;
    stopFollowing();
  };
}

/** Starts a bisect, or shows the question of the one in progress again. */
export function showBisect(repo?: string | null, good?: Commit) {
  const root = repo ?? (good && commitRepo(good)) ?? currentRepoRoot();
  const running = root ? useBisects.getState().states[root] : undefined;
  if (root && running) announce(root, running);
  else void import("./investigateDialogs").then((dialogs) => dialogs.showBisectStart(root, good?.id ?? ""));
}
