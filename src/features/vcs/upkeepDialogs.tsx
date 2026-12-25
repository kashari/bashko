/** Undo Last Git Operation, Fixup Into Earlier Commits, Clean Up Branches and Cherry-Pick Onto Branch. */
import { useEffect, useState, type ReactNode } from "react";
import type {
  BranchCleanup,
  BranchOperation,
  Commit,
  DeletedBranch,
  FixupPlan,
  HeadChange,
  ListedCommit,
  StaleBranch,
  UndoPreview,
} from "@/bindings";
import { call, commands } from "@/platform/ipc";
import { tx } from "@/platform/i18n";
import { isProtectedBranch } from "./branches";
import { Checkbox, Dialog, Icon, List, Select, Spinner, type SelectOption } from "@/ui";
import { notifications } from "@/workbench/contributions";
import { openDialog } from "./dialogs";
import { useBranches } from "./gitMenuDialogs";
import { formatTime } from "./model";
import { commitRepo } from "./multiRoot";
import { newestFirst } from "./operations";
import { errorMessage, runOp, saveAll } from "./ops";
import { currentRepoRoot, useVcs } from "./store";
import styles from "./Upkeep.module.css";

const RESULT = "vcs.operation";

function report(title: string, undo?: () => void, level: "info" | "warning" = "info", body?: ReactNode) {
  notifications().notify({
    group: "vcs",
    level,
    key: RESULT,
    title,
    body,
    userInitiated: true,
    actions: undo ? [{ label: "Undo", run: undo }] : [],
  });
}

/** Loads something of `repo` again whenever its state changes; a string is what went wrong. */
export function useLoaded<T>(load: () => Promise<T>, key: string): T | string | null {
  const version = useVcs((state) => state.version);
  const [loaded, setLoaded] = useState<{ key: string; value: T | string } | null>(null);
  useEffect(() => {
    let active = true;
    void load()
      .catch(errorMessage)
      .then((value) => active && setLoaded({ key, value }));
    return () => {
      active = false;
    };
    // oxlint-disable-next-line react-hooks/exhaustive-deps -- `key` names everything `load` depends on
  }, [key, version]);
  return loaded?.key === key ? loaded.value : null;
}

/** What a dialog shows while there is nothing to list yet, or why there never will be. */
export function Waiting({ value, empty }: { value: string | null; empty?: string }) {
  if (value === null && empty === undefined) return <Spinner size={16} />;
  return (
    <div className={styles.empty} role="status">
      {value ?? empty}
    </div>
  );
}

/** Opens a dialog for `repo`, else the selected repository. */
export function forRepo(repo: string | null | undefined, render: (repo: string, close: () => void) => ReactNode) {
  const root = repo ?? currentRepoRoot();
  if (root) openDialog((close) => render(root, close));
}

const commits = (count: number) => (count === 1 ? tx("1 commit") : tx`${count} commits`);

function CommitRow({ commit, end }: { commit: { short: string; subject: string }; end?: ReactNode }) {
  return (
    <span className={styles.row}>
      <span className={styles.hash}>{commit.short}</span>
      <span className={styles.grow} title={commit.subject}>
        {commit.subject}
      </span>
      {end}
    </span>
  );
}

// --- Undo -------------------------------------------------------------------

export const showUndoOperation = (repo?: string | null) =>
  forRepo(repo, (root, close) => <UndoDialog repo={root} onClose={close} />);

/** Moves the branch between two of its tips; without `keepsFiles` the files follow it. */
async function moveBranch(repo: string, from: string, to: string, keepsFiles: boolean, title: string) {
  const branch = useVcs.getState().heads[repo]?.head ?? null;
  const done = await runOp(title, async () => {
    await saveAll();
    if (keepsFiles) await call(commands.vcsTakeBack(repo, to, from));
    else await call(commands.vcsRestoreHead(repo, to, from, branch, null));
    return true;
  });
  return done === true;
}

function UndoDialog({ repo, onClose }: { repo: string; onClose: () => void }) {
  const operations = useLoaded(() => call(commands.vcsLastOperations(repo, 20)), repo);
  const [at, setAt] = useState(0);
  const list: BranchOperation[] = Array.isArray(operations) ? operations : [];
  const chosen = list[at];
  const now = list[0]?.after;
  const loaded = useLoaded(
    async () => (chosen && now ? call(commands.vcsUndoPreview(repo, chosen.before, now)) : null),
    `${chosen?.before}:${now}`,
  );
  const preview: UndoPreview | null = typeof loaded === "object" ? loaded : null;
  // Only commits in between: their changes stay in the files, staged.
  const keepsFiles = list.slice(0, at + 1).every((operation) => operation.keepsFiles);

  const run = async () => {
    if (!chosen || !now) return;
    onClose();
    const { before, what } = chosen;
    if (!(await moveBranch(repo, now, before, keepsFiles, tx("Undo Git Operation")))) return;
    report(tx`Undone: ${what}`, () => {
      void moveBranch(repo, before, now, keepsFiles, tx("Undo Git Operation")).then((done) => {
        if (done) report(tx`Back again: ${what}`);
      });
    });
  };

  return (
    <Dialog
      open
      title="Undo Last Git Operation"
      width={620}
      onClose={onClose}
      buttons={[
        { label: "Undo", role: "default", disabled: !preview, onClick: () => void run() },
        { label: "Cancel", role: "cancel" },
      ]}
    >
      <div className={styles.body}>
        {list.length === 0 ? (
          <Waiting
            value={typeof operations === "string" ? operations : null}
            empty={operations ? tx("Nothing has changed this branch yet.") : undefined}
          />
        ) : (
          <>
            <List
              className={`${styles.list} ${styles.short}`}
              aria-label={tx("Last operations")}
              items={list}
              getKey={(operation, index) => `${index}:${operation.after}`}
              activeIndex={at}
              onActiveChange={setAt}
              renderItem={(operation) => (
                <span className={styles.row}>
                  <span className={styles.grow}>{operation.what}</span>
                  <span className={styles.quiet}>{formatTime(operation.timeMs)}</span>
                </span>
              )}
            />
            {typeof loaded === "string" ? (
              <Waiting value={loaded} />
            ) : preview ? (
              <UndoEffect preview={preview} keepsFiles={keepsFiles} later={at} />
            ) : (
              <Spinner size={14} />
            )}
          </>
        )}
      </div>
    </Dialog>
  );
}

function UndoEffect({ preview, keepsFiles, later }: { preview: UndoPreview; keepsFiles: boolean; later: number }) {
  const { leaving, leavingCount, returning, returningCount, pushed, files } = preview;
  const group = (title: string, listed: ListedCommit[], count: number) =>
    count > 0 && (
      <div>
        <div>{title}</div>
        {listed.slice(0, 5).map((commit) => (
          <CommitRow
            key={commit.commit}
            commit={commit}
            end={commit.pushed && <span className={styles.quiet}>{tx("pushed")}</span>}
          />
        ))}
        {count > 5 && <div className={styles.quiet}>{tx`and ${count - 5} more`}</div>}
      </div>
    );
  return (
    <>
      {later > 0 && (
        <div>
          {later === 1 ? tx("Also undoes the operation after it.") : tx`Also undoes the ${later} operations after it.`}
        </div>
      )}
      {group(tx`${commits(leavingCount)} will leave the branch:`, leaving, leavingCount)}
      {group(tx`${commits(returningCount)} will come back:`, returning, returningCount)}
      <div>
        {keepsFiles
          ? tx("Your files stay as they are. The changes will be staged again.")
          : files === 1
            ? tx("1 file changes. Your local changes are kept.")
            : tx`${files} files change. Your local changes are kept.`}
      </div>
      {pushed > 0 && (
        <div className={styles.warning} role="alert">
          <Icon name="warning" size={14} />
          {pushed === 1
            ? tx("1 of these commits is already pushed. Others may have it.")
            : tx`${pushed} of these commits are already pushed. Others may have them.`}
        </div>
      )}
    </>
  );
}

// --- Fixup ------------------------------------------------------------------

export const showFixup = (repo?: string | null) =>
  forRepo(repo, (root, close) => <FixupDialog repo={root} onClose={close} />);

const LEAVE = "";

function FixupDialog({ repo, onClose }: { repo: string; onClose: () => void }) {
  const loaded = useLoaded(async () => {
    await saveAll();
    return call(commands.vcsFixupPlan(repo));
  }, repo);
  const plan = loaded && typeof loaded === "object" ? loaded : null;
  const ready = plan && plan.commits.length > 0 && plan.changes.length > 0;
  return ready ? (
    // The choices belong to one plan: what is staged can change behind the dialog.
    <FixupChoices key={`${plan.head}:${plan.staged}`} repo={repo} plan={plan} onClose={onClose} />
  ) : (
    <Dialog
      open
      title="Fixup Into Earlier Commits"
      width={620}
      onClose={onClose}
      buttons={[{ label: "Close", role: "cancel" }]}
    >
      <div className={styles.body}>
        <Waiting
          value={typeof loaded === "string" ? loaded : null}
          empty={
            !plan
              ? undefined
              : plan.commits.length === 0
                ? tx("Every commit of this branch is already pushed, so there is none to change.")
                : tx("Nothing is staged. Stage the changes that belong to earlier commits first.")
          }
        />
      </div>
    </Dialog>
  );
}

function FixupChoices({ repo, plan, onClose }: { repo: string; plan: FixupPlan; onClose: () => void }) {
  const [targets, setTargets] = useState(() => plan.changes.map((change) => change.suggested));
  const options: SelectOption[] = [
    { value: LEAVE, label: tx("Leave staged") },
    ...plan.commits.map((commit) => ({
      value: commit.commit,
      label: commit.subject,
      detail: commit.short,
      verbatim: true,
    })),
  ];
  const chosen = targets.filter(Boolean).length;
  const into = new Set(targets.filter(Boolean)).size;

  const undo = async ({ before, after }: HeadChange) => {
    if (await moveBranch(repo, after, before, true, tx("Undo Fixup"))) report(tx("Fixup undone"));
  };
  const run = async () => {
    onClose();
    const change = await runOp(tx("Fixup"), () => call(commands.vcsFixup(repo, plan.head, plan.staged, targets)));
    if (change) report(into === 1 ? tx("1 commit changed") : tx`${into} commits changed`, () => void undo(change));
  };

  return (
    <Dialog
      open
      title="Fixup Into Earlier Commits"
      width={760}
      resizable="both"
      onClose={onClose}
      buttons={[
        { label: "Fixup", role: "default", disabled: chosen === 0, onClick: () => void run() },
        { label: "Cancel", role: "cancel" },
      ]}
    >
      <div className={styles.body}>
        <div>
          {tx("Each staged change goes into a commit that is not pushed yet. The suggestion wrote those lines last.")}
        </div>
        <ul className={styles.changes} aria-label={tx("Staged changes")}>
          {plan.changes.map((change, index) => (
            // oxlint-disable-next-line react/no-array-index-key -- a plan's changes never move
            <li key={index} className={styles.change}>
              <span className={styles.row}>
                <span className={styles.name} title={change.path}>
                  {change.path}
                </span>
                {change.line !== null && <span className={styles.quiet}>{tx`line ${change.line}`}</span>}
              </span>
              <Select
                searchable
                aria-label={tx`Commit for ${change.path}`}
                value={targets[index] ?? LEAVE}
                options={options}
                onChange={(value) => setTargets(targets.map((old, i) => (i === index ? value || null : old)))}
              />
              {change.preview.length > 0 && <DiffLines lines={change.preview} more={change.moreLines} />}
            </li>
          ))}
        </ul>
        <div role="status">
          {chosen === 0
            ? tx("Choose a commit for at least one change.")
            : into === 1
              ? tx("1 commit will be rewritten, with those after it. Your files stay as they are.")
              : tx`${into} commits will be rewritten, with those after them. Your files stay as they are.`}
        </div>
      </div>
    </Dialog>
  );
}

export function DiffLines({ lines, more = 0 }: { lines: readonly string[]; more?: number }) {
  return (
    <div className={styles.code}>
      {lines.map((line, index) => (
        // oxlint-disable-next-line react/no-array-index-key -- fixed text
        <div key={index} data-sign={line[0]}>
          {line || " "}
        </div>
      ))}
      {more > 0 && <div className={styles.quiet}>{more === 1 ? tx("1 more line") : tx`${more} more lines`}</div>}
    </div>
  );
}

// --- Clean up branches ------------------------------------------------------

export const showBranchCleanup = (repo?: string | null) =>
  forRepo(repo, (root, close) => <CleanupDialog repo={root} onClose={close} />);

function whyStale(branch: StaleBranch, base: string): string {
  switch (branch.reason) {
    case "merged":
      return tx`merged into ${base}`;
    case "mergedLocally":
      return tx`merged into your local ${base.slice(base.indexOf("/") + 1)}, not pushed yet`;
    case "contained":
      return tx`changes are in ${base}`;
    default:
      return branch.unmerged === 1
        ? tx("deleted on the remote, 1 commit only here")
        : tx`deleted on the remote, ${branch.unmerged} commits only here`;
  }
}

function whyLocked(branch: StaleBranch): string {
  switch (branch.locked) {
    case "current":
      return tx("checked out");
    case "main":
      return tx("main branch");
    case "worktree":
      return tx("used by a worktree");
    default:
      return tx("protected in Settings");
  }
}

function CleanupDialog({ repo, onClose }: { repo: string; onClose: () => void }) {
  const loaded = useLoaded(() => call(commands.vcsStaleBranches(repo)), repo);
  const cleanup: BranchCleanup | null = loaded && typeof loaded === "object" ? loaded : null;
  // Merged branches are ticked; one with commits that exist nowhere else is not.
  const [changed, setChanged] = useState<ReadonlyMap<string, boolean>>(new Map());
  const locked = (branch: StaleBranch) => branch.locked || isProtectedBranch(branch.name);
  const ticked = (branch: StaleBranch) => !locked(branch) && (changed.get(branch.name) ?? branch.reason !== "gone");
  const doomed = cleanup?.branches.filter(ticked) ?? [];

  const run = async () => {
    onClose();
    const deleted: DeletedBranch[] = [];
    const failed: string[] = [];
    await runOp(tx("Delete branches"), async () => {
      for (const { name } of doomed) {
        try {
          // oxlint-disable-next-line no-await-in-loop -- Git locks its refs, so branches go one at a time
          deleted.push(await call(commands.vcsDeleteBranch(repo, name)));
        } catch (error) {
          failed.push(`${name}: ${errorMessage(error)}`);
        }
      }
    });
    const restore = async () => {
      const done = await runOp(tx("Restore branches"), async () => {
        // oxlint-disable-next-line no-await-in-loop -- one ref at a time
        for (const branch of deleted) await call(commands.vcsRestoreBranch(repo, branch));
        return true;
      });
      if (done) report(tx("Branches restored"));
    };
    report(
      deleted.length === 1 ? tx("1 branch deleted") : tx`${deleted.length} branches deleted`,
      deleted.length ? () => void restore() : undefined,
      failed.length ? "warning" : "info",
      failed.length ? tx`Not deleted: ${failed.join("; ")}` : undefined,
    );
  };

  return (
    <Dialog
      open
      title="Clean Up Branches"
      width={680}
      resizable="both"
      onClose={onClose}
      buttons={[
        {
          label: doomed.length === 1 ? tx("Delete 1 Branch") : tx`Delete ${doomed.length} Branches`,
          role: "default",
          disabled: doomed.length === 0,
          onClick: () => void run(),
        },
        { label: "Cancel", role: "cancel" },
      ]}
    >
      <div className={styles.body}>
        {!cleanup || cleanup.branches.length === 0 ? (
          <Waiting
            value={typeof loaded === "string" ? loaded : null}
            empty={cleanup ? tx("There is no branch to clean up.") : undefined}
          />
        ) : (
          <>
            <div>{tx("Local branches that are probably finished. Branches on the remote are not touched.")}</div>
            <ul className={styles.changes} aria-label={tx("Branches")}>
              {cleanup.branches.map((branch) => (
                <li key={branch.name} className={styles.branch} title={branch.subject}>
                  <Checkbox
                    className={styles.grow}
                    label={branch.name}
                    disabled={!!locked(branch)}
                    checked={ticked(branch)}
                    onChange={(on) => setChanged(new Map(changed).set(branch.name, on))}
                  />
                  <span className={styles.quiet}>
                    {locked(branch) ? whyLocked(branch) : whyStale(branch, cleanup.base)}
                  </span>
                  <span className={styles.quiet}>{formatTime(branch.lastCommitMs)}</span>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
    </Dialog>
  );
}

// --- Cherry-pick onto another branch ----------------------------------------

export function showCherryPickOnto(selected: readonly Commit[]) {
  const picked = newestFirst(selected);
  const first = picked[0];
  if (first)
    forRepo(commitRepo(first), (root, close) => <PickOntoDialog repo={root} picked={picked} onClose={close} />);
}

function PickOntoDialog({ repo, picked, onClose }: { repo: string; picked: readonly Commit[]; onClose: () => void }) {
  const branches = useBranches(repo);
  const [chosen, setChosen] = useState<string | null>(null);
  const options = branches
    .filter((branch) => !branch.remote && !branch.current)
    .map((branch) => ({ value: branch.name, label: branch.name, icon: "branch", verbatim: true }));

  const run = async () => {
    if (!chosen) return;
    onClose();
    const outcome = await runOp(tx("Cherry-Pick Onto Branch"), () =>
      call(commands.vcsCherryPickOnto(repo, picked.map((commit) => commit.id).reverse(), chosen)),
    );
    if (!outcome) return;
    if (outcome.kind === "conflicts") {
      const commit = picked.find(({ id }) => id === outcome.commit);
      report(
        tx`Not cherry-picked onto ${chosen}`,
        undefined,
        "warning",
        tx`“${commit?.summary ?? outcome.commit}” conflicts in ${outcome.files.join(", ")}. Nothing was changed. Check out the branch to resolve the conflicts there.`,
      );
      return;
    }
    if (outcome.picked === 0) {
      report(tx`${chosen} already has these changes`);
      return;
    }
    const undo = async () => {
      const done = await runOp(tx("Undo Cherry-Pick"), async () => {
        await call(commands.vcsRestoreOtherBranch(repo, chosen, outcome.change));
        return true;
      });
      if (done) report(tx("Cherry-pick undone"));
    };
    report(
      tx`${commits(outcome.picked)} cherry-picked onto ${chosen}`,
      () => void undo(),
      "info",
      outcome.skipped ? tx`${commits(outcome.skipped)} skipped: the branch has the changes already.` : undefined,
    );
  };

  return (
    <Dialog
      open
      title="Cherry-Pick Onto Branch"
      width={560}
      onClose={onClose}
      buttons={[
        { label: "Cherry-Pick", role: "default", disabled: !chosen, onClick: () => void run() },
        { label: "Cancel", role: "cancel" },
      ]}
    >
      <div className={styles.body}>
        <Select
          searchable
          autoFocus
          aria-label={tx("Branch")}
          placeholder="Select branch"
          value={chosen}
          options={options}
          onChange={setChosen}
        />
        <div>
          {picked.slice(0, 8).map((commit) => (
            <CommitRow key={commit.id} commit={{ short: commit.shortId, subject: commit.summary }} />
          ))}
          {picked.length > 8 && <div className={styles.quiet}>{tx`and ${picked.length - 8} more`}</div>}
        </div>
        <div>{tx("The commits are added to that branch. You stay on yours and no file changes.")}</div>
      </div>
    </Dialog>
  );
}
