/** Conflicts that aren't about lines: what happened in plain words, and one button per outcome. */
import { useEffect, useMemo, useRef, useState } from "react";
import type { ConflictFile, ConflictSide, MergeVersions } from "@/bindings";
import { tx, useTxTemplate } from "@/platform/i18n";
import { call, commands } from "@/platform/ipc";
import { Button, Kbd } from "@/ui";
import { DiffEditor } from "./DiffEditor";
import { diffInput } from "./diffInput";
import { mergeTitles } from "./conflicts";
import { acceptConflictSide } from "./conflictsUi";
import { baseName } from "./model";
import type { MergeSides } from "@/bindings";
import styles from "./MergeWorkspace.module.css";

interface Outcome {
  label: string;
  run: () => Promise<boolean>;
}

const short = (id: string | null) => id?.slice(0, 8) ?? "";

function describe(file: ConflictFile, paths: readonly string[]): { text: string; outcomes: Outcome[] } {
  const name = baseName(file.path);
  const take = (side: ConflictSide, of: readonly string[] = paths) => acceptConflictSide(of, side);
  const yours = (label: string): Outcome => ({ label, run: () => take("ours") });
  const theirs = (label: string): Outcome => ({ label, run: () => take("theirs") });
  switch (file.shape) {
    case "deletedByYou":
      return {
        text: tx`You deleted ${name}. The other side changed it.`,
        outcomes: [yours(tx("Delete the File")), theirs(tx("Keep Their Version"))],
      };
    case "deletedByThem":
      return {
        text: tx`The other side deleted ${name}. You changed it.`,
        outcomes: [yours(tx("Keep Your Version")), theirs(tx("Delete the File"))],
      };
    case "submodule":
      return {
        text: tx`${name} is a submodule, and the two sides point it at different commits. If one commit contains the other, take the newer one.`,
        outcomes: [
          yours(file.yours ? tx`Use Your Commit ${short(file.yours)}` : tx("Remove the Submodule")),
          theirs(file.theirs ? tx`Use Their Commit ${short(file.theirs)}` : tx("Remove the Submodule")),
        ],
      };
    case "link":
      return {
        text: tx`${name} is a symbolic link on at least one side, so its text can't be merged.`,
        outcomes: [yours(tx("Keep Yours")), theirs(tx("Keep Theirs"))],
      };
    default: {
      const { rename } = file;
      if (!rename?.yours || !rename.theirs)
        return {
          text: tx`Git could not say what happened to ${name}. Choose the side to take.`,
          outcomes: [yours(tx("Take Yours")), theirs(tx("Take Theirs"))],
        };
      const [mine, other] = [rename.yours, rename.theirs];
      return {
        text: tx`You renamed ${baseName(rename.from)} to ${baseName(mine)}. The other side renamed it to ${baseName(other)}. The changes inside the file are already merged.`,
        outcomes: [
          yours(tx`Name It ${baseName(mine)}`),
          theirs(tx`Name It ${baseName(other)}`),
          {
            label: tx("Keep Both Files"),
            run: async () => (await take("ours", [rename.from, mine])) && take("theirs", [other]),
          },
        ],
      };
    }
  }
}

export function MergeChoice({
  file,
  paths,
  sides,
  onResolved,
}: {
  file: ConflictFile;
  /** Every path of the conflict: a file renamed on both sides has three. */
  paths: readonly string[];
  sides: MergeSides;
  onResolved: (path: string) => void;
}) {
  const txt = useTxTemplate();
  const titles = mergeTitles(sides);
  const { text, outcomes } = describe(file, paths);
  const [busy, setBusy] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => root.current?.focus(), []);
  const choose = async (outcome: Outcome) => {
    if (busy) return;
    setBusy(true);
    if (await outcome.run()) onResolved(file.path);
    else setBusy(false);
  };
  return (
    <div
      ref={root}
      data-merge-file=""
      className={styles.choice}
      tabIndex={-1}
      onKeyDown={(e) => {
        const outcome = e.metaKey || e.ctrlKey ? undefined : outcomes[Number(e.key) - 1];
        if (!outcome) return;
        e.preventDefault();
        void choose(outcome);
      }}
    >
      <p className={styles.choiceText}>{text}</p>
      <dl className={styles.choiceSides}>
        <dt>{tx("Yours")}</dt>
        <dd>{txt(titles.yours)}</dd>
        <dt>{tx("Theirs")}</dt>
        <dd>{txt(titles.theirs)}</dd>
      </dl>
      <div className={styles.choiceButtons}>
        {outcomes.map((outcome, i) => (
          <Button key={outcome.label} disabled={busy} onClick={() => void choose(outcome)}>
            <Kbd>{i + 1}</Kbd>
            {outcome.label}
          </Button>
        ))}
      </div>
      {(file.shape === "deletedByYou" || file.shape === "deletedByThem") && <Survivor file={file} />}
    </div>
  );
}

/** What the side that kept the file did to it: the work that deleting it would drop. */
function Survivor({ file }: { file: ConflictFile }) {
  const [versions, setVersions] = useState<MergeVersions | null>(null);
  useEffect(() => {
    let alive = true;
    void call(commands.vcsConflictVersions(file.path))
      .then((found) => alive && setVersions(found))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [file.path]);
  const input = useMemo(() => {
    const kept = versions && !versions.binary ? (versions.ours ?? versions.theirs) : null;
    if (kept === null || !versions) return null;
    return diffInput({
      path: file.path,
      left: { type: "text", text: versions.base ?? "", label: tx("Original") },
      right: { type: "text", text: kept, label: versions.ours === null ? tx("Theirs") : tx("Yours") },
      embedded: true,
    });
  }, [versions, file.path]);
  return input && <div className={styles.diff}>{<DiffEditor input={input} />}</div>;
}
