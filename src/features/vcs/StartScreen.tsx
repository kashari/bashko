/** The empty editor of a Git project: the branch, what is not committed or pushed yet, and the latest commits. */
import { useEffect, useState } from "react";
import type { Commit } from "@/bindings";
import { executeAction } from "@/platform/actions";
import { tx } from "@/platform/i18n";
import { call, commands } from "@/platform/ipc";
import { Icon } from "@/ui";
import { revealCommit } from "./logStore";
import { formatTime } from "./model";
import { currentRepoRoot, useVcs } from "./store";
import { outgoingCount } from "./syncCommits";
import styles from "./StartScreen.module.css";

const RECENT = 6;
const NO_COMMITS: Commit[] = [];

function useRecentCommits(repo: string | null, head: string | null | undefined): Commit[] {
  const [found, setFound] = useState<{ repo: string; commits: Commit[] } | null>(null);
  useEffect(() => {
    if (!repo || !head) return;
    let live = true;
    const query = { branch: "HEAD", path: null, author: null, text: null, skip: 0, limit: RECENT };
    call(commands.vcsLog(repo, query)).then(
      (commits) => live && setFound({ repo, commits }),
      () => live && setFound(null),
    );
    return () => {
      live = false;
    };
  }, [repo, head]);
  return head && found?.repo === repo ? found.commits : NO_COMMITS;
}

function changesText(count: number): string {
  if (!count) return tx("No uncommitted changes");
  return count === 1 ? tx`${count} uncommitted change` : tx`${count} uncommitted changes`;
}

export function StartScreen() {
  const available = useVcs((s) => s.available && s.statusLoaded);
  const repo = useVcs((s) => (s.available ? currentRepoRoot() : null));
  const branch = useVcs((s) => s.branch);
  const changes = useVcs((s) => s.status.length);
  const commits = useRecentCommits(repo, branch?.headCommit);
  if (!available || !branch) return null;
  const outgoing = outgoingCount(branch);
  const rows = [
    { icon: "commit", text: changesText(changes), action: "toolwindow.commit" },
    outgoing > 0 && {
      icon: "git-push",
      text: outgoing === 1 ? tx`${outgoing} commit to push` : tx`${outgoing} commits to push`,
      action: "vcs.push",
    },
    branch.behind > 0 && {
      icon: "git-pull",
      text: branch.behind === 1 ? tx`${branch.behind} commit to pull` : tx`${branch.behind} commits to pull`,
      action: "vcs.update",
    },
  ].filter((row) => !!row);
  return (
    <section className={styles.start} aria-label={tx("Repository")}>
      <h2 className={styles.branch}>
        <Icon name="branch" />
        <span>{branch.head ?? tx`Detached at ${branch.headCommit?.slice(0, 8) ?? ""}`}</span>
      </h2>
      {rows.map((row) => (
        <button key={row.action} type="button" className={styles.row} onClick={() => void executeAction(row.action)}>
          <Icon name={row.icon} />
          <span className={styles.text}>{row.text}</span>
        </button>
      ))}
      {commits.length > 0 && (
        <>
          <h3 className={styles.title}>{tx("Recent commits")}</h3>
          {commits.map((commit) => (
            <button
              key={commit.id}
              type="button"
              className={styles.row}
              onClick={() => void revealCommit(commit.id, repo)}
            >
              <span className={styles.text}>{commit.summary}</span>
              <span className={styles.quiet}>{commit.author}</span>
              <span className={styles.quiet}>{formatTime(commit.timeMs)}</span>
            </button>
          ))}
        </>
      )}
    </section>
  );
}
