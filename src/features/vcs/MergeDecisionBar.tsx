/** The decisions for the conflict at hand, in words, with the commits behind each side. */
import { useEffect, useState } from "react";
import type { MergeReason } from "@/bindings";
import { executeAction } from "@/platform/actions";
import { tx } from "@/platform/i18n";
import { call, commands } from "@/platform/ipc";
import { Button, Kbd, T } from "@/ui";
import type { MergeCommand } from "./mergeActions";
import { originLabel } from "./mergeGutters";
import type { MergeOrigin } from "./mergeModel";
import { relativeBlameDate } from "./inlineBlame";
import styles from "./MergeEditor.module.css";

/** The conflict the bar is about. */
export interface ActiveConflict {
  index: number;
  /** Which of the file's conflicts it is, from 1. */
  position: number;
  count: number;
  origin: MergeOrigin | null;
  resolved: boolean;
  /** Its lines in each side's version, 0-based, end excluded. */
  yours: [number, number];
  theirs: [number, number];
}

const CHOICES: readonly [MergeCommand, string, string, readonly MergeOrigin[]][] = [
  ["takeYours", "1", "Yours", ["left"]],
  ["takeTheirs", "2", "Theirs", ["right"]],
  ["takeBoth", "3", "Both", ["both"]],
  ["takeBothReversed", "4", "Both, theirs first", ["bothReversed"]],
  ["takeOriginal", "0", "Original", ["base"]],
];

export function MergeDecisionBar({
  path,
  conflict,
  disabled,
  canUndo,
  run,
}: {
  path: string;
  conflict: ActiveConflict | null;
  disabled: boolean;
  canUndo: boolean;
  run: (command: MergeCommand) => void;
}) {
  const state = !conflict
    ? null
    : conflict.resolved && conflict.origin
      ? originLabel(conflict.origin)
      : tx("Undecided");
  return (
    <div className={styles.decision} role="group" aria-label={tx("Decide this conflict")}>
      <div className={styles.decisionRow}>
        <span
          className={styles.decisionTitle}
          role="status"
          data-open={conflict && !conflict.resolved ? true : undefined}
        >
          {conflict ? tx`Conflict ${conflict.position} of ${conflict.count}: ${state!}` : tx("No conflict selected")}
        </span>
        {CHOICES.map(([command, key, label, origins]) => (
          <Button
            key={command}
            size="small"
            disabled={disabled || !conflict}
            aria-pressed={!!conflict?.resolved && !!conflict.origin && origins.includes(conflict.origin)}
            data-chosen={(conflict?.resolved && conflict.origin && origins.includes(conflict.origin)) || undefined}
            onClick={() => run(command)}
          >
            <Kbd>{key}</Kbd>
            <T>{label}</T>
          </Button>
        ))}
        <Button size="small" disabled={disabled || !conflict} onClick={() => run("editResult")}>
          <Kbd>E</Kbd>
          <T>Edit</T>
        </Button>
        <Button
          size="small"
          className={styles.decisionUndo}
          disabled={disabled || !canUndo}
          onClick={() => run("undo")}
        >
          <Kbd>U</Kbd>
          <T>Undo</T>
        </Button>
      </div>
      {conflict && <Reasons path={path} conflict={conflict} />}
    </div>
  );
}

type Side = "ours" | "theirs";
interface Found {
  key: string;
  ours: MergeReason[];
  theirs: MergeReason[];
}
/** Shown at once; the rest unfold. */
const SHORT = 1;

function Reasons({ path, conflict }: { path: string; conflict: ActiveConflict }) {
  const { yours, theirs } = conflict;
  const key = JSON.stringify([path, yours, theirs]);
  const [found, setFound] = useState<Found | null>(null);
  const [all, setAll] = useState(false);
  useEffect(() => {
    let alive = true;
    const [, ours, other] = JSON.parse(key) as [string, [number, number], [number, number]];
    const load = async () => {
      const side = (which: Side, lines: [number, number]) =>
        call(commands.vcsMergeReasons(path, which, lines)).catch((): MergeReason[] => []);
      const [a, b] = await Promise.all([side("ours", ours), side("theirs", other)]);
      if (alive) setFound({ key, ours: a, theirs: b });
    };
    // Stepping through conflicts quickly asks only for the one it ends on.
    const timer = setTimeout(() => void load(), 150);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [key, path]);
  if (!found) return <div className={styles.reasons} />;
  const more = Math.max(found.ours.length, found.theirs.length) > SHORT;
  return (
    <div className={styles.reasons} data-stale={found.key !== key || undefined}>
      <Side label={tx("Yours")} reasons={found.ours} path={path} all={all} />
      <Side label={tx("Theirs")} reasons={found.theirs} path={path} all={all} />
      {more && (
        <button type="button" className={styles.processedLink} aria-expanded={all} onClick={() => setAll(!all)}>
          {all ? <T>Fewer commits</T> : <T>All commits</T>}
        </button>
      )}
    </div>
  );
}

function Side({
  label,
  reasons,
  path,
  all,
}: {
  label: string;
  reasons: readonly MergeReason[];
  path: string;
  all: boolean;
}) {
  return (
    <div className={styles.reasonSide}>
      <span className={styles.reasonLabel}>{label}</span>
      {reasons.length ? (
        <ul>
          {reasons.slice(0, all ? undefined : SHORT).map((reason) => (
            <li key={reason.commit}>
              <button
                type="button"
                className={styles.processedLink}
                title={tx("Show in Git Log")}
                onClick={() => void executeAction("vcs.showCommit", { id: reason.commit, path })}
              >
                {reason.short}
              </button>{" "}
              {reason.subject}{" "}
              <span className={styles.reasonBy}>
                {reason.author}, {relativeBlameDate(reason.timeMs)}
              </span>
            </li>
          ))}
        </ul>
      ) : (
        <span className={styles.reasonBy}>
          <T>No commit changed these lines</T>
        </span>
      )}
    </div>
  );
}
