/** The merge editor's toolbar and the row along its bottom that saves the file. */
import clsx from "clsx";
import { tx } from "@/platform/i18n";
import { Button, IconButton, T } from "@/ui";
import type { MergeCommand } from "./mergeActions";
import type { MergeSummary } from "./mergeModel";
import styles from "./MergeEditor.module.css";

interface ToolbarProps {
  /** The file being merged. */
  name: string;
  summary: MergeSummary;
  /** Moves between the conflicts of this merge editor. */
  step: (dir: 1 | -1) => void;
  /** Runs a command on this merge editor, whether or not it has focus. */
  run: (command: MergeCommand) => void;
  /** Conflict cleared or replaced outside this merge editor. */
  stale?: "resolved" | "changed";
}

/** Runs the button's command on its own editor; the action only supplies title and shortcut. */
const direct = (run: () => void) => (e: React.MouseEvent) => {
  e.preventDefault();
  run();
};

function leftText({ pending, conflicts }: MergeSummary) {
  if (!pending) return tx("Every conflict in this file is decided");
  const other = pending - conflicts;
  const changes = other === 1 ? tx`${other} change left in this file` : tx`${other} changes left in this file`;
  if (!conflicts) return changes;
  const left =
    conflicts === 1 ? tx`${conflicts} conflict left in this file` : tx`${conflicts} conflicts left in this file`;
  return other ? `${left}, ${changes}` : left;
}

export function MergeToolbar({ name, summary, step, run, stale }: ToolbarProps) {
  return (
    <div className={styles.toolbar} role="toolbar" aria-label={tx("Merge")}>
      <span className={styles.fileName}>{name}</span>
      <IconButton
        icon="arrow-up"
        title="Previous Conflict"
        action="diff.prevDifference"
        size="small"
        onClick={direct(() => step(-1))}
      />
      <IconButton
        icon="arrow-down"
        title="Next Conflict"
        action="diff.nextDifference"
        size="small"
        onClick={direct(() => step(1))}
      />
      <span className={styles.spring} />
      {summary.simple && (
        <Button size="small" disabled={!!stale} onClick={() => run("resolveSimple")}>
          <T>Resolve Simple Conflicts</T>
        </Button>
      )}
      <IconButton
        icon="more"
        title="More Merge Actions"
        size="small"
        action="merge.more"
        onClick={direct(() => run("more"))}
        data-merge-menu
      />
    </div>
  );
}

export function MergeFooter({
  summary,
  next,
  run,
  disabled = false,
}: {
  summary: MergeSummary | null;
  next: "file" | "review";
  run: (command: MergeCommand) => void;
  disabled?: boolean;
}) {
  return (
    <div className={styles.footer}>
      <span className={clsx(styles.status, summary && !summary.pending && styles.statusDone)} role="status">
        {summary && leftText(summary)}
      </span>
      <Button variant="primary" disabled={disabled || !summary || summary.pending > 0} onClick={() => run("apply")}>
        {next === "file" ? <T>Save and Next File</T> : <T>Save and Review</T>}
      </Button>
    </div>
  );
}
