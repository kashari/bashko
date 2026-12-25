/** Start a bisect, Recover Lost Commits and Compare Before and After Rebase. */
import { useState } from "react";
import type { BranchOperation, LostCommit, RangeDiffRow } from "@/bindings";
import { call, commands } from "@/platform/ipc";
import { tx } from "@/platform/i18n";
import { Button, Dialog, Input, List, Select, Spinner } from "@/ui";
import { newBranch } from "./branchOps";
import { showCommitRanges } from "./CompareBranches";
import { formatTime } from "./model";
import { runOp, saveAll } from "./ops";
import { DiffLines, Waiting, forRepo, useLoaded } from "./upkeepDialogs";
import styles from "./Upkeep.module.css";

// --- Bisect -----------------------------------------------------------------

export const showBisectStart = (repo: string | null, good: string) =>
  forRepo(repo, (root, close) => <BisectDialog repo={root} good={good} onClose={close} />);

function BisectDialog({ repo, good: initial, onClose }: { repo: string; good: string; onClose: () => void }) {
  const [bad, setBad] = useState("HEAD");
  const [good, setGood] = useState(initial);
  const run = async () => {
    onClose();
    await saveAll();
    await runOp(tx("Start Bisect"), () => call(commands.vcsBisectStart(repo, bad.trim(), good.trim())));
  };
  return (
    <Dialog
      open
      title="Bisect"
      width={520}
      onClose={onClose}
      buttons={[
        { label: "Start", role: "default", disabled: !bad.trim() || !good.trim(), onClick: () => void run() },
        { label: "Cancel", role: "cancel" },
      ]}
    >
      <div className={styles.body}>
        <div>
          {tx(
            "Finds the commit that broke something. Bashko checks out commits in between; you test each and say whether it is good or bad. Stop brings your branch back.",
          )}
        </div>
        <label className={styles.field}>
          <span>{tx("Bad commit")}</span>
          <Input value={bad} onChange={(event) => setBad(event.target.value)} />
        </label>
        <label className={styles.field}>
          <span>{tx("Good commit")}</span>
          <Input
            data-autofocus
            value={good}
            placeholder={tx("Tag, branch or hash from before the problem")}
            onChange={(event) => setGood(event.target.value)}
          />
        </label>
      </div>
    </Dialog>
  );
}

// --- Lost commits -----------------------------------------------------------

export const showLostCommits = (repo?: string | null) =>
  forRepo(repo, (root, close) => <LostDialog repo={root} onClose={close} />);

function LostDialog({ repo, onClose }: { repo: string; onClose: () => void }) {
  const loaded = useLoaded(() => call(commands.vcsLostCommits(repo)), repo);
  const [at, setAt] = useState(0);
  const lost: LostCommit[] = Array.isArray(loaded) ? loaded : [];
  const chosen = lost[Math.min(at, lost.length - 1)];
  const recover = (commit: LostCommit | undefined) => {
    if (!commit) return;
    onClose();
    void newBranch(commit.commit, repo);
  };
  return (
    <Dialog
      open
      title="Recover Lost Commits"
      width={700}
      resizable="both"
      onClose={onClose}
      footerStart={
        chosen && (
          <Button
            onClick={() => {
              onClose();
              const ranges = [{ repo, from: "HEAD", to: chosen.commit }];
              showCommitRanges(tx`Lost Commits: ${chosen.subject}`, ranges, () => recover(chosen));
            }}
          >
            Show Commits
          </Button>
        )
      }
      buttons={[
        { label: "New Branch…", role: "default", disabled: !chosen, onClick: () => recover(chosen) },
        { label: "Close", role: "cancel" },
      ]}
    >
      <div className={styles.body}>
        <div>
          {tx("Commits that no branch, tag or stash has any more. Git deletes them for good after some weeks.")}
        </div>
        {lost.length === 0 ? (
          <Waiting
            value={typeof loaded === "string" ? loaded : null}
            empty={loaded ? tx("No lost commits.") : undefined}
          />
        ) : (
          <List
            className={styles.list}
            aria-label={tx("Lost commits")}
            items={lost}
            getKey={(commit) => commit.commit}
            activeIndex={at}
            onActiveChange={setAt}
            onActivate={recover}
            renderItem={(commit) => (
              <span className={styles.row}>
                <span className={styles.hash}>{commit.short}</span>
                <span className={styles.grow} title={commit.subject}>
                  {commit.subject}
                </span>
                {commit.commits > 1 && <span className={styles.quiet}>{tx`and ${commit.commits - 1} before it`}</span>}
                <span className={styles.quiet}>{commit.author}</span>
                <span className={styles.quiet}>{formatTime(commit.timeMs)}</span>
              </span>
            )}
          />
        )}
      </div>
    </Dialog>
  );
}

// --- Before and after a rebase ----------------------------------------------

export const showRangeDiff = (repo?: string | null) =>
  forRepo(repo, (root, close) => <RangeDiffDialog repo={root} onClose={close} />);

const changeLabel: Record<RangeDiffRow["change"], () => string> = {
  same: () => tx("same"),
  changed: () => tx("changed"),
  removed: () => tx("removed"),
  added: () => tx("added"),
};

function RangeDiffDialog({ repo, onClose }: { repo: string; onClose: () => void }) {
  const operations = useLoaded(() => call(commands.vcsLastOperations(repo, 30)), repo);
  const list: BranchOperation[] = Array.isArray(operations) ? operations : [];
  const [picked, setPicked] = useState<number | null>(null);
  const at =
    picked ??
    Math.max(
      0,
      list.findIndex((operation) => operation.onto !== null),
    );
  const operation = list[at];
  const loaded = useLoaded(
    async () =>
      operation ? call(commands.vcsRangeDiff(repo, operation.before, operation.after, operation.onto)) : null,
    `${operation?.before}:${operation?.after}`,
  );
  const rows: RangeDiffRow[] | null = Array.isArray(loaded) ? loaded : null;
  const [pickedRow, setRow] = useState<number | null>(null);
  // Start at the first commit that is not the same.
  const row = pickedRow ?? Math.max(0, rows?.findIndex((r) => r.change !== "same") ?? 0);
  const shown = rows?.[row];
  return (
    <Dialog
      open
      title="Compare Before and After Rebase"
      width={820}
      resizable="both"
      onClose={onClose}
      buttons={[{ label: "Close", role: "cancel" }]}
    >
      <div className={styles.body}>
        {list.length === 0 ? (
          <Waiting
            value={typeof operations === "string" ? operations : null}
            empty={operations ? tx("Nothing has changed this branch yet.") : undefined}
          />
        ) : (
          <Select
            aria-label={tx("Operation")}
            value={String(at)}
            options={list.map((o, index) => ({
              value: String(index),
              label: o.what,
              detail: formatTime(o.timeMs),
              verbatim: true,
            }))}
            onChange={(value) => {
              setPicked(Number(value));
              setRow(null);
            }}
          />
        )}
        {typeof loaded === "string" ? (
          <Waiting value={loaded} />
        ) : !rows ? (
          operation && <Spinner size={14} />
        ) : (
          <>
            <List
              className={styles.list}
              aria-label={tx("Commits")}
              items={rows}
              getKey={(r, index) => `${index}:${r.after ?? r.before}`}
              activeIndex={row}
              onActiveChange={setRow}
              empty={tx("No commits to compare.")}
              renderItem={(r) => (
                <span className={styles.row}>
                  <span className={styles.tag} data-change={r.change}>
                    {changeLabel[r.change]()}
                  </span>
                  <span className={styles.hash}>{(r.after ?? r.before)?.slice(0, 8)}</span>
                  <span className={styles.grow} title={r.subject}>
                    {r.subject}
                  </span>
                </span>
              )}
            />
            {shown?.diff ? (
              <DiffLines lines={shown.diff.trimEnd().split("\n")} />
            ) : (
              shown && (
                <div className={styles.empty}>
                  {shown.change === "same"
                    ? tx("This commit has the same changes as before.")
                    : shown.change === "added"
                      ? tx("This commit was not there before.")
                      : tx("This commit is no longer there.")}
                </div>
              )
            )}
          </>
        )}
      </div>
    </Dialog>
  );
}
